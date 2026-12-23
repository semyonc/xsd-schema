//! What compiling decides about a bound expression, kept beside its nodes.
//!
//! [`optimize`] runs once, in [`XPathExpr::compile_with_vars`], after the
//! expression is bound and its dependencies and steps are read. It walks the
//! tree and decides, for some nodes, work that their handler in
//! [`eval_node`](super::eval::eval_node) can skip without any change to what
//! an evaluation returns or raises, in any evaluation context. The decisions
//! are installed in the arena ([`AstArena::set_forms`]) and read with
//! [`AstArena::form`]. The tree itself is not changed: every node keeps its
//! kind, children, names and spans, and [`XPathExpr::arena`] shows it as it
//! was bound.
//!
//! A decision is valid only for the arena it was made for: any change of the
//! arena makes every node plain again, and a tree a host builds or edits is
//! evaluated as it is.
//!
//! [`XPathExpr::compile_with_vars`]: super::api::XPathExpr::compile_with_vars
//! [`XPathExpr::arena`]: super::api::XPathExpr::arena

use crate::xpath::arena::{AstArena, AstNodeId, NO_NODE};
use crate::xpath::ast::{AstNode, Axis, FunctionCallNode, KindTest, NodeTest, PathExprNode};
use crate::xpath::depth::children;
use crate::xpath::eval::{axis_step_keeps_document_order, axis_step_result_shape, SequenceShape};
use crate::xpath::functions::{FunctionHandle, FunctionId};

/// What compiling decided about one node: the work its handler can skip.
///
/// Holds no name, value, cursor or callback, only node ids of the same arena,
/// so an arena keeps no more than its nodes do and stays `Send + Sync`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) enum Form {
    /// Nothing decided: the handler does all its work.
    #[default]
    Plain,
    /// The node evaluates to exactly what the node with this id evaluates to,
    /// in every evaluation context: the same value, the same error. The target
    /// is never itself forwarded, so one look reaches it.
    Forward(AstNodeId),
    /// A path step, at its place in the one path that holds it: how it runs,
    /// and what its result needs before the next step or the path's caller
    /// reads it.
    Step { how: StepForm, finish: Finish },
    /// A call of a built-in function whose one argument is a path whose last
    /// step can feed it item by item: the path's last step drains into what
    /// the function needs instead of a collected value. It applies only with
    /// the built-in function evaluator and in plain XPath 2.0, which the
    /// evaluation checks again; otherwise the call is evaluated as any other.
    Call(PathArg),
    /// A general comparison of an attribute named exactly with a literal that
    /// cannot raise, as `@sku = 'P0001'` or `@qty > 0`
    /// (`eval::attr_literal_form`): `step` is the attribute's step, and
    /// `number` says whether the literal is exactly the `xs:double` the
    /// comparison promotes it to (the evaluation reads that double from the
    /// literal the binding kept). It applies from a context node outside
    /// XPath 1.0 compatibility mode, under the codepoint default collation,
    /// and when the node has at most one attribute of the name, which the
    /// evaluation checks; otherwise the comparison is evaluated as any other.
    AttrLiteral { step: AstNodeId, number: bool },
}

/// The built-in function a path argument feeds directly.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum PathArg {
    /// `fn:count`: the number of items, none kept.
    Count,
    /// `fn:exists`: whether there is an item; the last step stops at its
    /// first.
    Exists,
    /// `fn:empty`: whether there is none; the last step stops at its first.
    Empty,
    /// `fn:boolean` of a path, whose value is nodes only: `fn:exists`.
    Boolean,
    /// `fn:not` of a path, whose value is nodes only: `fn:empty`.
    Not,
}

/// How a path step runs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum StepForm {
    /// The first step of a path, `descendant-or-self::node()`, followed by
    /// `child::T`, neither with a predicate, and no predicate on the axis
    /// steps right after them: from the one node the path starts at, the two
    /// select what `descendant::T` selects. They run as that one step, with
    /// the second step's id and test; the second is consumed with the first.
    DescendantPair,
}

/// What a step's result needs before it is read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Finish {
    /// Nothing: it is in document order without duplicates.
    Pass,
}

/// A walk's stack entry with this bit is a node whose children are done; one
/// without it, a node to enter. A node id never has it: an arena of 2^31 nodes
/// would not fit in memory.
const CHILDREN_DONE: u32 = 1 << 31;

