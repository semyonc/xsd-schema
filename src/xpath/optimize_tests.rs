//! What compiling decides about a bound expression: the decisions, read from
//! the arena of a compiled expression and shown as the forms an evaluation
//! runs, and evaluations of the same expression compiled with and without
//! them, which must agree in everything a caller can observe.

use std::cell::RefCell;
use std::cmp::Ordering;
use std::rc::Rc;

use super::*;
use crate::document::{BufferDocNavigator, BufferDocumentBuilder, BufferDocumentOptions};
use crate::namespace::table::NameTable;
use crate::namespace::NamespaceContextSnapshot;
use crate::types::XmlValue;
use crate::xpath::api::XPathExpr;
use crate::xpath::ast::{
    NameTest as AstNameTest, NodeTest as AstNodeTest, PathStepNode, ValueNode,
};
use crate::xpath::context::{DynamicContext, XPathContext};
use crate::xpath::error::XPathError;
use crate::xpath::functions::{
    BuiltinEvaluator, FunctionEvaluator, FunctionHandle, XPath10Catalog, XPath10Evaluator,
    XPathValue, FN_NAMESPACE,
};
use crate::xpath::iterator::XmlItem;
use crate::xpath::node_ops::same_node;
use crate::xpath::{
    Collation, CollationResolver, DomNavigator, DomNodeType, RoXmlNavigator, XPathMode,
};

// ============================================================================
// The forms an evaluation runs
// ============================================================================

/// The expression entered at `id` as an evaluation runs it: a forwarded node
/// is shown as its target, so a wrapper that is skipped does not appear.
fn shown(arena: &AstArena, id: AstNodeId) -> String {
    let id = match arena.form(id) {
        Form::Forward(target) => target,
        _ => id,
    };
    let list = |ids: &[AstNodeId]| {
        ids.iter()
            .map(|&id| shown(arena, id))
            .collect::<Vec<_>>()
            .join(", ")
    };
    match arena.get(id) {
        AstNode::ContextItem(_) => "ContextItem".to_string(),
        AstNode::Value(value) => match value {
            ValueNode::Empty => "Empty".to_string(),
            ValueNode::String(text) => format!("String({text:?})"),
            ValueNode::Integer(text) => format!("Integer({text})"),
            ValueNode::Decimal(text) => format!("Decimal({text})"),
            ValueNode::Double(text) => format!("Double({text})"),
            ValueNode::Boolean(value) => format!("Boolean({value})"),
            ValueNode::Typed(value) => format!("Typed({})", value.to_string_value()),
        },
        AstNode::VarRef(var) => format!("Var(${})", var.local_name),
        AstNode::Expr(expr) if expr.items.len() == 1 => format!("Expr({})", list(&expr.items)),
        AstNode::Expr(expr) => format!("Seq({})", list(&expr.items)),
        AstNode::PathExpr(path) => {
            let origin = if path.is_absolute { "root" } else { "focus" };
            let mut parts = vec![origin.to_string()];
            parts.extend(path_steps(arena, &path.steps));
            format!("Path({})", parts.join(", "))
        }
        AstNode::PathStep(step) => step_shown(arena, step, step.axis),
        AstNode::FunctionCall(call) => {
            let mut name = if call.prefix.is_empty() {
                call.local_name.clone()
            } else {
                format!("{}:{}", call.prefix, call.local_name)
            };
            if let Form::Call(consumer) = arena.form(id) {
                name = format!("{name} into {consumer:?}");
            }
            format!(
                "Call({name}{}{})",
                if call.args.is_empty() { "" } else { ", " },
                list(&call.args)
            )
        }
        AstNode::FilterExpr(filter) => format!(
            "Filter({}{})",
            shown(arena, filter.base),
            predicates(arena, &filter.predicates)
        ),
        AstNode::BinaryOp(op) => format!(
            "{:?}({}, {})",
            op.kind,
            shown(arena, op.left),
            shown(arena, op.right)
        ),
        AstNode::If(node) => format!(
            "If({}, {}, {})",
            shown(arena, node.test),
            shown(arena, node.then_branch),
            shown(arena, node.else_branch)
        ),
        AstNode::UnaryOp(op) => format!("{:?}({})", op.kind, shown(arena, op.operand)),
        AstNode::Range(range) => format!(
            "Range({}, {})",
            shown(arena, range.start),
            shown(arena, range.end)
        ),
        AstNode::TypeExpr(expr) => format!("{:?}({})", expr.kind, shown(arena, expr.operand)),
        AstNode::For(_) => "For(…)".to_string(),
        AstNode::Quantified(_) => "Quantified(…)".to_string(),
    }
}

/// The steps of a path as an evaluation runs them: a descendant pair as the
/// one step it runs, on the `descendant` axis with the second step's test.
fn path_steps(arena: &AstArena, steps: &[AstNodeId]) -> Vec<String> {
    let mut shown_steps = Vec::new();
    let mut index = 0;
    while index < steps.len() {
        let pair = matches!(
            arena.form(steps[index]),
            Form::Step {
                how: StepForm::DescendantPair,
                finish: Finish::Pass,
            }
        );
        match (pair, steps.get(index + 1).map(|&id| arena.get(id))) {
            (true, Some(AstNode::PathStep(second))) => {
                shown_steps.push(step_shown(arena, second, Axis::Descendant));
                index += 2;
            }
            _ => {
                shown_steps.push(shown(arena, steps[index]));
                index += 1;
            }
        }
    }
    shown_steps
}

fn step_shown(arena: &AstArena, step: &PathStepNode, axis: Axis) -> String {
    let test = match &step.test {
        AstNodeTest::Name(AstNameTest { prefix, local_name }) => {
            match (prefix.as_deref(), local_name.as_deref()) {
                (None, None) => "*".to_string(),
                (None, Some(local)) => format!("*:{local}"),
                (Some(prefix), None) => format!("{prefix}:*"),
                (Some(""), Some(local)) => local.to_string(),
                (Some(prefix), Some(local)) => format!("{prefix}:{local}"),
            }
        }
        AstNodeTest::Kind(kind) => kind.to_string(),
    };
    format!("{axis:?}({test}){}", predicates(arena, &step.predicates))
}

fn predicates(arena: &AstArena, predicates: &[AstNodeId]) -> String {
    predicates
        .iter()
        .map(|&id| format!("[{}]", shown(arena, id)))
        .collect()
}

fn names_with_prefixes(names: &NameTable) -> NamespaceContextSnapshot {
    let mut namespaces = NamespaceContextSnapshot::default();
    for (prefix, uri) in [
        ("a", "urn:a"),
        ("xs", "http://www.w3.org/2001/XMLSchema"),
        ("fn", FN_NAMESPACE),
    ] {
        namespaces
            .bindings
            .push((names.add(prefix), names.add(uri)));
    }
    namespaces
}

fn compiled(source: &str) -> XPathExpr {
    let names = NameTable::new();
    let ctx = XPathContext::new(&names).with_namespaces(names_with_prefixes(&names));
    XPathExpr::compile_with_vars(source, &ctx, &["x"]).unwrap_or_else(|e| panic!("{source}: {e}"))
}

/// The expression `source` as an evaluation of it runs it, from its entry.
fn effective(source: &str) -> String {
    let expr = compiled(source);
    shown(expr.arena(), expr.entry())
}

/// The same, compiled without the decisions: the tree as it is bound.
fn as_bound(source: &str) -> String {
    let names = NameTable::new();
    let ctx = XPathContext::new(&names).with_namespaces(names_with_prefixes(&names));
    let expr = XPathExpr::compile_unoptimized(source, &ctx, &["x"]).unwrap();
    assert_eq!(expr.entry(), expr.root());
    shown(expr.arena(), expr.root())
}

#[test]
fn an_expr_of_one_item_forwards_to_the_node_it_evaluates_to() {
    let expr = compiled("(1)");
    let arena = expr.arena();
    let Form::Forward(target) = arena.form(expr.root()) else {
        panic!("the root Expr of (1) forwards");
    };
    assert!(matches!(arena.get(target), AstNode::Value(ValueNode::Integer(text)) if text == "1"));
    assert_eq!(expr.entry(), target);
}

#[test]
fn an_expr_of_two_items_or_none_is_plain() {
    for source in ["1, 2", "()", "(1, 2)[1]"] {
        let expr = compiled(source);
        let arena = expr.arena();
        for (id, node) in arena.iter() {
            if let AstNode::Expr(expr_node) = node {
                if expr_node.items.len() != 1 {
                    assert_eq!(arena.form(id), Form::Plain, "{source}: node {id}");
                }
            }
        }
    }
}

#[test]
fn a_long_flat_path_and_a_deep_expression_are_walked_without_recursion() {
    // 2,000 steps side by side, and the deepest nesting the parser accepts.
    let flat = vec!["a"; 2_000].join("/");
    let expr = compiled(&flat);
    assert!(matches!(expr.arena().form(expr.root()), Form::Forward(_)));

    // Binding and evaluation recurse, and an unoptimized build's frames are
    // large (`depth.rs`), so the deep case gets a thread with a large stack.
    std::thread::Builder::new()
        .stack_size(1 << 28)
        .spawn(|| {
            let depth = crate::xpath::depth::MAX_EXPRESSION_DEPTH / 2 - 2;
            let deep = format!("{}1{}", "(".repeat(depth), ")".repeat(depth));
            let expr = compiled(&deep);
            assert!(matches!(expr.arena().form(expr.root()), Form::Forward(_)));
        })
        .unwrap()
        .join()
        .unwrap();
}

#[test]
fn a_tree_built_by_hand_is_plain() {
    use crate::xpath::arena::SourceSpan;
    use crate::xpath::ast::{ExprNode, ValueNode};
    let mut arena = AstArena::new();
    let one = arena.add(AstNode::Value(ValueNode::Integer("1".to_string())));
    let root = arena.add(AstNode::Expr(ExprNode::single(one, SourceSpan::new(0, 1))));
    assert_eq!(arena.form(root), Form::Plain);
}

// ============================================================================
// The same expression with and without the decisions
// ============================================================================

/// The test document: nested items, items in another namespace with the same
/// local name, text, a comment, a processing instruction, and a quantity that
/// is not a number.
const DOC: &str = r#"<orders xmlns:a="urn:a"><order id="o1" date="2026-01-01"><item sku="P1" qty="5" price="10"/><item sku="P2" qty="15" price="200"/><note>first</note></order><order id="o2"><item sku="P1" qty="x" price="300"/><!--c--><?pi data?>text<sub><item sku="P3" qty="1"/><a:item sku="A1"/></sub></order><a:order><a:item sku="A2"/><item sku="P4" qty="y"/></a:order></orders>"#;

