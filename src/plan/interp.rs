//! The interpreter: a loop over the crate's well-formedness reader and a
//! [`PlanRef`], answering [`Verdict::Valid`] only when the dynamic validator
//! would accept the document, and [`Verdict::Unknown`] otherwise.
//!
//! Every check of the shared well-formedness layer and the default parse
//! limits hold for an event before it reaches this loop (the reader is the
//! one the dynamic driver uses), so any reader error is `Unknown` and the
//! dynamic path reports it. Character data is joined as the dynamic driver
//! joins it (text, references); a comment, processing instruction or CDATA
//! section inside character content, a document type declaration, and an XML
//! declaration naming another version than 1.0 or another encoding than
//! UTF-8 answer `Unknown`.

use std::borrow::Cow;
use std::collections::HashSet;

use quick_xml::events::{BytesStart, BytesText, Event};
use quick_xml::XmlVersion;

use crate::xml::reader::{AttrKind, AttrSpan, SliceWfReader, WfBuffers};
use crate::xml::ParseLimits;
use crate::xml_entity::resolve_general_ref_in;

use super::model::*;
use super::unions::check_union;
use super::values::{check_list, check_value, is_xml_space, normalize};

const XSI_NAMESPACE: &[u8] = b"http://www.w3.org/2001/XMLSchema-instance";

/// The answer of `check`: a generated module's, or `Plan::check` (feature
/// `plan-build`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[must_use = "`Unknown` asks the dynamic validator"]
pub enum Verdict {
    /// The dynamic validator accepts the document (with default flags and
    /// parse limits): no error, and the root is valid.
    Valid,
    /// Ask the dynamic validator. This does not mean the document is
    /// invalid.
    Unknown(UnknownReason),
}

/// Where the tables stopped, not why a document would be invalid: counted
/// over a program's documents, it says what keeps them from the fast path.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum UnknownReason {
    /// The reader refused the input, or a limit was reached.
    Reader,
    /// A document type declaration, or an XML declaration with another
    /// version or encoding.
    Prolog,
    /// A construct the plan does not cover (a type, a declaration, a name,
    /// an `xsi:` or `xml:` attribute, a comment inside character content…).
    Construct,
    /// A value the plan's checks did not accept.
    Value,
    /// Structure: a child the content model does not take, content that
    /// does not end in an accepting state, a missing required attribute.
    Structure,
}

