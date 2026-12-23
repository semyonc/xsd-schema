//! The plan builder (feature `plan-build`): a [`PlanData`] from a compiled
//! [`SchemaSet`].
//!
//! It decides nothing the runtime decides elsewhere: content models are
//! determinized with the crate's reference content-model state as the oracle
//! (`ContentValidatorState::try_advance_element` per symbol, `is_complete`
//! for acceptance), children get their declaration and type through the same
//! two steps the runtime uses (`SchemaSet::governing_element_declaration`,
//! `SchemaSet::declared_element_type`), attribute tables come from
//! `SchemaSet::for_each_attribute_use`, and string-family value checks read
//! the effective facets and white space the runtime reads. Whatever is not
//! covered is marked so, and answers `Unknown` at run time.

use std::collections::{BTreeSet, HashMap, HashSet};

use crate::compiler::NfaTerm;
use crate::ids::{ComplexTypeKey, ElementKey, NameId, SimpleTypeKey, TypeKey};
use crate::parser::frames::{AttributeUseKind, IdentityKind, SimpleTypeVariety};
use crate::schema::attribute_uses::AttributeLookup;
use crate::schema::model::{DerivationSet, RegexCompat, XsdVersion};
use crate::schema::SchemaSet;
use crate::types::complex::{NamespaceConstraint, ProcessContents};
use crate::types::facets::{FacetSet, WhitespaceMode};
use crate::types::XmlTypeCode;
use crate::validation::content::{CompiledContentModel, ContentValidatorState};
use crate::validation::info::{ContentType, ValidationFlags};
use crate::validation::runtime::determine_content_type;
use crate::validation::SchemaValidator;

use super::alphabet::{step_alphabet, ComposedAlphabet};
use super::model::*;
use super::pattern::build_table;

/// A content model whose DFA has more states is not covered.
pub const DFA_STATE_LIMIT: usize = 20_000;

const XS_NAMESPACE: &str = "http://www.w3.org/2001/XMLSchema";
const XSI_NAMESPACE: &str = "http://www.w3.org/2001/XMLSchema-instance";

/// What the builder left uncovered, and other figures.
#[derive(Clone, Debug, Default)]
pub struct BuildReport {
    /// One line per uncovered type, declaration or check, with the reason.
    pub uncovered: Vec<String>,
    /// Pattern steps without a table or alphabet, with the reason.
    pub patterns_refused: Vec<String>,
    /// Pattern steps with a table.
    pub patterns_built: usize,
    /// The type each type plan was built for, by type plan id.
    pub type_keys: Vec<TypeKey>,
    /// Uncovered type plans, child plans and value checks by id, with the
    /// reason (what a harness reports a stop of the interpreter with).
    pub type_reasons: Vec<(u32, String)>,
    /// See `type_reasons`.
    pub child_reasons: Vec<(u32, String)>,
    /// See `type_reasons`.
    pub check_reasons: Vec<(u32, String)>,
}

/// Build the plan of every global element of `set`.
pub fn build(set: &SchemaSet) -> (PlanData, BuildReport) {
    match build_roots(set, &[]) {
        Ok(built) => built,
        Err(_) => unreachable!("no root was asked for"),
    }
}

/// Build the plan of the global elements `roots` of `set` (namespace URI,
/// `""` for none, and local name), or of every global element when `roots`
/// is empty. A document whose root is another element answers `Unknown`. A
/// name in `roots` that is no global element of `set` is an error naming it.
pub fn build_roots(
    set: &SchemaSet,
    roots: &[(String, String)],
) -> Result<(PlanData, BuildReport), String> {
    let validator = SchemaValidator::new(set, ValidationFlags::default());
    let mut b = Builder {
        set,
        validator: &validator,
        version: set.xsd_version,
        xs: set.name_table.get(XS_NAMESPACE),
        plan: PlanData::default(),
        report: BuildReport::default(),
        ns_ids: HashMap::new(),
        name_ids: HashMap::new(),
        type_memo: HashMap::new(),
        child_memo: HashMap::new(),
        check_memo: HashMap::new(),
        step_memo: HashMap::new(),
        alphabet_memo: HashMap::new(),
        type_states: HashMap::new(),
        valued_attrs: BTreeSet::new(),
        literal_valued: BTreeSet::new(),
        untyped_check: None,
        building: HashSet::new(),
        lax_globals: false,
        strict_wilds: Vec::new(),
        global_attrs_needed: false,
        probe: None,
        #[cfg(feature = "xsd11")]
        local_names: HashMap::new(),
        #[cfg(feature = "xsd11")]
        local_typed_children: HashMap::new(),
        #[cfg(feature = "xsd11")]
        local_type_child: NONE,
        xsi_memo: HashMap::new(),
        xsi_pending: Vec::new(),
        xsi_entries: Vec::new(),
        xsi_builtins: Vec::new(),
        xsi_names: None,
        no_xsi_memo: HashMap::new(),
    };
    b.plan.skip_child = NONE;
    b.plan.lax_child = NONE;
    b.plan.namespaces.push(Span { start: 0, len: 0 });
    b.ns_ids.insert(None, 0);

    // Global elements in a stable order (namespace URI, local name).
    let mut globals: Vec<(String, String, Option<NameId>, NameId, ElementKey)> = Vec::new();
    for (ns, table) in &set.namespaces {
        for (&local, &key) in &table.elements {
            let uri = ns
                .map(|n| set.name_table.resolve_ref(n).to_string())
                .unwrap_or_default();
            let name = set.name_table.resolve_ref(local).to_string();
            globals.push((uri, name, *ns, local, key));
        }
    }
    globals.sort_by(|a, b| (&a.0, &a.1).cmp(&(&b.0, &b.1)));
    let every_global: Vec<(Option<NameId>, NameId)> = globals.iter().map(|g| (g.2, g.3)).collect();
    if !roots.is_empty() {
        let missing: Vec<String> = missing_roots(set, roots)
            .iter()
            .map(|(uri, name)| format!("{{{uri}}}{name}"))
            .collect();
        if !missing.is_empty() {
            return Err(format!(
                "no global element declaration for {}",
                missing.join(", ")
            ));
        }
        globals.retain(|g| roots.iter().any(|(uri, name)| (&g.0, &g.1) == (uri, name)));
    }
    for (_, _, ns, local, key) in globals {
        // The root's declaration, by the rule a child's is found by.
        let Some(decl) = set.governing_element_declaration(local, ns, None, false) else {
            continue;
        };
        debug_assert_eq!(decl, key);
        let name = b.intern_name(ns, local);
        let child = b.child_plan(decl);
        b.plan.roots.push(Root { name, child });
    }
    b.plan.roots.sort_by_key(|r| r.name);
    // The globals wildcards may take and the types `xsi:type` may name
    // bring in more of both: until neither adds a plan.
    let mut done = vec![false; every_global.len()];
    loop {
        b.complete_globals(&every_global, &mut done);
        if !b.fill_xsi_sets() {
            break;
        }
    }
    b.finish_xsi_sets();
    b.plan.globals.sort_by_key(|r| r.name);
    if b.global_attrs_needed {
        b.global_attributes();
    }
    b.plan.hint_check = b.check(TypeKey::Simple(set.builtin_types().any_uri));
    b.check_uniques();
    b.fill_no_xsi_children();
    b.finish_name_table();
    Ok((b.plan, b.report))
}

/// The roots of `roots` (namespace URI, `""` for none, and local name) that
/// are no global element declaration of `set`, in the order given: the one
/// test of a root, for [`build_roots`] and `Plan::build_for_roots`.
pub(crate) fn missing_roots<S: AsRef<str>>(
    set: &SchemaSet,
    roots: &[(S, S)],
) -> Vec<(String, String)> {
    let mut globals: Vec<(String, String)> = Vec::new();
    for (ns, table) in &set.namespaces {
        for &local in table.elements.keys() {
            let uri = ns
                .map(|n| set.name_table.resolve_ref(n).to_string())
                .unwrap_or_default();
            globals.push((uri, set.name_table.resolve_ref(local).to_string()));
        }
    }
    roots
        .iter()
        .map(|(uri, name)| (uri.as_ref(), name.as_ref()))
        .filter(|&(uri, name)| {
            !globals
                .iter()
                .any(|g| (g.0.as_str(), g.1.as_str()) == (uri, name))
        })
        .map(|(uri, name)| (uri.to_string(), name.to_string()))
        .collect()
}

/// An alphabet as a map key: ASCII masks, past-ASCII flag, exclusions.
type AlphabetKey = (u64, u64, bool, Vec<(u32, u32)>);

/// XSD 1.1: the names a complex type declares locally, with their ·locally
/// declared type· where the declaration carries one.
#[cfg(feature = "xsd11")]
type LocalTypes = HashMap<(Option<NameId>, NameId), Option<TypeKey>>;
struct Builder<'a> {
    set: &'a SchemaSet,
    validator: &'a SchemaValidator<'a>,
    version: XsdVersion,
    xs: Option<NameId>,
    plan: PlanData,
    report: BuildReport,
    ns_ids: HashMap<Option<NameId>, u32>,
    name_ids: HashMap<(Option<NameId>, NameId), u32>,
    type_memo: HashMap<TypeKey, u32>,
    child_memo: HashMap<ElementKey, u32>,
    check_memo: HashMap<TypeKey, u32>,
    step_memo: HashMap<(Vec<String>, XsdVersion), PatternStep>,
    alphabet_memo: HashMap<AlphabetKey, u32>,
    /// Each element-only type plan's states: `states[start..end]`.
    type_states: HashMap<u32, (u32, u32)>,
    /// (type plan, attribute name) of attribute uses with a value constraint.
    valued_attrs: BTreeSet<(u32, u32)>,
    /// Child plans still being built (their entry is a placeholder).
    building: HashSet<u32>,
    /// Checks whose type's value is its white-space-normalized literal
    /// (the string family and `xs:anyURI`): value equality is equality of
    /// normalized literals.
    literal_valued: BTreeSet<u32>,
    /// The check of an attribute declared without a type (`xs:anySimpleType`
    /// by Structures §3.2.2.1, which the runtime does not validate).
    untyped_check: Option<u32>,
    /// Whether a `lax` element wildcard is in the plan: an element it takes
    /// without a declaration is `xs:anyType`'s, whose children a `lax`
    /// wildcard of every namespace takes, so every global element is one a
    /// wildcard may take.
    lax_globals: bool,
    /// The namespace constraints of the `strict` element wildcards in the
    /// plan, with the target namespace they are read against.
    strict_wilds: Vec<(NamespaceConstraint, Option<NameId>)>,
    /// Whether a `lax` or `strict` attribute wildcard is in the plan.
    global_attrs_needed: bool,
    /// A local name and a namespace URI no schema has (they are no XML
    /// names): a child of "any other" name, for the content-model oracle.
    probe: Option<(NameId, NameId)>,
    /// XSD 1.1: the names each complex type with a wildcard declares
    /// locally, with their ·locally declared type· where the declaration has
    /// one (`collect_local_bindings`).
    #[cfg(feature = "xsd11")]
    local_names: HashMap<ComplexTypeKey, LocalTypes>,
    /// XSD 1.1: the child plan of an element a wildcard takes without a
    /// global declaration, by its locally declared type.
    #[cfg(feature = "xsd11")]
    local_typed_children: HashMap<TypeKey, u32>,
    /// The uncovered child plan of an element a wildcard takes without a
    /// global declaration whose name its parent's type declares locally
    /// (`NONE` without one).
    #[cfg(feature = "xsd11")]
    local_type_child: u32,
    /// The `xsi:type` set of each (declared type, blocked derivation
    /// methods).
    xsi_memo: HashMap<(TypeKey, u8), u32>,
    /// The sets not filled yet: (set, declared type, blocked methods).
    xsi_pending: Vec<(u32, TypeKey, DerivationSet)>,
    /// The entries of each set so far.
    xsi_entries: Vec<Vec<XsiType>>,
    /// The built-in simple types of the sets, planned last: (set, name
    /// id, type).
    xsi_builtins: Vec<(u32, u32, TypeKey)>,
    /// The types an `xsi:type` can name, and below each type the ones
    /// derived from it (built on the first set).
    xsi_names: Option<XsiNames>,
    /// Copies of child plans without an `xsi:type` set, by the child plan
    /// copied (filled once every child plan is built).
    no_xsi_memo: HashMap<u32, u32>,
}

/// The types an `xsi:type` can name, as the runtime resolves its value
/// (`lookup_xsi_type` with default flags): every named type of the set and
/// every built-in type of its version.
struct XsiNames {
    /// (namespace, local name, type), in a stable order.
    names: Vec<(Option<NameId>, NameId, TypeKey)>,
    /// For each type, the entries of `names` whose base chain passes through
    /// it (themselves included).
    below: HashMap<TypeKey, Vec<u32>>,
}

impl<'a> Builder<'a> {
    fn name(&self, id: NameId) -> &str {
        self.set.name_table.resolve_ref(id)
    }

    fn push_bytes(&mut self, b: &[u8]) -> Span {
        let start = self.plan.bytes.len() as u32;
        self.plan.bytes.extend_from_slice(b);
        Span {
            start,
            len: b.len() as u32,
        }
    }

    fn literal(&mut self, s: &str) -> u32 {
        let span = self.push_bytes(s.as_bytes());
        self.plan.literals.push(span);
        self.plan.literals.len() as u32 - 1
    }