/// What a caller can observe of one evaluation.
#[derive(Debug)]
struct Observed<N: DomNavigator> {
    /// The value, as the variant it came in, or the error's code and text.
    value: Result<XPathValue<N>, (Option<&'static str>, String)>,
    warnings: Vec<(&'static str, String)>,
    /// The calls the function evaluator received, in order: the function and
    /// every argument's items, a node by where it is in its tree.
    calls: Vec<String>,
    /// The calls of the collation resolver and of its collation, in order.
    collations: Vec<String>,
}

/// A node as a caller can tell it from another: its path of positions from
/// the top of its tree, an attribute or namespace node by its name. The same
/// node gives the same key in every evaluation.
fn node_key<N: DomNavigator>(node: &N) -> String {
    let mut steps = Vec::new();
    let mut at = node.clone();
    loop {
        let step = match at.node_type() {
            DomNodeType::Attribute => format!("@{}", at.name()),
            DomNodeType::Namespace => format!("namespace({})", at.local_name()),
            _ => {
                let mut position = 1;
                let mut sibling = at.clone();
                while sibling.move_to_prev_sibling() {
                    position += 1;
                }
                position.to_string()
            }
        };
        if !at.move_to_parent() {
            steps.push(format!("{:?}", at.node_type()));
            break;
        }
        steps.push(step);
    }
    steps.reverse();
    steps.join("/")
}

/// The items of a value as a caller can tell them apart: a node by its key,
/// an atomic value by its type and value.
fn items_shown<N: DomNavigator>(value: &XPathValue<N>) -> String {
    let items: Vec<String> = value
        .as_slice()
        .iter()
        .map(|item| match item {
            XmlItem::Node(node) => node_key(node),
            XmlItem::Atomic(atomic) => format!("{atomic:?}"),
        })
        .collect();
    format!("[{}]", items.join(" "))
}

/// The URI of the recording collation (see [`recording_collation`]).
const RECORDING_COLLATION: &str = "urn:x-test:recording-collation";

thread_local! {
    /// The collation calls of the evaluation running on this thread.
    static COLLATIONS: RefCell<Vec<String>> = const { RefCell::new(Vec::new()) };
}

/// A host's collation resolver that records every call, and answers with a
/// collation that records every comparison and orders by code point.
#[derive(Debug)]
struct RecordingResolver;

impl CollationResolver for RecordingResolver {
    fn resolve(&self, uri: &str) -> Option<Rc<dyn Collation>> {
        COLLATIONS.with(|log| log.borrow_mut().push(format!("resolve {uri}")));
        Some(Rc::new(RecordingCollation))
    }
}

struct RecordingCollation;

impl Collation for RecordingCollation {
    fn compare(&self, a: &str, b: &str) -> Ordering {
        COLLATIONS.with(|log| log.borrow_mut().push(format!("compare {a:?} {b:?}")));
        a.cmp(b)
    }
}

/// `ctx` with the recording collation as its default: every comparison of
/// two strings goes to the host.
fn recording_collation(ctx: XPathContext<'_>) -> XPathContext<'_> {
    ctx.with_collation_resolver(&RecordingResolver)
        .with_default_collation(RECORDING_COLLATION)
}

/// A host's collation resolver that records every call and answers with a
/// recording collation that has a sort key: `keyed` (its key agrees with its
/// compare: code point order) or `badkey` (it compares ASCII letters without
/// case but keys the raw bytes, against the documented contract).
#[derive(Debug)]
struct KeyedResolver;

impl CollationResolver for KeyedResolver {
    fn resolve(&self, uri: &str) -> Option<Rc<dyn Collation>> {
        COLLATIONS.with(|log| log.borrow_mut().push(format!("resolve {uri}")));
        match uri {
            "urn:x-test:keyed" => Some(Rc::new(KeyedCollation { caseless: false })),
            "urn:x-test:badkey" => Some(Rc::new(KeyedCollation { caseless: true })),
            _ => None,
        }
    }
}

struct KeyedCollation {
    caseless: bool,
}

impl Collation for KeyedCollation {
    fn compare(&self, a: &str, b: &str) -> Ordering {
        COLLATIONS.with(|log| log.borrow_mut().push(format!("compare {a:?} {b:?}")));
        if self.caseless {
            a.to_ascii_lowercase().cmp(&b.to_ascii_lowercase())
        } else {
            a.cmp(b)
        }
    }

    fn sort_key(&self, s: &str) -> Option<Vec<u8>> {
        COLLATIONS.with(|log| log.borrow_mut().push(format!("key {s:?}")));
        Some(s.as_bytes().to_vec())
    }
}

/// `ctx` with the recording collation whose sort key agrees with its compare
/// as its default.
fn keyed_collation(ctx: XPathContext<'_>) -> XPathContext<'_> {
    ctx.with_collation_resolver(&KeyedResolver)
        .with_default_collation("urn:x-test:keyed")
}

/// `ctx` with the recording collation whose sort key disagrees with its
/// compare as its default.
fn badkey_collation(ctx: XPathContext<'_>) -> XPathContext<'_> {
    ctx.with_collation_resolver(&KeyedResolver)
        .with_default_collation("urn:x-test:badkey")
}

/// `ctx` as it is: the codepoint collation.
fn codepoint_collation(ctx: XPathContext<'_>) -> XPathContext<'_> {
    ctx
}

/// The default collations [`differential`] compares under.
type DefaultCollation = for<'a> fn(XPathContext<'a>) -> XPathContext<'a>;

/// The function evaluator an evaluation runs with: none (the built-in
/// functions, where a path argument may feed its function directly), or a
/// host's, which records every call and answers with the built-in function,
/// its value given as a vector when `uncanonical` (a host may return
/// `Sequence([])` or a vector of one item).
#[derive(Clone, Copy, Debug)]
enum Host {
    Builtin,
    Recorder { uncanonical: bool },
}

const HOSTS: [Host; 3] = [
    Host::Builtin,
    Host::Recorder { uncanonical: false },
    Host::Recorder { uncanonical: true },
];

/// A host's function evaluator (see [`Host`]): in the 1.0 language it answers
/// as the 1.0 evaluator does.
struct Recorder<'l> {
    log: &'l RefCell<Vec<String>>,
    uncanonical: bool,
    xpath10: bool,
}

impl<N: DomNavigator> FunctionEvaluator<N> for Recorder<'_> {
    fn eval(
        &self,
        handle: FunctionHandle,
        ctx: &mut DynamicContext<'_, N>,
        args: Vec<XPathValue<N>>,
    ) -> Result<XPathValue<N>, XPathError> {
        let shown: Vec<String> = args.iter().map(items_shown).collect();
        self.log
            .borrow_mut()
            .push(format!("{handle:?}({})", shown.join(", ")));
        let value = if self.xpath10 {
            XPath10Evaluator.eval(handle, ctx, args)?
        } else {
            BuiltinEvaluator.eval(handle, ctx, args)?
        };
        Ok(if self.uncanonical {
            XPathValue::Sequence(value.into_vec())
        } else {
            value
        })
    }
}

/// The focus an evaluation starts with.
#[derive(Clone)]
enum Focus<N: DomNavigator> {
    None,
    Item(XmlItem<N>),
}

#[derive(Clone, Copy, Debug)]
enum Mode {
    XPath20,
    Compatible,
    XPath10,
}

fn static_context<'a>(names: &'a NameTable, mode: Mode) -> XPathContext<'a> {
    let ctx = XPathContext::new(names).with_namespaces(names_with_prefixes(names));
    match mode {
        Mode::XPath20 => ctx,
        Mode::Compatible => ctx.with_xpath10_compatibility(true),
        // A host of the 1.0 language resolves its functions in the 1.0
        // catalog; the recording evaluator then answers with 1.0 results.
        Mode::XPath10 => ctx
            .with_mode(XPathMode::XPath10)
            .with_function_catalog(&XPath10Catalog),
    }
}

/// Evaluate `expr` from `focus` through the public evaluator (its entry), with
/// `$x` bound to `x`, a recording function evaluator and a warning collector.
fn observe<'d, N: DomNavigator + 'd>(
    expr: &XPathExpr,
    ctx: &XPathContext<'_>,
    focus: &Focus<N>,
    x: &XPathValue<N>,
    host: Host,
) -> Observed<N> {
    let log = RefCell::new(Vec::new());
    let recorder = Recorder {
        log: &log,
        uncanonical: matches!(host, Host::Recorder { uncanonical: true }),
        xpath10: ctx.mode() == XPathMode::XPath10,
    };
    let warnings = RefCell::new(Vec::new());
    COLLATIONS.with(|log| log.borrow_mut().clear());
    let value = expr
        .evaluator(ctx)
        .with_warnings(&warnings)
        .run_with(|evaluator| {
            evaluator.set_variable(expr.external_vars()[0].slot, x.clone());
            let dyn_ctx = evaluator.context();
            if let Focus::Item(item) = focus {
                dyn_ctx.context_item = Some(item.clone());
                dyn_ctx.context_position = 1;
                dyn_ctx.context_size = 1;
            }
            if let Host::Recorder { .. } = host {
                dyn_ctx.set_function_evaluator(Some(&recorder));
            }
        })
        .map_err(|e| (e.error_code(), e.to_string()));
    let warnings = warnings
        .into_inner()
        .into_iter()
        .map(|w| (w.code(), w.message().to_string()))
        .collect();
    Observed {
        value,
        warnings,
        calls: log.into_inner(),
        collations: COLLATIONS.with(|log| log.take()),
    }
}

/// Whether two observations agree: the same variant of the value, the same
/// items in order (a node the same node, an atomic value of the same type and
/// value), or the same error; the same warnings and calls.
fn agree<N: DomNavigator>(a: &Observed<N>, b: &Observed<N>) -> Result<(), String> {
    if a.warnings != b.warnings {
        return Err(format!("warnings {:?} / {:?}", a.warnings, b.warnings));
    }
    if a.calls != b.calls {
        return Err(format!("calls {:?} / {:?}", a.calls, b.calls));
    }
    if a.collations != b.collations {
        return Err(format!(
            "collation calls {:?} / {:?}",
            a.collations, b.collations
        ));
    }
    let (a, b) = match (&a.value, &b.value) {
        (Err(a), Err(b)) if a == b => return Ok(()),
        (Ok(a), Ok(b)) => (a, b),
        (a, b) => return Err(format!("{} / {}", outcome(a), outcome(b))),
    };
    let variant = |v: &XPathValue<N>| match v {
        XPathValue::Empty => "Empty",
        XPathValue::Item(_) => "Item",
        XPathValue::Sequence(_) => "Sequence",
    };
    if variant(a) != variant(b) || a.len() != b.len() {
        return Err(format!(
            "{} of {} / {} of {}",
            variant(a),
            a.len(),
            variant(b),
            b.len()
        ));
    }
    for (i, (x, y)) in a.as_slice().iter().zip(b.as_slice()).enumerate() {
        let same = match (x, y) {
            (XmlItem::Node(x), XmlItem::Node(y)) => same_node(x, y),
            (XmlItem::Atomic(x), XmlItem::Atomic(y)) => {
                x.type_code == y.type_code && format!("{x:?}") == format!("{y:?}")
            }
            _ => false,
        };
        if !same {
            return Err(format!("item {i}: {} / {}", item(x), item(y)));
        }
    }
    Ok(())
}

/// An item, for a message: a node by its kind and name, an atomic value as
/// it prints.
fn item<N: DomNavigator>(item: &XmlItem<N>) -> String {
    match item {
        XmlItem::Node(node) => format!("{:?} {}", node.node_type(), node.local_name()),
        XmlItem::Atomic(value) => format!("{value:?}"),
    }
}

/// A value, for a message.
fn value<N: DomNavigator>(value: &XPathValue<N>) -> String {
    let items: Vec<String> = value.as_slice().iter().map(item).collect();
    let variant = match value {
        XPathValue::Empty => "Empty",
        XPathValue::Item(_) => "Item",
        XPathValue::Sequence(_) => "Sequence",
    };
    format!("{variant}[{}]", items.join(", "))
}

fn outcome<N: DomNavigator>(
    outcome: &Result<XPathValue<N>, (Option<&'static str>, String)>,
) -> String {
    match outcome {
        Ok(v) => value(v),
        Err((code, text)) => format!("error {code:?}: {text}"),
    }
}

/// The focuses every expression is evaluated from on the tree under `root`:
/// none, `root`, every element and attribute below it (found without the
/// decisions, and relative to `root`, which need not be a document node), and
/// two atomic values.
fn focuses<N: DomNavigator>(root: &N, names: &NameTable) -> Vec<Focus<N>> {
    let ctx = XPathContext::new(names);
    let select =
        XPathExpr::compile_unoptimized("descendant-or-self::node()/(*|@*)", &ctx, &[]).unwrap();
    let nodes = select
        .evaluator(&ctx)
        .run_with_node(root.clone())
        .unwrap()
        .into_vec();
    let mut focuses = vec![Focus::None, Focus::Item(XmlItem::Node(root.clone()))];
    focuses.extend(nodes.into_iter().map(Focus::Item));
    focuses.push(Focus::Item(XmlItem::Atomic(XmlValue::integer(3.into()))));
    focuses.push(Focus::Item(XmlItem::Atomic(XmlValue::string("s"))));
    focuses
}

/// The values `$x` is bound to: one node as a vector of one, the empty
/// sequence as an empty vector, and an atomic value.
fn x_values<N: DomNavigator>(root: &N) -> Vec<XPathValue<N>> {
    vec![
        XPathValue::Sequence(vec![XmlItem::Node(root.clone())]),
        XPathValue::Sequence(Vec::new()),
        XPathValue::from_atomic(XmlValue::integer(1.into())),
    ]
}

/// Compile each of `sources` with and without the decisions, in every mode,
/// with the code point collation and with a host's recording collation as the
/// default, and evaluate both from every focus of the tree under `root`, with
/// every value of `$x`, with the built-in functions and with each host
/// evaluator of [`HOSTS`]; every pair must agree, host calls included. Returns
/// how many evaluations were compared.
fn differential<N: DomNavigator>(names: &NameTable, root: &N, sources: &[&str]) -> usize {
    differential_under(
        names,
        root,
        sources,
        &[codepoint_collation, recording_collation],
    )
}

/// [`differential`] under each of `collations` as the default collation.
fn differential_under<N: DomNavigator>(
    names: &NameTable,
    root: &N,
    sources: &[&str],
    collations: &[DefaultCollation],
) -> usize {
    let mut compared = 0;
    let modes = [Mode::XPath20, Mode::Compatible, Mode::XPath10];
    for (mode, collating) in modes
        .into_iter()
        .flat_map(|mode| (0..collations.len()).map(move |collating| (mode, collating)))
    {
        let ctx = collations[collating](static_context(names, mode));
        let focuses = focuses(root, names);
        for source in sources {
            let optimized = XPathExpr::compile_with_vars(source, &ctx, &["x"]);
            let plain = XPathExpr::compile_unoptimized(source, &ctx, &["x"]);
            let (optimized, plain) = match (optimized, plain) {
                (Ok(optimized), Ok(plain)) => (optimized, plain),
                (Err(a), Err(b)) => {
                    assert_eq!(a.error_code(), b.error_code(), "{mode:?} {source}");
                    continue;
                }
                (a, b) => panic!("{mode:?} {source}: {:?} / {:?}", a.err(), b.err()),
            };
            for focus in &focuses {
                for x in x_values(root) {
                    for host in HOSTS {
                        let a = observe(&optimized, &ctx, focus, &x, host);
                        let b = observe(&plain, &ctx, focus, &x, host);
                        if let Err(difference) = agree(&a, &b) {
                            let at = match focus {
                                Focus::None => "no focus".to_string(),
                                Focus::Item(at) => item(at),
                            };
                            let x = value(&x);
                            panic!(
                                "{mode:?} (collation {collating}) {host:?} `{source}` from {at}, $x = {x}: {difference}"
                            );
                        }
                        compared += 1;
                    }
                }
            }
        }
    }
    compared
}

/// [`differential`] on `xml` as a buffer document and through roxmltree.
fn on_both_navigators(xml: &str, sources: &[&str]) {
    let names = NameTable::new();
    let bump = bumpalo::Bump::new();
    let buffer = BufferDocumentBuilder::new(&bump, &names, None, BufferDocumentOptions::default())
        .unwrap()
        .build_bytes(xml.as_bytes())
        .unwrap();
    let compared = differential(
        &names,
        &BufferDocNavigator::new(&buffer, buffer.root()),
        sources,
    );
    assert!(compared > 0);
    let doc = roxmltree::Document::parse(xml).unwrap();
    let compared = differential(&names, &RoXmlNavigator::new(&doc), sources);
    assert!(compared > 0);
}

// ============================================================================
// Wrappers and the entry
// ============================================================================

#[test]
fn transparent_wrappers_are_skipped() {
    for (source, bound, run) in [
        (".", "Expr(Path(focus, ContextItem))", "ContextItem"),
        (
            "(.)",
            "Expr(Path(focus, Expr(Path(focus, ContextItem))))",
            "ContextItem",
        ),
        ("1", "Expr(Path(focus, Integer(1)))", "Integer(1)"),
        (
            "((1))",
            "Expr(Path(focus, Expr(Path(focus, Expr(Path(focus, Integer(1)))))))",
            "Integer(1)",
        ),
        ("'t'", "Expr(Path(focus, String(\"t\")))", "String(\"t\")"),
        ("()", "Expr(Path(focus, Empty))", "Empty"),
        ("1.5", "Expr(Path(focus, Decimal(1.5)))", "Decimal(1.5)"),
        ("1e0", "Expr(Path(focus, Double(1e0)))", "Double(1e0)"),
        (
            "@sku = 'P0001'",
            "Expr(GeneralEq(Path(focus, Attribute(sku)), Path(focus, String(\"P0001\"))))",
            "GeneralEq(Path(focus, Attribute(sku)), String(\"P0001\"))",
        ),
        (
            "@qty > 0",
            "Expr(GeneralGt(Path(focus, Attribute(qty)), Path(focus, Integer(0))))",
            "GeneralGt(Path(focus, Attribute(qty)), Integer(0))",
        ),
        (
            "item[(1)]",
            "Expr(Path(focus, Child(item)[Expr(Path(focus, Expr(Path(focus, Integer(1)))))]))",
            "Path(focus, Child(item)[Integer(1)])",
        ),
    ] {
        assert_eq!(as_bound(source), bound, "{source} as bound");
        assert_eq!(effective(source), run, "{source}");
    }
}

#[test]
fn wrappers_whose_value_may_not_be_canonical_are_kept() {
    // A variable, a function call, a filter, a cast may give a vector of one
    // item or none, which the path makes canonical; a path of a bare step
    // needs its origin; a sequence of two items and an absolute path are not
    // wrappers.
    for (source, run) in [
        ("$x", "Path(focus, Var($x))"),
        (
            "count($x)",
            "Path(focus, Call(count, Path(focus, Var($x))))",
        ),
        ("true()", "Path(focus, Call(true))"),
        (
            "(1, 2)[1]",
            "Path(focus, Filter(Seq(Integer(1), Integer(2))[Integer(1)]))",
        ),
        ("xs:integer('1')", "Path(focus, CastAs(String(\"1\")))"),
        ("@sku", "Path(focus, Attribute(sku))"),
        ("(@sku)", "Path(focus, Path(focus, Attribute(sku)))"),
        ("1, 2", "Seq(Integer(1), Integer(2))"),
        ("/", "Path(root)"),
        ("./item", "Path(focus, ContextItem, Child(item))"),
    ] {
        assert_eq!(effective(source), run, "{source}");
    }
}

#[test]
fn wrappers_agree_with_and_without_the_decisions() {
    on_both_navigators(
        DOC,
        &[
            ".",
            "(.)",
            "((.))",
            "1",
            "(1)",
            "'t'",
            "()",
            "(())",
            "1.5",
            "1e0",
            "true()",
            "$x",
            "($x)",
            "(1, 2)",
            "@sku",
            "(@sku)",
            "@sku = 'P1'",
            "(@qty) > 1",
            "@qty > (0)",
            "count(item)",
            "item[(1)]",
            "item[((1))]",
            ".[1]",
            "./item",
            "(.)/item",
            "xs:integer('1')",
            "-(1)",
            "if ((.)) then (1) else ('b')",
            "(1) + (2)",
            "xs:dayTimeDuration('PT0.1234567890123456789012345678S') + xs:dayTimeDuration('PT59S')",
            "string(.)",
            "name(.)",
            "(.) is (.)",
            "1 to (3)",
            "for $i in (1, 2) return ($i)",
            "some $i in (1, 2) satisfies ($i = 2)",
        ],
    );
}

#[test]
fn a_clone_evaluates_with_the_decisions_and_an_edit_without_them() {
    let names = NameTable::new();
    let ctx = XPathContext::new(&names);
    let expr = XPathExpr::compile("((1))", &ctx).unwrap();
    let eval_at = |arena: &AstArena, id: AstNodeId| {
        let mut dyn_ctx = DynamicContext::<RoXmlNavigator<'static>>::new(&ctx, 0);
        crate::xpath::eval::eval_node(arena, id, &mut dyn_ctx).map(|v| v.len())
    };

    // A clone of the expression keeps its entry; a clone of its arena keeps
    // the decisions, entered at the root or not.
    let cloned = expr.clone();
    assert_eq!(cloned.entry(), expr.entry());
    let arena = expr.arena().clone();
    assert_eq!(arena.form(expr.root()), Form::Forward(expr.entry()));
    assert_eq!(eval_at(&arena, expr.root()).unwrap(), 1);

    // Edit the clone: the root now holds a new literal `'two'`. A stale
    // forward would still answer the old literal.
    let mut edited = expr.arena().clone();
    let two = edited.add(AstNode::Value(ValueNode::String("two".to_string())));
    if let AstNode::Expr(root) = edited.get_mut(expr.root()) {
        root.items = vec![two];
    }
    assert_eq!(edited.form(expr.root()), Form::Plain);
    let mut dyn_ctx = DynamicContext::<RoXmlNavigator<'static>>::new(&ctx, 0);
    let value = crate::xpath::eval::eval_node(&edited, expr.root(), &mut dyn_ctx).unwrap();
    assert_eq!(value.as_slice().len(), 1);
    assert!(matches!(&value.as_slice()[0], XmlItem::Atomic(v) if v.to_string_value() == "two"));
    // The original is untouched.
    assert_eq!(expr.arena().form(expr.root()), Form::Forward(expr.entry()));
}

#[test]
fn an_atomic_focus_is_the_value_of_dot_and_refused_by_an_axis() {
    let names = NameTable::new();
    let ctx = XPathContext::new(&names);
    let run = |source: &str| {
        let expr = XPathExpr::compile(source, &ctx).unwrap();
        expr.evaluator(&ctx).run_with(
            |evaluator: &mut crate::xpath::api::TypedEvaluator<
                '_,
                '_,
                '_,
                RoXmlNavigator<'static>,
            >| {
                evaluator.context().context_item =
                    Some(XmlItem::Atomic(XmlValue::integer(7.into())));
            },
        )
    };
    let dot = run("((.))");
    assert!(
        matches!(dot, Ok(XPathValue::Item(XmlItem::Atomic(ref v))) if v.to_string_value() == "7")
    );
    let code = |result: Result<XPathValue<RoXmlNavigator<'static>>, XPathError>| {
        result.err().and_then(|e| e.error_code())
    };
    assert_eq!(code(run("@sku")), Some("XPTY0020"));
    assert_eq!(code(run("//item")), Some("XPTY0020"));
    let missing = XPathExpr::compile(".", &ctx).unwrap();
    assert_eq!(
        code(missing.evaluator(&ctx).run::<RoXmlNavigator<'static>>()),
        Some("XPDY0002")
    );
}

#[test]
fn a_compiled_expression_stays_send_and_sync() {
    fn send_sync<T: Send + Sync>() {}
    send_sync::<XPathExpr>();
}

// ============================================================================
// The descendant pair
// ============================================================================

#[test]
fn a_leading_descendant_pair_runs_as_one_descendant_step() {
    for (source, run) in [
        ("//*", "Path(root, Descendant(*))"),
        ("//node()", "Path(root, Descendant(node()))"),
        ("//item", "Path(root, Descendant(item))"),
        ("//a:item", "Path(root, Descendant(a:item))"),
        ("//*:item", "Path(root, Descendant(*:item))"),
        ("//a:*", "Path(root, Descendant(a:*))"),
        (
            "count(//*)",
            "Path(focus, Call(count into Count, Path(root, Descendant(*))))",
        ),
        (
            "count(//item/..)",
            "Path(focus, Call(count, Path(root, Descendant(item), Parent(node()))))",
        ),
        (
            "//item/@sku",
            "Path(root, Descendant(item), Attribute(sku))",
        ),
        ("//item/..", "Path(root, Descendant(item), Parent(node()))"),
        ("//item/x", "Path(root, Descendant(item), Child(x))"),
        (
            "//item/(x[1])",
            "Path(root, Descendant(item), Path(focus, Child(x)[Integer(1)]))",
        ),
        (
            "/descendant-or-self::node()/child::item",
            "Path(root, Descendant(item))",
        ),
        (
            "descendant-or-self::node()/item",
            "Path(focus, Descendant(item))",
        ),
        (
            "descendant-or-self::node()/node()",
            "Path(focus, Descendant(node()))",
        ),
    ] {
        assert_eq!(effective(source), run, "{source}");
    }
    // The tree as bound keeps both steps.
    assert_eq!(
        as_bound("//item"),
        "Expr(Path(root, DescendantOrSelf(node()), Child(item)))"
    );
}

#[test]
fn shapes_that_are_not_the_leading_pair_keep_their_steps() {
    for (source, run) in [
        // A predicate on either step sees each parent's children apart.
        ("//item[1]", "Path(root, DescendantOrSelf(node()), Child(item)[Integer(1)])"),
        ("//item[@sku]", "Path(root, DescendantOrSelf(node()), Child(item)[Path(focus, Attribute(sku))])"),
        (
            "count(//item[@sku = 'P0001'])",
            "Path(focus, Call(count, Path(root, DescendantOrSelf(node()), Child(item)[GeneralEq(Path(focus, Attribute(sku)), String(\"P0001\"))])))",
        ),
        (
            "/descendant-or-self::node()[1]/item",
            "Path(root, DescendantOrSelf(node())[Integer(1)], Child(item))",
        ),
        // Not at the start of the path.
        (".//item", "Path(focus, ContextItem, DescendantOrSelf(node()), Child(item))"),
        ("a//b", "Path(focus, Child(a), DescendantOrSelf(node()), Child(b))"),
        ("/a//b", "Path(root, Child(a), DescendantOrSelf(node()), Child(b))"),
        ("$x//item", "Path(focus, Var($x), DescendantOrSelf(node()), Child(item))"),
        (
            "(//a)//b",
            "Path(focus, Path(root, Descendant(a)), DescendantOrSelf(node()), Child(b))",
        ),
        // After a primary: a call or a union can give many nodes.
        (
            "root()//item",
            "Path(focus, Call(root), DescendantOrSelf(node()), Child(item))",
        ),
        (
            "(order | a:order)//item",
            "Path(focus, Union(Path(focus, Child(order)), Path(focus, Child(a:order))), DescendantOrSelf(node()), Child(item))",
        ),
        // The first step is not descendant-or-self::node().
        ("descendant-or-self::*/x", "Path(focus, DescendantOrSelf(*), Child(x))"),
        ("descendant::node()/x", "Path(focus, Descendant(node()), Child(x))"),
        ("self::node()/x", "Path(focus, SelfAxis(node()), Child(x))"),
        ("descendant-or-self::text()/x", "Path(focus, DescendantOrSelf(text()), Child(x))"),
        // The second step is not on the child axis.
        ("//@sku", "Path(root, DescendantOrSelf(node()), Attribute(sku))"),
        ("//@*", "Path(root, DescendantOrSelf(node()), Attribute(*))"),
        ("//self::item", "Path(root, DescendantOrSelf(node()), SelfAxis(item))"),
        ("//descendant::item", "Path(root, DescendantOrSelf(node()), Descendant(item))"),
        ("//..", "Path(root, DescendantOrSelf(node()), Parent(node()))"),
        ("//following::item", "Path(root, DescendantOrSelf(node()), Following(item))"),
        // The second step is a kind test other than node().
        ("//text()", "Path(root, DescendantOrSelf(node()), Child(text()))"),
        ("//comment()", "Path(root, DescendantOrSelf(node()), Child(comment()))"),
        (
            "//processing-instruction()",
            "Path(root, DescendantOrSelf(node()), Child(processing-instruction()))",
        ),
        ("//element()", "Path(root, DescendantOrSelf(node()), Child(element()))"),
        ("//element(item)", "Path(root, DescendantOrSelf(node()), Child(element(item)))"),
        ("//document-node()", "Path(root, DescendantOrSelf(node()), Child(document-node()))"),
        // An axis step with a predicate follows the pair, with only axis
        // steps between: the pair would give it its input in document order,
        // where the two steps give one parent's children after another, so
        // its predicate would run in another order.
        (
            "//item/x[1]",
            "Path(root, DescendantOrSelf(node()), Child(item), Child(x)[Integer(1)])",
        ),
        (
            "//*/*[name(.) = 'c']",
            "Path(root, DescendantOrSelf(node()), Child(*), Child(*)[GeneralEq(Path(focus, Call(name, ContextItem)), String(\"c\"))])",
        ),
        (
            "//a/b/c[1]",
            "Path(root, DescendantOrSelf(node()), Child(a), Child(b), Child(c)[Integer(1)])",
        ),
        (
            "//item/@sku[. = 'P1']",
            "Path(root, DescendantOrSelf(node()), Child(item), Attribute(sku)[GeneralEq(ContextItem, String(\"P1\"))])",
        ),
        (
            "//item/..[1]",
            "Path(root, DescendantOrSelf(node()), Child(item), Parent(node())[Integer(1)])",
        ),
        // The second step is not an axis step.
        ("//(item)", "Path(root, DescendantOrSelf(node()), Path(focus, Child(item)))"),
        ("//.", "Path(root, DescendantOrSelf(node()), ContextItem)"),
    ] {
        assert_eq!(effective(source), run, "{source}");
    }
}

#[test]
fn a_step_reached_from_two_places_keeps_no_form() {
    // No parsed tree shares a node; build one that does, through the pass
    // itself: one path, its first step listed twice.
    let names = NameTable::new();
    let ctx = XPathContext::new(&names);
    let expr = XPathExpr::compile_unoptimized("//item", &ctx, &[]).unwrap();
    let mut arena = expr.arena().clone();
    let AstNode::Expr(top) = arena.get(expr.root()).clone() else {
        panic!("an Expr at the root");
    };
    let path = top.items[0];
    let AstNode::PathExpr(mut shared) = arena.get(path).clone() else {
        panic!("a path");
    };
    shared.steps.push(shared.steps[0]);
    shared.steps.push(shared.steps[1]);
    *arena.get_mut(path) = AstNode::PathExpr(shared.clone());
    optimize(&mut arena, expr.root(), true);
    assert_eq!(arena.form(shared.steps[0]), Form::Plain);

    // The same tree without the second listing gets the pair.
    let mut arena = expr.arena().clone();
    optimize(&mut arena, expr.root(), true);
    assert!(matches!(arena.form(shared.steps[0]), Form::Step { .. }));
}

#[test]
fn an_edited_pair_evaluates_as_edited() {
    // `//item` with its first step changed to `child::node()`: the children's
    // children named item, which a stale pair would answer as every
    // descendant item.
    let names = NameTable::new();
    let ctx = XPathContext::new(&names);
    let doc = roxmltree::Document::parse(DOC).unwrap();
    let run = |arena: &AstArena, entry: AstNodeId| {
        let mut dyn_ctx = DynamicContext::new(&ctx, 1);
        dyn_ctx.context_item = Some(XmlItem::Node(RoXmlNavigator::new(&doc)));
        crate::xpath::eval::eval_node(arena, entry, &mut dyn_ctx).map(|v| v.len())
    };
    let expr = XPathExpr::compile("//item", &ctx).unwrap();
    assert_eq!(run(expr.arena(), expr.entry()).unwrap(), 5);
    let first = (0..expr.arena().len() as AstNodeId)
        .find(|&id| {
            matches!(expr.arena().get(id), AstNode::PathStep(step) if step.axis == Axis::DescendantOrSelf)
        })
        .unwrap();
    // A clone keeps the pair and its answer.
    let cloned = expr.arena().clone();
    assert!(matches!(cloned.form(first), Form::Step { .. }));
    assert_eq!(run(&cloned, expr.entry()).unwrap(), 5);
    let mut edited = expr.arena().clone();
    if let AstNode::PathStep(step) = edited.get_mut(first) {
        step.axis = Axis::Child;
    }
    assert_eq!(edited.form(first), Form::Plain);
    // /child::node()/child::item: no item is a child of a child of the
    // document node here (they are grandchildren of `orders`).
    assert_eq!(run(&edited, expr.root()).unwrap(), 0);
}

/// Descendant pairs, the shapes that keep their steps, and paths after a pair,
/// evaluated with and without the decisions.
const PAIR_SOURCES: &[&str] = &[
    "//*",
    "//node()",
    "//item",
    "//a:item",
    "//*:item",
    "//a:*",
    "//order",
    "//note",
    "//sub",
    "count(//*)",
    "count(//node())",
    "count(//item)",
    "count(//item/..)",
    "//item/..",
    "//item/../..",
    "//item/ancestor::*",
    "//item[1]",
    "(//item)[1]",
    "//item[last()]",
    "(//item)[last()]",
    "//item[position() = last()]",
    "//item[@sku]",
    "//item[@qty > 1]",
    "sum(//item/@qty)",
    "//item/@sku",
    "//item/@*",
    "//@*",
    "//@sku",
    "//text()",
    "//comment()",
    "//processing-instruction()",
    "//element()",
    "//element(item)",
    "//self::item",
    "//..",
    "//following::item",
    "//descendant::item",
    "//item/self::item",
    "//item/following-sibling::*",
    "//item/preceding-sibling::*",
    "//sub//item",
    ".//item",
    "item//x",
    "$x//item",
    "(//a:order)//item",
    "root()//item",
    "(order | a:order)//item",
    "(//order | //sub)//item",
    "//item/(@sku)",
    "//item/string(@sku)",
    "//item/(.)",
    "//item[1]/@sku",
    "descendant-or-self::node()/item",
    "descendant-or-self::node()/node()",
    "/descendant-or-self::node()/child::item",
    "//order[item]",
    "//node()/..",
    "(//*)[last()]",
    "//item | //order",
    "count(//*) + count(//node())",
    "//item/x",
    "//*[1]",
    "//item/name()",
    "//(item)",
    "//.",
    "exists(//item)",
    "empty(//nothing)",
    "//item = 'P1'",
    "//item/@sku = 'P1'",
    "for $i in //item return $i/@sku",
    "some $i in //item satisfies $i/@qty = 'x'",
    "//item/@qty * 2",
    "//*/*[name(.) = 'item']",
    "//*/*[xs:integer(@qty) ge 0]",
    "count(//*/*[xs:integer(@qty) ge 0])",
    "//order/item[xs:integer(@qty) ge 0]",
    "//orders/order/item[xs:integer(@qty) ge 0]",
    "//*/*/@qty[xs:integer(.) ge 0]",
    "exists(//*/*/@qty[xs:integer(.) ge 0])",
    "//item/..[name(.) != 'x']",
    "//*/*[@sku = 'P1']",
    "//*/*[@sku < 'P3']",
    "//item/x[1]",
    "//item/(x[1])",
    "//item/(.[xs:integer(@qty) ge 0])",
    "(//*/*[xs:integer(@qty) ge 0])[1]",
    ".//*/*[name(.) = 'item']",
];

/// Two failing values in two subtrees, the first in document order under the
/// second parent a `//*/*` step reaches: a predicate run in another order
/// raises another error, calls a host with other nodes first, and records
/// another warning.
const TWO_FAILURES: &str = r#"<r><a><x><c n="1" d="0" t="PT51.1234567890123456789012345678S">1</c></x></a><b><c n="q" d="1" t="PT52.1234567890123456789012345678S">q</c></b></r>"#;

const TWO_FAILURE_SOURCES: &[&str] = &[
    "//*/*[xs:integer(@n) idiv xs:integer(@d) ge 0]",
    "count(//*/*[xs:integer(@n) idiv xs:integer(@d) ge 0])",
    "exists(//*/*/@n[xs:integer(.) idiv xs:integer(../@d) ge 0])",
    "//*/@n[xs:integer(.) idiv (xs:integer(.) - 1) ge 0]",
    "//*/*[name(.) = 'c']",
    "//*/*[. = 'q']",
    "//*/*[xs:dayTimeDuration(@t) + xs:dayTimeDuration('PT0.0000000000000000000000000001S') gt xs:dayTimeDuration('PT0S')]",
    ".//*/*[name(.) = 'c']",
    "//*/*",
    "//c/..",
];

#[test]
fn predicates_after_a_pair_run_in_the_order_they_ran_before() {
    on_both_navigators(TWO_FAILURES, TWO_FAILURE_SOURCES);
}

#[test]
fn descendant_pairs_agree_with_and_without_the_decisions() {
    on_both_navigators(DOC, PAIR_SOURCES);
}

#[test]
fn descendant_pairs_agree_in_an_assertion_scope_and_below_an_orphan() {
    let names = NameTable::new();
    let bump = bumpalo::Bump::new();
    let doc = BufferDocumentBuilder::new(&bump, &names, None, BufferDocumentOptions::default())
        .unwrap()
        .build_bytes(DOC.as_bytes())
        .unwrap();
    let ctx = XPathContext::new(&names);
    let second_order = XPathExpr::compile_unoptimized("/orders/order[2]", &ctx, &[])
        .unwrap()
        .evaluator(&ctx)
        .run_with_node(BufferDocNavigator::new(&doc, doc.root()))
        .unwrap()
        .into_vec();
    let [XmlItem::Node(order)] = &second_order[..] else {
        panic!("one order");
    };
    let at = order.current_ref();
    // In an assertion scope `//item` is empty (the document node hides its
    // children); below an orphan it raises XPDY0050; relative pairs see the
    // subtree.
    for root in [
        BufferDocNavigator::new_assertion(&doc, at),
        BufferDocNavigator::new_orphan(&doc, at),
    ] {
        assert!(differential(&names, &root, PAIR_SOURCES) > 0);
    }
    let count = |root: BufferDocNavigator<'_>, source: &str| {
        let expr = XPathExpr::compile(source, &ctx).unwrap();
        expr.evaluator(&ctx)
            .run_with_node(root)
            .map(|v| v.len())
            .map_err(|e| e.error_code())
    };
    assert_eq!(
        count(BufferDocNavigator::new_assertion(&doc, at), "//item"),
        Ok(0)
    );
    assert_eq!(
        count(
            BufferDocNavigator::new_assertion(&doc, at),
            "descendant-or-self::node()/item"
        ),
        Ok(2)
    );
    assert_eq!(
        count(BufferDocNavigator::new_orphan(&doc, at), "//item"),
        Err(Some("XPDY0050"))
    );
    assert_eq!(
        count(
            BufferDocNavigator::new_orphan(&doc, at),
            "descendant-or-self::node()/item"
        ),
        Ok(2)
    );
}

#[test]
fn per_parent_and_whole_result_positions_stay_apart() {
    // XPath 2.0 §3.2.4: `//item[1]` is the first item of every parent,
    // `(//item)[1]` the first of all; `//item/..` visits a parent once per
    // child and gives it once.
    let mut xml = String::from("<orders>");
    for order in 0..100 {
        xml.push_str(&format!("<order id='o{order}'>"));
        for item in 0..3 {
            xml.push_str(&format!("<item sku='P{item}'/>"));
        }
        xml.push_str("</order>");
    }
    xml.push_str("</orders>");
    let doc = roxmltree::Document::parse(&xml).unwrap();
    let names = NameTable::new();
    let ctx = XPathContext::new(&names);
    let count = |source: &str| {
        let expr = XPathExpr::compile(source, &ctx).unwrap();
        let plain = XPathExpr::compile_unoptimized(source, &ctx, &[]).unwrap();
        let a = expr
            .evaluator(&ctx)
            .run_with_node(RoXmlNavigator::new(&doc))
            .unwrap()
            .len();
        let b = plain
            .evaluator(&ctx)
            .run_with_node(RoXmlNavigator::new(&doc))
            .unwrap()
            .len();
        assert_eq!(a, b, "{source}");
        a
    };
    assert_eq!(count("//item[1]"), 100);
    assert_eq!(count("(//item)[1]"), 1);
    assert_eq!(count("//item"), 300);
    assert_eq!(count("//item/.."), 100);
    assert_eq!(count("//item[last()]"), 100);
    assert_eq!(count("(//item)[last()]"), 1);
}

#[test]
fn a_long_path_after_a_pair_and_a_deep_predicate_evaluate_alike() {
    // Each `/order[1]/..` gives `orders` back once. (`/order/..` would give
    // it once per order: the steps keep duplicates until the end of the
    // path, so 300 of them would double the sequence 300 times.)
    let long = format!("//orders{}", "/order[1]/..".repeat(300));
    let long_self = format!("//item{}", "/self::item".repeat(1000));
    let deep_predicate = format!("//item[{}1{}]", "(".repeat(60), ")".repeat(60));
    let deep_pair = format!("{}//item{}", "(".repeat(60), ")".repeat(60));
    // A relative path of one path keeps its wrapper (the inner value is not
    // known to be canonical); the pair inside is still found.
    assert_eq!(
        effective(&deep_pair),
        format!(
            "{}Path(root, Descendant(item)){}",
            "Path(focus, ".repeat(60),
            ")".repeat(60)
        )
    );
    std::thread::Builder::new()
        .stack_size(1 << 28)
        .spawn(move || on_both_navigators(DOC, &[&long, &long_self, &deep_predicate, &deep_pair]))
        .unwrap()
        .join()
        .unwrap();
}

// ============================================================================
// A path that feeds its function directly
// ============================================================================

/// Compiled in `mode`, with `$x` and the prefix `a`.
fn compiled_in(source: &str, mode: Mode) -> XPathExpr {
    let names = NameTable::new();
    let ctx = static_context(&names, mode);
    XPathExpr::compile_with_vars(source, &ctx, &["x"]).unwrap_or_else(|e| panic!("{source}: {e}"))
}

#[test]
fn count_of_a_path_whose_last_step_needs_no_sort_takes_the_count_from_the_axis() {
    for (source, run) in [
        ("count(//*)", "Path(focus, Call(count into Count, Path(root, Descendant(*))))"),
        ("count(//node())", "Path(focus, Call(count into Count, Path(root, Descendant(node()))))"),
        ("count(item)", "Path(focus, Call(count into Count, Path(focus, Child(item))))"),
        (
            "count(/orders/order/item)",
            "Path(focus, Call(count into Count, Path(root, Child(orders), Child(order), Child(item))))",
        ),
        ("fn:count(item)", "Path(focus, Call(fn:count into Count, Path(focus, Child(item))))"),
        ("count(@*)", "Path(focus, Call(count into Count, Path(focus, Attribute(*))))"),
        ("count(text())", "Path(focus, Call(count into Count, Path(focus, Child(text()))))"),
        ("count(..)", "Path(focus, Call(count into Count, Path(focus, Parent(node()))))"),
        (
            "count(item[1]/x)",
            "Path(focus, Call(count into Count, Path(focus, Child(item)[Integer(1)], Child(x))))",
        ),
        ("count(self::item)", "Path(focus, Call(count into Count, Path(focus, SelfAxis(item))))"),
        (
            "count(following-sibling::*)",
            "Path(focus, Call(count into Count, Path(focus, FollowingSibling(*))))",
        ),
        (
            "count(descendant-or-self::node()/item)",
            "Path(focus, Call(count into Count, Path(focus, Descendant(item))))",
        ),
        (
            "count(item) + 1",
            "Add(Path(focus, Call(count into Count, Path(focus, Child(item)))), Integer(1))",
        ),
    ] {
        assert_eq!(effective(source), run, "{source}");
    }
}

#[test]
fn count_of_anything_else_gets_its_finished_argument() {
    for (source, run) in [
        // Not a path, or a path ending in an expression.
        ("count($x)", "Path(focus, Call(count, Path(focus, Var($x))))"),
        ("count(1)", "Path(focus, Call(count, Integer(1)))"),
        (
            "count((1, 'a', item))",
            "Path(focus, Call(count, Path(focus, Seq(Integer(1), String(\"a\"), Path(focus, Child(item))))))",
        ),
        (
            "count(item | x)",
            "Path(focus, Call(count, Union(Path(focus, Child(item)), Path(focus, Child(x)))))",
        ),
        (
            "count(item/(@sku, 1))",
            "Path(focus, Call(count, Path(focus, Child(item), Seq(Path(focus, Attribute(sku)), Integer(1)))))",
        ),
        ("count(.)", "Path(focus, Call(count, ContextItem))"),
        (
            "count((item))",
            "Path(focus, Call(count, Path(focus, Path(focus, Child(item)))))",
        ),
        // The last step's result needs a sort or loses duplicates.
        (
            "count(//item/..)",
            "Path(focus, Call(count, Path(root, Descendant(item), Parent(node()))))",
        ),
        ("count(item/..)", "Path(focus, Call(count, Path(focus, Child(item), Parent(node()))))"),
        (
            "count(//order/item)",
            "Path(focus, Call(count, Path(root, Descendant(order), Child(item))))",
        ),
        (
            "count(//item/@sku)",
            "Path(focus, Call(count, Path(root, Descendant(item), Attribute(sku))))",
        ),
        ("count(ancestor::*)", "Path(focus, Call(count, Path(focus, Ancestor(*))))"),
        (
            "count(preceding-sibling::*)",
            "Path(focus, Call(count, Path(focus, PrecedingSibling(*))))",
        ),
        (
            "count(item/following-sibling::*)",
            "Path(focus, Call(count, Path(focus, Child(item), FollowingSibling(*))))",
        ),
        (
            "count($x/item)",
            "Path(focus, Call(count, Path(focus, Var($x), Child(item))))",
        ),
        (
            "count(.//item)",
            "Path(focus, Call(count, Path(focus, ContextItem, DescendantOrSelf(node()), Child(item))))",
        ),
        // A predicate on the last step.
        ("count(item[1])", "Path(focus, Call(count, Path(focus, Child(item)[Integer(1)])))"),
        (
            "count(//item[@sku])",
            "Path(focus, Call(count, Path(root, DescendantOrSelf(node()), Child(item)[Path(focus, Attribute(sku))])))",
        ),
        // Another function, or the argument of a wider call.
        ("sum(item)", "Path(focus, Call(sum, Path(focus, Child(item))))"),
        (
            "count(count(item))",
            "Path(focus, Call(count, Path(focus, Call(count into Count, Path(focus, Child(item))))))",
        ),
    ] {
        assert_eq!(effective(source), run, "{source}");
    }
}

#[test]
fn a_count_is_taken_from_the_axis_only_in_plain_xpath_2() {
    for mode in [Mode::Compatible, Mode::XPath10] {
        let expr = compiled_in("count(//*) + count(item)", mode);
        let arena = expr.arena();
        for id in 0..arena.len() as AstNodeId {
            assert!(
                !matches!(arena.form(id), Form::Call(_)),
                "{mode:?}: node {id} marked"
            );
        }
    }
    let expr = compiled_in("count(item)", Mode::XPath20);
    assert!((0..expr.arena().len() as AstNodeId)
        .any(|id| matches!(expr.arena().form(id), Form::Call(_))));

    // Compiled in plain XPath 2.0 and evaluated with a context in a 1.0 mode:
    // the evaluation sees the mode and takes the call as any other.
    let doc = roxmltree::Document::parse(DOC).unwrap();
    let names = NameTable::new();
    let expr = XPathExpr::compile("count(//item)", &static_context(&names, Mode::XPath20)).unwrap();
    for mode in [Mode::XPath20, Mode::Compatible, Mode::XPath10] {
        let at_run = static_context(&names, mode);
        let got = expr
            .evaluator(&at_run)
            .run_with_node(RoXmlNavigator::new(&doc))
            .unwrap();
        assert!(
            matches!(got, XPathValue::Item(XmlItem::Atomic(ref v)) if v.to_string_value() == "5"),
            "{mode:?}: {}",
            value(&got)
        );
    }
}

#[test]
fn a_count_of_another_namespace_is_its_own_function() {
    use crate::types::SequenceType;
    use crate::xpath::functions::{DynamicFunctionSignature, FunctionSet};

    let doc = roxmltree::Document::parse(DOC).unwrap();
    let mut functions = FunctionSet::<RoXmlNavigator<'_>>::new();
    functions.register(
        DynamicFunctionSignature::new(
            "urn:my",
            "count",
            vec![SequenceType::any()],
            SequenceType::integer(),
        ),
        |_ctx, _args| Ok(XPathValue::integer(99)),
    );
    let names = NameTable::new();
    let mut namespaces = names_with_prefixes(&names);
    namespaces
        .bindings
        .push((names.add("my"), names.add("urn:my")));
    let ctx = XPathContext::new(&names)
        .with_namespaces(namespaces)
        .with_function_catalog(&functions);
    let expr = XPathExpr::compile("my:count(//item)", &ctx).unwrap();
    assert_eq!(
        shown(expr.arena(), expr.entry()),
        "Path(focus, Call(my:count, Path(root, Descendant(item))))"
    );
    let value = expr
        .evaluator(&ctx)
        .run_with(|eval| {
            eval.context().set_function_evaluator(Some(&functions));
            eval.context().context_item = Some(XmlItem::Node(RoXmlNavigator::new(&doc)));
        })
        .unwrap();
    assert!(
        matches!(value, XPathValue::Item(XmlItem::Atomic(ref v)) if v.to_string_value() == "99")
    );
}

/// A host evaluator that answers `fn:count`, `fn:exists` and `fn:empty`
/// itself, with values of its own, and records the length of each argument.
struct CountIntercept<'l> {
    seen: &'l RefCell<Vec<usize>>,
}