/// Where the tables stopped on something they do not cover, for a harness
/// that counts it (the shipped tier ignores it).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum Stop<'a> {
    /// The root's name is no global element of the plan.
    Root,
    /// A declaration the plan does not cover (its child plan).
    Child(u32),
    /// A type the plan does not cover (its type plan).
    Type(u32),
    /// An attribute its type plan has no use for: the type plan, the
    /// attribute's namespace id and local name.
    Attribute(u32, u32, &'a [u8]),
    /// An attribute in the schema-instance namespace (its local name) that
    /// the plan does not take there.
    Xsi(&'a [u8]),
    /// A name with the `xml` prefix.
    XmlPrefix,
    /// A value check the plan does not cover, or a value it did not accept
    /// (the check).
    Check(u32),
    /// A CDATA section inside an element.
    Cdata,
    /// A reference in content that is not simple.
    Reference,
    /// A comment or processing instruction inside character content.
    CommentInValue,
}

/// The value tier behind the plan's own checks.
///
/// The shipped tier ([`Shipped`]) has none: a value check the plan does not
/// cover, or a value its check does not accept, answers `Unknown`. The
/// harness's delegating tier (feature `plan-build`) asks the dynamic
/// validator's own function instead, so the differential also tests names,
/// content models and attributes where a value the plan leaves out occurs. A
/// plan without a `SchemaSet` has only the shipped tier.
pub trait ValueTier {
    /// Whether the delegating tier is on.
    fn delegating(&self) -> bool;
    /// Whether `value` is valid for the check's type (only asked when
    /// `delegating()`).
    fn value(&mut self, delegate: u32, value: &str) -> bool;
    /// The value check `check` is about to run (a harness counts them; the
    /// shipped tier does nothing).
    #[inline]
    fn note(&mut self, check: u32) {
        let _ = check;
    }
    /// Where the tables stopped (a harness counts it; the shipped tier does
    /// nothing).
    #[inline]
    fn stopped(&mut self, at: Stop<'_>) {
        let _ = at;
    }
}

/// The shipped value tier: nothing behind the plan.
#[derive(Clone, Copy, Debug, Default)]
pub struct Shipped;

impl ValueTier for Shipped {
    fn delegating(&self) -> bool {
        false
    }
    fn value(&mut self, _: u32, _: &str) -> bool {
        false
    }
}

/// One open element: what its children, its character content and its end
/// tag need of its child plan and type plan, read from the tables once, when
/// it starts.
#[derive(Clone, Copy, Debug)]
struct Frame {
    /// What the type allows as content.
    content: Content,
    /// The declaration's `CHILD_*` bits.
    flags: u8,
    /// The DFA state (element-only content).
    state: u32,
    /// The value check (simple content).
    check: u32,
    /// The declaration's `default` or `fixed` literal.
    value: u32,
    /// The declaration's narrow `xs:unique` (`NONE` without one).
    unique: u32,
    /// This element's instance of it.
    unique_inst: u32,
    scope_len: u32,
    scope_bytes: u32,
}

/// The character content of the innermost open element so far.
///
/// Most values arrive as one piece of the input (one text event that end-of-
/// line normalization leaves alone): that piece is kept as it is, borrowed.
/// Only a value of several pieces (text, a reference, text) is joined, in
/// [`Scratch::text`].
#[derive(Clone, Copy, Debug)]
enum Text<'a> {
    /// No character content yet.
    None,
    /// One piece, borrowed from the input, and whether it is known to have
    /// no byte up to #x20 (so that no `whiteSpace` changes it).
    One(&'a str, bool),
    /// Several pieces, joined in `Scratch::text`.
    Joined,
}

/// Whether `b` has a carriage return, and whether it has any byte up to #x20
/// (white space; the reader lets no other such byte through).
#[inline]
fn scan_text(b: &[u8]) -> (bool, bool) {
    let (mut cr, mut low) = (false, false);
    for &x in b {
        cr |= x == b'\r';
        low |= x <= b' ';
    }
    (cr, low)
}

impl<'a> Text<'a> {
    /// Append the text event `t`, as `BytesText::xml_content` gives it for
    /// `version`: with the line ends normalized.
    #[inline]
    fn push_text(&mut self, t: BytesText<'a>, version: XmlVersion, joined: &mut String) {
        let (cr, low) = scan_text(t.as_bytes());
        if cr || version == XmlVersion::Explicit1_1 {
            // A line end to normalize (XML 1.1 has more of them).
            self.push(t.xml_content(version), false, joined);
        } else {
            // XML 1.0 normalizes #xD only: without one, the text as written
            // is the content.
            self.push(t.into_inner(), !low, joined);
        }
    }

    /// Append a piece that lives as long as the input; `clean`: it is known
    /// to have no byte up to #x20.
    #[inline(always)]
    fn push(&mut self, piece: Cow<'a, str>, clean: bool, joined: &mut String) {
        match (*self, piece) {
            (Text::None, Cow::Borrowed(p)) => *self = Text::One(p, clean),
            (_, piece) => self.push_str(&piece, joined),
        }
    }

    /// Append a piece of any lifetime.
    fn push_str(&mut self, piece: &str, joined: &mut String) {
        match *self {
            Text::None => joined.clear(),
            Text::One(first, _) => {
                joined.clear();
                joined.push_str(first);
            }
            Text::Joined => {}
        }
        joined.push_str(piece);
        *self = Text::Joined;
    }
}

/// The buffers `check` works in (a generated module's, or `Plan::check`),
/// kept between calls: one per thread or task. A call starts from nothing
/// (a document leaves no state behind), so one scratch serves every plan and
/// module; only the buffers' capacity is kept, and the interpreter allocates
/// nothing once they have grown for a document of a shape it has seen (the
/// XML reader underneath still makes a few allocations per document).
/// `Send`: a task that moves to another thread takes its scratch along.
#[derive(Debug)]
pub struct Scratch {
    stack: Vec<Frame>,
    /// The joined character content of the innermost open element, when it
    /// came in several pieces ([`Text::Joined`]).
    text: String,
    /// (prefix start, prefix end, namespace id) in `scope_bytes`.
    scope: Vec<(u32, u32, u32)>,
    scope_bytes: Vec<u8>,
    hasher: ahash::RandomState,
    ids: HashSet<u64>,
    uniques: HashSet<(u32, u64)>,
    unique_counter: u32,
    norm: String,
    /// Whether the document has declared the schema-instance namespace
    /// (only then can an element have `xsi:type` or `xsi:nil`).
    xsi_bound: bool,
    /// The reader's buffers, lent to the reader of each document.
    reader: WfBuffers,
}

impl Default for Scratch {
    fn default() -> Self {
        Self::new()
    }
}

impl Scratch {
    /// Empty buffers, with a fresh hash key.
    pub fn new() -> Self {
        Scratch {
            stack: Vec::new(),
            text: String::new(),
            scope: Vec::new(),
            scope_bytes: Vec::new(),
            hasher: ahash::RandomState::new(),
            ids: HashSet::new(),
            uniques: HashSet::new(),
            unique_counter: 0,
            norm: String::new(),
            xsi_bound: false,
            reader: WfBuffers::default(),
        }
    }

    fn reset(&mut self) {
        self.stack.clear();
        self.text.clear();
        self.scope.clear();
        self.scope_bytes.clear();
        self.ids.clear();
        self.uniques.clear();
        self.unique_counter = 0;
        self.xsi_bound = false;
    }

    /// The namespace id of a prefix (the empty one: the default namespace).
    #[inline]
    fn resolve(&self, prefix: &[u8]) -> Option<u32> {
        if prefix.is_empty() && self.scope.is_empty() {
            // No declaration in scope: no namespace.
            return Some(0);
        }
        self.resolve_declared(prefix)
    }

    #[inline(never)]
    fn resolve_declared(&self, prefix: &[u8]) -> Option<u32> {
        if prefix == b"xml" {
            return None;
        }
        for &(a, b, ns) in self.scope.iter().rev() {
            if &self.scope_bytes[a as usize..b as usize] == prefix {
                return Some(ns);
            }
        }
        // The reader refuses an unbound prefix; unprefixed means no
        // namespace until a default is declared.
        prefix.is_empty().then_some(0)
    }
}

/// Runs the tables of `plan` over `input`, and nothing else: a generated
/// module's `check` is this call with the module's own tables. `Valid` holds
/// for the set the tables were built from, as the [module
/// documentation](crate::plan) says; any other answer is `Unknown`, with the reason
/// the tables stopped.
pub fn check(plan: PlanRef<'_>, input: &[u8], scratch: &mut Scratch) -> Verdict {
    check_with(plan, input, scratch, &mut Shipped)
}

/// [`check`] with a value tier behind the plan's own value checks (the
/// harness's).
pub fn check_with<T: ValueTier>(
    plan: PlanRef<'_>,
    input: &[u8],
    scratch: &mut Scratch,
    tier: &mut T,
) -> Verdict {
    scratch.reset();
    // The plan is twenty slices: every function below takes it by reference.
    match run(&plan, input, scratch, tier) {
        Ok(()) => Verdict::Valid,
        Err(reason) => Verdict::Unknown(reason),
    }
}

type Step = Result<(), UnknownReason>;

fn run<T: ValueTier>(plan: &PlanRef<'_>, input: &[u8], s: &mut Scratch, tier: &mut T) -> Step {
    let limits = ParseLimits::default();
    // The reader works in the scratch's buffers and hands them back,
    // whatever the outcome.
    let buffers = std::mem::take(&mut s.reader);
    let mut reader = SliceWfReader::from_slice_reusing(input, &limits, false, buffers);
    let outcome = events(plan, &mut reader, s, tier);
    s.reader = reader.into_buffers();
    outcome
}

/// The loop over the reader's events.
fn events<'a, T: ValueTier>(
    plan: &PlanRef<'_>,
    reader: &mut SliceWfReader<'a>,
    s: &mut Scratch,
    tier: &mut T,
) -> Step {
    let mut root_seen = false;
    // The character content of the innermost open element.
    let mut text = Text::None;
    loop {
        // The one place events come from.
        let event = reader.read_event().map_err(|_| UnknownReason::Reader)?;
        match event {
            Event::Decl(_) => {
                let d = reader.declaration().ok_or(UnknownReason::Reader)?;
                let utf8 = d.encoding.is_none_or(|e| e.eq_ignore_ascii_case("UTF-8"));
                if d.version != "1.0" || !utf8 {
                    return Err(UnknownReason::Prolog);
                }
            }
            Event::DocType(_) => return Err(UnknownReason::Prolog),
            Event::Start(ref e) => {
                start(plan, reader, e, s, tier, &mut root_seen)?;
                text = Text::None;
            }
            Event::Empty(ref e) => {
                start(plan, reader, e, s, tier, &mut root_seen)?;
                end(plan, s, tier, Text::None)?;
                text = Text::None;
            }
            Event::End(_) => {
                end(plan, s, tier, text)?;
                text = Text::None;
            }
            Event::Text(t) => {
                if s.stack.is_empty() {
                    continue; // white space outside the root
                }
                match top_content(s) {
                    Content::Simple => text.push_text(t, reader.quick_xml_version(), &mut s.text),
                    Content::ElementOnly
                        if t.as_bytes()
                            .iter()
                            .all(|&b| matches!(b, b' ' | b'\t' | b'\n' | b'\r')) => {}
                    // Any character content.
                    Content::Mixed | Content::Skip | Content::Lax => {}
                    _ => return Err(UnknownReason::Structure),
                }
            }
            Event::GeneralRef(ref g) => {
                if s.stack.is_empty() {
                    continue;
                }
                let content = top_content(s);
                if !matches!(
                    content,
                    Content::Simple | Content::Mixed | Content::Skip | Content::Lax
                ) {
                    tier.stopped(Stop::Reference);
                    return Err(UnknownReason::Construct);
                }
                let mut utf8 = [0u8; 4];
                let r = resolve_general_ref_in(g, &mut utf8).map_err(|_| UnknownReason::Reader)?;
                if content == Content::Simple {
                    text.push_str(r, &mut s.text);
                }
            }
            Event::CData(_) => {
                if !s.stack.is_empty()
                    && !matches!(
                        top_content(s),
                        Content::Mixed | Content::Skip | Content::Lax
                    )
                {
                    tier.stopped(Stop::Cdata);
                    return Err(UnknownReason::Construct);
                }
            }
            Event::Comment(_) | Event::PI(_) => {
                if !s.stack.is_empty() && top_content(s) == Content::Simple {
                    tier.stopped(Stop::CommentInValue);
                    return Err(UnknownReason::Construct);
                }
            }
            Event::Eof => {
                return if root_seen && s.stack.is_empty() {
                    Ok(())
                } else {
                    Err(UnknownReason::Structure)
                };
            }
        }
    }
}