    fn intern_ns(&mut self, ns: Option<NameId>) -> u32 {
        if let Some(&id) = self.ns_ids.get(&ns) {
            return id;
        }
        let uri = ns.map(|n| self.name(n).to_string()).unwrap_or_default();
        let span = self.push_bytes(uri.as_bytes());
        self.plan.namespaces.push(span);
        let id = self.plan.namespaces.len() as u32 - 1;
        self.ns_ids.insert(ns, id);
        id
    }

    fn intern_name(&mut self, ns: Option<NameId>, local: NameId) -> u32 {
        if let Some(&id) = self.name_ids.get(&(ns, local)) {
            return id;
        }
        let ns_id = self.intern_ns(ns);
        let local_bytes = self.name(local).to_string();
        let span = self.push_bytes(local_bytes.as_bytes());
        self.plan.names.push(NameEntry {
            ns: ns_id,
            start: span.start,
            len: span.len,
        });
        let id = self.plan.names.len() as u32 - 1;
        self.name_ids.insert((ns, local), id);
        id
    }

    fn finish_name_table(&mut self) {
        let n = self.plan.names.len().max(1);
        let cap = (n * 4).next_power_of_two();
        let mut table = vec![NONE; cap];
        let mask = cap - 1;
        for (i, e) in self.plan.names.iter().enumerate() {
            let local = &self.plan.bytes[e.start as usize..(e.start + e.len) as usize];
            let mut p = hash_name(e.ns, local) as usize & mask;
            while table[p] != NONE {
                p = (p + 1) & mask;
            }
            table[p] = i as u32;
        }
        self.plan.name_table = table;
    }

    fn uncovered(&mut self, what: impl Into<String>) {
        self.report.uncovered.push(what.into());
    }

    fn type_uncovered(&mut self, id: u32, label: &str, why: &str) {
        self.uncovered(format!("type {label}: {why}"));
        self.report.type_reasons.push((id, why.to_string()));
    }

    fn child_uncovered(&mut self, id: u32, label: &str, why: &str) {
        self.uncovered(format!("element {label}: {why}"));
        self.report.child_reasons.push((id, why.to_string()));
    }

    fn element_label(&self, key: ElementKey) -> String {
        let e = &self.set.arenas.elements[key];
        e.name
            .map(|n| self.name(n).to_string())
            .unwrap_or_else(|| "(unnamed)".into())
    }

    fn type_label(&self, tk: TypeKey) -> String {
        let name = match tk {
            TypeKey::Simple(k) => self.set.arenas.simple_types.get(k).and_then(|t| t.name),
            TypeKey::Complex(k) => self.set.arenas.complex_types.get(k).and_then(|t| t.name),
        };
        name.map(|n| self.name(n).to_string())
            .unwrap_or_else(|| "(anonymous)".into())
    }

    // -----------------------------------------------------------------------
    // Child plans: a declaration's type plan with what the declaration adds.
    // -----------------------------------------------------------------------

    fn child_plan(&mut self, key: ElementKey) -> u32 {
        if let Some(&c) = self.child_memo.get(&key) {
            return c;
        }
        let id = self.plan.children.len() as u32;
        self.plan.children.push(ChildPlan {
            ty: NONE,
            flags: CHILD_UNCOVERED,
            value: NONE,
            unique: NONE,
            xsi: NONE,
        });
        self.child_memo.insert(key, id);
        self.building.insert(id);

        let set = self.set;
        let e = &set.arenas.elements[key];
        let mut flags = 0u8;
        let mut value = NONE;
        let label = self.element_label(key);
        if e.is_abstract {
            self.child_uncovered(id, &label, "abstract");
            flags |= CHILD_UNCOVERED;
        }
        if !e.alternatives.is_empty() {
            self.child_uncovered(id, &label, "type alternatives");
            flags |= CHILD_UNCOVERED;
        }
        if e.deferred_type_error.is_some() {
            self.child_uncovered(id, &label, "deferred type error");
            flags |= CHILD_UNCOVERED;
        }
        if e.nillable {
            flags |= CHILD_NILLABLE;
        }
        if let Some(f) = &e.fixed_value {
            flags |= CHILD_FIXED;
            value = self.literal(f);
        } else if let Some(d) = &e.default_value {
            flags |= CHILD_DEFAULT;
            value = self.literal(d);
        }
        let mut unique = NONE;
        for &ic in &e.identity_constraints {
            match self.narrow_unique(ic) {
                Some(attr) if unique == NONE => {
                    self.plan.uniques.push(UniquePlan { attr });
                    unique = self.plan.uniques.len() as u32 - 1;
                }
                _ => {
                    self.child_uncovered(
                        id,
                        &label,
                        "identity constraint beyond xs:unique ./* @attr",
                    );
                    flags |= CHILD_UNCOVERED;
                }
            }
        }
        let ty = match set.declared_element_type(key) {
            Some(t) => self.type_plan(t),
            None => {
                self.child_uncovered(id, &label, "no type");
                flags |= CHILD_UNCOVERED;
                NONE
            }
        };
        if flags & (CHILD_DEFAULT | CHILD_FIXED) != 0 && ty != NONE {
            // A value constraint is the value of an empty element: checked
            // like content, on simple content only. An `xs:ID` value would
            // count at document level for every such element.
            let tp = self.plan.types[ty as usize];
            let checkable = tp.content == Content::Simple
                && self
                    .plan
                    .checks
                    .get(tp.check as usize)
                    .is_some_and(|c| c.flags & (CHECK_ID | CHECK_QNAME) == 0);
            if !checkable {
                self.child_uncovered(
                    id,
                    &label,
                    "a value constraint on content the plan does not check",
                );
                flags |= CHILD_UNCOVERED;
            }
        }
        // The types an `xsi:type` may name here: derived from the declared
        // type, not blocked by the declaration's {disallowed substitutions}
        // or the declared type's {prohibited substitutions} (the runtime's
        // `resolve_declared_element_type`).
        let xsi = match set.declared_element_type(key) {
            Some(declared) if flags & CHILD_UNCOVERED == 0 => {
                let mut block =
                    crate::compiler::substitution::effective_element_constraints(set, e)
                        .0
                        .element_block_mask();
                if let TypeKey::Complex(ck) = declared {
                    if let Some(ct) = set.arenas.complex_types.get(ck) {
                        block |= ct.block.element_block_mask();
                    }
                }
                self.xsi_set(declared, block)
            }
            _ => NONE,
        };
        self.plan.children[id as usize] = ChildPlan {
            ty,
            flags,
            value,
            unique,
            xsi,
        };
        self.building.remove(&id);
        id
    }

    /// The `xsi:type` set of a declaration of type `declared` whose element
    /// and type block the derivation methods `block` (filled later, by
    /// [`fill_xsi_sets`](Self::fill_xsi_sets)).
    fn xsi_set(&mut self, declared: TypeKey, block: DerivationSet) -> u32 {
        let key = (declared, block.bits());
        if let Some(&x) = self.xsi_memo.get(&key) {
            return x;
        }
        let x = self.plan.xsi_sets.len() as u32;
        self.plan.xsi_sets.push(XsiSet { start: 0, end: 0 });
        self.xsi_entries.push(Vec::new());
        self.xsi_memo.insert(key, x);
        self.xsi_pending.push((x, declared, block));
        x
    }

    /// Fill the pending `xsi:type` sets: every type an `xsi:type` can name
    /// that the runtime takes for the declared type (`resolve_xsi_type`:
    /// derived from it, and not by a blocked method), with its type plan.
    /// Returns whether there was one to fill.
    fn fill_xsi_sets(&mut self) -> bool {
        if self.xsi_pending.is_empty() {
            return false;
        }
        while let Some((x, declared, block)) = self.xsi_pending.pop() {
            let set = self.set;
            let builtin = set.builtin_types();
            let candidates = self.xsi_candidates(declared);
            for (ns, local, t) in candidates {
                let derived = set.is_type_derived_from(t, declared, DerivationSet::empty())
                    && (block.is_empty() || set.is_type_derived_from(t, declared, block));
                if !derived {
                    continue;
                }
                let name = self.intern_name(ns, local);
                match t {
                    TypeKey::Simple(k) if builtin.is_builtin(k) => {
                        self.xsi_builtins.push((x, name, t));
                    }
                    _ => {
                        let ty = self.type_plan(t);
                        self.xsi_entries[x as usize].push(XsiType { name, ty });
                    }
                }
            }
        }
        true
    }

    /// Plan the built-in simple types of the `xsi:type` sets, and lay the
    /// sets out. A built-in type the schema does not use is in the plan only
    /// for an `xsi:type` that may name it: what it leaves uncovered is not
    /// the schema's, and the report does not list it (every type the schema
    /// uses has its plan by now, reported).
    fn finish_xsi_sets(&mut self) {
        let listed = self.report.uncovered.len();
        for (x, name, t) in std::mem::take(&mut self.xsi_builtins) {
            let ty = self.type_plan(t);
            self.xsi_entries[x as usize].push(XsiType { name, ty });
        }
        self.report.uncovered.truncate(listed);
        for (x, mut entries) in std::mem::take(&mut self.xsi_entries)
            .into_iter()
            .enumerate()
        {
            entries.sort_by_key(|e| e.name);
            let start = self.plan.xsi_types.len() as u32;
            self.plan.xsi_types.extend(entries);
            self.plan.xsi_sets[x] = XsiSet {
                start,
                end: self.plan.xsi_types.len() as u32,
            };
        }
    }

    /// The names an `xsi:type` can give whose type may be derived from
    /// `declared`: those whose base chain passes through it, or through a
    /// member of it (a union).
    fn xsi_candidates(&mut self, declared: TypeKey) -> Vec<(Option<NameId>, NameId, TypeKey)> {
        let set = self.set;
        let names = self.xsi_names.get_or_insert_with(|| xsi_names(set));
        let mut at: BTreeSet<u32> = BTreeSet::new();
        let mut todo = vec![declared];
        let mut seen = HashSet::new();
        while let Some(t) = todo.pop() {
            if !seen.insert(t) {
                continue;
            }
            if let Some(below) = names.below.get(&t) {
                at.extend(below.iter().copied());
            }
            if let TypeKey::Simple(k) = t {
                if let Some(d) = set.arenas.simple_types.get(k) {
                    if d.variety == SimpleTypeVariety::Union {
                        todo.extend(d.resolved_member_types.iter().copied());
                    }
                }
            }
        }
        at.into_iter().map(|i| names.names[i as usize]).collect()
    }

    /// A copy of the child plan `c` without an `xsi:type` set (filled by
    /// [`fill_no_xsi_children`](Self::fill_no_xsi_children)).
    #[cfg(feature = "xsd11")]
    fn no_xsi_child(&mut self, c: u32) -> u32 {
        if let Some(&n) = self.no_xsi_memo.get(&c) {
            return n;
        }
        let n = self.plan.children.len() as u32;
        self.plan.children.push(ChildPlan {
            ty: NONE,
            flags: CHILD_UNCOVERED,
            value: NONE,
            unique: NONE,
            xsi: NONE,
        });
        self.no_xsi_memo.insert(c, n);
        n
    }

    /// Fill the copies [`no_xsi_child`](Self::no_xsi_child) made.
    fn fill_no_xsi_children(&mut self) {
        let mut copies: Vec<(u32, u32)> = self.no_xsi_memo.iter().map(|(&c, &n)| (c, n)).collect();
        copies.sort_unstable();
        for (c, n) in copies {
            self.plan.children[n as usize] = ChildPlan {
                xsi: NONE,
                ..self.plan.children[c as usize]
            };
        }
    }

    /// The child plan of an element a `skip` wildcard took.
    fn skip_child(&mut self) -> u32 {
        if self.plan.skip_child == NONE {
            let ty = self.plan.types.len() as u32;
            self.plan.types.push(TypePlan {
                content: Content::Skip,
                start: NONE,
                check: NONE,
                attr_start: 0,
                attr_end: 0,
                required: 0,
                awild: NONE,
            });
            self.report
                .type_keys
                .push(TypeKey::Complex(self.set.any_type_key()));
            self.plan.children.push(ChildPlan {
                ty,
                flags: 0,
                value: NONE,
                unique: NONE,
                xsi: NONE,
            });
            self.plan.skip_child = self.plan.children.len() as u32 - 1;
        }
        self.plan.skip_child
    }

    /// The child plan of an element a wildcard takes without a global
    /// declaration of its name where its parent's type declares the name
    /// locally with the type `t` (XSD 1.1): no declaration, so not nillable,
    /// no value constraint, and an `xsi:type` on it answers `Unknown`.
    #[cfg(feature = "xsd11")]
    fn local_typed_child(&mut self, t: TypeKey) -> u32 {
        if let Some(&c) = self.local_typed_children.get(&t) {
            return c;
        }
        let ty = self.type_plan(t);
        self.plan.children.push(ChildPlan {
            ty,
            flags: 0,
            value: NONE,
            unique: NONE,
            xsi: NONE,
        });
        let c = self.plan.children.len() as u32 - 1;
        self.local_typed_children.insert(t, c);
        c
    }

    /// The uncovered child plan of an element a wildcard takes without a
    /// global declaration of its name where its parent's type declares the
    /// name locally without a type the plan knows (XSD 1.1).
    #[cfg(feature = "xsd11")]
    fn local_type_child(&mut self) -> u32 {
        if self.local_type_child == NONE {
            let id = self.plan.children.len() as u32;
            self.plan.children.push(ChildPlan {
                ty: NONE,
                flags: CHILD_UNCOVERED,
                value: NONE,
                unique: NONE,
                xsi: NONE,
            });
            self.child_uncovered(
                id,
                "(a wildcard's)",
                "XSD 1.1: a wildcard's element whose name the type declares locally",
            );
            self.local_type_child = id;
        }
        self.local_type_child
    }