impl<N: DomNavigator> FunctionEvaluator<N> for CountIntercept<'_> {
    fn eval(
        &self,
        handle: FunctionHandle,
        ctx: &mut DynamicContext<'_, N>,
        args: Vec<XPathValue<N>>,
    ) -> Result<XPathValue<N>, XPathError> {
        use crate::xpath::functions::FunctionId;
        if handle == FunctionHandle::from(FunctionId::Count) {
            self.seen.borrow_mut().push(args[0].len());
            return Ok(XPathValue::integer(1000 + args[0].len() as i64));
        }
        if handle == FunctionHandle::from(FunctionId::Exists)
            || handle == FunctionHandle::from(FunctionId::Empty)
        {
            self.seen.borrow_mut().push(args[0].len());
            return Ok(XPathValue::string("host"));
        }
        BuiltinEvaluator.eval(handle, ctx, args)
    }
}

#[test]
fn a_host_that_answers_count_gets_the_finished_argument() {
    let doc = roxmltree::Document::parse(DOC).unwrap();
    let names = NameTable::new();
    let ctx = static_context(&names, Mode::XPath20);
    let expr = XPathExpr::compile("count(//item) + count(item)", &ctx).unwrap();
    assert!(shown(expr.arena(), expr.entry()).contains("into Count"));
    let seen = RefCell::new(Vec::new());
    let host = CountIntercept { seen: &seen };
    let value = expr
        .evaluator(&ctx)
        .run_with(|eval| {
            eval.context().set_function_evaluator(Some(&host));
            eval.context().context_item = Some(XmlItem::Node(RoXmlNavigator::new(&doc)));
        })
        .unwrap();
    // Both calls reached the host, in order, with their whole argument.
    assert_eq!(*seen.borrow(), vec![5, 0]);
    assert!(
        matches!(value, XPathValue::Item(XmlItem::Atomic(ref v)) if v.to_string_value() == "2005")
    );
}