/// What the innermost open element allows as content.
#[inline]
fn top_content(s: &Scratch) -> Content {
    s.stack.last().map_or(Content::Uncovered, |f| f.content)
}

/// Open an element. The common tag has no attribute and no namespace
/// declaration: what only the others need is out of line
/// ([`declare_namespaces`], [`attributes`], and [`root_child`] for the
/// document's first tag).
fn start<T: ValueTier>(
    plan: &PlanRef<'_>,
    reader: &SliceWfReader<'_>,
    e: &BytesStart<'_>,
    s: &mut Scratch,
    tier: &mut T,
    root_seen: &mut bool,
) -> Step {
    use UnknownReason::*;
    let tag: &str = e;
    let spans = reader.attributes();
    let scope_len = s.scope.len() as u32;
    let scope_bytes = s.scope_bytes.len() as u32;

    // 1. Namespace declarations.
    if reader.namespace_declarations() != 0 {
        declare_namespaces(plan, reader, tag, spans, s)?;
    }

    // 2. The element's name, split where the reader found its colon.
    let name = e.name().0.as_bytes();
    let (prefix, local) = match reader.name_colon() {
        Some(colon) => (
            name.get(..colon).ok_or(Reader)?,
            name.get(colon + 1..).ok_or(Reader)?,
        ),
        None => (&[][..], name),
    };
    let Some(ns) = s.resolve(prefix) else {
        tier.stopped(Stop::XmlPrefix);
        return Err(Construct);
    };

    // 3. Its child plan: a global element at the root, else the parent's
    //    transition, found by comparing the name with the transitions'.
    let mut parent_unique = None;
    let child_id = match s.stack.last_mut() {
        None => root_child(plan, ns, local, root_seen).inspect_err(|&r| {
            if r == Construct {
                tier.stopped(Stop::Root);
            }
        })?,
        Some(f) if f.content == Content::Skip => plan.skip_child,
        Some(f) if f.content == Content::Lax => {
            if ns == XSI_NS {
                return Err(Construct);
            }
            // xs:anyType's children: a lax wildcard's.
            match plan.global(ns, local) {
                NONE => plan.lax_child,
                c => c,
            }
        }
        Some(f) => {
            if !matches!(f.content, Content::ElementOnly | Content::Mixed) {
                return Err(Structure);
            }
            if f.unique != NONE {
                let u = plan.uniques.get(f.unique as usize).ok_or(Construct)?;
                parent_unique = Some((u.attr, f.unique_inst));
            }
            let st = plan.states.get(f.state as usize).ok_or(Construct)?;
            let ts = plan
                .transitions
                .get(st.t_start as usize..st.t_end as usize)
                .ok_or(Construct)?;
            // A few transitions: compare names; many: one hashed lookup.
            let mut found = None;
            if ts.len() <= 4 {
                for t in ts {
                    if plan.name_is(t.name, ns, local) {
                        found = Some(t);
                        break;
                    }
                }
            } else {
                let name = plan.lookup(ns, local);
                if name != NONE {
                    found = ts.iter().find(|t| t.name == name);
                }
            }
            match found {
                Some(t) if t.child != NONE => {
                    f.state = t.next;
                    t.child
                }
                Some(_) => return Err(Structure),
                None => {
                    let (next, child) = wild_child(plan, f.state, ns, local)?;
                    f.state = next;
                    child
                }
            }
        }
    };
    let Some(child) = plan.children.get(child_id as usize) else {
        // A root whose name is not that of a global element.
        tier.stopped(Stop::Root);
        return Err(Structure);
    };
    if child.flags & CHILD_UNCOVERED != 0 {
        tier.stopped(Stop::Child(child_id));
        return Err(Construct);
    }
    if spans.is_empty() {
        // The common tag: no attribute, so no `xsi:type` or `xsi:nil`. What
        // only a tag with attributes needs stays out of line, so that this
        // path costs what it did before the plan read `xsi:` attributes
        // (measured in executed instructions per document).
        return open(
            plan,
            reader,
            tag,
            &[],
            (child_id, child),
            (child.ty, false),
            parent_unique,
            (scope_len, scope_bytes),
            s,
            tier,
        );
    }
    open_attributed(
        plan,
        reader,
        tag,
        spans,
        (child_id, child),
        parent_unique,
        (scope_len, scope_bytes),
        s,
        tier,
    )
}