    /// The child plan of an element a `lax` wildcard took without a global
    /// declaration of its name: laxly assessed, with `xs:anyType`'s content
    /// model and attribute wildcard (Structures §3.3.4.6 clause 3; the
    /// runtime's `lax_assessment_content_model`).
    fn lax_child(&mut self) -> u32 {
        if self.plan.lax_child == NONE {
            let ty = self.type_plan(TypeKey::Complex(self.set.any_type_key()));
            self.plan.children.push(ChildPlan {
                ty,
                flags: 0,
                value: NONE,
                unique: NONE,
                xsi: NONE,
            });
            self.plan.lax_child = self.plan.children.len() as u32 - 1;
        }
        self.plan.lax_child
    }

    /// The global elements a `lax` or `strict` wildcard of the plan may
    /// take, by the rule a wildcard's child finds its declaration
    /// (`governing_element_declaration`): every global element when a `lax`
    /// wildcard is in the plan, else those in a `strict` wildcard's
    /// namespaces. Their plans may hold wildcards of their own, so this
    /// runs until no global is added.
    fn complete_globals(&mut self, every_global: &[(Option<NameId>, NameId)], done: &mut [bool]) {
        loop {
            let mut added = false;
            for (i, &(ns, local)) in every_global.iter().enumerate() {
                if done[i] {
                    continue;
                }
                let wanted = self.lax_globals
                    || self.strict_wilds.iter().any(|(c, tns)| c.matches(ns, *tns));
                if !wanted {
                    continue;
                }
                done[i] = true;
                added = true;
                let Some(decl) = self
                    .set
                    .governing_element_declaration(local, ns, None, false)
                else {
                    continue;
                };
                let name = self.intern_name(ns, local);
                let child = self.child_plan(decl);
                self.plan.globals.push(Root { name, child });
            }
            if !added {
                break;
            }
        }
    }

    /// Every global attribute declaration, for the attributes a `lax` or
    /// `strict` attribute wildcard takes (`lookup_attribute`).
    fn global_attributes(&mut self) {
        let set = self.set;
        let mut all: Vec<(String, String, Option<NameId>, NameId)> = Vec::new();
        for (ns, table) in &set.namespaces {
            for &local in table.attributes.keys() {
                let uri = ns.map(|n| self.name(n).to_string()).unwrap_or_default();
                all.push((uri, self.name(local).to_string(), *ns, local));
            }
        }
        all.sort_by(|a, b| (a.2.is_some(), &a.0, &a.1).cmp(&(b.2.is_some(), &b.0, &b.1)));
        for (_, _, ns, local) in all {
            let Some(key) = set.lookup_attribute(ns, local) else {
                continue;
            };
            let name = self.intern_name(ns, local);
            let d = &set.arenas.attributes[key];
            let mut check = match d.resolved_type {
                Some(tk @ TypeKey::Simple(_)) => self.check(tk),
                _ => NONE,
            };
            // A `fixed` QName compares expanded names, each spelling with its
            // own bindings: equal bytes are no equal values. Not covered.
            if d.fixed_value.is_some()
                && self
                    .plan
                    .checks
                    .get(check as usize)
                    .is_some_and(|c| c.flags & CHECK_QNAME != 0)
            {
                check = NONE;
            }
            let fixed = match &d.fixed_value {
                Some(v) => self.literal(v),
                None => NONE,
            };
            self.plan
                .global_attrs
                .push(GlobalAttr { name, check, fixed });
        }
        self.plan.global_attrs.sort_by_key(|a| a.name);
    }

    /// The probe names: a local name and a namespace no schema document
    /// can have (they hold a control character and a space).
    fn probe(&mut self) -> (NameId, NameId) {
        *self.probe.get_or_insert_with(|| {
            let table = &self.set.name_table;
            (
                table.add("\u{1}plan probe"),
                table.add("\u{1}plan probe namespace"),
            )
        })
    }

    /// The attribute name id of an `xs:unique` with selector `./*` and one
    /// field `@attr` (unqualified), declared in place.
    fn narrow_unique(&mut self, ic: crate::ids::IdentityConstraintKey) -> Option<u32> {
        let d = self.set.arenas.identity_constraints.get(ic)?;
        if !matches!(d.kind, IdentityKind::Unique) || d.ref_name.is_some() || d.fields.len() != 1 {
            return None;
        }
        // XPath's white space is XML's `S` (the runtime's lexer).
        if crate::types::facets::trim_xml_whitespace(&d.selector.xpath) != "./*" {
            return None;
        }
        let attr =
            crate::types::facets::trim_xml_whitespace(&d.fields[0].xpath).strip_prefix('@')?;
        let ncname = attr.bytes().enumerate().all(|(i, b)| {
            b.is_ascii_alphabetic()
                || b == b'_'
                || (i > 0 && (b.is_ascii_digit() || b == b'-' || b == b'.'))
        });
        if attr.is_empty() || !ncname {
            return None;
        }
        let local = self.set.name_table.get(attr)?;
        Some(self.intern_name(None, local))
    }

    /// A narrow `xs:unique` compares attribute values as white-space
    /// normalized literals, which is value equality only for the string
    /// family and `xs:anyURI`, and sees defaulted attributes the interpreter
    /// does not: so every child type the element may contain must give the
    /// field's attribute such a type and no value constraint, or the element
    /// is uncovered.
    fn check_uniques(&mut self) {
        for c in 0..self.plan.children.len() {
            let child = self.plan.children[c];
            if child.unique == NONE || child.ty == NONE {
                continue;
            }
            let attr = self.plan.uniques[child.unique as usize].attr;
            let mut bad: Option<String> = None;
            let (s0, s1) = match self.type_states.get(&child.ty) {
                Some(&states) => states,
                // `xs:anyType` content: its children are a wildcard's, whose
                // attributes no type plan lists (and the interpreter compares
                // no field there).
                None if matches!(
                    self.plan.types[child.ty as usize].content,
                    Content::Skip | Content::Lax
                ) =>
                {
                    bad = Some("a wildcard child".into());
                    (0, 0)
                }
                None => continue, // no element children: the selector selects nothing
            };
            for s in s0..s1 {
                let st = self.plan.states[s as usize];
                if self.has_wilds(s) {
                    // A child a wildcard takes: its attributes are not the
                    // ones a type plan lists.
                    bad = Some("a wildcard child".into());
                }
                for t in &self.plan.transitions[st.t_start as usize..st.t_end as usize] {
                    if t.child == NONE {
                        continue; // a refusal
                    }
                    let ty = self.plan.children[t.child as usize].ty;
                    if ty == NONE {
                        continue;
                    }
                    let tp = self.plan.types[ty as usize];
                    if matches!(tp.content, Content::Skip | Content::Lax) || tp.awild != NONE {
                        bad = Some("a wildcard child or attribute".into());
                    }
                    for u in &self.plan.attrs[tp.attr_start as usize..tp.attr_end as usize] {
                        if u.name != attr {
                            continue;
                        }
                        let ch = self.plan.checks[u.check as usize];
                        // An `Any` check's value is its literal (never a
                        // list's or a union's: see `CheckKind::Any`). An
                        // attribute without a type has no typed value, and
                        // the runtime compares it with a typed field by
                        // strings: it is left to the runtime.
                        let literal_is_value = (ch.kind == CheckKind::Any
                            || self.literal_valued.contains(&u.check))
                            && Some(u.check) != self.untyped_check;
                        if !literal_is_value || self.valued_attrs.contains(&(ty, attr)) {
                            bad = Some(format!("{:?} {:?}", ch.kind, ch.ws));
                        }
                    }
                }
            }
            if let Some(why) = bad {
                self.plan.children[c].flags |= CHILD_UNCOVERED;
                self.report.child_reasons.push((
                    c as u32,
                    "xs:unique over a field the plan does not compare".into(),
                ));
                let n = self.plan.names[attr as usize];
                let local = String::from_utf8_lossy(
                    &self.plan.bytes[n.start as usize..(n.start + n.len) as usize],
                )
                .into_owned();
                self.uncovered(format!(
                    "xs:unique over @{local}: a child type gives it a check that is no preserve \
                     string ({why}), or a value constraint"
                ));
            }
        }
    }

    // -----------------------------------------------------------------------
    // Type plans.
    // -----------------------------------------------------------------------

    fn type_plan(&mut self, tk: TypeKey) -> u32 {
        if let Some(&t) = self.type_memo.get(&tk) {
            return t;
        }
        let id = self.plan.types.len() as u32;
        self.plan.types.push(TypePlan {
            content: Content::Uncovered,
            start: NONE,
            check: NONE,
            attr_start: 0,
            attr_end: 0,
            required: 0,
            awild: NONE,
        });
        self.report.type_keys.push(tk);
        self.type_memo.insert(tk, id);
        let ck = match tk {
            TypeKey::Simple(_) => {
                let check = self.check(tk);
                let t = &mut self.plan.types[id as usize];
                t.content = Content::Simple;
                t.check = check;
                return id;
            }
            TypeKey::Complex(ck) => ck,
        };
        let label = self.type_label(tk);
        let set = self.set;
        let ct = &set.arenas.complex_types[ck];
        if ck == set.any_type_key() {
            match self.any_type() {
                Ok(awild) => {
                    let t = &mut self.plan.types[id as usize];
                    t.content = Content::Lax;
                    t.awild = awild;
                    // A child of `Lax` content with no global declaration
                    // of its name takes the lax child plan.
                    self.lax_child();
                }
                Err(why) => self.type_uncovered(id, &label, why),
            }
            return id;
        }
        if ct.target_namespace == self.xs {
            self.type_uncovered(id, &label, "a complex type in the XML Schema namespace");
            return id;
        }
        if ct.is_abstract {
            // cvc-type.2: no element is valid with it as its governing type.
            self.plan.types[id as usize].content = Content::Abstract;
            return id;
        }
        if self.has_assertions(ck) {
            self.type_uncovered(id, &label, "assertions");
            return id;
        }
        let (a0, a1, required) = match self.attribute_uses(ck, id) {
            Ok(uses) => uses,
            Err(why) => {
                self.type_uncovered(id, &label, &format!("attribute uses: {why}"));
                return id;
            }
        };
        let awild = match self.attribute_wildcard(ck, a0, a1) {
            Ok(w) => w,
            Err(why) => {
                self.type_uncovered(id, &label, why);
                return id;
            }
        };
        {
            let t = &mut self.plan.types[id as usize];
            t.attr_start = a0;
            t.attr_end = a1;
            t.required = required;
            t.awild = awild;
        }
        match determine_content_type(set, ct) {
            ContentType::Empty => self.plan.types[id as usize].content = Content::Empty,
            ContentType::TextOnly => {
                // Simple content: the check of its value (for a type with
                // simple content, a chain of checks: `simple_content_check`).
                let check = self.check(tk);
                let t = &mut self.plan.types[id as usize];
                t.content = Content::Simple;
                t.check = check;
            }
            // Mixed content: the same DFA over the element children, any
            // character content between them (§3.4.4.2 clause 1.4).
            variety @ (ContentType::ElementOnly | ContentType::Mixed) => {
                match self.content_model(ck) {
                    Ok(start) => {
                        let t = &mut self.plan.types[id as usize];
                        t.content = if variety == ContentType::Mixed {
                            Content::Mixed
                        } else {
                            Content::ElementOnly
                        };
                        t.start = start;
                        let n = self.plan.states.len() as u32;
                        self.type_states.insert(id, (start, n));
                    }
                    Err(why) => self.type_uncovered(id, &label, &why),
                }
            }
        }
        id
    }