/// `count` over paths that are taken from the axis, and over everything that
/// is not, evaluated with and without the decisions.
const COUNT_SOURCES: &[&str] = &[
    "count(//*)",
    "count(//node())",
    "count(//item)",
    "count(//a:item)",
    "count(//*:item)",
    "count(item)",
    "count(*)",
    "count(node())",
    "count(@*)",
    "count(@sku)",
    "count(text())",
    "count(comment())",
    "count(processing-instruction())",
    "count(..)",
    "count(self::item)",
    "count(/orders/order/item)",
    "count(/orders/order/item[2])",
    "count(//order/item)",
    "fn:count(item)",
    "count((item))",
    "count(item[1]/x)",
    "count(sub/item)",
    "count($x)",
    "count(1)",
    "count(())",
    "count((1, 'a', item))",
    "count(item | note)",
    "count(//item/..)",
    "count(item/..)",
    "count(//item/@sku)",
    "count(ancestor::*)",
    "count(ancestor-or-self::node())",
    "count(preceding-sibling::*)",
    "count(preceding::*)",
    "count(following::*)",
    "count(item/following-sibling::*)",
    "count($x/item)",
    "count(.//item)",
    "count(item[1])",
    "count(item[@qty > 1])",
    "count(//item[@sku])",
    "count(item/(@sku, 1))",
    "count((1, 2)/item)",
    "count(item/string(@sku))",
    "count(//item) + count(item)",
    "count(count(item))",
    "count(/)",
    "count(.)",
    "count(descendant-or-self::node()/item)",
    "count(//sub//item)",
];