/// [`open`] for a tag with attributes: `xsi:type` and `xsi:nil` first (the
/// type they give governs the other attributes), when the document binds
/// the schema-instance namespace.
#[inline(never)]
#[allow(clippy::too_many_arguments)]
fn open_attributed<T: ValueTier>(
    plan: &PlanRef<'_>,
    reader: &SliceWfReader<'_>,
    tag: &str,
    spans: &[AttrSpan],
    (child_id, child): (u32, &ChildPlan),
    parent_unique: Option<(u32, u32)>,
    scope: (u32, u32),
    s: &mut Scratch,
    tier: &mut T,
) -> Step {
    let governing = if s.xsi_bound && child_id != plan.skip_child {
        instance_attributes(
            plan,
            reader,
            tag,
            spans,
            (child_id, child),
            parent_unique.is_some(),
            s,
            tier,
        )?
    } else {
        (child.ty, false)
    };
    open(
        plan,
        reader,
        tag,
        spans,
        (child_id, child),
        governing,
        parent_unique,
        scope,
        s,
        tier,
    )
}

/// The rest of [`start`]: the element of the child plan `child_id`,
/// governed by the type plan `ty_id` (and ·nilled· when `nilled`), checks
/// its attributes `spans` and is pushed.
#[inline(always)]
#[allow(clippy::too_many_arguments)]
fn open<T: ValueTier>(
    plan: &PlanRef<'_>,
    reader: &SliceWfReader<'_>,
    tag: &str,
    spans: &[AttrSpan],
    (child_id, child): (u32, &ChildPlan),
    (ty_id, nilled): (u32, bool),
    parent_unique: Option<(u32, u32)>,
    (scope_len, scope_bytes): (u32, u32),
    s: &mut Scratch,
    tier: &mut T,
) -> Step {
    use UnknownReason::*;
    let ty = plan.types.get(ty_id as usize).ok_or(Construct)?;
    match ty.content {
        Content::Uncovered => {
            tier.stopped(Stop::Type(ty_id));
            return Err(Construct);
        }
        // cvc-type.2.
        Content::Abstract => return Err(Structure),
        _ => {}
    }
    // A value constraint is checked on simple content only (the builder
    // leaves other declarations with one uncovered).
    if child.flags & (CHILD_DEFAULT | CHILD_FIXED) != 0 && ty.content != Content::Simple {
        tier.stopped(Stop::Child(child_id));
        return Err(Construct);
    }

    // 4. Attributes.
    let uses = plan
        .attrs
        .get(ty.attr_start as usize..ty.attr_end as usize)
        .ok_or(Construct)?;
    if spans.is_empty() {
        if ty.required != 0 {
            return Err(Structure);
        }
    } else if ty.content == Content::Skip {
        skipped_attributes(tag, spans, s, tier)?;
    } else {
        attributes(
            plan,
            reader,
            tag,
            spans,
            (ty_id, uses, ty.awild),
            ty.required,
            parent_unique,
            s,
            tier,
        )?;
    }
    if nilled {
        // A ·nilled· element: no character or element children
        // (cvc-elt.3.2.1), no value to check, nothing for its `xs:unique`.
        s.stack.push(Frame {
            content: Content::Empty,
            flags: 0,
            state: NONE,
            check: NONE,
            value: NONE,
            unique: NONE,
            unique_inst: 0,
            scope_len,
            scope_bytes,
        });
        return Ok(());
    }
    let unique_inst = if child.unique != NONE {
        s.unique_counter += 1;
        s.unique_counter
    } else {
        0
    };
    s.stack.push(Frame {
        content: ty.content,
        flags: child.flags,
        state: ty.start,
        check: ty.check,
        value: child.value,
        unique: child.unique,
        unique_inst,
        scope_len,
        scope_bytes,
    });
    Ok(())
}