    /// `xs:anyType` as the plan's `Lax` content: its content model must be
    /// one `lax` wildcard of every namespace, its content mixed, and its
    /// attribute wildcard `lax` over every namespace, as the runtime has
    /// them; returns the attribute wildcard.
    fn any_type(&mut self) -> Result<u32, &'static str> {
        let set = self.set;
        let ck = set.any_type_key();
        let lax_any = |nc: &NamespaceConstraint, pc: ProcessContents, not: bool| {
            matches!(nc, NamespaceConstraint::Any) && pc == ProcessContents::Lax && !not
        };
        let model_ok = match self.validator.content_models.models.get(&ck) {
            Some(CompiledContentModel::Nfa { nfa, .. }) => {
                let mut wild = false;
                let mut other = false;
                for st in &nfa.states {
                    match &st.term {
                        Some(NfaTerm::Wildcard {
                            namespace_constraint,
                            process_contents,
                            not_qnames,
                        }) => {
                            wild = true;
                            other |= !lax_any(
                                namespace_constraint,
                                *process_contents,
                                !not_qnames.is_empty(),
                            );
                        }
                        Some(NfaTerm::Element { .. }) => other = true,
                        None => {}
                    }
                }
                wild && !other
            }
            _ => false,
        };
        if !model_ok
            || determine_content_type(set, &set.arenas.complex_types[ck]) != ContentType::Mixed
        {
            return Err("xs:anyType as the runtime prepares it is not one lax wildcard");
        }
        match crate::schema::derivation::compute_runtime_attribute_wildcard(set, ck) {
            Some(w)
                if w.process_contents == crate::parser::frames::ProcessContents::Lax
                    && w.not_qname.is_empty()
                    && matches!(w.namespace, crate::schema::derivation::CanonicalNs::Any) => {}
            _ => return Err("xs:anyType's attribute wildcard as the runtime has it is not lax"),
        }
        self.lax_globals = true;
        self.global_attrs_needed = true;
        let start = self.plan.wild_ns.len() as u32;
        self.plan.attr_wilds.push(AttrWild {
            process: PROCESS_LAX,
            negated: true,
            ns_start: start,
            ns_end: start,
        });
        Ok(self.plan.attr_wilds.len() as u32 - 1)
    }

    /// The type's attribute wildcard, as the runtime computes it for an
    /// attribute no use names (`compute_runtime_attribute_wildcard`):
    /// `NONE` without one. Such an attribute reaches the wildcard only if
    /// the runtime's per-name lookup finds no use for it either, so every
    /// name the type's derivation chain mentions and the walk (`uses`) left
    /// out must be one the lookup does not find.
    fn attribute_wildcard(
        &mut self,
        ck: ComplexTypeKey,
        a0: u32,
        a1: u32,
    ) -> Result<u32, &'static str> {
        use crate::schema::derivation::{compute_runtime_attribute_wildcard, CanonicalNs};
        let set = self.set;
        let Some(w) = compute_runtime_attribute_wildcard(set, ck) else {
            return Ok(NONE);
        };
        if !w.not_qname.is_empty() {
            return Err("an attribute wildcard with notQName");
        }
        let used: HashSet<u32> = self.plan.attrs[a0 as usize..a1 as usize]
            .iter()
            .map(|u| u.name)
            .collect();
        let any_type = set.any_type_key();
        let mut cur = Some(ck);
        for _ in 0..100 {
            let Some(k) = cur.filter(|&k| k != any_type) else {
                break;
            };
            let ct = &set.arenas.complex_types[k];
            let mut names: Vec<(Option<NameId>, NameId)> = Vec::new();
            for (i, attr_use) in ct.attributes.iter().enumerate() {
                let resolved = ct.resolved_attributes.get(i);
                let (name, ns) =
                    set.resolve_attr_use_name_ns(attr_use, resolved, ct.target_namespace);
                names.push((ns, name));
            }
            for ga in set.collect_group_attributes(ct) {
                names.push((ga.namespace, ga.name));
            }
            for (ns, local) in names {
                if self
                    .name_ids
                    .get(&(ns, local))
                    .is_some_and(|id| used.contains(id))
                {
                    continue;
                }
                let top = &set.arenas.complex_types[ck];
                if matches!(
                    set.find_attribute_in_type(top, local, ns),
                    AttributeLookup::Found(..)
                ) {
                    return Err("an attribute the per-name lookup finds and the walk does not");
                }
                // XSD 1.1, Element Locally Valid (Complex Type) clause 5: an
                // attribute the wildcard takes with a global declaration
                // whose type is not validly substitutable for the type a
                // base declares for the name is invalid (the runtime's
                // `check_attribute_locally_declared_type`). The tables take
                // a global by its name alone: such a type is not covered.
                if !set.is_xsd10()
                    && w.process_contents != crate::parser::frames::ProcessContents::Skip
                {
                    let any_simple = TypeKey::Simple(set.builtin_types().any_simple_type);
                    let governing = set
                        .lookup_attribute(ns, local)
                        .map(|g| set.arenas.attributes[g].resolved_type.unwrap_or(any_simple));
                    let declared = set.attribute_locally_declared_type(ck, local, ns);
                    if let (Some(g), Some(l)) = (governing, declared) {
                        if !set.is_type_derived_from(g, l, DerivationSet::empty()) {
                            return Err("an attribute the wildcard takes against a base's type");
                        }
                    }
                }
            }
            cur = match ct.resolved_base_type {
                Some(TypeKey::Complex(b)) if b != k => Some(b),
                _ => None,
            };
        }
        let (negated, list): (bool, Vec<Option<NameId>>) = match &w.namespace {
            CanonicalNs::Any => (true, Vec::new()),
            CanonicalNs::Enum(set) => (false, set.iter().copied().collect()),
            CanonicalNs::Not(set) => (true, set.iter().copied().collect()),
        };
        // Interned in the order of their URIs: the tables do not depend on a
        // hash set's order.
        let mut list: Vec<(String, Option<NameId>)> = list
            .into_iter()
            .map(|ns| (ns.map(|n| self.name(n).to_string()).unwrap_or_default(), ns))
            .collect();
        list.sort_by(|a, b| (a.1.is_some(), &a.0).cmp(&(b.1.is_some(), &b.0)));
        let mut ids: Vec<u32> = list.into_iter().map(|(_, ns)| self.intern_ns(ns)).collect();
        ids.sort_unstable();
        ids.dedup();
        let process = {
            use crate::parser::frames::ProcessContents as P;
            match w.process_contents {
                P::Skip => PROCESS_SKIP,
                P::Lax => PROCESS_LAX,
                P::Strict => PROCESS_STRICT,
            }
        };
        if process != PROCESS_SKIP {
            self.global_attrs_needed = true;
        }
        let ns_start = self.plan.wild_ns.len() as u32;
        self.plan.wild_ns.extend(ids);
        self.plan.attr_wilds.push(AttrWild {
            process,
            negated,
            ns_start,
            ns_end: self.plan.wild_ns.len() as u32,
        });
        Ok(self.plan.attr_wilds.len() as u32 - 1)
    }

    /// Whether the type or a base type has `xs:assert` (XSD 1.1).
    fn has_assertions(&self, ck: ComplexTypeKey) -> bool {
        let set = self.set;
        let mut cur = Some(ck);
        for _ in 0..100 {
            let Some(k) = cur else { return false };
            let ct = &set.arenas.complex_types[k];
            #[cfg(feature = "xsd11")]
            if !ct.assertions.is_empty() {
                return true;
            }
            if let crate::parser::frames::ComplexContentResult::Simple(sc) = &ct.content {
                if !sc.assertions.is_empty() {
                    return true;
                }
            }
            cur = match ct.resolved_base_type {
                Some(TypeKey::Complex(b)) if b != k && b != set.any_type_key() => Some(b),
                _ => None,
            };
        }
        true
    }

    /// The type's attribute uses, through the runtime's walk: (start, end,
    /// required bits), or why they are not covered.
    fn attribute_uses(
        &mut self,
        ck: ComplexTypeKey,
        type_id: u32,
    ) -> Result<(u32, u32, u64), &'static str> {
        let set = self.set;
        let mut uses = Vec::new();
        set.for_each_attribute_use(ck, |u| {
            uses.push((
                u.namespace,
                u.name,
                u.use_kind,
                u.type_key,
                u.value.map(str::to_string),
                u.fixed,
            ));
        });
        if uses.len() > 64 {
            return Err("over 64");
        }
        let mut out = Vec::with_capacity(uses.len());
        let mut required = 0u64;
        let ct = &set.arenas.complex_types[ck];
        for (bit, (ns, local, use_kind, ty, value, fixed)) in uses.into_iter().enumerate() {
            // The walk drives required and defaulted attributes; a present
            // attribute is validated against the per-name lookup, which
            // differs from the walk in one XSD 1.0 corner (a prohibited use
            // with a fixed value). Take the use only where both agree on its
            // type and fixed value.
            let walk_fixed = if fixed { value.as_deref() } else { None };
            match set.find_attribute_in_type(ct, local, ns) {
                AttributeLookup::Found(_, found_ty, found_fixed, _, _)
                    if found_ty == ty && found_fixed.as_deref() == walk_fixed => {}
                _ => return Err("a use the per-name lookup does not confirm"),
            }
            if ns.is_some_and(|n| self.name(n) == XSI_NAMESPACE) {
                // The interpreter reads `xsi:` attributes as the built-in
                // declarations.
                return Err("an attribute use in the schema-instance namespace");
            }
            let name = self.intern_name(ns, local);
            let (check, tk) = match ty {
                Some(tk @ TypeKey::Simple(_)) => (self.check(tk), Some(tk)),
                // A declaration without a type has `xs:anySimpleType`
                // (Structures §3.2.2.1); the runtime validates no value
                // against it and compares a `fixed` value as written.
                None => (self.untyped_check(), None),
                Some(TypeKey::Complex(_)) => return Err("an attribute without a simple type"),
            };
            if let Some(v) = &value {
                // An absent attribute with a value constraint is still there
                // for the runtime: its value is validated, and an ID, IDREF,
                // ENTITY or QName value counts at document level. So the
                // constraint must be a value the plan could check itself and
                // that its type accepts.
                let c = self.plan.checks[check as usize];
                if c.kind == CheckKind::Uncovered
                    || c.flags & (CHECK_ID | CHECK_QNAME) != 0
                    || tk.is_some_and(|tk| {
                        crate::validation::simple::validate_schema_literal(v, tk, set, None)
                            .is_err()
                    })
                {
                    return Err("a value constraint the plan cannot count or check");
                }
                self.valued_attrs.insert((type_id, name));
            }
            if use_kind == AttributeUseKind::Required {
                required |= 1 << bit;
            }
            let fixed = match (fixed, value) {
                (true, Some(v)) => self.literal(&v),
                _ => NONE,
            };
            out.push(AttrUse {
                name,
                check,
                bit: bit as u8,
                fixed,
            });
        }
        // XSD 1.0 allows one ID attribute per element instance, and the
        // runtime counts them (ct-props-correct.5).
        let ids = out
            .iter()
            .filter(|u| self.plan.checks[u.check as usize].flags & CHECK_ID != 0)
            .count();
        if ids > 1 && self.version == XsdVersion::V1_0 {
            return Err("two ID attributes (XSD 1.0)");
        }
        let start = self.plan.attrs.len() as u32;
        self.plan.attrs.extend(out);
        Ok((start, self.plan.attrs.len() as u32, required))
    }

    /// Determinize the type's content model with the crate's reference
    /// content-model state as the oracle. Returns the start state.
    fn content_model(&mut self, ck: ComplexTypeKey) -> Result<u32, String> {
        let set = self.set;
        let ct = &set.arenas.complex_types[ck];
        let model = match self.validator.content_models.models.get(&ck) {
            Some(m) => m,
            None => return Err("no prepared content model".into()),
        };
        let nfa = match model {
            CompiledContentModel::Nfa { nfa, .. } => nfa.clone(),
            CompiledContentModel::NfaWithOpenContent { .. } => return Err("open content".into()),
            CompiledContentModel::AllGroup(_) => return Err("xs:all".into()),
        };
        let subst = self.validator.subst_groups.as_ref();
        let tns = ct.target_namespace;

        // The alphabet: every element term's name. A name several terms carry
        // must lead to one child plan, whichever term the runtime matches.
        let mut symbols: Vec<(Option<NameId>, NameId)> = Vec::new();
        let mut decls: HashMap<(Option<NameId>, NameId), Vec<ElementKey>> = HashMap::new();
        // The namespaces the model's wildcards tell apart: no namespace, the
        // target namespace, every namespace a wildcard lists; every other
        // one is "any other namespace".
        let mut classes: Vec<Option<NameId>> = vec![None, tns];
        let mut wild = false;
        let mut extra: Vec<(Option<NameId>, NameId)> = Vec::new();
        for st in &nfa.states {
            match &st.term {
                Some(NfaTerm::Element {
                    name,
                    namespace,
                    element_key,
                    resolved_type,
                }) => {
                    let term = crate::validation::content::ElementMatchInfo {
                        element_key: *element_key,
                        resolved_type: *resolved_type,
                        process_contents: None,
                    };
                    let Some(decl) =
                        set.governing_element_declaration(*name, *namespace, Some(term), false)
                    else {
                        return Err("an element term with no declaration".into());
                    };
                    let entry = decls.entry((*namespace, *name)).or_default();
                    if entry.is_empty() {
                        symbols.push((*namespace, *name));
                    }
                    if !entry.contains(&decl) {
                        entry.push(decl);
                    }
                    // A substitution group's head: the runtime's content
                    // model takes every name of the group's substitutable
                    // members at the head's term (Structures §3.3.6.3:
                    // neither abstract nor blocked by the head's or its
                    // type's {disallowed substitutions}, the map's rule), and
                    // the member's own (global) declaration governs it:
                    // they join the alphabet, in an order of their own.
                    if let Some(names) = subst.and_then(|m| m.get(&decl)) {
                        let mut members: Vec<(String, String, Option<NameId>, NameId)> = names
                            .iter()
                            .filter(|&&(n, ns)| (ns, n) != (*namespace, *name))
                            .map(|&(n, ns)| {
                                let uri = ns.map(|u| self.name(u).to_string()).unwrap_or_default();
                                (uri, self.name(n).to_string(), ns, n)
                            })
                            .collect();
                        members.sort_by(|a, b| {
                            (a.2.is_some(), &a.0, &a.1).cmp(&(b.2.is_some(), &b.0, &b.1))
                        });
                        let member_term = crate::validation::content::ElementMatchInfo {
                            element_key: None,
                            resolved_type: None,
                            process_contents: None,
                        };
                        for (_, _, mns, mname) in members {
                            let Some(mdecl) = set.governing_element_declaration(
                                mname,
                                mns,
                                Some(member_term),
                                false,
                            ) else {
                                return Err(
                                    "a substitution group member with no declaration".into()
                                );
                            };
                            let entry = decls.entry((mns, mname)).or_default();
                            if entry.is_empty() {
                                symbols.push((mns, mname));
                            }
                            if !entry.contains(&mdecl) {
                                entry.push(mdecl);
                            }
                        }
                    }
                }
                Some(NfaTerm::Wildcard {
                    namespace_constraint,
                    process_contents,
                    not_qnames,
                }) => {
                    wild = true;
                    match namespace_constraint {
                        NamespaceConstraint::List(l) | NamespaceConstraint::Not(l) => {
                            classes.extend(l.iter().copied());
                        }
                        NamespaceConstraint::Any
                        | NamespaceConstraint::Other
                        | NamespaceConstraint::TargetNamespace
                        | NamespaceConstraint::Local => {}
                    }
                    // The names a wildcard excludes are told apart by name.
                    extra.extend(not_qnames.iter().copied());
                    match process_contents {
                        ProcessContents::Skip => {}
                        ProcessContents::Lax => self.lax_globals = true,
                        ProcessContents::Strict => {
                            self.strict_wilds.push((namespace_constraint.clone(), tns))
                        }
                    }
                }
                None => {}
            }
        }
        // XSD 1.1 checks a child a wildcard takes against a local
        // declaration of its name in the parent's type (§3.4.4.2 clause 5,
        // dynamic EDC): such names are told apart by name. (A build without
        // `xsd11` applies neither rule, in the tables as in the runtime.)
        #[cfg(feature = "xsd11")]
        if wild && self.version == XsdVersion::V1_1 {
            let groups = self.binding_groups();
            let names: LocalTypes = crate::schema::edc::collect_local_bindings(set, groups, ck)
                .into_iter()
                .map(|(name, binding)| {
                    let ty = match binding {
                        crate::schema::edc::DefaultBinding::Element { resolved_type, .. } => {
                            resolved_type
                        }
                        _ => None,
                    };
                    (name, ty)
                })
                .collect();
            let mut local: Vec<(String, String, Option<NameId>, NameId)> = names
                .keys()
                .map(|&(ns, n)| {
                    let uri = ns.map(|u| self.name(u).to_string()).unwrap_or_default();
                    (uri, self.name(n).to_string(), ns, n)
                })
                .collect();
            local.sort_by(|a, b| (a.2.is_some(), &a.0, &a.1).cmp(&(b.2.is_some(), &b.0, &b.1)));
            extra.extend(local.into_iter().map(|(_, _, ns, n)| (ns, n)));
            self.local_names.insert(ck, names);
        }
        let element_symbols = symbols.len();
        // The names a wildcard excludes come in the order the set lists them
        // (`##defined`: as its documents were read). Ordered by namespace
        // name and local name, as the classes and the substitution members
        // are, the tables are the same however the documents were read: a
        // generated module's fallback set reads them in an order of its own.
        let mut extra: Vec<(String, String, Option<NameId>, NameId)> = extra
            .into_iter()
            .map(|(ns, n)| {
                let uri = ns.map(|u| self.name(u).to_string()).unwrap_or_default();
                (uri, self.name(n).to_string(), ns, n)
            })
            .collect();
        extra.sort_by(|a, b| (a.2.is_some(), &a.0, &a.1).cmp(&(b.2.is_some(), &b.0, &b.1)));
        for (_, _, ns, n) in extra {
            if !symbols.contains(&(ns, n)) {
                symbols.push((ns, n));
            }
        }
        let mut class_ids: Vec<(Option<NameId>, u32)> = Vec::new();
        if wild {
            let mut named: Vec<(String, Option<NameId>)> = classes
                .into_iter()
                .map(|ns| (ns.map(|n| self.name(n).to_string()).unwrap_or_default(), ns))
                .collect();
            named.sort_by(|a, b| (a.1.is_some(), &a.0).cmp(&(b.1.is_some(), &b.0)));
            named.dedup_by(|a, b| a.1 == b.1);
            for (_, ns) in named {
                let id = self.intern_ns(ns);
                class_ids.push((ns, id));
            }
            let (_, other) = self.probe();
            class_ids.push((Some(other), UNKNOWN_NS));
        }
        let mut sym_child = Vec::with_capacity(symbols.len());
        let mut sym_name = Vec::with_capacity(symbols.len());
        for (si, &(ns, local)) in symbols.iter().enumerate() {
            sym_name.push(self.intern_name(ns, local));
            if si >= element_symbols {
                sym_child.push(NONE);
                continue;
            }
            let keys = decls[&(ns, local)].clone();
            let plans: Vec<u32> = keys.iter().map(|&k| self.child_plan(k)).collect();
            let first = plans[0];
            // A plan still being built is a placeholder, equal to nothing
            // yet: with several declarations for one name, every plan must
            // be finished to be compared.
            if plans.len() > 1 && plans.iter().any(|p| self.building.contains(p)) {
                return Err("one name, declarations that differ (one still being built)".into());
            }
            if plans[1..].iter().any(|&p| !self.same_child(first, p)) {
                return Err("one name, declarations that differ".into());
            }
            sym_child.push(first);
        }

        let initial = ContentValidatorState::from_compiled(model);
        let mut keys: HashMap<String, u32> = HashMap::new();
        keys.insert(state_key(&initial)?, 0);
        let mut frontiers = vec![initial];
        // Per state: (symbol, next state or NONE, child or NONE), and the
        // wildcard entries (namespace id, next, process).
        let mut rows: Vec<Vec<(usize, u32, u32)>> = Vec::new();
        let mut wild_rows: Vec<Vec<Wild>> = Vec::new();
        let mut accept = Vec::new();
        let mut i = 0;
        while i < frontiers.len() {
            if frontiers.len() > DFA_STATE_LIMIT {
                return Err(format!("DFA over {DFA_STATE_LIMIT} states"));
            }
            accept.push(frontiers[i].is_complete());
            let mut row = Vec::new();
            for (si, &(ns, local)) in symbols.iter().enumerate() {
                let mut next = frontiers[i].clone();
                match next.try_advance_element(local, ns, tns, self.version, subst) {
                    Ok(Some(info)) => {
                        let child = match info.process_contents {
                            None => {
                                let decl =
                                    set.governing_element_declaration(local, ns, Some(info), false);
                                if si >= element_symbols
                                    || decl.is_none_or(|d| !decls[&(ns, local)].contains(&d))
                                {
                                    return Err("a match the alphabet does not explain".into());
                                }
                                sym_child[si]
                            }
                            Some(pc) => self.wildcard_child(ck, ns, local, info, pc),
                        };
                        let id = Self::frontier(&mut keys, &mut frontiers, next)?;
                        row.push((si, id, child));
                    }
                    Ok(None) => row.push((si, NONE, NONE)),
                    Err(e) => return Err(format!("content-model limit: {e}")),
                }
            }
            // A child of any other name: by its namespace class.
            let mut wild_row = Vec::new();
            if wild {
                let (probe, _) = self.probe();
                for &(ns, id) in &class_ids {
                    let mut next = frontiers[i].clone();
                    match next.try_advance_element(probe, ns, tns, self.version, subst) {
                        Ok(Some(info)) => {
                            let Some(pc) = info.process_contents else {
                                return Err("a match the alphabet does not explain".into());
                            };
                            // The child plans the interpreter gives a name
                            // the entry takes (a global's comes from
                            // `complete_globals`).
                            match pc {
                                ProcessContents::Skip => {
                                    self.skip_child();
                                }
                                ProcessContents::Lax => {
                                    self.lax_child();
                                }
                                ProcessContents::Strict => {}
                            }
                            let next = Self::frontier(&mut keys, &mut frontiers, next)?;
                            wild_row.push(Wild {
                                state: NONE,
                                ns: id,
                                next,
                                process: process_of(pc),
                            });
                        }
                        Ok(None) => wild_row.push(Wild {
                            state: NONE,
                            ns: id,
                            next: NONE,
                            process: PROCESS_NONE,
                        }),
                        Err(e) => return Err(format!("content-model limit: {e}")),
                    }
                }
                if wild_row.iter().all(|w| w.process == PROCESS_NONE) {
                    wild_row.clear();
                }
            }
            // A name with no transition is refused: by the entry of its
            // namespace when that takes no name, else by a transition of its
            // own (a refusal), so that it never reaches the entry. The
            // interpreter finds the entry of a namespace no class names under
            // `UNKNOWN_NS`, the probe's (the last class).
            row.retain(|&(si, _, child)| {
                child != NONE
                    || !wild_row.is_empty() && {
                        let ns = symbols[si].0;
                        let k = class_ids
                            .iter()
                            .position(|&(c, _)| c == ns)
                            .unwrap_or(class_ids.len() - 1);
                        wild_row.get(k).is_some_and(|w| w.process != PROCESS_NONE)
                    }
            });
            rows.push(row);
            wild_rows.push(wild_row);
            i += 1;
        }
        let base = self.plan.states.len() as u32;
        for (i, ((row, wild_row), acc)) in rows.into_iter().zip(wild_rows).zip(accept).enumerate() {
            let t_start = self.plan.transitions.len() as u32;
            for (si, next, child) in row {
                self.plan.transitions.push(Transition {
                    name: sym_name[si],
                    next: if child == NONE { NONE } else { base + next },
                    child,
                });
            }
            for w in wild_row {
                self.plan.wilds.push(Wild {
                    state: base + i as u32,
                    next: if w.next == NONE { NONE } else { base + w.next },
                    ..w
                });
            }
            self.plan.states.push(StatePlan {
                t_start,
                t_end: self.plan.transitions.len() as u32,
                accept: acc,
            });
        }
        Ok(base)
    }

    /// Whether DFA state `s` has wildcard entries.
    fn has_wilds(&self, s: u32) -> bool {
        let i = self.plan.wilds.partition_point(|w| w.state < s);
        self.plan.wilds.get(i).is_some_and(|w| w.state == s)
    }

    /// The id of the DFA state `next`, added to the frontier when new.
    fn frontier(
        keys: &mut HashMap<String, u32>,
        frontiers: &mut Vec<ContentValidatorState>,
        next: ContentValidatorState,
    ) -> Result<u32, String> {
        let key = state_key(&next)?;
        Ok(match keys.get(&key) {
            Some(&id) => id,
            None => {
                let id = frontiers.len() as u32;
                keys.insert(key, id);
                frontiers.push(next);
                id
            }
        })
    }

    /// XSD 1.1: the substitution groups the local bindings of a content
    /// model read — with their abstract members, as the runtime's bindings
    /// (`PreparedContentModels::binding_substitution_groups`); content-model
    /// matching reads the validator's map without them.
    #[cfg(feature = "xsd11")]
    fn binding_groups(&self) -> Option<&'a crate::compiler::SubstitutionGroupMap> {
        self.validator
            .content_models
            .binding_substitution_groups(self.set)
    }

    /// The child plan of a child named (`ns`, `local`) that a wildcard of
    /// the type `ck` took with `pc` (`NONE`: the runtime refuses it), as the
    /// runtime decides it: `skip`, not assessed; otherwise its global
    /// declaration (`governing_element_declaration`), checked in XSD 1.1
    /// against a local declaration of its name (dynamic EDC), and without
    /// one `xs:anyType` for `lax`, a refusal for `strict` — but in XSD 1.1
    /// not where the type declares the name locally (below).
    fn wildcard_child(
        &mut self,
        ck: ComplexTypeKey,
        ns: Option<NameId>,
        local: NameId,
        info: crate::validation::content::ElementMatchInfo,
        pc: ProcessContents,
    ) -> u32 {
        let set = self.set;
        if pc == ProcessContents::Skip {
            return self.skip_child();
        }
        let decl = set.governing_element_declaration(local, ns, Some(info), false);
        // XSD 1.1: without a governing declaration, the governing type of
        // such an element is its ·locally declared type· (Structures
        // §3.3.4.6, governing type definition, clauses 6 and 7), and the
        // element is strictly assessed against it, as the dynamic validator
        // does (`locally_declared_type`). A declaration whose type the
        // binding does not carry is not covered.
        #[cfg(feature = "xsd11")]
        if decl.is_none() {
            if let Some(&local_type) = self.local_names.get(&ck).and_then(|m| m.get(&(ns, local))) {
                return match local_type {
                    Some(t) => self.local_typed_child(t),
                    None => self.local_type_child(),
                };
            }
        }
        match decl {
            Some(decl) => {
                #[cfg(not(feature = "xsd11"))]
                let _ = ck;
                #[cfg(feature = "xsd11")]
                if self.version == XsdVersion::V1_1 {
                    let outcome = crate::schema::edc::check_dynamic_edc(
                        set,
                        self.binding_groups(),
                        ck,
                        (ns, local),
                        set.declared_element_type(decl),
                        Some(decl),
                    );
                    match outcome {
                        crate::schema::edc::EdcOutcome::Mismatch { .. } => return NONE,
                        crate::schema::edc::EdcOutcome::Subsumes => {
                            // An `xsi:type` there must also be validly
                            // substitutable for the local declaration's
                            // type (§3.4.4.2 clause 5): not covered.
                            let c = self.child_plan(decl);
                            return self.no_xsi_child(c);
                        }
                        crate::schema::edc::EdcOutcome::NoLocalBinding => {}
                    }
                }
                self.child_plan(decl)
            }
            None if pc == ProcessContents::Lax => self.lax_child(),
            None => NONE,
        }
    }

    /// Whether two child plans are the same in everything the interpreter
    /// reads.
    fn same_child(&self, a: u32, b: u32) -> bool {
        let (x, y) = (
            self.plan.children[a as usize],
            self.plan.children[b as usize],
        );
        let lit = |v: u32| (v != NONE).then(|| self.plan.literals[v as usize]);
        let bytes = |s: Option<Span>| s.map(|s| self.plan.as_ref().span(s).to_vec());
        let uniq = |u: u32| (u != NONE).then(|| self.plan.uniques[u as usize].attr);
        a == b
            || (x.ty == y.ty
                && x.flags == y.flags
                && bytes(lit(x.value)) == bytes(lit(y.value))
                && uniq(x.unique) == uniq(y.unique)
                && x.xsi == y.xsi)
    }

    // -----------------------------------------------------------------------
    // Value checks.
    // -----------------------------------------------------------------------

    fn push_check(&mut self, c: CheckPlan) -> u32 {
        self.plan.checks.push(c);
        self.plan.checks.len() as u32 - 1
    }

    fn delegate(&mut self, tk: TypeKey) -> u32 {
        self.plan.delegates.push(tk);
        self.plan.delegates.len() as u32 - 1
    }

    fn simple_check(kind: CheckKind, delegate: u32) -> CheckPlan {
        CheckPlan {
            kind,
            lex: Lex::String,
            ws: Ws::Preserve,
            flags: 0,
            min_len: 0,
            max_len: NONE,
            enum_start: NONE,
            enum_end: NONE,
            pat_start: 0,
            pat_end: 0,
            bounds: NONE,
            next: NONE,
            delegate,
        }
    }

    fn check(&mut self, tk: TypeKey) -> u32 {
        if let Some(&c) = self.check_memo.get(&tk) {
            return c;
        }
        let delegate = self.delegate(tk);
        let plan = match tk {
            TypeKey::Complex(ck) => self.simple_content_check(ck, delegate),
            TypeKey::Simple(sk) => self.simple_type_check(sk, None, delegate),
        };
        let id = self.push_check(plan);
        if !matches!(
            plan.kind,
            CheckKind::Value | CheckKind::Any | CheckKind::List | CheckKind::Union
        ) {
            let label = self.type_label(tk);
            let why = self.value_reason(tk, plan.kind);
            self.uncovered(format!("value type {label}: {:?} ({why})", plan.kind));
            self.report.check_reasons.push((id, why));
        }
        // A value of the string family or `xs:anyURI` is its normalized
        // literal: a narrow `xs:unique` may compare such values as bytes.
        if plan.kind == CheckKind::Value && plan.lex == Lex::String && plan.next == NONE {
            self.literal_valued.insert(id);
        }
        self.check_memo.insert(tk, id);
        id
    }

    /// The check of an attribute declared without a type: every value, as
    /// written (one check for all of them).
    fn untyped_check(&mut self) -> u32 {
        if let Some(c) = self.untyped_check {
            return c;
        }
        let c = self.push_check(Self::simple_check(CheckKind::Any, NONE));
        self.untyped_check = Some(c);
        c
    }

    /// The value check of a complex type with simple content, as the
    /// dynamic path validates such content (`validate_simple_type` on the
    /// complex type): along the derivation chain each restriction's own
    /// `whiteSpace` normalizes the value first, the content's simple type
    /// validates it, and then the facets each restriction declares are
    /// checked on that value, read by the simple type's built-in datatype.
    /// The facets of a restriction are not those of a simple type: their
    /// patterns are compiled when they are matched, as XSD 1.1 patterns.
    ///
    /// All of it becomes a chain of checks of the one value: the simple
    /// type's check, then one per restriction with facets, each normalizing
    /// with the strongest white space that applies to it (normalizations
    /// compose to the strongest of them). A content type whose values are
    /// IDs, references, QNames or notations — or a list or union, which may
    /// hold them — is not covered, nor a chain without a simple type.
    fn simple_content_check(&mut self, ck: ComplexTypeKey, delegate: u32) -> CheckPlan {
        use crate::parser::frames::{ComplexContentResult, DerivationMethod};
        let set = self.set;
        let mut cur = TypeKey::Complex(ck);
        let mut outer_ws = Ws::Preserve;
        let mut layers: Vec<ComplexTypeKey> = Vec::new();
        let mut value_type = None;
        for _ in 0..100 {
            match cur {
                TypeKey::Simple(sk) => {
                    value_type = Some(sk);
                    break;
                }
                TypeKey::Complex(k) => {
                    let Some(ct) = set.arenas.complex_types.get(k) else {
                        break;
                    };
                    if k == set.any_type_key() {
                        break;
                    }
                    let ComplexContentResult::Simple(sc) = &ct.content else {
                        break;
                    };
                    if sc.derivation == DerivationMethod::Restriction {
                        if let Some(w) = &sc.facets.whitespace {
                            outer_ws = strongest(outer_ws, ws_of(w.value));
                        }
                        if !sc.facets.is_empty() {
                            layers.push(k);
                        }
                    }
                    match ct.resolved_simple_content_type.or(ct.resolved_base_type) {
                        Some(next) if next != cur => cur = next,
                        _ => break,
                    }
                }
            }
        }
        let Some(sk) = value_type else {
            return Self::simple_check(CheckKind::Uncovered, delegate);
        };
        let mut head = self.simple_type_check(sk, Some(outer_ws), delegate);
        if matches!(head.kind, CheckKind::List | CheckKind::Union) {
            // A list's or a union's own check, with no restriction of simple
            // content on top: those facets would read the list or union
            // value, which a chain of checks does not carry.
            return if layers.is_empty() {
                head
            } else {
                Self::simple_check(CheckKind::Delegate, delegate)
            };
        }
        if head.kind != CheckKind::Value && head.kind != CheckKind::Any {
            // Uncovered stays uncovered (IDs, references, QNames, lists,
            // unions); anything else the delegating tier decides on the
            // whole content.
            return head;
        }
        if head.flags & (CHECK_ID | CHECK_QNAME) != 0 {
            return Self::simple_check(CheckKind::Uncovered, delegate);
        }
        let Some(code) = crate::validation::simple::resolve_type_code(sk, set) else {
            return Self::simple_check(CheckKind::Uncovered, delegate);
        };
        // The value the restrictions' facets see: normalized by the simple
        // type's white space after the restrictions' own.
        let inner_ws = strongest(outer_ws, head.ws);
        let mut next = NONE;
        for &k in layers.iter().rev() {
            let ComplexContentResult::Simple(sc) = &set.arenas.complex_types[k].content else {
                return Self::simple_check(CheckKind::Uncovered, delegate);
            };
            let facets = sc.facets.clone();
            let ws = match &facets.whitespace {
                Some(w) => strongest(inner_ws, ws_of(w.value)),
                None => strongest(inner_ws, default_ws(code)),
            };
            let mut layer = self.value_check(code, &facets, ws, self.version, false, delegate);
            match layer.kind {
                CheckKind::Value | CheckKind::Any => {}
                _ => return Self::simple_check(CheckKind::Delegate, delegate),
            }
            layer.next = next;
            next = self.push_check(layer);
        }
        if head.kind == CheckKind::Any && next != NONE {
            head.kind = CheckKind::Value;
        }
        head.next = next;
        head
    }

    /// The value check of a simple type: its effective facets and white
    /// space (`ws_floor`: a white space at least as strong is applied
    /// first, for simple content), as `validate_atomic_type` reads them.
    fn simple_type_check(
        &mut self,
        sk: SimpleTypeKey,
        ws_floor: Option<Ws>,
        delegate: u32,
    ) -> CheckPlan {
        let set = self.set;
        if set
            .arenas
            .simple_types
            .get(sk)
            .is_some_and(|d| d.variety == SimpleTypeVariety::List)
        {
            return self.list_check(sk, delegate);
        }
        if set
            .arenas
            .simple_types
            .get(sk)
            .is_some_and(|d| d.variety == SimpleTypeVariety::Union)
        {
            return self.union_check(sk, delegate);
        }
        let Some(builtin) = self.builtin_of(sk) else {
            return Self::simple_check(CheckKind::Uncovered, delegate);
        };
        if matches!(
            builtin.as_str(),
            "IDREF" | "IDREFS" | "ENTITY" | "ENTITIES" | "NOTATION"
        ) {
            return Self::simple_check(CheckKind::Uncovered, delegate);
        }
        let Some(code) = crate::validation::simple::resolve_type_code(sk, set) else {
            return Self::simple_check(CheckKind::Delegate, delegate);
        };
        // The same families by the built-in type code the value is read
        // with: a schema document may name its own types in the XML Schema
        // namespace, so the name of the nearest ancestor there is not enough.
        if matches!(
            code,
            XmlTypeCode::IdRef
                | XmlTypeCode::IdRefs
                | XmlTypeCode::Entity
                | XmlTypeCode::Entities
                | XmlTypeCode::Notation
                | XmlTypeCode::NmTokens
        ) {
            return Self::simple_check(CheckKind::Uncovered, delegate);
        }
        let facets = set.effective_facets(sk);
        if code == XmlTypeCode::QName {
            // Datatypes §3.3.18: the lexical form, and its prefix bound
            // where the value occurs (`CHECK_QNAME`, the interpreter). Of the
            // facets only `pattern` reads the lexical form: an enumeration
            // compares expanded names, and the delegating tier would read
            // the value without the bindings in scope. Not covered with any
            // other facet.
            let mut rest = (*facets).clone();
            rest.patterns.clear();
            rest.whitespace = None;
            if !rest.is_empty() {
                return Self::simple_check(CheckKind::Uncovered, delegate);
            }
            let c = self.value_check(code, &facets, Ws::Collapse, self.version, false, delegate);
            return if c.kind == CheckKind::Value {
                c
            } else {
                Self::simple_check(CheckKind::Uncovered, delegate)
            };
        }
        if matches!(
            code,
            XmlTypeCode::AnySimpleType | XmlTypeCode::AnyAtomicType
        ) {
            // No datatype: every value, as written.
            return if facets.is_empty() {
                Self::simple_check(CheckKind::Any, delegate)
            } else {
                Self::simple_check(CheckKind::Delegate, delegate)
            };
        }
        let ws = ws_of(crate::validation::simple::atomic_whitespace(sk, set));
        let ws = match ws_floor {
            Some(w) => strongest(w, ws),
            None => ws,
        };
        let id = code == XmlTypeCode::Id;
        self.value_check(code, &facets, ws, self.version, id, delegate)
    }

    /// The check of a list type's value, as `validate_list_type` validates
    /// it (Datatypes §4.3.6, §4.3.1–§4.3.3): the value collapsed, its number
    /// of items against `length`, `minLength` and `maxLength`, the collapsed
    /// value against the enumeration (a literal equal to it, as written) and
    /// the patterns, and every item against the item type's check. A list
    /// whose items the plan does not check itself (IDs, references, QNames,
    /// unions) is not covered, nor `xs:IDREFS` and `xs:ENTITIES`; one whose
    /// facets or items only the delegating tier checks goes to it whole.
    fn list_check(&mut self, sk: SimpleTypeKey, delegate: u32) -> CheckPlan {
        let set = self.set;
        let uncovered = Self::simple_check(CheckKind::Uncovered, delegate);
        let Some(d) = set.arenas.simple_types.get(sk) else {
            return uncovered;
        };
        if matches!(
            crate::validation::simple::resolve_type_code(sk, set),
            Some(XmlTypeCode::IdRefs | XmlTypeCode::Entities)
        ) {
            return uncovered;
        }
        let Some(item_tk @ TypeKey::Simple(_)) = d.resolved_item_type else {
            return uncovered;
        };
        let item = self.check(item_tk);
        let ic = self.plan.checks[item as usize];
        match ic.kind {
            CheckKind::Value | CheckKind::Any
                if ic.flags & (CHECK_ID | CHECK_QNAME) == 0 && ic.next == NONE => {}
            // A union of atomic types (Datatypes §2.4.1.2: its basic members
            // are atomic), no list among them.
            CheckKind::Union if !self.union_has_list(&ic) => {}
            CheckKind::Delegate => return Self::simple_check(CheckKind::Delegate, delegate),
            _ => return uncovered,
        }
        let facets = set.effective_facets(sk);
        // The length facets count items; the rest read the collapsed value
        // as a string's facets do.
        let mut min = 0u64;
        let mut max = u64::MAX;
        if let Some(l) = &facets.length {
            min = min.max(l.value);
            max = max.min(l.value);
        }
        if let Some(l) = &facets.min_length {
            min = min.max(l.value);
        }
        if let Some(l) = &facets.max_length {
            max = max.min(l.value);
        }
        if min > u64::from(u32::MAX - 1) || (max != u64::MAX && max >= u64::from(NONE)) {
            return Self::simple_check(CheckKind::Delegate, delegate);
        }
        let mut rest = (*facets).clone();
        rest.length = None;
        rest.min_length = None;
        rest.max_length = None;
        let mut c = self.value_check(
            XmlTypeCode::String,
            &rest,
            Ws::Collapse,
            self.version,
            false,
            delegate,
        );
        match c.kind {
            CheckKind::Value | CheckKind::Any => {}
            _ => return c,
        }
        c.kind = CheckKind::List;
        c.min_len = min as u32;
        c.max_len = if max == u64::MAX { NONE } else { max as u32 };
        c.next = item;
        c
    }

    /// The check of a union type's value, as `validate_union_type` validates
    /// it (Datatypes §2.4.1.3): the member types are tried in order, the
    /// first that takes the value decides, and the union's own facets are
    /// checked on that member's value (`check_union_facets`). Its patterns
    /// read the lexical value with that member's white space (Datatypes
    /// §4.3.6); without an enumeration or an assertion on the union, a value
    /// is therefore valid when some member takes it and the value matches the
    /// patterns as that member normalizes it (`unions::check_union`: as each
    /// member up to the one taken normalizes it). A member the plan does not check (an `xs:ID`, whose value
    /// would count at document level; a reference, a QName, a NOTATION)
    /// leaves the union uncovered, since the first member that takes a value
    /// decides what it is. A member only the delegating tier checks decides
    /// nothing; a member union with no patterns stands for its members.
    fn union_check(&mut self, sk: SimpleTypeKey, delegate: u32) -> CheckPlan {
        let set = self.set;
        let uncovered = Self::simple_check(CheckKind::Uncovered, delegate);
        let to_delegate = Self::simple_check(CheckKind::Delegate, delegate);
        let Some(d) = set.arenas.simple_types.get(sk) else {
            return uncovered;
        };
        if d.resolved_member_types.is_empty() {
            return uncovered;
        }
        // Each check once, at its first place: the members are tried in
        // order and the first that takes a value decides, so a check met
        // again later can never be the first to take it (nor change how the
        // members before the one taken normalize a value for the union's
        // patterns). Without this, a union of unions copies every entry of
        // each inner one: `Ui = union(Ui-1, Ui-1)` doubles at each level.
        let mut members: Vec<u32> = Vec::new();
        let mut listed: HashSet<u32> = HashSet::new();
        let mut push = |members: &mut Vec<u32>, id: u32| {
            if listed.insert(id) {
                members.push(id);
            }
        };
        let mut decided = false;
        for &m in &d.resolved_member_types {
            if !matches!(m, TypeKey::Simple(_)) {
                return uncovered;
            }
            let id = self.check(m);
            let mc = self.plan.checks[id as usize];
            match mc.kind {
                CheckKind::Value | CheckKind::Any
                    if mc.flags & (CHECK_ID | CHECK_QNAME) == 0 && mc.next == NONE =>
                {
                    decided = true;
                    push(&mut members, id);
                }
                CheckKind::List => {
                    decided = true;
                    push(&mut members, id);
                }
                CheckKind::Union if mc.pat_start == mc.pat_end => {
                    decided = true;
                    for &inner in &self.plan.members[mc.min_len as usize..mc.max_len as usize] {
                        push(&mut members, inner);
                    }
                }
                CheckKind::Union | CheckKind::Delegate => push(&mut members, id),
                _ => return uncovered,
            }
        }
        if !decided {
            return to_delegate;
        }
        // The union's own facets: patterns only. An enumeration compares
        // values of the member that took the value.
        let facets = set.effective_facets(sk);
        let mut own = crate::types::facets::FacetSet {
            patterns: facets.patterns.clone(),
            ..Default::default()
        };
        let mut rest = (*facets).clone();
        rest.patterns.clear();
        if !rest.is_empty() {
            return to_delegate;
        }
        own.patterns.retain(|s| !s.is_empty());
        let mut c = self.value_check(
            XmlTypeCode::String,
            &own,
            Ws::Collapse,
            self.version,
            false,
            delegate,
        );
        match c.kind {
            CheckKind::Value | CheckKind::Any => {}
            _ => return c,
        }
        // Even where a member takes every value, the check stays a union's:
        // an `Any` check says that the value is the literal (an `xs:unique`
        // compares such values as bytes), and a union's value is the value
        // of the member that takes the literal first.
        let start = self.plan.members.len() as u32;
        self.plan.members.extend(members);
        c.kind = CheckKind::Union;
        c.min_len = start;
        c.max_len = self.plan.members.len() as u32;
        c.next = NONE;
        c
    }

    /// Whether one of the union check `c`'s members is a list.
    fn union_has_list(&self, c: &CheckPlan) -> bool {
        self.plan.members[c.min_len as usize..c.max_len as usize]
            .iter()
            .any(|&m| self.plan.checks[m as usize].kind == CheckKind::List)
    }

    /// A `Value` check of a value of the built-in datatype `code` against
    /// `facets`, normalized with `ws`, patterns read as patterns of
    /// `pattern_version`. Any facet the check cannot carry exactly leaves it
    /// to the delegating tier.
    fn value_check(
        &mut self,
        code: XmlTypeCode,
        facets: &FacetSet,
        ws: Ws,
        pattern_version: XsdVersion,
        id: bool,
        delegate: u32,
    ) -> CheckPlan {
        use XmlTypeCode as C;
        // What the plan cannot check itself goes to the delegating tier,
        // except an `xs:ID` value: the runtime counts it at document level
        // (also as an absent attribute's default), which a delegated check
        // does not see, so such a type is uncovered.
        let fallback = Self::simple_check(
            if id {
                CheckKind::Uncovered
            } else {
                CheckKind::Delegate
            },
            delegate,
        );
        let (lex, mut flags) = match code {
            C::String | C::NormalizedString | C::Token | C::AnyUri => (Lex::String, 0),
            C::Name => (Lex::Name, 0),
            C::NCName => (Lex::NCName, 0),
            C::Id => (Lex::NCName, 0),
            C::NmToken => (Lex::NmToken, 0),
            C::Language => (Lex::Language, 0),
            C::Integer
            | C::Long
            | C::Int
            | C::Short
            | C::Byte
            | C::NonNegativeInteger
            | C::PositiveInteger
            | C::NonPositiveInteger
            | C::NegativeInteger
            | C::UnsignedLong
            | C::UnsignedInt
            | C::UnsignedShort
            | C::UnsignedByte => (Lex::Integer, 0),
            C::Decimal => (Lex::Decimal, 0),
            C::Boolean => (Lex::Boolean, CHECK_RAW_PATTERNS),
            C::Float => (Lex::Float, CHECK_RAW_PATTERNS),
            C::Double => (Lex::Double, CHECK_RAW_PATTERNS),
            C::DateTime => (Lex::DateTime, CHECK_RAW_PATTERNS),
            C::DateTimeStamp => (Lex::DateTime, CHECK_RAW_PATTERNS | CHECK_TZ_REQUIRED),
            C::Date => (Lex::Date, CHECK_RAW_PATTERNS),
            C::Time => (Lex::Time, CHECK_RAW_PATTERNS),
            C::GYearMonth => (Lex::GYearMonth, CHECK_RAW_PATTERNS),
            C::GYear => (Lex::GYear, CHECK_RAW_PATTERNS),
            C::GMonthDay => (Lex::GMonthDay, CHECK_RAW_PATTERNS),
            C::GDay => (Lex::GDay, CHECK_RAW_PATTERNS),
            C::GMonth => (Lex::GMonth, CHECK_RAW_PATTERNS),
            C::Duration => (Lex::Duration, CHECK_RAW_PATTERNS),
            C::YearMonthDuration => (Lex::YearMonthDuration, CHECK_RAW_PATTERNS),
            C::DayTimeDuration => (Lex::DayTimeDuration, CHECK_RAW_PATTERNS),
            C::HexBinary => (Lex::HexBinary, 0),
            C::Base64Binary => (Lex::Base64Binary, 0),
            C::QName => (Lex::QName, CHECK_QNAME),
            _ => return fallback,
        };
        if id {
            flags |= CHECK_ID;
        }
        if self.version == XsdVersion::V1_0 {
            flags |= CHECK_XSD10;
        }
        // XSD 1.1 assertions bind `$value`; the plan has no XPath.
        if !facets.assertions.is_empty() {
            return fallback;
        }
        let stringlike = matches!(
            lex,
            Lex::String | Lex::Name | Lex::NCName | Lex::NmToken | Lex::Language
        );
        let binary = matches!(lex, Lex::HexBinary | Lex::Base64Binary);
        let numeric = matches!(lex, Lex::Integer | Lex::Decimal);
        let timed = matches!(lex, Lex::DateTime | Lex::Date | Lex::Time);
        let has_length =
            facets.length.is_some() || facets.min_length.is_some() || facets.max_length.is_some();
        let has_range = facets.min_inclusive.is_some()
            || facets.max_inclusive.is_some()
            || facets.min_exclusive.is_some()
            || facets.max_exclusive.is_some();
        let has_digits = facets.total_digits.is_some() || facets.fraction_digits.is_some();
        if (has_length && !(stringlike || binary))
            || (has_range && !(numeric || timed))
            || (has_digits && !numeric)
        {
            return fallback;
        }
        if let Some(tz) = &facets.explicit_timezone {
            use crate::types::facets::ExplicitTimezone as E;
            let dated = timed
                || matches!(
                    lex,
                    Lex::GYearMonth | Lex::GYear | Lex::GMonthDay | Lex::GDay | Lex::GMonth
                );
            if !dated {
                return fallback;
            }
            match tz.value {
                E::Required => flags |= CHECK_TZ_REQUIRED,
                E::Prohibited => flags |= CHECK_TZ_PROHIBITED,
                E::Optional => {}
            }
        }

        // Lengths.
        let mut min = 0u64;
        let mut max = u64::MAX;
        if let Some(l) = &facets.length {
            min = min.max(l.value);
            max = max.min(l.value);
        }
        if let Some(l) = &facets.min_length {
            min = min.max(l.value);
        }
        if let Some(l) = &facets.max_length {
            max = max.min(l.value);
        }
        if min > u64::from(u32::MAX - 1) || (max != u64::MAX && max >= u64::from(NONE)) {
            return fallback;
        }
        let max_len = if max >= u64::from(NONE) {
            NONE
        } else {
            max as u32
        };

        // Range and digit facets.
        let mut bounds = NONE;
        if numeric || has_range {
            let Some(b) = self.bounds(code, lex, facets) else {
                return fallback;
            };
            self.plan.bounds.push(b);
            bounds = self.plan.bounds.len() as u32 - 1;
        }

        // Enumeration: the literals as written, sorted.
        let (enum_start, enum_end) = match &facets.enumeration {
            Some(e) => {
                let mut values: Vec<&String> = e.values.iter().collect();
                values.sort();
                let lits: Vec<u32> = values.into_iter().map(|v| self.literal(v)).collect();
                let start = self.plan.enum_literals.len() as u32;
                self.plan.enum_literals.extend(lits);
                (start, self.plan.enum_literals.len() as u32)
            }
            None => (NONE, NONE),
        };

        // Patterns.
        let steps: Vec<Vec<String>> = facets
            .patterns
            .iter()
            .filter(|s| !s.is_empty())
            .map(|s| s.iter().map(|p| p.value.clone()).collect())
            .collect();
        let built: Vec<PatternStep> = steps
            .into_iter()
            .map(|s| self.pattern_step(s, pattern_version))
            .collect();
        let pat_start = self.plan.pattern_steps.len() as u32;
        self.plan.pattern_steps.extend(built);
        let pat_end = self.plan.pattern_steps.len() as u32;

        let plain = lex == Lex::String
            && ws == Ws::Preserve
            && min == 0
            && max_len == NONE
            && enum_start == NONE
            && pat_start == pat_end
            && !id;
        CheckPlan {
            kind: if plain {
                CheckKind::Any
            } else {
                CheckKind::Value
            },
            lex,
            ws,
            flags,
            min_len: min as u32,
            max_len,
            enum_start,
            enum_end,
            pat_start,
            pat_end,
            bounds,
            next: NONE,
            delegate,
        }
    }

    /// The range and digit facets of a check, with the built-in range of an
    /// integer type; `None` when one of them is a literal the plan does not
    /// read exactly, or when dates disagree on having a time zone.
    fn bounds(&mut self, code: XmlTypeCode, lex: Lex, facets: &FacetSet) -> Option<Bounds> {
        use crate::types::facets::normalize_whitespace;
        use XmlTypeCode as C;
        let (int_lo, int_hi) = match code {
            C::Long => (i128::from(i64::MIN), i128::from(i64::MAX)),
            C::Int => (i128::from(i32::MIN), i128::from(i32::MAX)),
            C::Short => (i128::from(i16::MIN), i128::from(i16::MAX)),
            C::Byte => (i128::from(i8::MIN), i128::from(i8::MAX)),
            C::NonNegativeInteger => (0, i128::MAX),
            C::PositiveInteger => (1, i128::MAX),
            C::NonPositiveInteger => (i128::MIN, 0),
            C::NegativeInteger => (i128::MIN, -1),
            C::UnsignedLong => (0, i128::from(u64::MAX)),
            C::UnsignedInt => (0, i128::from(u32::MAX)),
            C::UnsignedShort => (0, i128::from(u16::MAX)),
            C::UnsignedByte => (0, i128::from(u8::MAX)),
            _ => (i128::MIN, i128::MAX),
        };
        let mut zoned: Option<bool> = None;
        let mut bound = |literal: Option<&String>, this: &mut Self| -> Option<Bound> {
            let Some(literal) = literal else {
                return Some(Bound::NONE);
            };
            let lit = normalize_whitespace(literal, crate::types::facets::WhitespaceMode::Collapse);
            match lex {
                Lex::Integer | Lex::Decimal => {
                    if !crate::types::validators::is_valid_xsd_decimal_lexical(&lit) {
                        return None;
                    }
                    let (mant, scale, _, _) = super::values::read_decimal(&lit)?;
                    Some(Bound {
                        set: true,
                        mant,
                        scale,
                        frac: Span { start: 0, len: 0 },
                    })
                }
                Lex::DateTime | Lex::Date | Lex::Time => {
                    let (whole, frac, tz) = super::values::read_moment(&lit, lex)?;
                    if *zoned.get_or_insert(tz) != tz {
                        return None;
                    }
                    let frac = this.push_bytes(frac.as_bytes());
                    Some(Bound {
                        set: true,
                        mant: whole,
                        scale: 0,
                        frac,
                    })
                }
                _ => None,
            }
        };
        let min_incl = bound(facets.min_inclusive.as_ref().map(|f| &f.value), self)?;
        let min_excl = bound(facets.min_exclusive.as_ref().map(|f| &f.value), self)?;
        let max_incl = bound(facets.max_inclusive.as_ref().map(|f| &f.value), self)?;
        let max_excl = bound(facets.max_exclusive.as_ref().map(|f| &f.value), self)?;
        Some(Bounds {
            min_incl,
            min_excl,
            max_incl,
            max_excl,
            int_lo,
            int_hi,
            total_digits: facets.total_digits.as_ref().map_or(NONE, |f| f.value),
            fraction_digits: facets.fraction_digits.as_ref().map_or(NONE, |f| f.value),
            zoned: zoned.unwrap_or(false),
        })
    }

    /// Why a value check is not the plan's own: the kind of value that keeps
    /// it out, for the report.
    fn value_reason(&self, tk: TypeKey, kind: CheckKind) -> String {
        let set = self.set;
        // The simple type at the end of a simple-content chain, as
        // `simple_content_check` walks it.
        let mut cur = tk;
        let mut sk = None;
        for _ in 0..100 {
            match cur {
                TypeKey::Simple(k) => {
                    sk = Some(k);
                    break;
                }
                TypeKey::Complex(k) => {
                    let Some(ct) = set.arenas.complex_types.get(k) else {
                        break;
                    };
                    match ct.resolved_simple_content_type.or(ct.resolved_base_type) {
                        Some(next) if next != cur => cur = next,
                        _ => break,
                    }
                }
            }
        }
        let Some(sk) = sk else {
            return "simple content without a simple type".into();
        };
        if let Some(d) = set.arenas.simple_types.get(sk) {
            match d.variety {
                SimpleTypeVariety::List => {
                    let Some(item @ TypeKey::Simple(_)) = d.resolved_item_type else {
                        return "list".into();
                    };
                    let item_checked = self
                        .check_memo
                        .get(&item)
                        .and_then(|&c| self.plan.checks.get(c as usize))
                        .is_some_and(|c| {
                            matches!(c.kind, CheckKind::Value | CheckKind::Any | CheckKind::Union)
                                && c.flags & (CHECK_ID | CHECK_QNAME) == 0
                        });
                    // The item type keeps the list out, or else the list's
                    // own facets, or a restriction of simple content over it.
                    return if !item_checked {
                        format!("list of {}", self.value_reason(item, kind))
                    } else if !set.effective_facets(sk).assertions.is_empty() {
                        "assertion facet".into()
                    } else if matches!(tk, TypeKey::Complex(_)) {
                        "a restriction of list content".into()
                    } else {
                        "a facet or datatype the plan does not check".into()
                    };
                }
                SimpleTypeVariety::Union => {
                    // The first member the plan does not check, or else the
                    // union's own facets, or a restriction of simple content
                    // over it.
                    let mut decided = false;
                    for &m in &d.resolved_member_types {
                        let mc = self
                            .check_memo
                            .get(&m)
                            .and_then(|&c| self.plan.checks.get(c as usize));
                        match mc {
                            Some(c)
                                if c.flags & (CHECK_ID | CHECK_QNAME) == 0
                                    && c.kind != CheckKind::Uncovered =>
                            {
                                decided |= c.kind != CheckKind::Delegate;
                            }
                            Some(c) => return format!("union of {}", self.value_reason(m, c.kind)),
                            None => return "union".into(),
                        }
                    }
                    let facets = set.effective_facets(sk);
                    return if !decided {
                        "union of values the plan does not check".into()
                    } else if facets.enumeration.is_some() {
                        "union with an enumeration".into()
                    } else if !facets.assertions.is_empty() {
                        "assertion facet".into()
                    } else if matches!(tk, TypeKey::Complex(_)) {
                        "a restriction of union content".into()
                    } else {
                        "a facet or datatype the plan does not check".into()
                    };
                }
                _ => {}
            }
        }
        if let Some(code) = crate::validation::simple::resolve_type_code(sk, set) {
            use XmlTypeCode as C;
            let family = match code {
                C::IdRef | C::IdRefs => Some("IDREF"),
                C::Entity | C::Entities => Some("ENTITY"),
                C::Notation => Some("NOTATION"),
                C::QName => Some("QName"),
                C::NmTokens => Some("list"),
                C::Id => Some("ID"),
                _ => None,
            };
            if let Some(f) = family {
                return f.into();
            }
            if !set.effective_facets(sk).assertions.is_empty() {
                return "assertion facet".into();
            }
        }
        match kind {
            CheckKind::Delegate => "a facet or datatype the plan does not check".into(),
            _ => "other".into(),
        }
    }

    /// The built-in datatype a simple type is derived from (its nearest
    /// ancestor in the XML Schema namespace), with every step atomic.
    fn builtin_of(&self, sk: SimpleTypeKey) -> Option<String> {
        let set = self.set;
        let mut cur = sk;
        for _ in 0..100 {
            let d = set.arenas.simple_types.get(cur)?;
            if !matches!(d.variety, SimpleTypeVariety::Atomic) {
                return None;
            }
            if d.target_namespace == self.xs && d.name.is_some() {
                return d.name.map(|n| self.name(n).to_string());
            }
            match d.resolved_base_type {
                Some(TypeKey::Simple(b)) if b != cur => cur = b,
                _ => return None,
            }
        }
        None
    }

    fn pattern_step(&mut self, patterns: Vec<String>, version: XsdVersion) -> PatternStep {
        let key = (patterns, version);
        if let Some(&s) = self.step_memo.get(&key) {
            return s;
        }
        let patterns = key.0;
        let refs: Vec<&str> = patterns.iter().map(String::as_str).collect();
        let mut refused = None;
        let alphabet = match step_alphabet(&refs, version) {
            Ok(a) => self.intern_alphabet(&a),
            Err(e) => {
                refused = Some(format!("{e:?}"));
                self.intern_alphabet(&ComposedAlphabet {
                    ascii_lo: 0,
                    ascii_hi: 0,
                    non_ascii: false,
                    excluded: Vec::new(),
                })
            }
        };
        let table = if refused.is_some() {
            NONE
        } else if self.set.regex_compatibility() != RegexCompat::Strict {
            refused = Some("lenient regex mode".into());
            NONE
        } else {
            match build_table(&refs, version) {
                Ok(t) => {
                    let classes = self.push_bytes(&t.classes).start;
                    let accept: Vec<u8> = t.accept.iter().map(|&a| u8::from(a)).collect();
                    let accept = self.push_bytes(&accept).start;
                    let trans = self.plan.pattern_trans.len() as u32;
                    self.plan.pattern_trans.extend_from_slice(&t.trans);
                    self.plan.patterns.push(PatternTable {
                        classes,
                        stride: t.stride as u32,
                        trans,
                        states: t.accept.len() as u32,
                        start: t.start,
                        accept,
                    });
                    self.report.patterns_built += 1;
                    self.plan.patterns.len() as u32 - 1
                }
                Err(e) => {
                    refused = Some(e);
                    NONE
                }
            }
        };
        if let Some(why) = refused {
            self.report
                .patterns_refused
                .push(format!("{patterns:?}: {why}"));
        }
        let step = PatternStep { table, alphabet };
        self.step_memo.insert((patterns, version), step);
        step
    }

    fn intern_alphabet(&mut self, a: &ComposedAlphabet) -> u32 {
        let key = (a.ascii_lo, a.ascii_hi, a.non_ascii, a.excluded.clone());
        if let Some(&id) = self.alphabet_memo.get(&key) {
            return id;
        }
        let excl_start = self.plan.excluded.len() as u32;
        self.plan.excluded.extend_from_slice(&a.excluded);
        self.plan.alphabets.push(Alphabet {
            ascii_lo: a.ascii_lo,
            ascii_hi: a.ascii_hi,
            non_ascii: a.non_ascii,
            excl_start,
            excl_end: self.plan.excluded.len() as u32,
        });
        let id = self.plan.alphabets.len() as u32 - 1;
        self.alphabet_memo.insert(key, id);
        id
    }
}