#[test]
fn counts_agree_with_and_without_the_decisions() {
    on_both_navigators(DOC, COUNT_SOURCES);
}

#[test]
fn counts_agree_in_an_assertion_scope_and_below_an_orphan() {
    let names = NameTable::new();
    let bump = bumpalo::Bump::new();
    let doc = BufferDocumentBuilder::new(&bump, &names, None, BufferDocumentOptions::default())
        .unwrap()
        .build_bytes(DOC.as_bytes())
        .unwrap();
    let ctx = XPathContext::new(&names);
    let second_order = XPathExpr::compile_unoptimized("/orders/order[2]", &ctx, &[])
        .unwrap()
        .evaluator(&ctx)
        .run_with_node(BufferDocNavigator::new(&doc, doc.root()))
        .unwrap()
        .into_vec();
    let [XmlItem::Node(order)] = &second_order[..] else {
        panic!("one order");
    };
    let at = order.current_ref();
    for root in [
        BufferDocNavigator::new_assertion(&doc, at),
        BufferDocNavigator::new_orphan(&doc, at),
    ] {
        assert!(differential(&names, &root, COUNT_SOURCES) > 0);
    }
    let count = |root: BufferDocNavigator<'_>, source: &str| {
        let expr = XPathExpr::compile(source, &ctx).unwrap();
        expr.evaluator(&ctx)
            .run_with_node(root)
            .map(|v| match v {
                XPathValue::Item(XmlItem::Atomic(v)) => v.to_string_value(),
                other => format!("{} items", other.len()),
            })
            .map_err(|e| e.error_code())
    };
    assert_eq!(
        count(BufferDocNavigator::new_assertion(&doc, at), "count(//item)"),
        Ok("0".to_string())
    );
    assert_eq!(
        count(
            BufferDocNavigator::new_assertion(&doc, at),
            "count(descendant-or-self::node()/item)"
        ),
        Ok("2".to_string())
    );
    assert_eq!(
        count(BufferDocNavigator::new_orphan(&doc, at), "count(//item)"),
        Err(Some("XPDY0050"))
    );
    assert_eq!(
        count(
            BufferDocNavigator::new_orphan(&doc, at),
            "count(descendant-or-self::node()/item)"
        ),
        Ok("2".to_string())
    );
}

#[test]
fn a_count_raises_what_its_argument_raises() {
    let doc = roxmltree::Document::parse(DOC).unwrap();
    let names = NameTable::new();
    let ctx = static_context(&names, Mode::XPath20);
    let root = RoXmlNavigator::new(&doc);
    let item = {
        let expr = XPathExpr::compile_unoptimized("(//item)[1]", &ctx, &[]).unwrap();
        expr.evaluator(&ctx)
            .run_with_node(root.clone())
            .unwrap()
            .into_vec()
            .remove(0)
    };
    let code = |source: &str, focus: Focus<RoXmlNavigator<'_>>| {
        let expr = XPathExpr::compile_with_vars(source, &ctx, &["x"]).unwrap();
        observe(&expr, &ctx, &focus, &XPathValue::empty(), Host::Builtin)
            .value
            .err()
            .and_then(|(code, _)| code)
    };
    let atomic = Focus::Item(XmlItem::Atomic(XmlValue::integer(3.into())));
    let node = Focus::Item(XmlItem::Node(root.clone()));
    assert_eq!(
        code("count(item/(@sku, 1))", Focus::Item(item.clone())),
        None
    );
    assert_eq!(
        code("count(//item/(@sku, 1))", node.clone()),
        Some("XPTY0018")
    );
    assert_eq!(code("count((1, 2)/item)", node.clone()), Some("XPTY0019"));
    assert_eq!(code("count(item)", atomic.clone()), Some("XPTY0020"));
    assert_eq!(code("count(//item)", atomic), Some("XPTY0020"));
    assert_eq!(code("count(item)", Focus::None), Some("XPDY0002"));
    for source in ["count()", "count(item, item)", "fn:count()"] {
        let a = XPathExpr::compile(source, &ctx)
            .err()
            .and_then(|e| e.error_code());
        let b = XPathExpr::compile_unoptimized(source, &ctx, &[])
            .err()
            .and_then(|e| e.error_code());
        assert_eq!(a, Some("XPST0017"), "{source}");
        assert_eq!(a, b, "{source}");
    }
}

// ============================================================================
// `exists` and `empty` of a path
// ============================================================================

#[test]
fn exists_and_empty_of_a_path_whose_last_step_needs_no_sort_stop_at_its_first_item() {
    for (source, run) in [
        ("exists(item)", "Path(focus, Call(exists into Exists, Path(focus, Child(item))))"),
        ("empty(item)", "Path(focus, Call(empty into Empty, Path(focus, Child(item))))"),
        (
            "exists(//item)",
            "Path(focus, Call(exists into Exists, Path(root, Descendant(item))))",
        ),
        (
            "empty(//nothing)",
            "Path(focus, Call(empty into Empty, Path(root, Descendant(nothing))))",
        ),
        ("fn:exists(@sku)", "Path(focus, Call(fn:exists into Exists, Path(focus, Attribute(sku))))"),
        (
            "exists(/orders/order/item[2]/@sku)",
            "Path(focus, Call(exists into Exists, Path(root, Child(orders), Child(order), Child(item)[Integer(2)], Attribute(sku))))",
        ),
        (
            "not(exists(following-sibling::*))",
            "Path(focus, Call(not, Path(focus, Call(exists into Exists, Path(focus, FollowingSibling(*))))))",
        ),
    ] {
        assert_eq!(effective(source), run, "{source}");
    }
}

#[test]
fn exists_and_empty_of_anything_else_get_their_finished_argument() {
    for (source, run) in [
        ("exists($x)", "Path(focus, Call(exists, Path(focus, Var($x))))"),
        ("empty(1)", "Path(focus, Call(empty, Integer(1)))"),
        (
            "exists(//item/..)",
            "Path(focus, Call(exists, Path(root, Descendant(item), Parent(node()))))",
        ),
        (
            "empty(ancestor::*)",
            "Path(focus, Call(empty, Path(focus, Ancestor(*))))",
        ),
        (
            "exists(item[1])",
            "Path(focus, Call(exists, Path(focus, Child(item)[Integer(1)])))",
        ),
        (
            "empty(item | note)",
            "Path(focus, Call(empty, Union(Path(focus, Child(item)), Path(focus, Child(note)))))",
        ),
        (
            "exists(item/(@sku, 1))",
            "Path(focus, Call(exists, Path(focus, Child(item), Seq(Path(focus, Attribute(sku)), Integer(1)))))",
        ),
    ] {
        assert_eq!(effective(source), run, "{source}");
    }
}

/// `exists` and `empty` over paths that stop at their first item, and over
/// everything that does not; a step before the last that raises; the first
/// match as the last node of the document.
const EXISTS_SOURCES: &[&str] = &[
    "exists(//item)",
    "empty(//item)",
    "exists(//nothing)",
    "empty(//nothing)",
    "exists(//a:item)",
    "exists(//*:item)",
    "exists(item)",
    "empty(item)",
    "exists(*)",
    "exists(node())",
    "exists(@*)",
    "exists(@sku)",
    "empty(@nothing)",
    "exists(text())",
    "exists(comment())",
    "empty(processing-instruction())",
    "exists(..)",
    "exists(self::item)",
    "exists(/orders/order/item)",
    "empty(/orders/order/item[2])",
    "fn:exists(item)",
    "fn:empty(item)",
    "exists(item[1]/@sku)",
    "exists(/orders/order/item[@qty > 1]/@sku)",
    "empty(/orders/order[@id = 'o2']/item[@qty > 1]/@sku)",
    "exists(following-sibling::*)",
    "exists(following::*)",
    "empty(following::node())",
    "exists(//last)",
    "empty(//last)",
    "exists(/orders/a:order/item)",
    "exists($x)",
    "empty($x)",
    "exists(1)",
    "empty(())",
    "exists((1, 'a', item))",
    "exists(item | note)",
    "exists(//item/..)",
    "empty(item/..)",
    "exists(ancestor::*)",
    "empty(preceding-sibling::*)",
    "exists(preceding::*)",
    "exists($x/item)",
    "exists(.//item)",
    "exists(item[1])",
    "empty(item[@qty > 1])",
    "exists((1, 2)/item)",
    "exists(item/(@sku, 1))",
    "exists(//item/(@sku, 1))",
    "exists(item) and empty(note)",
    "empty(item) or exists(@id)",
    "exists(/)",
    "exists(.)",
    "exists(descendant-or-self::node()/item)",
    "count(/orders/order/item[@qty > 1]/@sku)",
];

/// [`DOC`] with one more element, `last`, as the last node of the document:
/// a search for it runs the whole axis before it finds it.
const LAST_DOC: &str = r#"<orders xmlns:a="urn:a"><order id="o1" date="2026-01-01"><item sku="P1" qty="5" price="10"/><item sku="P2" qty="15" price="200"/><note>first</note></order><order id="o2"><item sku="P1" qty="x" price="300"/><!--c--><?pi data?>text<sub><item sku="P3" qty="1"/><a:item sku="A1"/></sub></order><a:order><a:item sku="A2"/><item sku="P4" qty="2"/><last/></a:order></orders>"#;

#[test]
fn exists_and_empty_agree_with_and_without_the_decisions() {
    on_both_navigators(DOC, EXISTS_SOURCES);
    on_both_navigators(LAST_DOC, EXISTS_SOURCES);
}

#[test]
fn exists_and_empty_agree_in_an_assertion_scope_and_below_an_orphan() {
    let names = NameTable::new();
    let bump = bumpalo::Bump::new();
    let doc = BufferDocumentBuilder::new(&bump, &names, None, BufferDocumentOptions::default())
        .unwrap()
        .build_bytes(LAST_DOC.as_bytes())
        .unwrap();
    let ctx = XPathContext::new(&names);
    let last_order = XPathExpr::compile_unoptimized("/orders/*[3]", &ctx, &[])
        .unwrap()
        .evaluator(&ctx)
        .run_with_node(BufferDocNavigator::new(&doc, doc.root()))
        .unwrap()
        .into_vec();
    let [XmlItem::Node(order)] = &last_order[..] else {
        panic!("one order");
    };
    let at = order.current_ref();
    for root in [
        BufferDocNavigator::new_assertion(&doc, at),
        BufferDocNavigator::new_orphan(&doc, at),
    ] {
        assert!(differential(&names, &root, EXISTS_SOURCES) > 0);
    }
    let answer = |root: BufferDocNavigator<'_>, source: &str| {
        let expr = XPathExpr::compile(source, &ctx).unwrap();
        expr.evaluator(&ctx)
            .run_with_node(root)
            .map(|v| v.as_bool())
            .map_err(|e| e.error_code())
    };
    let assertion = || BufferDocNavigator::new_assertion(&doc, at);
    let orphan = || BufferDocNavigator::new_orphan(&doc, at);
    assert_eq!(answer(assertion(), "exists(//last)"), Ok(Some(false)));
    assert_eq!(
        answer(assertion(), "exists(descendant-or-self::node()/last)"),
        Ok(Some(true))
    );
    assert_eq!(answer(orphan(), "exists(//last)"), Err(Some("XPDY0050")));
    assert_eq!(answer(orphan(), "empty(//last)"), Err(Some("XPDY0050")));
    assert_eq!(answer(orphan(), "exists(descendant::last)"), Ok(Some(true)));
}

#[test]
fn exists_and_empty_raise_what_their_argument_raises() {
    let doc = roxmltree::Document::parse(DOC).unwrap();
    let names = NameTable::new();
    let ctx = static_context(&names, Mode::XPath20);
    let root = RoXmlNavigator::new(&doc);
    let code = |source: &str, focus: Focus<RoXmlNavigator<'_>>| {
        let expr = XPathExpr::compile_with_vars(source, &ctx, &["x"]).unwrap();
        observe(&expr, &ctx, &focus, &XPathValue::empty(), Host::Builtin)
            .value
            .err()
            .and_then(|(code, _)| code)
    };
    let atomic = Focus::Item(XmlItem::Atomic(XmlValue::integer(3.into())));
    let node = Focus::Item(XmlItem::Node(root));
    for function in ["exists", "empty"] {
        let call = |arg: &str| format!("{function}({arg})");
        assert_eq!(
            code(&call("//item/(@sku, 1)"), node.clone()),
            Some("XPTY0018")
        );
        assert_eq!(code(&call("(1, 2)/item"), node.clone()), Some("XPTY0019"));
        assert_eq!(code(&call("item"), atomic.clone()), Some("XPTY0020"));
        assert_eq!(code(&call("//item"), atomic.clone()), Some("XPTY0020"));
        assert_eq!(code(&call("item"), Focus::None), Some("XPDY0002"));
        // A step before the last raises, though the first order already has
        // an item that would answer.
        assert_eq!(
            code(&call("/orders/order/item[@qty > 1]/@sku"), node.clone()),
            Some("FORG0001")
        );
        for source in [format!("{function}()"), format!("{function}(item, item)")] {
            let a = XPathExpr::compile(&source, &ctx)
                .err()
                .and_then(|e| e.error_code());
            let b = XPathExpr::compile_unoptimized(&source, &ctx, &[])
                .err()
                .and_then(|e| e.error_code());
            assert_eq!(a, Some("XPST0017"), "{source}");
            assert_eq!(a, b, "{source}");
        }
    }
}