/// `xsi:type` and `xsi:nil` on an element of the child plan `child_id`:
/// the type plan that governs it and whether it is ·nilled·, as the
/// runtime decides them (`resolve_declared_element_type`). The plan covers
/// an `xsi:type` naming a type of the declaration's set (`ChildPlan::xsi`),
/// on a declaration without a value constraint and outside a narrow
/// `xs:unique`; `xsi:nil` on a declaration; any other case answers
/// `Unknown`.
#[inline(never)]
#[allow(clippy::too_many_arguments)]
fn instance_attributes<T: ValueTier>(
    plan: &PlanRef<'_>,
    reader: &SliceWfReader<'_>,
    tag: &str,
    spans: &[AttrSpan],
    (child_id, child): (u32, &ChildPlan),
    in_unique: bool,
    s: &Scratch,
    tier: &mut T,
) -> Result<(u32, bool), UnknownReason> {
    use UnknownReason::*;
    let (mut xsi_type, mut xsi_nil) = (None, None);
    for span in spans.iter().filter(|a| a.kind == AttrKind::Attribute) {
        let prefix = span.prefix(tag.as_bytes());
        if prefix.is_empty() || s.resolve(prefix) != Some(XSI_NS) {
            continue;
        }
        let slot = match span.local(tag.as_bytes()) {
            b"type" => &mut xsi_type,
            b"nil" => &mut xsi_nil,
            _ => continue, // the other attributes' turn
        };
        if slot.replace(span).is_some() {
            // The same attribute twice under two prefixes.
            return Err(Construct);
        }
    }
    if xsi_type.is_none() && xsi_nil.is_none() {
        return Ok((child.ty, false));
    }
    if child_id == plan.lax_child {
        // No declaration: `xsi:nil` is an attribute of its own, and
        // `xsi:type` the governing type with no declared one (not covered).
        let local: &[u8] = if xsi_type.is_some() { b"type" } else { b"nil" };
        tier.stopped(Stop::Xsi(local));
        return Err(Construct);
    }
    let version = reader.quick_xml_version();
    let mut nilled = false;
    if let Some(span) = xsi_nil {
        let value = span.value_in(tag, version).map_err(|_| Reader)?;
        // An xs:boolean: its white space collapsed, then one of four
        // literals (the runtime nils on "true" and "1").
        nilled = match value.trim_matches(|c: char| c.is_ascii() && is_xml_space(c as u8)) {
            "true" | "1" => true,
            "false" | "0" => false,
            _ => return Err(Value),
        };
        // cvc-elt.3.1: only a nillable declaration takes it.
        if child.flags & CHILD_NILLABLE == 0 {
            return Err(Structure);
        }
        // cvc-elt.3.2.2.
        if nilled && child.flags & CHILD_FIXED != 0 {
            return Err(Structure);
        }
    }
    let mut ty = child.ty;
    if let Some(span) = xsi_type {
        if child.xsi == NONE
            || child.flags & (CHILD_DEFAULT | CHILD_FIXED) != 0
            || child.unique != NONE
            || in_unique
        {
            tier.stopped(Stop::Xsi(b"type"));
            return Err(Construct);
        }
        let value = span.value_in(tag, version).map_err(|_| Reader)?;
        // An xs:QName: white space collapsed, then a prefix the element
        // has in scope (none: the default namespace) and a local name.
        let v = value.trim_matches(|c: char| c.is_ascii() && is_xml_space(c as u8));
        if v.starts_with(char::is_whitespace) || v.ends_with(char::is_whitespace) {
            // Other Unicode white space at either end is part of the value
            // (U+1680 is even a name character): not read here.
            tier.stopped(Stop::Xsi(b"type"));
            return Err(Construct);
        }
        let (prefix, local) = match v.split_once(':') {
            Some((p, l)) if !p.is_empty() => (p.as_bytes(), l.as_bytes()),
            Some(_) => return Err(Construct),
            None => (&[][..], v.as_bytes()),
        };
        let ns = match s.resolve(prefix) {
            Some(ns) if ns != XSI_NS => ns,
            _ => return Err(Construct),
        };
        // A name the plan has (an NCName of the schema), and a type of the
        // set: else not covered (the name may resolve to no type, or to one
        // not derived from the declared type).
        let name = plan.lookup(ns, local);
        ty = if name == NONE {
            NONE
        } else {
            plan.xsi_type(child.xsi, name)
        };
        if ty == NONE {
            tier.stopped(Stop::Xsi(b"type"));
            return Err(Construct);
        }
    }
    Ok((ty, nilled))
}

/// The next state and the child plan of a child element that no transition
/// of the state `state` names: what the state's wildcards do with its
/// namespace (`skip`: not assessed; `lax`: its global declaration, else
/// `xs:anyType`; `strict`: its global declaration).
#[inline(never)]
fn wild_child(
    plan: &PlanRef<'_>,
    state: u32,
    ns: u32,
    local: &[u8],
) -> Result<(u32, u32), UnknownReason> {
    use UnknownReason::*;
    let i = plan.wilds.partition_point(|w| w.state < state);
    let ws = &plan.wilds[i..];
    let ws = &ws[..ws.partition_point(|w| w.state == state)];
    if ws.is_empty() {
        return Err(Structure);
    }
    if ns == XSI_NS {
        // The schema-instance namespace is no namespace id of the plan.
        return Err(Construct);
    }
    let w = ws
        .iter()
        .find(|w| w.ns == ns)
        .or_else(|| ws.iter().find(|w| w.ns == UNKNOWN_NS))
        .ok_or(Structure)?;
    let child = match w.process {
        PROCESS_SKIP => plan.skip_child,
        PROCESS_LAX => match plan.global(ns, local) {
            NONE => plan.lax_child,
            c => c,
        },
        PROCESS_STRICT => match plan.global(ns, local) {
            NONE => return Err(Structure),
            c => c,
        },
        _ => return Err(Structure),
    };
    Ok((w.next, child))
}