/// The `PROCESS_*` of a wildcard's process contents.
/// The types an `xsi:type` can name in `set` ([`XsiNames`]).
fn xsi_names(set: &SchemaSet) -> XsiNames {
    let builtin = set.builtin_types();
    let any_type = TypeKey::Complex(set.any_type_key());
    let mut found: Vec<(String, String, Option<NameId>, NameId)> = Vec::new();
    for (ns, table) in &set.namespaces {
        for &local in table.types.keys() {
            found.push((String::new(), String::new(), *ns, local));
        }
    }
    let xs = set.name_table.get(XS_NAMESPACE);
    for (_, d) in set.arenas.simple_types.iter() {
        if let (Some(name), true) = (d.name, d.target_namespace == xs) {
            found.push((String::new(), String::new(), xs, name));
        }
    }
    if let Some(any) = set.name_table.get("anyType") {
        found.push((String::new(), String::new(), xs, any));
    }
    for f in &mut found {
        f.0 =
            f.2.map(|n| set.name_table.resolve_ref(n).to_string())
                .unwrap_or_default();
        f.1 = set.name_table.resolve_ref(f.3).to_string();
    }
    // Only an NCName with no Unicode white space at either end: a name
    // stored otherwise (an uncollapsed `name=" T"`, a U+1680 at either end,
    // which is a name character) is not taken.
    found.retain(|f| crate::namespace::qname::is_ncname(&f.1) && f.1.trim() == f.1);
    found.sort_by(|a, b| (a.2.is_some(), &a.0, &a.1).cmp(&(b.2.is_some(), &b.0, &b.1)));
    found.dedup_by(|a, b| (a.2, a.3) == (b.2, b.3));
    let mut names = Vec::new();
    let mut below: HashMap<TypeKey, Vec<u32>> = HashMap::new();
    for (_, _, ns, local) in found {
        // As the runtime resolves the name (`lookup_xsi_type`, default
        // flags).
        let Some(t) = set
            .lookup_type(ns, local)
            .or_else(|| set.xsi_type_built_in(ns, local, false))
        else {
            continue;
        };
        let i = names.len() as u32;
        names.push((ns, local, t));
        // Its base chain, up to xs:anyType.
        let mut cur = Some(t);
        let mut seen = HashSet::new();
        while let Some(k) = cur {
            if !seen.insert(k) {
                break;
            }
            below.entry(k).or_default().push(i);
            cur = match k {
                TypeKey::Complex(c) => match set.arenas.complex_types.get(c) {
                    Some(ct) => ct.resolved_base_type,
                    None => None,
                }
                .or((k != any_type).then_some(any_type)),
                TypeKey::Simple(sk) => set
                    .arenas
                    .simple_types
                    .get(sk)
                    .and_then(|d| d.resolved_base_type)
                    .or_else(|| builtin.get_base_type(sk).map(TypeKey::Simple))
                    .or(Some(any_type)),
            };
        }
    }
    XsiNames { names, below }
}