#[test]
fn a_host_that_answers_exists_and_empty_gets_the_finished_argument() {
    let doc = roxmltree::Document::parse(DOC).unwrap();
    let names = NameTable::new();
    let ctx = static_context(&names, Mode::XPath20);
    let expr = XPathExpr::compile("(exists(//item), empty(item), count(//item))", &ctx).unwrap();
    let shown = shown(expr.arena(), expr.entry());
    assert!(
        shown.contains("into Exists") && shown.contains("into Empty"),
        "{shown}"
    );
    let seen = RefCell::new(Vec::new());
    let host = CountIntercept { seen: &seen };
    let got = expr
        .evaluator(&ctx)
        .run_with(|eval| {
            eval.context().set_function_evaluator(Some(&host));
            eval.context().context_item = Some(XmlItem::Node(RoXmlNavigator::new(&doc)));
        })
        .unwrap();
    // Every call reached the host, in order, with its whole argument.
    assert_eq!(*seen.borrow(), vec![5, 0, 5]);
    let answers: Vec<String> = got
        .as_slice()
        .iter()
        .map(|item| match item {
            XmlItem::Atomic(v) => v.to_string_value(),
            XmlItem::Node(_) => "a node".to_string(),
        })
        .collect();
    assert_eq!(answers, ["host", "host", "1005"]);
}

/// A general comparison of an exact attribute with a literal, and the forms
/// next to it that stay general, agree with and without the decisions: every
/// operator against a string, an integer, a decimal and a double, over values
/// that are numbers, are not, are empty or padded, `NaN`, `INF` and `-0`, and
/// an attribute that is absent; an attribute in a namespace by prefix and by
/// `*:`; the literal on the left; two attributes; a sequence and a variable.
#[test]
fn attribute_comparisons_agree_with_and_without_the_decisions() {
    const XML: &str = r#"<r xmlns:a="urn:a" a="1" b="" c=" 1 " d="abc" e="NaN" f="INF" g="-0" h="1e2" s="P1" a:n="1" n="2"><i a="2"/></r>"#;
    let mut sources = Vec::new();
    for attribute in ["a", "b", "c", "d", "e", "f", "g", "h", "s", "zz"] {
        for op in ["=", "!=", "<", "<=", ">", ">="] {
            for literal in ["'1'", "'P1'", "1", "0", "1.0", "1e0", "-0e0", "100"] {
                sources.push(format!("@{attribute} {op} {literal}"));
            }
        }
    }
    sources.extend(
        [
            "@a:n = '1'",
            "@a:n = 1",
            "@*:n = '1'",
            "@*:n > 1",
            "'P1' = @s",
            "1 < @a",
            "@a = @n",
            "@a = (1, 2)",
            "@a = $x",
            "i[@a = 2]",
            "count(i[@a = '2'])",
            "@a = 99999999999999999999",
            "@a = 1.5",
        ]
        .map(String::from),
    );
    let sources: Vec<&str> = sources.iter().map(String::as_str).collect();
    on_both_navigators(XML, &sources);
}

/// The same over a document validated by a schema: attributes typed as a
/// string, an integer, a list, a union and a double, and an attribute of an
/// element that is nilled. A typed attribute is compared by the general
/// helpers, from the node the exact walk found.
#[test]
fn typed_attribute_comparisons_agree_with_and_without_the_decisions() {
    use crate::document::typed_builder::build_typed_document;
    use crate::pipeline::load_and_process_schema;
    use crate::schema::SchemaSet;

    const SCHEMA: &str = r#"<xs:schema xmlns:xs="http://www.w3.org/2001/XMLSchema">
      <xs:simpleType name="intList"><xs:list itemType="xs:integer"/></xs:simpleType>
      <xs:simpleType name="intOrString"><xs:union memberTypes="xs:integer xs:string"/></xs:simpleType>
      <xs:element name="r">
        <xs:complexType>
          <xs:sequence>
            <xs:element name="n" nillable="true" maxOccurs="2">
              <xs:complexType><xs:simpleContent><xs:extension base="xs:integer">
                <xs:attribute name="k" type="xs:integer"/>
              </xs:extension></xs:simpleContent></xs:complexType>
            </xs:element>
          </xs:sequence>
          <xs:attribute name="s" type="xs:string"/>
          <xs:attribute name="i" type="xs:integer"/>
          <xs:attribute name="l" type="intList"/>
          <xs:attribute name="u" type="intOrString"/>
          <xs:attribute name="v" type="intOrString"/>
          <xs:attribute name="d" type="xs:double"/>
        </xs:complexType>
      </xs:element>
    </xs:schema>"#;
    const XML: &str = r#"<r xmlns:xsi="http://www.w3.org/2001/XMLSchema-instance" s="P1" i="1" l="1 2 3" u="x" v="2" d="1.5"><n xsi:nil="true" k="1"/><n k="2">3</n></r>"#;
    let mut schema_set = SchemaSet::xsd11();
    load_and_process_schema(SCHEMA.as_bytes(), "test.xsd", &mut schema_set, None).unwrap();
    let bump = bumpalo::Bump::new();
    let doc = build_typed_document(
        XML.as_bytes(),
        &bump,
        &schema_set,
        BufferDocumentOptions::default(),
    )
    .unwrap();
    let mut sources = Vec::new();
    for attribute in ["s", "i", "l", "u", "v", "d", "zz"] {
        for op in ["=", "!=", "<", ">="] {
            for literal in ["'1'", "'P1'", "'x'", "1", "2", "1.5", "1e0"] {
                sources.push(format!("@{attribute} {op} {literal}"));
            }
        }
    }
    sources.extend(
        [
            "n/@k = 1",
            "n[@k = 1]",
            "n[@k = 2]",
            "count(n[@k > 0])",
            "n[@k > 1]",
            "n[. > 2]",
            "n[@k]",
            "n[data(.) = 3]",
            "n[@k = 2][1]",
            "n[@k > 0][last()]",
            "exists(n[@k = 2])",
            "count(n[@k != 1])",
        ]
        .map(String::from),
    );
    let sources: Vec<&str> = sources.iter().map(String::as_str).collect();
    let compared = differential(&schema_set.name_table, &doc.create_navigator(), &sources);
    assert!(compared > 0);
}

/// A decimal literal the cast to `xs:decimal` refuses (too precise, too large)
/// raises when it is evaluated, and the general comparison evaluates it with
/// the attribute present or absent: such a comparison is not marked, and
/// raises the literal's error either way, with and without the decisions.
#[test]
fn a_comparison_with_a_literal_that_raises_raises_with_or_without_the_attribute() {
    const XML: &str = r#"<r a="1"/>"#;
    const LITERALS: [&str; 2] = [
        "1.00000000000000000000000000000000000001",
        "100000000000000000000000000000000000000.5",
    ];
    let mut sources = Vec::new();
    for attribute in ["a", "zz"] {
        for literal in LITERALS {
            for op in ["=", "!=", "<", ">="] {
                sources.push(format!("@{attribute} {op} {literal}"));
            }
        }
    }
    let sources: Vec<&str> = sources.iter().map(String::as_str).collect();
    on_both_navigators(XML, &sources);

    // The error itself, from the element, on both navigators.
    let names = NameTable::new();
    let ctx = XPathContext::new(&names);
    let bump = bumpalo::Bump::new();
    let buffer = BufferDocumentBuilder::new(&bump, &names, None, BufferDocumentOptions::default())
        .unwrap()
        .build_bytes(XML.as_bytes())
        .unwrap();
    let doc = roxmltree::Document::parse(XML).unwrap();
    let mut on_buffer = BufferDocNavigator::new(&buffer, buffer.root());
    assert!(on_buffer.move_to_first_child());
    let mut on_roxml = RoXmlNavigator::new(&doc);
    assert!(on_roxml.move_to_first_child());
    for literal in LITERALS {
        let own = XPathExpr::compile(literal, &ctx)
            .unwrap()
            .evaluator(&ctx)
            .run::<RoXmlNavigator<'_>>()
            .err()
            .and_then(|e| e.error_code());
        assert!(own.is_some(), "{literal} raises");
        for source in sources.iter().filter(|source| source.ends_with(literal)) {
            let expr = XPathExpr::compile(source, &ctx).unwrap();
            let buffer_code = expr
                .evaluator(&ctx)
                .run_with_node(on_buffer.clone())
                .err()
                .and_then(|e| e.error_code());
            let roxml_code = expr
                .evaluator(&ctx)
                .run_with_node(on_roxml.clone())
                .err()
                .and_then(|e| e.error_code());
            assert_eq!((buffer_code, roxml_code), (own, own), "{source}");
        }
    }
}

/// Two attributes of one expanded name on one element, which the push API
/// accepts (it does not check uniqueness) and a host navigator can report:
/// every step and comparison selects or compares both, with and without the
/// decisions, in every mode; once with one name, once with two prefixes
/// bound to one namespace.
#[test]
fn duplicate_attributes_agree_with_and_without_the_decisions() {
    let names = NameTable::new();
    let bump = bumpalo::Bump::new();
    let mut builder =
        BufferDocumentBuilder::new(&bump, &names, None, BufferDocumentOptions::default()).unwrap();
    builder.start_element("r", "", "", &[]).unwrap();
    builder.end_of_attributes();
    builder.start_element("e", "", "", &[]).unwrap();
    builder.attribute("a", "", "", "1").unwrap();
    builder.attribute("b", "", "", "x").unwrap();
    builder.attribute("a", "", "", "2").unwrap();
    builder.end_of_attributes();
    builder.end_element().unwrap();
    builder
        .start_element("e", "", "", &[("p", "urn:a"), ("q", "urn:a")])
        .unwrap();
    builder.attribute("a", "urn:a", "p", "1").unwrap();
    builder.attribute("a", "urn:a", "q", "2").unwrap();
    builder.end_of_attributes();
    builder.end_element().unwrap();
    builder.end_element().unwrap();
    let doc = builder.finalize().unwrap();
    let mut sources = Vec::new();
    for name in ["a", "a:a"] {
        sources.push(format!("@{name}"));
        sources.push(format!("count(@{name})"));
        sources.push(format!("(@{name})[2]"));
        sources.push(format!("count(e[@{name} = '2'])"));
        sources.push(format!("e[@{name} = '2']"));
        sources.push(format!("e[@{name} > 1]"));
        sources.push(format!("e[@{name} = 2][1]"));
        sources.push(format!("e[@{name} != 1][last()]"));
        sources.push(format!("exists(e[@{name} = 1])"));
        sources.push(format!("empty(e[@{name} = 3])"));
        for op in ["=", "!=", "<", "<=", ">", ">="] {
            for literal in ["'1'", "'2'", "1", "2"] {
                sources.push(format!("@{name} {op} {literal}"));
            }
        }
    }
    let sources: Vec<&str> = sources.iter().map(String::as_str).collect();
    let compared = differential(&names, &BufferDocNavigator::new(&doc, doc.root()), &sources);
    assert!(compared > 0);
}

/// Under a default collation with a sort key, a comparison of an attribute
/// with a literal is made as the general comparison makes it: the same
/// results and the same calls to the host's collation (sort keys where the
/// comparison cache indexes the comparison), and the same places in the
/// cache, which tracks a limited number of comparisons, for the comparisons
/// after it; with a sort key that agrees with its compare and with one that
/// does not.
#[test]
fn attribute_comparisons_under_a_collation_with_a_sort_key_agree() {
    const XML: &str = r#"<r><e v="a" n="1"/><e v="b" n="2"/><e v="A" n="3"/></r>"#;
    let marked: Vec<String> = (1..=33).map(|i| format!("@v = 'b{i:02}'")).collect();
    let slots = format!(
        "for $i in 1 to 3 return ({} or string(@v) = ('a', 'c'))",
        marked.join(" or ")
    );
    let sources = [
        "count(//e[@v = 'a'])",
        "count(//e[@v != 'a'])",
        "count(//e[@v < 'b'])",
        "count(//e[@n > 1])",
        "for $i in 1 to 4 return count(//e[@v = 'a'])",
        slots.as_str(),
        "e[@v = 'a']",
        "e[@v = 'a' or @v = 'b']",
        "e[@v = ('a', 'b')]",
        "e[string(@v) = 'a']",
        "e[@v = 'a'][1]",
        "e[@v != 'a'][last()]",
        "exists(e[@v = 'A'])",
        "empty(//e[@v = 'c'])",
    ];
    let names = NameTable::new();
    let bump = bumpalo::Bump::new();
    let buffer = BufferDocumentBuilder::new(&bump, &names, None, BufferDocumentOptions::default())
        .unwrap()
        .build_bytes(XML.as_bytes())
        .unwrap();
    let collations: [DefaultCollation; 2] = [keyed_collation, badkey_collation];
    let compared = differential_under(
        &names,
        &BufferDocNavigator::new(&buffer, buffer.root()),
        &sources,
        &collations,
    );
    assert!(compared > 0);
    let doc = roxmltree::Document::parse(XML).unwrap();
    let compared = differential_under(&names, &RoXmlNavigator::new(&doc), &sources, &collations);
    assert!(compared > 0);
}

// ============================================================================
// Predicates evaluated in place
// ============================================================================

/// Orders whose quantities raise on the first, a middle and the last item
/// (`o` 2, 3, 4), nested items, a namespaced item, an order without items.
const LOCAL_DOC: &str = r#"<r xmlns:a="urn:a"><o id="1"><i q="5" s="P1"/><i q="15" s="P2"/><i q="25" s="P3"/></o><o id="2"><i q="x" s="P1"/><i q="20"/><i q="30" s="P2"/></o><o id="3"><i q="40"/><i q="y"/><i q="2" s="P3"/></o><o id="4"><i q="7"/><i q="8"/><i q="z"/></o><o id="5"><i q="11"><i q="12"/><i q="13" s="P1"/></i><a:i q="14"/></o><o id="6"/></r>"#;