/// The attributes of an element a `skip` wildcard took: not validated, but
/// the dynamic validator still validates `xsi:` attributes, which the plan
/// does not take.
#[inline(never)]
fn skipped_attributes<T: ValueTier>(
    tag: &str,
    spans: &[AttrSpan],
    s: &Scratch,
    tier: &mut T,
) -> Step {
    for span in spans.iter().filter(|a| a.kind == AttrKind::Attribute) {
        let prefix = span.prefix(tag.as_bytes());
        if prefix.is_empty() || prefix == b"xml" {
            continue;
        }
        if s.resolve(prefix) == Some(XSI_NS) {
            tier.stopped(Stop::Xsi(span.local(tag.as_bytes())));
            return Err(UnknownReason::Construct);
        }
    }
    Ok(())
}

/// Bring the namespace declarations of a start tag into scope.
#[inline(never)]
fn declare_namespaces(
    plan: &PlanRef<'_>,
    reader: &SliceWfReader<'_>,
    tag: &str,
    spans: &[AttrSpan],
    s: &mut Scratch,
) -> Step {
    let version = reader.quick_xml_version();
    for span in spans.iter().filter(|a| a.kind != AttrKind::Attribute) {
        let prefix = span.prefix(tag.as_bytes());
        let uri = span
            .value_in(tag, version)
            .map_err(|_| UnknownReason::Reader)?;
        let ns = if uri.as_bytes() == XSI_NAMESPACE {
            s.xsi_bound = true;
            XSI_NS
        } else {
            plan.namespace_id(uri.as_bytes())
        };
        let a = s.scope_bytes.len() as u32;
        s.scope_bytes.extend_from_slice(prefix);
        s.scope.push((a, s.scope_bytes.len() as u32, ns));
    }
    Ok(())
}

/// The child plan of the document's first tag: a global element.
#[inline(never)]
fn root_child(
    plan: &PlanRef<'_>,
    ns: u32,
    local: &[u8],
    root_seen: &mut bool,
) -> Result<u32, UnknownReason> {
    if *root_seen {
        return Err(UnknownReason::Structure);
    }
    *root_seen = true;
    let name = plan.lookup(ns, local);
    if name == NONE {
        return Err(UnknownReason::Construct);
    }
    Ok(plan.root(name))
}

/// The attributes of a start tag against the attribute uses `uses` of its
/// type, `required` being the bits of the required ones. `parent_unique` is
/// the field attribute and the instance of the parent's narrow `xs:unique`.
#[inline(never)]
#[allow(clippy::too_many_arguments)]
fn attributes<T: ValueTier>(
    plan: &PlanRef<'_>,
    reader: &SliceWfReader<'_>,
    tag: &str,
    spans: &[AttrSpan],
    (ty, uses, awild): (u32, &[AttrUse], u32),
    required: u64,
    parent_unique: Option<(u32, u32)>,
    s: &mut Scratch,
    tier: &mut T,
) -> Step {
    use UnknownReason::*;
    let version = reader.quick_xml_version();
    let mut seen = 0u64;
    for span in spans.iter().filter(|a| a.kind == AttrKind::Attribute) {
        let prefix = span.prefix(tag.as_bytes());
        let ans = if prefix.is_empty() {
            0
        } else {
            match s.resolve(prefix) {
                Some(ns) => ns,
                None => {
                    tier.stopped(Stop::XmlPrefix);
                    return Err(Construct);
                }
            }
        };
        if ans == XSI_NS {
            let alocal = span.local(tag.as_bytes());
            if alocal == b"type" || alocal == b"nil" {
                // Read before (`instance_attributes`).
                continue;
            }
            let value = span.value_in(tag, version).map_err(|_| Reader)?;
            let root = s.stack.is_empty();
            schema_location_hint(plan, span.local(tag.as_bytes()), &value, root, s, tier)?;
            continue;
        }
        let alocal = span.local(tag.as_bytes());
        let Some(u) = uses.iter().find(|u| plan.name_is(u.name, ans, alocal)) else {
            let value = span.value_in(tag, version).map_err(|_| Reader)?;
            wild_attribute(plan, (ty, awild), ans, alocal, &value, s, tier)?;
            continue;
        };
        let aname = u.name;
        let bit = 1u64 << u.bit;
        if seen & bit != 0 {
            return Err(Structure);
        }
        seen |= bit;
        let value = span.value_in(tag, version).map_err(|_| Reader)?;
        if u.fixed != NONE {
            let lit = plan.literals.get(u.fixed as usize).ok_or(Construct)?;
            // Equal lexical forms have equal values.
            if plan.span(*lit) != value.as_bytes() {
                return Err(Value);
            }
        }
        run_check(plan, u.check, &value, false, s, tier)?;
        if let Some((attr, inst)) = parent_unique {
            if attr == aname {
                // The builder admits only fields whose value is the
                // normalized literal.
                let ws = plan.checks.get(u.check as usize).ok_or(Construct)?.ws;
                let v = normalize(&value, ws, &mut s.norm);
                let h = s.hasher.hash_one(v.as_bytes());
                if !s.uniques.insert((inst, h)) {
                    return Err(Value);
                }
            }
        }
    }
    if seen & required != required {
        return Err(Structure);
    }
    Ok(())
}