/// Decide what the handlers of the tree under `root` can skip, install it in
/// `arena`, and return the node an evaluation of the whole expression can
/// start at: `root`, or the target of its forward. `plain_xpath20` says that
/// the expression is compiled as XPath 2.0 without XPath 1.0 compatibility,
/// the only mode in which a call is marked [`Form::Call`].
///
/// The walk keeps an explicit stack and visits children before their parent,
/// so neither a deeply nested expression nor a long path recurses here. A node
/// reached a second time is not walked again; a tree the parser built has no
/// such node.
pub(crate) fn optimize(arena: &mut AstArena, root: AstNodeId, plain_xpath20: bool) -> AstNodeId {
    let len = arena.len();
    let mut forms = vec![Form::Plain; len];
    // How often each node was reached: 0, 1, or 2 for twice or more.
    let mut reached = vec![0u8; len];
    // The first steps of the paths that start with a descendant pair.
    let mut pairs = Vec::new();
    // The calls a path argument might feed directly, decided once the pairs
    // are known: whether the argument's last step needs a sort depends on
    // how the steps before it run.
    let mut calls = Vec::new();
    let mut stack: Vec<u32> = Vec::with_capacity(16);
    stack.push(root);
    while let Some(entry) = stack.pop() {
        if entry & CHILDREN_DONE != 0 && entry != NO_NODE {
            let id = entry & !CHILDREN_DONE;
            if reached.get(id as usize).is_some_and(|&times| times > 0) {
                forms[id as usize] = decide(arena, id, &forms);
                match arena.get(id) {
                    AstNode::PathExpr(path) => pairs.extend(descendant_pair(arena, path)),
                    AstNode::FunctionCall(call) if plain_xpath20 => {
                        calls.extend(path_arg(call).map(|consumer| (id, consumer)));
                    }
                    _ => {}
                }
            }
            continue;
        }
        // A child id past the end of the arena (a sentinel) is no node.
        let Some(times) = reached.get_mut(entry as usize) else {
            continue;
        };
        *times = (*times + 1).min(2);
        if *times > 1 {
            continue;
        }
        stack.push(entry | CHILDREN_DONE);
        children(arena.get(entry), &mut stack);
    }
    // A step's form holds for its place in one path: a step reached from two
    // places (which no parsed tree has) keeps none.
    for first in pairs {
        if reached[first as usize] == 1 {
            forms[first as usize] = Form::Step {
                how: StepForm::DescendantPair,
                finish: Finish::Pass,
            };
        }
    }
    for (id, consumer) in calls {
        let AstNode::FunctionCall(call) = arena.get(id) else {
            continue;
        };
        if let AstNode::PathExpr(path) = arena.get(effective(&forms, call.args[0])) {
            if forms[id as usize] == Form::Plain && last_step_drains(arena, path, &forms) {
                forms[id as usize] = Form::Call(consumer);
            }
        }
    }
    let entry = effective(&forms, root);
    arena.set_forms(forms);
    entry
}

/// The consumer a call of a built-in of one argument can give its argument:
/// bound by the handle and the number of arguments, so `fn:count` under any
/// prefix is the call, and a `count` of another namespace is not.
fn path_arg(call: &FunctionCallNode) -> Option<PathArg> {
    if call.args.len() != 1 {
        return None;
    }
    let handle = call.function_handle?;
    [
        (FunctionId::Count, PathArg::Count),
        (FunctionId::Exists, PathArg::Exists),
        (FunctionId::Empty, PathArg::Empty),
        (FunctionId::Boolean, PathArg::Boolean),
        (FunctionId::Not, PathArg::Not),
    ]
    .into_iter()
    .find_map(|(id, consumer)| (handle == FunctionHandle::from(id)).then_some(consumer))
}

/// Whether the last step of `path` can drain into a consumer, or stop at its
/// first item for one that needs no more: an axis step with no predicate, or
/// with one that is evaluated on each candidate as the axis gives it
/// (`eval::filters_in_place`; the consumer then gets the survivors), whose
/// result the evaluator's own order rules
/// (`axis_step_keeps_document_order` over the shape the steps before it
/// give, a descendant pair as the one step it runs) find in document order
/// without duplicates. Then the path's value is exactly that step's items, as
/// the axis gives them: nothing to sort, no duplicate to remove, and nodes
/// only. Any other path is collected, and the function gets its value.
fn last_step_drains(arena: &AstArena, path: &PathExprNode, forms: &[Form]) -> bool {
    let steps = &path.steps;
    let mut shape = SequenceShape::SINGLE_NODE;
    let mut index = 0;
    while index < steps.len() {
        let mut id = steps[index];
        let mut axis = None;
        if matches!(
            forms.get(id as usize),
            Some(Form::Step {
                how: StepForm::DescendantPair,
                ..
            })
        ) && index + 1 < steps.len()
        {
            index += 1;
            id = steps[index];
            axis = Some(Axis::Descendant);
        }
        let last = index + 1 == steps.len();
        let normalize =
            last || !matches!(arena.try_get(steps[index + 1]), Some(AstNode::PathStep(_)));
        match arena.try_get(id) {
            Some(AstNode::PathStep(step)) => {
                let axis = axis.unwrap_or(step.axis);
                let ordered = axis_step_keeps_document_order(axis, shape);
                if last {
                    return ordered
                        && (step.predicates.is_empty()
                            || crate::xpath::eval::filters_in_place(arena, id));
                }
                shape = axis_step_result_shape(axis, shape, ordered || normalize);
            }
            _ if last => return false,
            _ => shape = SequenceShape::UNKNOWN,
        }
        index += 1;
    }
    false
}