/// Predicates that are evaluated on each candidate as the axis gives it, and
/// the shapes around them that are not.
const LOCAL_SOURCES: &[&str] = &[
    // One local predicate: a comparison of an attribute with a literal,
    // others, a numeric value (compared with the position), a node test.
    "i[@q > 10]",
    "i[@q = '15']",
    "i[@q != 5]",
    "i[@s]",
    "i[not(@s)]",
    "i[@q > 10 and @s]",
    "i[@q > 10 or @s = 'P1']",
    "i[@q - 4]",
    "i[number(@q) idiv 10]",
    "i[count(@*)]",
    "i[string(@s) = 'P1']",
    "i[contains(@s, '2')]",
    "i[@s < 'P2']",
    "i[. is ../i[1]]",
    "i[$x]",
    "i[@q > $x]",
    "i[i]",
    "i[i/@q > 12]",
    "@q[. > 10]",
    "@*[. = 'P1']",
    "self::*[@q > 10]",
    // Consumers of a last step with one local predicate.
    "count(i[@q > 10])",
    "exists(i[@q > 10])",
    "empty(i[@q > 10])",
    "exists(i[@q > 100])",
    "count(//i[@q > 10])",
    "exists(//i[@s = 'P2'])",
    "empty(o/i[@q = 'x'])",
    "boolean(i[@q > 10])",
    "not(i[@q > 10])",
    // Several input nodes, steps after it.
    "o/i[@q > 10]",
    "//i[@q > 10]",
    "//o[@id > 2]/i",
    "i[@q > 10]/@s",
    "i[@q > 10]/..",
    "i[@q > 10]/following-sibling::i[1]",
    "o[@id > 1]/i[@q > 10]",
    // Reverse axes.
    "i[last()]/preceding-sibling::i[@q > 10]",
    "i[last()]/preceding-sibling::i[@q > 10][1]",
    "ancestor-or-self::*[@id]",
    "ancestor::*[@id > 1][1]",
    "preceding::i[@q > 10]",
    "preceding::i[@q > 10][1]",
    // Positional predicates before and after a local one; several.
    "i[@q > 10][1]",
    "i[@q > 10][2]",
    "i[@q > 10][last()]",
    "i[@q > 10][position() < 3]",
    "i[@q > 10][@s]",
    "i[@q > 10][@s][1]",
    "i[1][@q > 10]",
    "i[last()][@q > 10]",
    "o/i[@q > 10][1]",
    "o/i[@q > 10][last()]",
    "o/i[@q > 10][@s]",
    "//i[@q > 10][1]",
    "count(o/i[@q > 10][1])",
    "exists(i[@q > 10][1])",
    // Not in place: the focus read, nested predicates, a filter expression.
    "i[position() > 1]",
    "i[last() - 1]",
    "i[position() = last()]",
    "o[i[@q > 10]]",
    "o[count(i[@q > 10]) > 1]",
    "o[i[@q > 10][1]]",
    "(o/i)[@q > 10]",
    "(i)[@q > 10][1]",
    // Variables and bindings around it.
    "for $o in o return $o/i[@q > 10]",
    "some $i in i[@q > 10] satisfies $i/@s",
    "every $i in i[@q > 10] satisfies $i/@q > 10",
    "i[@q > 10] | i[@s]",
];

#[test]
fn local_predicates_agree_with_and_without_the_decisions() {
    on_both_navigators(LOCAL_DOC, LOCAL_SOURCES);
    // A buffer document over another name table: the names are compared by
    // their text.
    let names = NameTable::new();
    let doc_names = NameTable::new();
    doc_names.add("zzz");
    let bump = bumpalo::Bump::new();
    let buffer =
        BufferDocumentBuilder::new(&bump, &doc_names, None, BufferDocumentOptions::default())
            .unwrap()
            .build_bytes(LOCAL_DOC.as_bytes())
            .unwrap();
    let compared = differential(
        &names,
        &BufferDocNavigator::new(&buffer, buffer.root()),
        LOCAL_SOURCES,
    );
    assert!(compared > 0);
}

/// A host's function in a predicate can read every field of the focus, the
/// size of the run included: such a predicate is not evaluated in place,
/// whether the call is the predicate or inside it, and gives what it gave.
#[test]
fn a_host_function_in_a_predicate_sees_the_whole_focus() {
    use crate::types::sequence::SequenceType;
    use crate::xpath::functions::{DynamicFunctionSignature, FunctionSet};
    type Nav = RoXmlNavigator<'static>;
    const EXT: &str = "urn:x-test:ext";

    let xml: &'static str = LOCAL_DOC;
    let doc: &'static roxmltree::Document<'static> =
        Box::leak(Box::new(roxmltree::Document::parse(xml).unwrap()));
    let mut functions: FunctionSet<Nav> = FunctionSet::with_builtins();
    functions.register(
        DynamicFunctionSignature::new(EXT, "focus", vec![], SequenceType::string()),
        |ctx, _| {
            Ok(XPathValue::from_atomic(XmlValue::string(format!(
                "{}/{}",
                ctx.context_position, ctx.context_size
            ))))
        },
    );
    let names = NameTable::new();
    let mut namespaces = NamespaceContextSnapshot::default();
    namespaces.bindings.push((names.add("ext"), names.add(EXT)));
    let ctx = XPathContext::new(&names)
        .with_namespaces(namespaces)
        .with_function_catalog(&functions);
    let root = RoXmlNavigator::new(doc);
    let orders = XPathExpr::compile_unoptimized("//o", &ctx, &[])
        .unwrap()
        .evaluator(&ctx)
        .run_with_node(root.clone())
        .unwrap()
        .into_vec();
    let sources = [
        "i[ext:focus() = '2/3']",
        "i[@q > 10 and ext:focus() = '3/3']",
        "i[ends-with(ext:focus(), '/3')]",
        "count(i[ext:focus() = '1/3'])",
        "exists(i[ext:focus() = '3/3'])",
        "i[ext:focus() = '2/3'][1]",
    ];
    let mut compared = 0;
    for source in sources {
        let optimized = XPathExpr::compile(source, &ctx).unwrap();
        let plain = XPathExpr::compile_unoptimized(source, &ctx, &[]).unwrap();
        for order in orders.iter().chain([&XmlItem::Node(root.clone())]) {
            let XmlItem::Node(node) = order else {
                unreachable!()
            };
            let run = |expr: &XPathExpr| {
                expr.evaluator(&ctx)
                    .run_with_node_and_setup(Some(node.clone()), |eval| {
                        eval.context().set_function_evaluator(Some(&functions));
                    })
                    .map(|value| items_shown(&value))
                    .map_err(|error| error.to_string())
            };
            assert_eq!(run(&optimized), run(&plain), "{source}");
            compared += 1;
        }
    }
    // The run of `o` 1 has three items: the second is selected by its focus.
    let first = XPathExpr::compile("count(i[ext:focus() = '2/3'])", &ctx).unwrap();
    let XmlItem::Node(o1) = &orders[0] else {
        unreachable!()
    };
    let count = first
        .evaluator(&ctx)
        .run_with_node_and_setup(Some(o1.clone()), |eval| {
            eval.context().set_function_evaluator(Some(&functions));
        })
        .unwrap();
    assert!(items_shown(&count).contains("Integer(1)"));
    assert!(compared > 0);
}

/// Numbers that equal the position of some candidates and not of others, on
/// elements of every depth, with two namespaces in scope and attributes whose
/// names are one and two characters long.
const POSITION_DOC: &str = r#"<r xmlns:a="urn:a" xmlns:bb="urn:b" n="1"><o n="2"><i n="1"/><i n="3"/><i n="3"/><i n="2" m="4"/></o><o n="1" m="2"><i n="2"/><i n="2" m="1"><i n="1"/><i n="2"/></i><a:i n="3"/><i/></o><o/><o n="3"><i n="4"/><i n="1"/><i n="2" xmlns:c="urn:c"/><i n="1"/></o></r>"#;

/// A predicate whose value is a number and that is not a positional shape:
/// in place, it is compared with the position the axis gives the candidate
/// (its count in the run, reversed on a reverse axis), where a collected run
/// gave its index. On every axis a step can have, from one input node and
/// from several, and through the descendant pair.
const POSITION_SOURCES: &[&str] = &[
    // From one input node.
    "*[count(preceding-sibling::*) + 1]",
    "*[xs:integer(@n)]",
    "*[number(@n)]",
    "child::*[string-length(name())]",
    "descendant::*[xs:integer(@n)]",
    "descendant::*[number(@m)]",
    "descendant-or-self::*[xs:integer(@n)]",
    "descendant-or-self::node()[count(preceding-sibling::node()) + 1]",
    "self::*[xs:integer(@n)]",
    "self::node()[number(@n)]",
    "@*[xs:integer(.)]",
    "@*[number(.)]",
    "@*[string-length(name())]",
    "namespace::*[string-length(name())]",
    "namespace::*[count(../namespace::*) - 1]",
    "parent::*[xs:integer(@n)]",
    "ancestor::*[xs:integer(@n)]",
    "ancestor::*[number(@m)]",
    "ancestor-or-self::*[xs:integer(@n)]",
    "ancestor-or-self::*[count(ancestor::*) + 1]",
    "following::*[xs:integer(@n)]",
    "following-sibling::*[xs:integer(@n)]",
    "following-sibling::*[count(preceding-sibling::*)]",
    "preceding::*[xs:integer(@n)]",
    "preceding::*[number(@m)]",
    "preceding-sibling::*[xs:integer(@n)]",
    "preceding-sibling::*[count(following-sibling::*)]",
    // From several input nodes: the position starts again for each.
    "o/*[xs:integer(@n)]",
    "o/*[count(preceding-sibling::*) + 1]",
    "*/descendant::*[number(@n)]",
    "*/@*[xs:integer(.)]",
    "*/namespace::*[string-length(name())]",
    "*/ancestor::*[xs:integer(@n)]",
    "*/following-sibling::*[xs:integer(@n)]",
    "*/preceding-sibling::*[xs:integer(@n)]",
    "*/following::*[number(@n)]",
    "*/preceding::*[xs:integer(@n)]",
    "*/*/parent::*[xs:integer(@n)]",
    // Through the descendant pair.
    "//*[xs:integer(@n)]",
    "//i[number(@n)]",
    ".//i[xs:integer(@n)]",
    "//i[count(preceding-sibling::*) + 1]",
    "//@n[xs:integer(.)]",
    // A position after it, and the consumers.
    "*[xs:integer(@n)][1]",
    "o/*[number(@n)][last()]",
    "count(//i[xs:integer(@n)])",
    "exists(preceding::*[xs:integer(@n)])",
];

#[test]
fn a_number_in_place_is_compared_with_the_position_the_axis_gives() {
    // Every source has a step that filters in place: the comparison below is
    // of that path against the tree evaluated as written.
    let names = NameTable::new();
    let ctx = static_context(&names, Mode::XPath20);
    for source in POSITION_SOURCES {
        let expr = XPathExpr::compile_with_vars(source, &ctx, &["x"]).unwrap();
        let arena = expr.arena();
        assert!(
            arena
                .iter()
                .any(|(id, _)| crate::xpath::eval::filters_in_place(arena, id)),
            "`{source}`: no step filters in place"
        );
    }
    on_both_navigators(POSITION_DOC, POSITION_SOURCES);
}

/// Runs that the positions of their survivors do not tell apart: the first
/// survivor of the second order is at a later position than the last one of
/// the first. An order without items, and one whose only item survives.
const RUNS_DOC: &str = r#"<r><o><i q="1"/><i q="20"/><i q="2"/></o><o><i q="1"/><i q="1"/><i q="1"/><i q="30"/><i q="40"/></o><o/><o><i q="50"/></o></r>"#;

const RUNS_SOURCES: &[&str] = &[
    "o/i[@q > 10][1]",
    "o/i[@q > 10][2]",
    "o/i[@q > 10][last()]",
    "o/i[@q > 10][0]",
    "o/i[@q < 10][last()]",
    "//i[@q > 10][last()]",
    "o/i[@q > 10][1]/@q",
    "o/i[@q > 10][1][@q]",
    // A third predicate filters what the position selected.
    "o/i[@q > 10][1][@q > 25]",
    "o/i[@q > 10][last()][@q < 45]",
    "o/i[@q > 10][1][2]",
    "o/i[@q > 10][last()][position() > 1]",
    "i[@q > 10][1][@q < 25]",
    "i[@q > 10][last()][@q < 35]",
    "i[@q > 10][1][last()]",
    "i[@q > 10][last()][2]",
    "count(o/i[@q > 10][1][@q > 25])",
    "exists(o[2]/i[@q > 10][1][@q < 25])",
    "empty(o/i[@q > 10][last()][2])",
    "o/i[@q > 10][position() = 1]",
    "count(o/i[@q > 10][1])",
    "count(o/i[@q > 10][last()])",
    "exists(o/i[@q > 10][2])",
    "empty(o/i[@q > 10][3])",
    "o[i[@q > 10][2]]",
    "o/i[last()]/preceding-sibling::i[@q > 0][1]",
    "o/i[1]/following-sibling::i[@q > 0][last()]",
    "o/i[. is ../i[2]][1]",
];

#[test]
fn positions_select_from_the_survivors_of_each_run() {
    on_both_navigators(RUNS_DOC, RUNS_SOURCES);
}

/// `source` compiled and evaluated under `ctx` from the element below `root`:
/// its items as [`items_shown`] gives them, or the code of its error.
fn from_element<N: DomNavigator>(
    source: &str,
    ctx: &XPathContext<'_>,
    root: &N,
) -> Result<String, Option<&'static str>> {
    let mut element = root.clone();
    assert!(element.move_to_first_child());
    XPathExpr::compile(source, ctx)
        .unwrap()
        .evaluator(ctx)
        .run_with_node(element)
        .map(|value| items_shown(&value))
        .map_err(|error| error.error_code())
}

/// A third predicate after `[p][n]` or `[p][last()]` filters the node they
/// selected, whether it selects by position or not, from one input node and
/// from several, with the early-exit switch off and on.
#[test]
fn a_third_predicate_filters_what_a_position_selected() {
    // The survivors of `[@q > 10]`: `20` in the first order, `30` and `40` in
    // the second, none in the third, `50` in the fourth.
    const CASES: &[(&str, &str)] = &[
        ("o/i[@q > 10][1][@q > 25]", "[Root/1/2/4 Root/1/4/1]"),
        ("o/i[@q > 10][last()][@q < 45]", "[Root/1/1/2 Root/1/2/5]"),
        ("o/i[@q > 10][1][2]", "[]"),
        ("o/i[@q > 10][last()][position() > 1]", "[]"),
        ("o[2]/i[@q > 10][1][@q < 25]", "[]"),
        ("o[2]/i[@q > 10][last()][@q < 35]", "[]"),
        ("o[2]/i[@q > 10][1][2]", "[]"),
        ("o[2]/i[@q > 10][last()][position() > 1]", "[]"),
        ("o[2]/i[@q > 10][last()][@q > 35]", "[Root/1/2/5]"),
    ];
    fn check<N: DomNavigator>(names: &NameTable, root: &N) {
        let off = static_context(names, Mode::XPath20);
        let on = off.clone().with_early_exit(true);
        for (source, expected) in CASES {
            for ctx in [&off, &on] {
                assert_eq!(
                    from_element(source, ctx, root).as_deref(),
                    Ok(*expected),
                    "`{source}`, switch {}",
                    ctx.early_exit()
                );
            }
        }
    }
    let names = NameTable::new();
    let bump = bumpalo::Bump::new();
    let buffer = BufferDocumentBuilder::new(&bump, &names, None, BufferDocumentOptions::default())
        .unwrap()
        .build_bytes(RUNS_DOC.as_bytes())
        .unwrap();
    check(&names, &BufferDocNavigator::new(&buffer, buffer.root()));
    let doc = roxmltree::Document::parse(RUNS_DOC).unwrap();
    check(&names, &RoXmlNavigator::new(&doc));
}

// ============================================================================
// The early-exit switch
// ============================================================================