/// An attribute no use of the type plan `ty` names, against its attribute
/// wildcard `awild`: allowed by its namespaces, then by its process contents
/// (`skip`: not validated; `lax`: by its global declaration if there is one;
/// `strict`: by its global declaration).
#[inline(never)]
fn wild_attribute<T: ValueTier>(
    plan: &PlanRef<'_>,
    (ty, awild): (u32, u32),
    ns: u32,
    local: &[u8],
    value: &str,
    s: &mut Scratch,
    tier: &mut T,
) -> Step {
    use UnknownReason::*;
    let allowed = plan.attr_wilds.get(awild as usize).filter(|w| {
        let listed = plan
            .wild_ns
            .get(w.ns_start as usize..w.ns_end as usize)
            .is_some_and(|l| l.contains(&ns));
        listed != w.negated
    });
    let Some(w) = allowed else {
        tier.stopped(Stop::Attribute(ty, ns, local));
        return Err(Construct);
    };
    if w.process == PROCESS_SKIP {
        return Ok(());
    }
    let Some(g) = plan.global_attr(ns, local) else {
        return if w.process == PROCESS_LAX {
            Ok(())
        } else {
            Err(Structure)
        };
    };
    let c = plan.checks.get(g.check as usize).ok_or(Construct)?;
    // XSD 1.0 allows one ID attribute per element, which the plan does not
    // count across uses and wildcards.
    if c.flags & CHECK_ID != 0 && c.flags & CHECK_XSD10 != 0 {
        return Err(Construct);
    }
    if g.fixed != NONE {
        let lit = plan.literals.get(g.fixed as usize).ok_or(Construct)?;
        if plan.span(*lit) != value.as_bytes() {
            return Err(Value);
        }
    }
    run_check(plan, g.check, value, false, s, tier)
}

/// An `xsi:schemaLocation` or `xsi:noNamespaceSchemaLocation` hint, on the
/// root only: there no item of any namespace has appeared yet, so XSD 1.0's
/// rule against late-arriving components cannot apply. The value is checked
/// as the runtime checks it: `xs:anyURI` tokens, an even number of them for
/// `schemaLocation`. Every other `xsi:` attribute is not covered.
fn schema_location_hint<T: ValueTier>(
    plan: &PlanRef<'_>,
    local: &[u8],
    value: &str,
    root: bool,
    s: &mut Scratch,
    tier: &mut T,
) -> Step {
    use UnknownReason::*;
    if !root || plan.hint_check == NONE {
        tier.stopped(Stop::Xsi(local));
        return Err(Construct);
    }
    // The items are separated by XML white space; a value with other
    // Unicode white space (or U+000C, which `split_ascii_whitespace` would
    // take as a separator) is not read here.
    if value
        .chars()
        .any(|c| c.is_whitespace() && !(c.is_ascii() && is_xml_space(c as u8)))
    {
        return Err(Value);
    }
    match local {
        b"schemaLocation" => {
            let mut n = 0usize;
            for t in value.split_ascii_whitespace() {
                run_check(plan, plan.hint_check, t, false, s, tier)?;
                n += 1;
            }
            if !n.is_multiple_of(2) {
                return Err(Value);
            }
            Ok(())
        }
        b"noNamespaceSchemaLocation" => run_check(plan, plan.hint_check, value, false, s, tier),
        _ => {
            tier.stopped(Stop::Xsi(local));
            Err(Construct)
        }
    }
}

/// Close the innermost open element, whose character content is `text`.
fn end<T: ValueTier>(plan: &PlanRef<'_>, s: &mut Scratch, tier: &mut T, text: Text<'_>) -> Step {
    use UnknownReason::*;
    let f = s.stack.pop().ok_or(Structure)?;
    s.scope.truncate(f.scope_len as usize);
    s.scope_bytes.truncate(f.scope_bytes as usize);
    match f.content {
        Content::ElementOnly | Content::Mixed => match plan.states.get(f.state as usize) {
            Some(st) if st.accept => Ok(()),
            _ => Err(Structure),
        },
        Content::Simple => match text {
            Text::Joined => {
                let value = std::mem::take(&mut s.text);
                let r = simple_value(plan, &f, &value, false, s, tier);
                s.text = value;
                r
            }
            Text::One(value, clean) => simple_value(plan, &f, value, clean, s, tier),
            Text::None => simple_value(plan, &f, "", false, s, tier),
        },
        Content::Empty | Content::Skip | Content::Lax => Ok(()),
        Content::Uncovered | Content::Abstract => Err(Construct),
    }
}

/// The value of the element `f`, of simple content: its character content
/// `value` (`clean`: known to have no byte up to #x20), or its value
/// constraint when it has no character content.
#[inline]
fn simple_value<T: ValueTier>(
    plan: &PlanRef<'_>,
    f: &Frame,
    value: &str,
    clean: bool,
    s: &mut Scratch,
    tier: &mut T,
) -> Step {
    use UnknownReason::*;
    let constraint = f.flags & (CHILD_DEFAULT | CHILD_FIXED) != 0;
    let (value, clean) = if constraint && value.is_empty() {
        // An element with no character children takes its value constraint
        // as its value (cvc-elt.5.1).
        let lit = plan.literals.get(f.value as usize).ok_or(Construct)?;
        let lit = std::str::from_utf8(plan.span(*lit)).map_err(|_| Construct)?;
        (lit, false)
    } else if f.flags & CHILD_FIXED != 0 {
        // Equal lexical forms have equal values (cvc-elt.5.2.2).
        let lit = plan.literals.get(f.value as usize).ok_or(Construct)?;
        if plan.span(*lit) != value.as_bytes() {
            return Err(Value);
        }
        (value, clean)
    } else {
        (value, clean)
    };
    run_check(plan, f.check, value, clean, s, tier)
}