fn process_of(pc: ProcessContents) -> u8 {
    match pc {
        ProcessContents::Skip => PROCESS_SKIP,
        ProcessContents::Lax => PROCESS_LAX,
        ProcessContents::Strict => PROCESS_STRICT,
    }
}

/// The stronger of two white-space normalizations: normalizing with one and
/// then the other is normalizing with the stronger.
fn strongest(a: Ws, b: Ws) -> Ws {
    match (a, b) {
        (Ws::Collapse, _) | (_, Ws::Collapse) => Ws::Collapse,
        (Ws::Replace, _) | (_, Ws::Replace) => Ws::Replace,
        _ => Ws::Preserve,
    }
}

/// The white space a built-in datatype's validator applies when no
/// `whiteSpace` facet says otherwise.
fn default_ws(code: XmlTypeCode) -> Ws {
    match crate::types::validators::VALIDATOR_REGISTRY.get_by_code(code) {
        Some(v) => ws_of(v.whitespace()),
        None => Ws::Preserve,
    }
}

fn ws_of(mode: WhitespaceMode) -> Ws {
    match mode {
        WhitespaceMode::Preserve => Ws::Preserve,
        WhitespaceMode::Replace => Ws::Replace,
        WhitespaceMode::Collapse => Ws::Collapse,
    }
}