/// Errors before, between and after the candidates that pass: the first
/// order's second `q` is no number, the second order's first, the third
/// order's last.
const SWITCH_DOC: &str = r#"<r><o><i q="20"/><i q="x"/><i q="5"/></o><o><i q="y"/><i q="30"/></o><o><i q="1"/><i q="40"/><i q="z"/></o><o><i q="50"/><i q="60"/></o><o/></r>"#;

const SWITCH_SOURCES: &[&str] = &[
    "exists(o/i[xs:integer(@q) gt 15])",
    "empty(o/i[xs:integer(@q) gt 15])",
    "boolean(o/i[xs:integer(@q) gt 15])",
    "not(o/i[xs:integer(@q) gt 15])",
    "exists(o/i[@q > 15])",
    "empty(//i[@q = 40])",
    "exists(o[4]/i[xs:integer(@q) gt 15])",
    "exists(o[3]/i[xs:integer(@q) gt 15])",
    "o/i[xs:integer(@q) gt 15][1]",
    "o/i[@q > 15][1]",
    "o/i[xs:integer(@q) gt 15][2]",
    "o/i[xs:integer(@q) gt 15][last()]",
    "o[4]/i[xs:integer(@q) gt 15][1]",
    "o[1]/i[xs:integer(@q) gt 15][1]",
    "count(o/i[xs:integer(@q) gt 15][1])",
    "exists(o/i[xs:integer(@q) gt 15][2])",
    "exists(o/i[xs:integer(@q) gt 15][last()])",
    "o/i[last()]/preceding-sibling::i[xs:integer(@q) gt 15][1]",
    "exists(o/i[last()]/preceding-sibling::i[xs:integer(@q) gt 15])",
    "exists(o[exists(i[xs:integer(@q) gt 15])])",
    "o[exists(i[xs:integer(@q) gt 15])]",
    "if (exists(o/i[xs:integer(@q) gt 15])) then 1 else 2",
    "exists(o/i[xs:integer(@q) gt 15]) and exists(o/i[@q = 'x'])",
    // Not stopped: a count, arithmetic, a collation, a host's function,
    // several predicates, a positional first predicate.
    "count(o/i[xs:integer(@q) gt 15])",
    "exists(o/i[xs:integer(@q) + 1 gt 15])",
    "exists(o/i[-xs:integer(@q) lt -15])",
    "exists(o/i[contains(@q, '0') and xs:integer(@q) gt 15])",
    "exists(o/i[compare(@q, '2') = 0 or xs:integer(@q) gt 15])",
    "exists(o/i[string-length(@q) = 1][xs:integer(@q) gt 15])",
    "exists(o/i[1][xs:integer(@q) gt 15])",
    "exists(o/i[position() < 3][xs:integer(@q) gt 15])",
    "exists(o/i[xs:integer(@q) gt 15][position() < 3])",
    "o/i[xs:integer(@q) gt 15][position() = last()]",
    "sum(o/i[xs:integer(@q) gt 15]/@q)",
];

/// The cases of a comparison with the switch on that the reference does not
/// give: the reference raised, and the run with the switch returned a value
/// (`Value`) or raised the same code for another node (`Code`).
#[derive(Debug, PartialEq)]
enum Skipped {
    Value,
    Code,
}

/// Whether `source` holds a shape the switch may stop in: `fn:exists`,
/// `fn:empty`, `fn:boolean`, `fn:not` of a path, or `[p][n]`.
fn stop_shape(source: &str) -> bool {
    ["exists(", "empty(", "boolean(", "not(", "]["]
        .iter()
        .any(|shape| source.contains(shape))
}

/// Whether `a` starts with `b`.
fn starts<T: PartialEq>(a: &[T], b: &[T]) -> bool {
    a.len() >= b.len() && a[..b.len()] == b[..]
}

/// Compile each of `sources` with the early-exit switch on and as written
/// with it off, in every mode and under both default collations, and evaluate
/// both as [`differential`] does. Every pair agrees, or the reference raised
/// and the run with the switch, for a shape it may stop in, returned a value
/// or raised the same code, its warnings and host calls starting with the
/// reference's. Returns every case of the second kind.
fn differential_switched<N: DomNavigator>(
    names: &NameTable,
    root: &N,
    sources: &[&str],
) -> Vec<(Skipped, String)> {
    let mut skipped = Vec::new();
    let collations: [DefaultCollation; 2] = [codepoint_collation, recording_collation];
    let modes = [Mode::XPath20, Mode::Compatible, Mode::XPath10];
    for (mode, collating) in modes
        .into_iter()
        .flat_map(|mode| (0..collations.len()).map(move |collating| (mode, collating)))
    {
        let off = collations[collating](static_context(names, mode));
        let on = off.clone().with_early_exit(true);
        let focuses = focuses(root, names);
        for source in sources {
            let switched = XPathExpr::compile_with_vars(source, &on, &["x"]);
            let plain = XPathExpr::compile_unoptimized(source, &off, &["x"]);
            let (switched, plain) = match (switched, plain) {
                (Ok(switched), Ok(plain)) => (switched, plain),
                (Err(a), Err(b)) => {
                    assert_eq!(a.error_code(), b.error_code(), "{mode:?} {source}");
                    continue;
                }
                (a, b) => panic!("{mode:?} {source}: {:?} / {:?}", a.err(), b.err()),
            };
            for focus in &focuses {
                for x in x_values(root) {
                    for host in HOSTS {
                        let a = observe(&switched, &on, focus, &x, host);
                        let b = observe(&plain, &off, focus, &x, host);
                        let Err(difference) = agree(&a, &b) else {
                            continue;
                        };
                        let at = match focus {
                            Focus::None => "no focus".to_string(),
                            Focus::Item(at) => item(at),
                        };
                        let case = format!(
                            "{mode:?} (collation {collating}) {host:?} `{source}` from {at}, $x = {}: {} / {}",
                            value(&x),
                            outcome(&a.value),
                            outcome(&b.value)
                        );
                        let kind = match (&a.value, &b.value) {
                            (Ok(_), Err(_)) => Some(Skipped::Value),
                            (Err((a, _)), Err((b, _))) if a == b => Some(Skipped::Code),
                            _ => None,
                        };
                        let skips = kind.is_some()
                            && stop_shape(source)
                            && starts(&a.warnings, &b.warnings)
                            && starts(&a.calls, &b.calls)
                            && starts(&a.collations, &b.collations);
                        match kind {
                            Some(kind) if skips => skipped.push((kind, case)),
                            _ => panic!("{case}: {difference}"),
                        }
                    }
                }
            }
        }
    }
    skipped
}

/// [`differential_switched`] on `xml` as a buffer document, through
/// roxmltree, and as a buffer document over another name table; the cases
/// it lists, printed.
fn switched_on_both_navigators(xml: &str, sources: &[&str]) -> Vec<(Skipped, String)> {
    let names = NameTable::new();
    let bump = bumpalo::Bump::new();
    let buffer = BufferDocumentBuilder::new(&bump, &names, None, BufferDocumentOptions::default())
        .unwrap()
        .build_bytes(xml.as_bytes())
        .unwrap();
    let mut skipped = differential_switched(
        &names,
        &BufferDocNavigator::new(&buffer, buffer.root()),
        sources,
    );
    let doc = roxmltree::Document::parse(xml).unwrap();
    skipped.extend(differential_switched(
        &names,
        &RoXmlNavigator::new(&doc),
        sources,
    ));
    let doc_names = NameTable::new();
    doc_names.add("zzz");
    let other =
        BufferDocumentBuilder::new(&bump, &doc_names, None, BufferDocumentOptions::default())
            .unwrap()
            .build_bytes(xml.as_bytes())
            .unwrap();
    skipped.extend(differential_switched(
        &names,
        &BufferDocNavigator::new(&other, other.root()),
        sources,
    ));
    for (kind, case) in &skipped {
        println!("{kind:?}: {case}");
    }
    skipped
}

#[test]
fn the_switch_skips_only_errors() {
    let skipped = switched_on_both_navigators(SWITCH_DOC, SWITCH_SOURCES);
    // Every case is plain XPath 2.0 under the codepoint collation with the
    // built-in functions, in a shape that stops.
    for (_, case) in &skipped {
        assert!(case.starts_with("XPath20 (collation 0) Builtin "), "{case}");
    }
    // The stops happen: `exists` past the second order's error, and `[1]`.
    let has = |kind: Skipped, text: &str| {
        skipped
            .iter()
            .any(|(k, case)| *k == kind && case.contains(text))
    };
    assert!(has(
        Skipped::Value,
        "`exists(o/i[xs:integer(@q) gt 15])` from Element r"
    ));
    assert!(has(
        Skipped::Value,
        "`not(o/i[xs:integer(@q) gt 15])` from Element r"
    ));
    assert!(has(
        Skipped::Value,
        "`o[1]/i[xs:integer(@q) gt 15][1]` from Element r"
    ));
    assert!(has(
        Skipped::Code,
        "`o/i[xs:integer(@q) gt 15][1]` from Element r"
    ));
    // And none where the switch does not apply.
    for source in [
        "count(o/i[xs:integer(@q) gt 15])",
        "exists(o/i[xs:integer(@q) + 1 gt 15])",
        "exists(o/i[contains(@q, '0') and xs:integer(@q) gt 15])",
        "exists(o/i[string-length(@q) = 1][xs:integer(@q) gt 15])",
        "o/i[xs:integer(@q) gt 15][last()]",
    ] {
        assert!(
            !skipped
                .iter()
                .any(|(_, case)| case.contains(&format!("`{source}`"))),
            "{source}"
        );
    }
}

#[test]
fn local_predicates_agree_with_the_switch_on() {
    for (doc, sources) in [
        (LOCAL_DOC, LOCAL_SOURCES),
        (RUNS_DOC, RUNS_SOURCES),
        (LAST_DOC, EXISTS_SOURCES),
    ] {
        let skipped = switched_on_both_navigators(doc, sources);
        for (_, case) in &skipped {
            assert!(case.starts_with("XPath20 (collation 0) Builtin "), "{case}");
        }
    }
}

/// An expression compiled with the switch off does not stop when evaluated
/// with it on, nor one compiled with it on when evaluated with it off.
#[test]
fn the_switch_is_read_when_compiling_and_when_evaluating() {
    let names = NameTable::new();
    let doc = roxmltree::Document::parse(SWITCH_DOC).unwrap();
    let mut r = RoXmlNavigator::new(&doc);
    r.move_to_first_child();
    let off = static_context(&names, Mode::XPath20);
    let on = off.clone().with_early_exit(true);
    let source = "exists(o/i[xs:integer(@q) gt 15])";
    let run = |compiled: &XPathContext<'_>, evaluated: &XPathContext<'_>| {
        XPathExpr::compile(source, compiled)
            .unwrap()
            .evaluator(evaluated)
            .run_with_node(r.clone())
            .map(|value| value.len())
    };
    assert_eq!(run(&on, &on).ok(), Some(1));
    assert!(run(&off, &on).is_err());
    assert!(run(&on, &off).is_err());
    assert!(run(&off, &off).is_err());
    // A host's function evaluator, XPath 1.0 compatibility mode and a
    // default collation that is not the codepoint one each turn it off.
    let compatible = on.clone().with_xpath10_compatibility(true);
    assert!(run(&compatible, &compatible).is_err());
    assert!(run(&on, &compatible).is_err());
    let collated = recording_collation(on.clone());
    assert!(run(&collated, &collated).is_err());
    let log = RefCell::new(Vec::new());
    let recorder = Recorder {
        log: &log,
        uncanonical: false,
        xpath10: false,
    };
    let hosted = XPathExpr::compile(source, &on)
        .unwrap()
        .evaluator(&on)
        .run_with_node_and_setup(Some(r.clone()), |evaluator| {
            evaluator.context().set_function_evaluator(Some(&recorder));
        });
    assert!(hosted.is_err());
}

/// Two orders: the second quantity of the first is no number, those of the
/// second are. A predicate that holds for the first item raises on the second.
const QUIET_DOC: &str = r#"<r><o><i q="20"/><i q="x"/></o><o><i q="30"/><i q="40"/></o></r>"#;

/// Predicates alike but for one call: the first calls only built-ins the
/// evaluation may stop at, the second `concat`, `substring`, `contains` or
/// `sum`, which it may not.
const QUIET_PAIRS: &[(&str, &str)] = &[
    (
        "xs:integer(string(@q)) gt 15",
        "xs:integer(concat(@q, '')) gt 15",
    ),
    (
        "xs:integer(normalize-space(@q)) gt 15",
        "xs:integer(substring(@q, 1)) gt 15",
    ),
    (
        "string-length(@q) = 2 or xs:integer(@q) gt 15",
        "contains(@q, '0') or xs:integer(@q) gt 15",
    ),
    ("number(xs:integer(@q)) gt 15", "sum(xs:integer(@q)) gt 15"),
];

/// The shapes an evaluation may stop in, their last step from several input
/// nodes and from one; `{p}` is the predicate.
const STOP_SHAPES: &[&str] = &[
    "exists(o/i[{p}])",
    "exists(o[1]/i[{p}])",
    "empty(o/i[{p}])",
    "empty(o[1]/i[{p}])",
    "boolean(o/i[{p}])",
    "boolean(o[1]/i[{p}])",
    "not(o/i[{p}])",
    "not(o[1]/i[{p}])",
    "o/i[{p}][1]",
    "o[1]/i[{p}][1]",
];

/// With the switch on, a predicate evaluated in place that calls a built-in
/// outside the ones the evaluation may stop at raises the error it raises with
/// the switch off; the same predicate with a call from them stops before the
/// item that raises.
#[test]
fn a_call_outside_the_quiet_built_ins_keeps_the_error() {
    fn check<N: DomNavigator>(names: &NameTable, root: &N) {
        let off = static_context(names, Mode::XPath20);
        let on = off.clone().with_early_exit(true);
        for (quiet, other) in QUIET_PAIRS {
            for shape in STOP_SHAPES {
                let stops = shape.replace("{p}", quiet);
                let raises = shape.replace("{p}", other);
                let reference = from_element(&stops, &off, root);
                assert_eq!(reference, Err(Some("FORG0001")), "`{stops}`");
                assert!(
                    from_element(&stops, &on, root).is_ok(),
                    "`{stops}` does not stop"
                );
                assert_eq!(from_element(&raises, &off, root), reference, "`{raises}`");
                assert_eq!(
                    from_element(&raises, &on, root),
                    reference,
                    "`{raises}` stops"
                );
            }
        }
    }
    // Each predicate is evaluated in place: it is the stop that differs.
    let names = NameTable::new();
    let on = static_context(&names, Mode::XPath20).with_early_exit(true);
    for (quiet, other) in QUIET_PAIRS {
        for shape in STOP_SHAPES {
            for source in [shape.replace("{p}", quiet), shape.replace("{p}", other)] {
                let expr = XPathExpr::compile(&source, &on).unwrap();
                let arena = expr.arena();
                assert!(
                    arena
                        .iter()
                        .any(|(id, _)| crate::xpath::eval::filters_in_place(arena, id)),
                    "`{source}`: no step filters in place"
                );
            }
        }
    }
    let bump = bumpalo::Bump::new();
    let buffer = BufferDocumentBuilder::new(&bump, &names, None, BufferDocumentOptions::default())
        .unwrap()
        .build_bytes(QUIET_DOC.as_bytes())
        .unwrap();
    check(&names, &BufferDocNavigator::new(&buffer, buffer.root()));
    let doc = roxmltree::Document::parse(QUIET_DOC).unwrap();
    check(&names, &RoXmlNavigator::new(&doc));
}