/// Run the check `id` (and the checks chained to it) on `value` (`clean`:
/// known to have no byte up to #x20).
#[inline]
fn run_check<T: ValueTier>(
    plan: &PlanRef<'_>,
    id: u32,
    value: &str,
    clean: bool,
    s: &mut Scratch,
    tier: &mut T,
) -> Step {
    use UnknownReason::*;
    tier.note(id);
    let head = plan.checks.get(id as usize).ok_or(Construct)?;
    // What the delegating tier says where the plan does not decide: about
    // the whole value, for the head check's type.
    let delegate = head.delegate;
    let fallback = |tier: &mut T| {
        if tier.delegating() && delegate != NONE && tier.value(delegate, value) {
            Ok(())
        } else {
            Err(Value)
        }
    };
    let mut c = head;
    loop {
        match c.kind {
            CheckKind::Uncovered => {
                tier.stopped(Stop::Check(id));
                return Err(Construct);
            }
            CheckKind::Any => {}
            CheckKind::Delegate => return fallback(tier),
            // A list is a head with no further check (`next` is its items').
            CheckKind::List => {
                return match check_list(plan, c, value, &mut s.norm) {
                    Ok(()) => Ok(()),
                    Err(e) if !tier.delegating() => {
                        tier.stopped(Stop::Check(id));
                        Err(e)
                    }
                    Err(_) => fallback(tier),
                };
            }
            // A union is a head with no further check either.
            CheckKind::Union => {
                return match check_union(plan, c, value, clean, true, &mut s.norm) {
                    Ok(()) => Ok(()),
                    Err(e) if !tier.delegating() => {
                        tier.stopped(Stop::Check(id));
                        Err(e)
                    }
                    Err(_) => fallback(tier),
                };
            }
            CheckKind::Value => match check_value(plan, c, value, clean, &mut s.norm) {
                Ok(v) => {
                    if c.flags & (CHECK_ID | CHECK_QNAME) != 0 {
                        if c.flags & CHECK_QNAME != 0 {
                            qname_bound(v, &s.scope, &s.scope_bytes)?;
                        } else {
                            // The ID's value is its collapsed literal; a hash
                            // collision reads as a duplicate.
                            let h = s.hasher.hash_one(v.as_bytes());
                            if !s.ids.insert(h) {
                                return Err(Value);
                            }
                        }
                    }
                }
                Err(e) if !tier.delegating() => {
                    tier.stopped(Stop::Check(id));
                    return Err(e);
                }
                Err(_) => {
                    fallback(tier)?;
                    if c.flags & (CHECK_ID | CHECK_QNAME) != 0 {
                        let v =
                            value.trim_matches(|ch: char| ch.is_ascii() && is_xml_space(ch as u8));
                        if c.flags & CHECK_QNAME != 0 {
                            // The delegating tier reads a QName without the
                            // bindings in scope.
                            qname_bound(v, &s.scope, &s.scope_bytes)?;
                        } else {
                            let h = s.hasher.hash_one(v.as_bytes());
                            if !s.ids.insert(h) {
                                return Err(Value);
                            }
                        }
                    }
                    return Ok(());
                }
            },
        }
        if c.next == NONE {
            return Ok(());
        }
        c = plan.checks.get(c.next as usize).ok_or(Construct)?;
    }
}

/// An `xs:QName` value's prefix is bound in the namespaces in scope
/// (Datatypes §3.3.18: "The mapping from lexical space to value space for a
/// particular QName ·literal· depends on the namespace bindings in scope
/// where the literal occurs"; the runtime's `cvc-datatype-valid.1.2.1`). An
/// unprefixed one needs no binding. `xml` is not looked up: `Unknown`. For
/// an element's character content the scope no longer holds the element's
/// own declarations: a prefix only they bind answers `Unknown` too. A value
/// with white space outside ASCII answers `Unknown`: it is rare, and U+1680
/// is a name character, so such a value is not read here.
#[cold]
#[inline(never)]
fn qname_bound(v: &str, scope: &[(u32, u32, u32)], bytes: &[u8]) -> Step {
    if v.chars().any(|c| !c.is_ascii() && c.is_whitespace()) {
        return Err(UnknownReason::Value);
    }
    let Some((prefix, _)) = v.split_once(':') else {
        return Ok(());
    };
    let prefix = prefix.as_bytes();
    if prefix != b"xml"
        && scope
            .iter()
            .any(|&(a, b, _)| bytes.get(a as usize..b as usize) == Some(prefix))
    {
        Ok(())
    } else {
        Err(UnknownReason::Value)
    }
}

/// Whether a pattern table accepts the whole of `v`.
pub fn table_accepts(plan: &PlanRef<'_>, t: &PatternTable, v: &[u8]) -> bool {
    let Some(classes) = plan.bytes.get(t.classes as usize..t.classes as usize + 256) else {
        return false;
    };
    let Some(trans) = plan.pattern_trans.get(t.trans as usize..) else {
        return false;
    };
    let stride = t.stride as usize;
    let mut state = t.start as usize;
    for &b in v {
        let i = state * stride + classes[b as usize] as usize;
        state = match trans.get(i) {
            Some(&n) => n as usize,
            None => return false,
        };
        if state == 0 {
            return false;
        }
    }
    state < t.states as usize && plan.bytes.get(t.accept as usize + state) == Some(&1)
}

/// Whether every character of `v` is in the alphabet.
pub fn in_alphabet(plan: &PlanRef<'_>, a: &Alphabet, v: &str) -> bool {
    let excluded = plan
        .excluded
        .get(a.excl_start as usize..a.excl_end as usize)
        .unwrap_or_default();
    v.chars().all(|ch| {
        let c = ch as u32;
        if c < 64 {
            a.ascii_lo & (1 << c) != 0
        } else if c < 128 {
            a.ascii_hi & (1 << (c - 64)) != 0
        } else {
            a.non_ascii
                && excluded
                    .binary_search_by(|&(lo, hi)| {
                        if hi < c {
                            std::cmp::Ordering::Less
                        } else if lo > c {
                            std::cmp::Ordering::Greater
                        } else {
                            std::cmp::Ordering::Equal
                        }
                    })
                    .is_err()
        }
    })
}