/// A canonical key of a content-model state: equal keys, equal states. The
/// configurations of the counted forms are sets, so their entries are sorted
/// (their iteration order carries no meaning); every other field is kept.
fn state_key(state: &ContentValidatorState) -> Result<String, String> {
    use crate::compiler::ActiveStates;
    let ContentValidatorState::Nfa {
        active_states,
        open_content: None,
        ..
    } = state
    else {
        return Err("a content-model state other than a plain NFA".into());
    };
    let sorted = |mut v: Vec<String>| {
        v.sort();
        v
    };
    Ok(match active_states {
        ActiveStates::Simple(s) => format!("S{s:?}"),
        ActiveStates::Counted {
            configs,
            num_counters,
        } => format!(
            "C{num_counters}{:?}",
            sorted(configs.iter().map(|c| format!("{c:?}")).collect())
        ),
        ActiveStates::RangedSingle {
            state_ranges,
            counter_def,
        } => format!(
            "R{counter_def:?}{:?}",
            sorted(
                state_ranges
                    .iter()
                    .map(|(k, r)| format!("{k:?}:{r:?}"))
                    .collect()
            )
        ),
        ActiveStates::Hybrid {
            configs,
            ranged_counter_idx,
            num_counters,
        } => format!(
            "H{ranged_counter_idx},{num_counters}{:?}",
            sorted(
                configs
                    .iter()
                    .map(|(k, r)| format!("{k:?}:{r:?}"))
                    .collect()
            )
        ),
    })
}