/// The first step of `path` when the path starts with
/// `descendant-or-self::node()/child::T`, neither step with a predicate, T a
/// name test (bound) or `node()`.
///
/// From one node, the children of the node and of all its descendants are
/// its descendants, each once: `descendant::T` with the same test, in
/// document order without duplicates, which the two steps give only once
/// sorted. A path starts from one node, the document node for a leading `/`
/// (raising the same errors as before for a tree without one) or the context
/// node. The second step keeps its whole test; an axis whose principal node
/// kind is not element, another kind test, a predicate on either step (which
/// sees each parent's children apart), or a pair after the first step keeps
/// the two steps.
///
/// So does a predicate on any axis step of the run of axis steps that follows
/// the pair. The steps of that run get their input unsorted (the sort waits
/// for the end of the run), and the two steps give one parent's children
/// after another, where the one step gives document order: the same nodes,
/// in another order. A step runs its predicates once per input node, in input
/// order, so they would run in another order too, which a host sees (the
/// calls of its function evaluator and collations, the first error raised,
/// the warning recorded). Steps without predicates test nodes only, which
/// nothing observes; a step that is not an axis step gets its input sorted.
fn descendant_pair(arena: &AstArena, path: &PathExprNode) -> Option<AstNodeId> {
    let [first, second, ..] = path.steps[..] else {
        return None;
    };
    let (AstNode::PathStep(all), AstNode::PathStep(child)) =
        (arena.try_get(first)?, arena.try_get(second)?)
    else {
        return None;
    };
    let every_node = all.axis == Axis::DescendantOrSelf
        && all.predicates.is_empty()
        && matches!(all.test, NodeTest::Kind(KindTest::AnyKind));
    let child_test = child.axis == Axis::Child
        && child.predicates.is_empty()
        && match &child.test {
            NodeTest::Name(_) => child.resolved_test.is_some(),
            NodeTest::Kind(kind) => matches!(kind, KindTest::AnyKind),
        };
    // The evaluation's own order rules say whether the one step passes.
    let passes = axis_step_keeps_document_order(Axis::Descendant, SequenceShape::SINGLE_NODE);
    let later_predicate = path.steps[2..]
        .iter()
        .map_while(|&id| match arena.try_get(id) {
            Some(AstNode::PathStep(step)) => Some(step),
            _ => None,
        })
        .any(|step| !step.predicates.is_empty());
    (every_node && child_test && passes && !later_predicate).then_some(first)
}

/// The node `id` evaluates to: the target of its forward, or itself.
fn effective(forms: &[Form], id: AstNodeId) -> AstNodeId {
    match forms.get(id as usize) {
        Some(Form::Forward(target)) => *target,
        _ => id,
    }
}

/// What the handler of `id` can skip, its children decided in `forms`.
fn decide(arena: &AstArena, id: AstNodeId, forms: &[Form]) -> Form {
    match arena.get(id) {
        // `eval_node` evaluates an `Expr` of one item as that item, in every
        // mode (only two or more items are refused in XPath 1.0).
        AstNode::Expr(expr) if expr.items.len() == 1 => {
            Form::Forward(effective(forms, expr.items[0]))
        }
        // `eval_path_expr` evaluates a relative path of one primary as that
        // primary, its value made canonical by `XPathValue::from_sequence`.
        // The context item and a literal are never a `Sequence`, so for them
        // that is no change, in every mode and context: an atomic context item
        // is the value of `.`, a missing one raises XPDY0002 in `.` itself. A
        // variable, a call or a cast can give a vector of one item or none, and
        // keep the path; so does a bare step, which needs the path's origin.
        AstNode::PathExpr(path) if !path.is_absolute && path.steps.len() == 1 => {
            let target = effective(forms, path.steps[0]);
            match arena.get(target) {
                AstNode::ContextItem(_) | AstNode::Value(_) => Form::Forward(target),
                _ => Form::Plain,
            }
        }
        AstNode::BinaryOp(op) => {
            crate::xpath::eval::attr_literal_form(arena, op).unwrap_or_default()
        }
        _ => Form::Plain,
    }
}

#[cfg(test)]
#[path = "optimize_tests.rs"]
mod tests;
