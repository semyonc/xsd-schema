//! The well-formedness layer over quick-xml.
//!
//! [`WfReader`] wraps a `quick_xml::Reader` and checks every event it hands
//! out before the caller sees it: the document structure, names, tags,
//! characters, references, the XML and document type declarations, the
//! namespace constraints (see the [module documentation](crate::xml)), and
//! the [`ParseLimits`]. A start tag is checked as a whole — every attribute,
//! every namespace declaration, every prefix, reference and byte — before it
//! is returned, so nothing of a refused tag reaches a caller that interns
//! names. What quick-xml itself detects (mismatched end tags, unclosed
//! markup) is reported the same way, as [`NotWellFormed`]; only an I/O error
//! of the source stays quick-xml's. quick-xml also refuses an event whose
//! bytes are not UTF-8 before the layer sees it; the layer then runs its
//! checks on those bytes, so such input is reported with the rule, message
//! and position the checks give it (`not_utf8`).
//!
//! The rules are those of the version the XML declaration names: XML 1.1
//! (Second Edition) and Namespaces in XML 1.1 for exactly `version="1.1"`,
//! XML 1.0 (Fifth Edition) and Namespaces in XML 1.0 otherwise. The 1.0 scans
//! are the hot loops; the 1.1 ones are separate functions.
//!
//! The checks run over bytes the event already holds: one pass over a start
//! tag, one over a text run, comment, CDATA section or processing
//! instruction, each with a vectorizable fast path for the common case.
//!
//! Positions are byte offsets into the input, a leading byte-order mark
//! included ([`buffer_position`](WfReader::buffer_position) too).
//!
//! There are two sources. A [`WfReader`] over any `BufRead` reads each event
//! into the caller's buffer ([`read_event_into`](WfReader::read_event_into));
//! a [`SliceWfReader`], over input that is in memory as a whole, hands out
//! events that borrow the input ([`read_event`](SliceWfReader::read_event)),
//! without the copy. Both run the same checks on the same bytes, so what they
//! accept, the events and every diagnostic are the same. A caller's read loop
//! takes its events through [`NextEvent`], which both implement.
//!
//! The case of the `<!DOCTYPE` keyword is not visible in quick-xml's event:
//! it is checked on the markup (still in the buffer, or in the input), by
//! [`NextEvent::confirm_doctype`] (a caller that reports the declaration
//! calls it first) or else at the next read.

use std::borrow::Cow;
use std::collections::HashMap;
use std::hash::BuildHasherDefault;
use std::io::BufRead;

use ahash::AHasher;
use quick_xml::errors::{IllFormedError, SyntaxError};
use quick_xml::events::{BytesCData, Event};
use quick_xml::Reader;

use super::chars::{
    char_ref_value, decode_at, find_bad_utf8, find_non_char, find_non_char11, is_char, is_char11,
    is_name, is_name_char, is_name_start, is_space, scan_name, xml11_line_end_at, NameScan,
};
use super::error::{NotWellFormed, WellFormednessRule as R, XmlDeclaration, XmlVersion};
use super::limits::{LimitExceeded, ParseLimit, ParseLimits};
use crate::namespace::table::XML_NAMESPACE;

/// The namespace name bound to the `xmlns` prefix (Namespaces in XML 1.0
/// §3).
pub(crate) const XMLNS_NAMESPACE: &str = "http://www.w3.org/2000/xmlns/";

type FastMap<K, V> = HashMap<K, V, BuildHasherDefault<AHasher>>;

/// Why a [`WfReader`] stopped.
#[derive(Debug)]
pub(crate) enum WfError {
    /// An I/O error of the source — the one thing the reader reports that
    /// no well-formedness rule names.
    Io(std::io::Error),
    /// A well-formedness rule.
    NotWellFormed(NotWellFormed),
    /// A parse limit.
    Limit(LimitExceeded),
}

/// Where a caller decodes the event a [`WfReader`] returned last (its start,
/// as an input offset, and the version).
///
/// The layer checks every event before it returns it: its names, attribute
/// values and character data are well-formed UTF-8, its prefixes bound, its
/// references to characters or to the five predefined entities, and the
/// input does not end inside an element. A caller that still finds one of
/// these wrong while decoding the event — an invariant of the layer broken —
/// reports it through these as the well-formedness error it is, not as a
/// panic and not as a quick-xml error. Not reached for an event the layer
/// returned.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Recheck {
    pos: u64,
    version: XmlVersion,
}

impl Recheck {
    /// Bytes that are not UTF-8 (XML 1.0 §4.3.3).
    #[cold]
    #[inline(never)]
    pub(crate) fn utf8(self) -> WfError {
        self.refusal(R::Encoding, "bytes that are not UTF-8")
    }

    /// A prefix with no namespace in scope (NSC: Prefix Declared).
    #[cold]
    #[inline(never)]
    pub(crate) fn unbound(self, prefix: &[u8]) -> WfError {
        self.refusal(
            R::PrefixDeclared,
            format!(
                "the prefix '{}' is not bound to a namespace in scope",
                shown(prefix)
            ),
        )
    }

    /// Input that ends inside `depth` elements.
    #[cold]
    #[inline(never)]
    pub(crate) fn truncated(self, depth: usize) -> WfError {
        self.refusal(
            R::Truncated,
            format!(
                "the input ends inside {depth} element{} not closed",
                if depth == 1 { "" } else { "s" }
            ),
        )
    }

    /// What a quick-xml decoding or normalization function reports.
    #[cold]
    #[inline(never)]
    pub(crate) fn decoding(self, e: quick_xml::Error) -> WfError {
        decoding_refusal(e, self.pos, self.version)
    }

    fn refusal(self, rule: R, message: impl Into<Box<str>>) -> WfError {
        WfError::NotWellFormed(NotWellFormed::new(rule, self.pos, message, self.version))
    }
}

/// A quick-xml error as the layer reports it, at the input offset `pos`: the
/// I/O error of the source as [`WfError::Io`], everything else as the
/// well-formedness rule it breaks.
#[cold]
#[inline(never)]
fn decoding_refusal(e: quick_xml::Error, pos: u64, version: XmlVersion) -> WfError {
    match e {
        // quick-xml wraps the source's error in a fresh `Arc` to make its own
        // error type `Clone`, and holds no other reference, so the error comes
        // out as it was; were it shared, it is kept as the source of an error
        // of the same kind.
        quick_xml::Error::Io(e) => WfError::Io(
            std::sync::Arc::try_unwrap(e)
                .unwrap_or_else(|shared| std::io::Error::new(shared.kind(), shared)),
        ),
        other => WfError::NotWellFormed(NotWellFormed::new(
            rule_of(&other),
            pos,
            other.to_string(),
            version,
        )),
    }
}

/// The well-formedness rule a quick-xml error (other than I/O) reports.
fn rule_of(e: &quick_xml::Error) -> R {
    use quick_xml::escape::EscapeError;
    use quick_xml::events::attributes::AttrError;
    use quick_xml::name::NamespaceError;
    match e {
        // Not a refusal; `decoding_refusal` takes it apart first.
        quick_xml::Error::Io(_) => R::Markup,
        quick_xml::Error::Syntax(_) => R::Truncated,
        quick_xml::Error::IllFormed(_) => R::Markup,
        quick_xml::Error::Encoding(_) => R::Encoding,
        quick_xml::Error::InvalidAttr(AttrError::Duplicated(..)) => R::UniqueAttSpec,
        quick_xml::Error::InvalidAttr(_) => R::StartTag,
        quick_xml::Error::Escape(EscapeError::UnrecognizedEntity(..)) => R::EntityDeclared,
        quick_xml::Error::Escape(EscapeError::InvalidCharRef(_)) => R::LegalCharacter,
        quick_xml::Error::Escape(_) => R::Reference,
        quick_xml::Error::Namespace(NamespaceError::UnknownPrefix(_)) => R::PrefixDeclared,
        quick_xml::Error::Namespace(_) => R::ReservedPrefix,
    }
}

/// Where the reader is in the document (\[1\] `document ::= prolog element
/// Misc*`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Phase {
    Prolog,
    Root,
    Epilog,
}

/// The limits, `usize::MAX` for none.
#[derive(Debug, Clone, Copy)]
struct Max {
    depth: usize,
    name: usize,
    uri: usize,
    attributes: usize,
    declarations: usize,
    in_scope: usize,
    value: usize,
    text: usize,
    nodes: usize,
}

impl Max {
    fn of(l: &ParseLimits) -> Self {
        let m = |v: Option<usize>| v.unwrap_or(usize::MAX);
        Max {
            depth: m(l.max_depth),
            name: m(l.max_name_bytes),
            uri: m(l.max_namespace_uri_bytes),
            attributes: m(l.max_attributes),
            declarations: m(l.max_namespace_declarations),
            in_scope: m(l.max_namespaces_in_scope),
            value: m(l.max_attribute_value_bytes),
            text: m(l.max_text_bytes),
            nodes: m(l.max_nodes),
        }
    }
}

/// One namespace declaration in force: its prefix and its namespace name
/// (bytes of [`Scope::bytes`]) and the hash of each. An empty name is a prefix
/// undeclared (Namespaces in XML 1.1).
#[derive(Debug, Clone, Copy)]
struct Binding {
    /// The hash of the namespace name, computed once per declaration, so
    /// that attributes compare expanded names by hash first.
    hash: u64,
    /// The key of the prefix in [`Scope::heads`].
    key: u64,
    /// The prefix is `bytes[start..mid]`, the namespace name `bytes[mid..end]`.
    start: usize,
    mid: usize,
    end: usize,
    /// The next declaration in force with the same key (an index into
    /// [`Scope::bindings`]): the one of the same prefix that this one hides
    /// or, where two prefixes share a key, one of the other prefix.
    older: Option<usize>,
}

/// The hasher of [`Scope::heads`], whose keys are hashes already.
#[derive(Debug, Default, Clone, Copy)]
struct KeyHasher(u64);

impl std::hash::Hasher for KeyHasher {
    fn finish(&self) -> u64 {
        self.0
    }

    fn write(&mut self, bytes: &[u8]) {
        // Not reached: the keys are `u64`.
        for &b in bytes {
            self.0 = self.0.rotate_left(8) ^ u64::from(b);
        }
    }

    fn write_u64(&mut self, key: u64) {
        self.0 = key;
    }
}

/// The layer's own namespace scope: what each prefix is bound to, for NSC:
/// Prefix Declared, NSC: Attributes Unique and the namespaces-in-scope limit.
/// Changed only by elements that declare namespaces.
///
/// Everything is kept in three flat buffers that a declaration appends to
/// and the end of its element truncates, so a declaration allocates nothing
/// once they have grown, and the memory held is that of the declarations in
/// force.
#[derive(Debug, Default)]
struct Scope {
    /// The declarations of the open elements, in document order: the
    /// restoration stack.
    bindings: Vec<Binding>,
    /// Their prefixes and namespace names, one after the other.
    bytes: Vec<u8>,
    /// Per prefix key (the keyed hash of the prefix, the empty one for the
    /// default namespace), the innermost declaration in force with that key;
    /// the older ones follow through [`Binding::older`].
    heads: HashMap<u64, usize, BuildHasherDefault<KeyHasher>>,
    /// The largest `heads.capacity()` seen after an insertion, for
    /// [`retained_bytes`](Self::retained_bytes). The capacity a map reports
    /// falls when entries are removed (an XML 1.1 undeclaration removes one)
    /// while its table stays as large as it was, and clearing a map that is
    /// already empty does not bring it back.
    heads_cap_peak: usize,
    /// The hash key of the prefixes: random per scope, so that no input
    /// chooses its collisions.
    keys: ahash::RandomState,
    /// Per open element with declarations: its depth and `bindings.len()`
    /// before them.
    marks: Vec<(usize, usize)>,
    /// How many prefixes (the default namespace included, the `xml` prefix
    /// not) are bound now — whose innermost binding is not an
    /// undeclaration.
    active: usize,
}

impl Scope {
    /// The prefixes bound now (see `active`).
    fn in_scope(&self) -> usize {
        self.active
    }

    /// Forgets every declaration and keeps the buffers: the scope of the
    /// next document.
    fn clear(&mut self) {
        self.bindings.clear();
        self.bytes.clear();
        self.heads.clear();
        self.marks.clear();
        self.active = 0;
    }

    /// About how many bytes of heap the buffers of this scope hold: an
    /// estimate that is not below what they hold.
    fn retained_bytes(&self) -> usize {
        let heads_cap = self.heads.capacity().max(self.heads_cap_peak);
        let heads_bytes = if heads_cap == 0 {
            0
        } else {
            // The table of a map with this capacity: a power of two of
            // buckets, of which seven in eight are filled at most, each with
            // one control byte, and 16 control bytes more at the end.
            let buckets = (heads_cap.saturating_mul(8) / 7).max(4).next_power_of_two();
            buckets
                .saturating_mul(std::mem::size_of::<(u64, usize)>() + 1)
                .saturating_add(16)
        };
        self.bindings
            .capacity()
            .saturating_mul(std::mem::size_of::<Binding>())
            .saturating_add(self.bytes.capacity())
            .saturating_add(heads_bytes)
            .saturating_add(
                self.marks
                    .capacity()
                    .saturating_mul(std::mem::size_of::<(usize, usize)>()),
            )
    }

    /// The key of a prefix in `heads`.
    #[inline]
    fn key(&self, prefix: &[u8]) -> u64 {
        self.keys.hash_one(prefix)
    }

    /// The innermost declaration of `prefix` in force, in the chain that
    /// starts at `at`.
    fn find(&self, mut at: Option<usize>, prefix: &[u8]) -> Option<&Binding> {
        while let Some(i) = at {
            let b = &self.bindings[i];
            if &self.bytes[b.start..b.mid] == prefix {
                return Some(b);
            }
            at = b.older;
        }
        None
    }

    fn push(&mut self, depth: usize, prefix: &[u8], uri: &[u8]) {
        if self.marks.last().map(|m| m.0) != Some(depth) {
            self.marks.push((depth, self.bindings.len()));
        }
        let key = self.key(prefix);
        let older = self.heads.insert(key, self.bindings.len());
        self.heads_cap_peak = self.heads_cap_peak.max(self.heads.capacity());
        // Whether the prefix counts towards `active` before and after.
        let counted = prefix != b"xml";
        let was = counted && self.find(older, prefix).is_some_and(|b| b.mid != b.end);
        let now = counted && !uri.is_empty();
        self.active = self.active + usize::from(now) - usize::from(was);
        let start = self.bytes.len();
        self.bytes.extend_from_slice(prefix);
        let mid = self.bytes.len();
        self.bytes.extend_from_slice(uri);
        self.bindings.push(Binding {
            hash: fnv1a(uri),
            key,
            start,
            mid,
            end: self.bytes.len(),
            older,
        });
    }

    /// Closes the element at `depth`.
    #[inline]
    fn pop(&mut self, depth: usize) {
        if self.marks.last().map(|m| m.0) != Some(depth) {
            return;
        }
        self.pop_declarations();
    }

    #[cold]
    #[inline(never)]
    fn pop_declarations(&mut self) {
        let (_, mark) = self.marks.pop().expect("checked above");
        while self.bindings.len() > mark {
            // The last declaration is the head of its chain: every later
            // one is gone and has put its `older` back.
            let b = self.bindings.pop().expect("above the mark");
            match b.older {
                Some(older) => self.heads.insert(b.key, older),
                None => self.heads.remove(&b.key),
            };
            let prefix = &self.bytes[b.start..b.mid];
            let counted = prefix != b"xml";
            let was = counted && b.mid != b.end;
            let now = counted && self.find(b.older, prefix).is_some_and(|o| o.mid != o.end);
            self.active = self.active + usize::from(now) - usize::from(was);
            self.bytes.truncate(b.start);
        }
    }

    /// The namespace a prefix is bound to: `(hash, name)`, or `None` when it
    /// is not bound (never declared, or undeclared in XML 1.1).
    fn resolve(&self, prefix: &[u8]) -> Option<(u64, &[u8])> {
        if prefix == b"xml" {
            return Some((fnv1a(XML_NAMESPACE.as_bytes()), XML_NAMESPACE.as_bytes()));
        }
        let head = self.heads.get(&self.key(prefix)).copied();
        self.find(head, prefix)
            .filter(|b| b.mid != b.end)
            .map(|b| (b.hash, &self.bytes[b.mid..b.end]))
    }
}

fn fnv1a(b: &[u8]) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for &x in b {
        h ^= u64::from(x);
        h = h.wrapping_mul(0x0100_0000_01b3);
    }
    h
}

/// What an attribute of a start tag is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum AttrKind {
    /// An attribute.
    Attribute,
    /// `xmlns="…"`.
    DefaultNamespace,
    /// `xmlns:p="…"`.
    PrefixNamespace,
}

/// One attribute of the start tag [`WfReader::read_event_into`] returned
/// last, as offsets into the tag's bytes (`BytesStart`'s, between `<` and
/// `>`), so a caller reads the tag's attributes without parsing it again.
#[derive(Debug, Clone, Copy)]
pub(crate) struct AttrSpan {
    key: (usize, usize),
    /// The offset of the colon in the name, for a prefixed attribute.
    colon: Option<usize>,
    value: (usize, usize),
    pub(crate) kind: AttrKind,
    /// The value needs attribute-value normalization (it holds a reference,
    /// a tab, a line feed, a carriage return, or an XML 1.1 line end).
    needs_normalization: bool,
}

impl AttrSpan {
    /// The qualified name.
    pub(crate) fn key<'t>(&self, tag: &'t [u8]) -> &'t [u8] {
        &tag[self.key.0..self.key.1]
    }

    /// The prefix of an attribute (empty when unprefixed), or the prefix a
    /// namespace declaration declares (empty for the default namespace).
    pub(crate) fn prefix<'t>(&self, tag: &'t [u8]) -> &'t [u8] {
        match (self.kind, self.colon) {
            (AttrKind::Attribute, Some(c)) => &tag[self.key.0..c],
            (AttrKind::PrefixNamespace, Some(c)) => &tag[c + 1..self.key.1],
            _ => &[],
        }
    }

    /// The local part of an attribute's name.
    pub(crate) fn local<'t>(&self, tag: &'t [u8]) -> &'t [u8] {
        match self.colon {
            Some(c) => &tag[c + 1..self.key.1],
            None => self.key(tag),
        }
    }

    /// The prefix of an attribute (empty when unprefixed), or the prefix a
    /// namespace declaration declares (empty for the default namespace), cut
    /// out of a tag that is text already; `None` if the span does not fit
    /// the tag.
    #[inline]
    pub(crate) fn prefix_in<'t>(&self, tag: &'t str) -> Option<&'t str> {
        match (self.kind, self.colon) {
            (AttrKind::Attribute, Some(c)) => tag.get(self.key.0..c),
            (AttrKind::PrefixNamespace, Some(c)) => tag.get(c + 1..self.key.1),
            _ => Some(""),
        }
    }

    /// The local part of an attribute's name, cut out of a tag that is text
    /// already; `None` if the span does not fit the tag.
    #[inline]
    pub(crate) fn local_in<'t>(&self, tag: &'t str) -> Option<&'t str> {
        match self.colon {
            Some(c) => tag.get(c + 1..self.key.1),
            None => tag.get(self.key.0..self.key.1),
        }
    }

    /// The value as written.
    pub(crate) fn raw_value<'t>(&self, tag: &'t [u8]) -> &'t [u8] {
        &tag[self.value.0..self.value.1]
    }

    /// [`value`](Self::value) of a tag that is text already (quick-xml hands
    /// a start tag out as `str`): a value that needs no normalization is cut
    /// out of it, with no second look at its bytes.
    #[inline]
    pub(crate) fn value_in<'t>(
        &self,
        tag: &'t str,
        version: quick_xml::XmlVersion,
    ) -> Result<Cow<'t, str>, quick_xml::Error> {
        match tag.get(self.value.0..self.value.1) {
            Some(raw) if !self.needs_normalization => Ok(Cow::Borrowed(raw)),
            // Normalization; or offsets that are no character boundaries
            // (not reached: a value lies between two quotes).
            _ => self.value(tag.as_bytes(), version),
        }
    }

    /// The normalized value (XML 1.0 / 1.1 §3.3.3), as quick-xml's
    /// `Attribute::normalized_value` gives it for `version` (the reader's
    /// [`quick_xml_version`](WfReader::quick_xml_version)). The value was
    /// checked: references resolve, the bytes are UTF-8.
    pub(crate) fn value<'t>(
        &self,
        tag: &'t [u8],
        version: quick_xml::XmlVersion,
    ) -> Result<Cow<'t, str>, quick_xml::Error> {
        let text = |b: &'t [u8]| std::str::from_utf8(b).map_err(quick_xml::Error::from);
        let raw = text(self.raw_value(tag))?;
        if self.needs_normalization {
            quick_xml::events::attributes::Attribute {
                key: quick_xml::name::QName(text(self.key(tag))?),
                value: Cow::Borrowed(raw),
            }
            .normalized_value(version)
        } else {
            Ok(Cow::Borrowed(raw))
        }
    }
}

/// An event as the checks see it: the bytes quick-xml hands out for it,
/// between the markup delimiters (an end tag's are not looked at).
#[derive(Debug, Clone, Copy)]
enum Raw<'a> {
    Text(&'a [u8]),
    /// Between `&` and `;`.
    Ref(&'a [u8]),
    Start(&'a [u8]),
    Empty(&'a [u8]),
    End,
    CData(&'a [u8]),
    Comment(&'a [u8]),
    Pi(&'a [u8]),
    Decl(&'a [u8]),
    /// After `<!DOCTYPE` and white space, up to `>`.
    DocType(&'a [u8]),
    Eof,
}

impl<'a> Raw<'a> {
    /// The bytes of an event that quick-xml returned.
    ///
    /// The checks do not look at the encoding of these bytes again
    /// ([`WfState::check`] with `utf8_checked`), on the ground that quick-xml
    /// holds the content of an event as `str`. Each is therefore taken here
    /// through a `&str`: with a quick-xml whose events hold bytes this does
    /// not compile, and the checks are not left without their ground.
    #[inline]
    fn of(event: &'a Event<'_>) -> Self {
        #[inline(always)]
        fn utf8(text: &str) -> &[u8] {
            text.as_bytes()
        }
        match event {
            Event::Text(t) => Raw::Text(utf8(t)),
            Event::GeneralRef(r) => Raw::Ref(utf8(r)),
            Event::Start(e) => Raw::Start(utf8(e)),
            Event::Empty(e) => Raw::Empty(utf8(e)),
            Event::End(_) => Raw::End,
            Event::CData(c) => Raw::CData(utf8(c)),
            Event::Comment(c) => Raw::Comment(utf8(c)),
            Event::PI(p) => Raw::Pi(utf8(p)),
            Event::Decl(d) => Raw::Decl(utf8(d)),
            Event::DocType(t) => Raw::DocType(utf8(t)),
            Event::Eof => Raw::Eof,
        }
    }
}

/// White space as quick-xml reads it around names and in declarations.
fn is_quick_xml_space(b: u8) -> bool {
    matches!(b, b' ' | b'\r' | b'\n' | b'\t')
}

/// The document type declaration returned last, whose keyword is still to be
/// checked on its markup: where it ended, and its content's length and hash
/// (so that an unrelated buffer is not mistaken for it).
#[derive(Debug, Clone, Copy)]
struct PendingDoctype {
    /// Where the read that returned it started, in quick-xml offsets (white
    /// space the read skipped included).
    before: u64,
    after: u64,
    len: usize,
    hash: u64,
}

/// The well-formedness layer over a `quick_xml::Reader`.
///
/// `W` is what the reader keeps of the input itself: nothing (`()`) for a
/// buffered source, the whole input for a [`SliceWfReader`].
pub(crate) struct WfReader<B, W = ()> {
    inner: Reader<B>,
    /// The whole input, a leading BOM included (`()` for a buffered source).
    whole: W,
    /// Everything the checks keep, shared by both sources.
    st: WfState,
}

/// The well-formedness layer's state and its checks, independent of the
/// source: one copy of the check code serves the buffered and the slice
/// reader (so neither changes how the other is compiled).
struct WfState {
    /// quick-xml's `trim_text_start`: white space before character data and
    /// markup is skipped.
    trim: bool,
    /// Length of a leading UTF-8 byte-order mark that quick-xml removed (it
    /// counts offsets after it); added to every reported position.
    bom: u64,
    /// Whether the start of the input was looked at for a BOM.
    started: bool,
    /// Where an XML declaration may start, in quick-xml offsets: 0, or 3
    /// after a BOM quick-xml did not remove (one that arrived split across
    /// `fill_buf` calls).
    decl_at: u64,
    max: Max,
    phase: Phase,
    depth: usize,
    /// Events handed out so far (a BOM-only text event is not one).
    events: u64,
    count_event: bool,
    seen_doctype: bool,
    doctype_pending: Option<PendingDoctype>,
    nodes: usize,
    /// In a run of character data (text and references): its start and size
    /// so far.
    run: Option<(u64, usize)>,
    scope: Scope,
    /// The attributes of the last start tag.
    attrs: Vec<AttrSpan>,
    /// Of the last start tag: the offset of the colon in its name, if it is
    /// prefixed, and how many namespace declarations it has.
    name_colon: Option<usize>,
    declarations: usize,
    version: XmlVersion,
    /// The XML declaration, once read: what it says, with its `version` and
    /// its `encoding` kept one after the other in `decl_text`.
    declaration: Option<DeclSeen>,
    decl_text: String,
    /// Where the last event's markup starts, in quick-xml offsets.
    last_start: u64,
    /// What `check_text` found in the text event checked last, inside the
    /// root element: `TEXT_NON_WS` for a byte that is not white space,
    /// `TEXT_CR` for a carriage return. Both are set for every text of an
    /// XML 1.1 document, whose line ends are not looked for here. The
    /// streaming driver reads it
    /// ([`last_text_has_cr_and_all_ws`](WfReader::last_text_has_cr_and_all_ws))
    /// and does not scan the text again.
    last_text_flags: u8,
    /// The qualified names of the open elements, as written, one after the
    /// other (`open_at` has where each starts): for naming the innermost one
    /// when the input ends inside it.
    ///
    /// A source that has the whole input (`names_in_input`) does not copy
    /// them: `open_at` then has where each name starts in the input, and
    /// `open` holds the innermost name only, brought in before an error
    /// that names it is built ([`SliceWfReader::name_innermost`]).
    open: Vec<u8>,
    open_at: Vec<usize>,
    names_in_input: bool,
}

/// The growable buffers of a reader. A caller that reads one document after
/// another takes them from the reader that is done (`WfReader::into_buffers`)
/// and gives them to the next ([`SliceWfReader::from_slice_reusing`] /
/// [`WfReader::new_reusing`]): this layer then allocates nothing for a
/// document like the ones read before it. Empty by default.
#[derive(Debug, Default)]
pub(crate) struct WfBuffers {
    scope: Scope,
    attrs: Vec<AttrSpan>,
    open: Vec<u8>,
    open_at: Vec<usize>,
    decl_text: String,
}

/// How many [`WfBuffers`] a [`WfBufferPool`] keeps.
const MAX_POOLED_WF_BUFFERS: usize = 4;
/// The most a [`WfBuffers`] may hold ([`WfBuffers::retained_bytes`]) to be
/// kept by a [`WfBufferPool`].
const MAX_POOLED_WF_RETAINED_BYTES: usize = 64 * 1024;

impl WfBuffers {
    /// About how many bytes of heap the buffers hold together: an estimate
    /// that is not below what they hold.
    pub(crate) fn retained_bytes(&self) -> usize {
        self.scope
            .retained_bytes()
            .saturating_add(
                self.attrs
                    .capacity()
                    .saturating_mul(std::mem::size_of::<AttrSpan>()),
            )
            .saturating_add(self.open.capacity())
            .saturating_add(
                self.open_at
                    .capacity()
                    .saturating_mul(std::mem::size_of::<usize>()),
            )
            .saturating_add(self.decl_text.capacity())
    }
}

/// The [`WfBuffers`] of the readers of earlier documents, kept by a validator
/// for the readers of the next ones: a reader that gets them allocates
/// nothing for a document like those read before, and does not draw a new
/// random key for its namespace scope.
///
/// At most [`MAX_POOLED_WF_BUFFERS`] are kept, one for each document read at
/// the same time, and none that holds more than
/// [`MAX_POOLED_WF_RETAINED_BYTES`]: what a very deep document, or one with
/// very many attributes or namespace declarations, made its reader allocate
/// is freed with that reader.
#[derive(Debug, Default)]
pub(crate) struct WfBufferPool {
    idle: std::sync::Mutex<Vec<WfBuffers>>,
}

impl WfBufferPool {
    /// Buffers for a new reader: kept ones, or empty ones.
    pub(crate) fn lend(&self) -> WfBuffers {
        self.idle
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .pop()
            .unwrap_or_default()
    }

    /// Keeps `buffers` (emptied: [`WfReader::into_buffers`]) for a later
    /// reader, unless they are too large or enough are kept already.
    pub(crate) fn give_back(&self, buffers: WfBuffers) {
        if buffers.retained_bytes() > MAX_POOLED_WF_RETAINED_BYTES {
            return;
        }
        let mut idle = self
            .idle
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if idle.len() < MAX_POOLED_WF_BUFFERS {
            idle.push(buffers);
        }
    }
}

/// What the reader keeps of the XML declaration (the text is in
/// [`WfState::decl_text`]).
#[derive(Debug, Clone, Copy)]
struct DeclSeen {
    /// The length of `version` in the text; `encoding` is the rest.
    version_len: usize,
    has_encoding: bool,
    standalone: Option<bool>,
}

/// The XML declaration of the document being read, borrowed from the reader:
/// an [`XmlDeclaration`] without its strings.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) struct XmlDeclRef<'r> {
    /// The `version` pseudo-attribute, e.g. `"1.0"`.
    pub(crate) version: &'r str,
    /// The `encoding` pseudo-attribute, if any, as written.
    pub(crate) encoding: Option<&'r str>,
    /// The `standalone` pseudo-attribute, if any.
    pub(crate) standalone: Option<bool>,
}

impl XmlDeclRef<'_> {
    /// The declaration as the public type.
    pub(crate) fn to_declaration(self) -> XmlDeclaration {
        XmlDeclaration {
            version: self.version.to_string(),
            encoding: self.encoding.map(str::to_string),
            standalone: self.standalone,
        }
    }
}

impl<'r> From<&'r XmlDeclaration> for XmlDeclRef<'r> {
    fn from(declaration: &'r XmlDeclaration) -> Self {
        Self {
            version: &declaration.version,
            encoding: declaration.encoding.as_deref(),
            standalone: declaration.standalone,
        }
    }
}

/// A [`WfReader`] over input that is in memory as a whole: its events borrow
/// the input ([`read_event`](Self::read_event)).
pub(crate) type SliceWfReader<'a> = WfReader<&'a [u8], &'a [u8]>;

/// The UTF-8 byte-order mark.
const UTF8_BOM: &[u8] = &[0xEF, 0xBB, 0xBF];

/// A quick-xml reader configured the way the layer reads.
fn configured<B>(mut inner: Reader<B>, trim_text_start: bool) -> Reader<B> {
    let config = inner.config_mut();
    config.trim_text_start = trim_text_start;
    config.trim_text_end = false;
    config.check_end_names = true;
    inner
}

impl<B: BufRead> WfReader<B> {
    /// A reader over `reader` with `limits`. `trim_text_start` is quick-xml's
    /// option (white space before character data and markup is skipped); the
    /// instance readers keep it off, the schema-document reader on.
    pub(crate) fn new(reader: B, limits: &ParseLimits, trim_text_start: bool) -> Self {
        Self::new_reusing(reader, limits, trim_text_start, WfBuffers::default())
    }

    /// [`new`](Self::new) with the buffers of a reader that is done
    /// ([`WfReader::into_buffers`]).
    pub(crate) fn new_reusing(
        reader: B,
        limits: &ParseLimits,
        trim_text_start: bool,
        buffers: WfBuffers,
    ) -> Self {
        WfReader::with_parts(
            configured(Reader::from_reader(reader), trim_text_start),
            (),
            limits,
            buffers,
            false,
        )
    }

    /// The next event, checked. Clears `buf` first.
    pub(crate) fn read_event_into<'b>(
        &mut self,
        buf: &'b mut Vec<u8>,
    ) -> Result<Event<'b>, WfError> {
        if !self.st.started {
            self.st.started = true;
            // quick-xml removes a UTF-8 BOM it sees in the first fill of its
            // source and counts offsets after it; look the same way (a BOM
            // split across fills is taken care of in `check_text`).
            match self.inner.get_mut().fill_buf() {
                Ok([0xEF, 0xBB, 0xBF, ..]) => self.st.bom = 3,
                Ok(_) => {}
                Err(e) => return Err(WfError::Io(e)),
            }
        }
        if let Some(p) = self.st.doctype_pending.take() {
            self.st.check_doctype_markup(buf, p)?;
        }
        buf.clear();
        let before = self.inner.buffer_position();
        // quick-xml refuses an event whose bytes are not UTF-8 after it has
        // read them into `buf`; they are what the checks below explain that
        // refusal with. The borrow checker cannot see that a failed read
        // leaves no borrow of `buf` behind (the returned event is the only
        // thing that borrows it), so the buffer is reached through a raw
        // pointer on that path (doc/UNSAFE.md, item 3). The slice source
        // (`SliceWfReader::read_event`) takes the refused bytes from the
        // input instead and needs neither block.
        let buf: *mut Vec<u8> = buf;
        // SAFETY: `buf` comes from the `&'b mut Vec<u8>` this function holds,
        // so it is valid and unaliased for `'b`; this is its only use on the
        // path that returns the event.
        let event = match self.inner.read_event_into(unsafe { &mut *buf }) {
            Ok(event) => event,
            Err(quick_xml::Error::Encoding(e)) => {
                // SAFETY: the read failed, so nothing borrows `*buf` any
                // more: the error owns its data and the mutable reborrow
                // above ended with the call. This shared reborrow is the last
                // use of the pointer.
                let raw = unsafe { &*buf };
                return Err(self.refused(raw, before, quick_xml::Error::Encoding(e)));
            }
            Err(e) => return Err(self.quick_xml_error(e)),
        };
        self.accept(&event, before)?;
        Ok(event)
    }
}

impl<'a> SliceWfReader<'a> {
    /// A reader over the whole input `input`, otherwise as
    /// [`WfReader::new`].
    pub(crate) fn from_slice(input: &'a [u8], limits: &ParseLimits, trim_text_start: bool) -> Self {
        Self::from_slice_reusing(input, limits, trim_text_start, WfBuffers::default())
    }

    /// [`from_slice`](Self::from_slice) with the buffers of a reader that is
    /// done (`WfReader::into_buffers`).
    pub(crate) fn from_slice_reusing(
        input: &'a [u8],
        limits: &ParseLimits,
        trim_text_start: bool,
        buffers: WfBuffers,
    ) -> Self {
        WfReader::with_parts(
            configured(Reader::from_reader(input), trim_text_start),
            input,
            limits,
            buffers,
            true,
        )
    }

    /// Brings the name of the innermost open element, which this source
    /// leaves in the input, into the state: called before an error that may
    /// name it is built.
    #[cold]
    #[inline(never)]
    fn name_innermost(&mut self) {
        self.st.open.clear();
        if let Some(&at) = self.st.open_at.last() {
            let rest = self.whole.get(at..).unwrap_or_default();
            let end = scan_name(rest, 0).map_or(0, |name| name.end);
            self.st.open.extend_from_slice(&rest[..end]);
        }
    }

    /// The next event, checked; it borrows the input.
    pub(crate) fn read_event(&mut self) -> Result<Event<'a>, WfError> {
        if !self.st.started {
            self.st.started = true;
            // quick-xml's slice reader removes a leading UTF-8 BOM before its
            // first event and counts offsets after it, as the buffered one
            // does with a BOM in its first fill (here the whole input).
            if self.whole.starts_with(UTF8_BOM) {
                self.st.bom = 3;
            }
        }
        if let Some(p) = self.st.doctype_pending.take() {
            self.st
                .check_doctype_markup(self.markup(p.before, p.after), p)?;
        }
        let before = self.inner.buffer_position();
        let event = match self.inner.read_event() {
            Ok(event) => event,
            Err(quick_xml::Error::Encoding(e)) => {
                // quick-xml has moved past the refused bytes (its offset
                // counts them, as the buffered reader's does), so they are
                // the input between the two offsets.
                let raw = self.markup(before, self.inner.buffer_position());
                self.name_innermost();
                return Err(self.refused(raw, before, quick_xml::Error::Encoding(e)));
            }
            Err(e) => {
                self.name_innermost();
                return Err(self.quick_xml_error(e));
            }
        };
        if matches!(event, Event::Eof) {
            // Input that ends inside an element is refused with its name.
            self.name_innermost();
        }
        self.accept(&event, before)?;
        Ok(event)
    }

    /// The bytes of the event read from the quick-xml offset `before` to
    /// `after`: what the buffered reader holds in its buffer for it. That is
    /// the input between the two, less the white space the read skipped
    /// before it (with `trim_text_start`; the event itself never starts with
    /// white space then).
    fn markup(&self, before: u64, after: u64) -> &'a [u8] {
        let whole: &'a [u8] = self.whole;
        let at = |q: u64| usize::try_from(q + self.st.bom).unwrap_or(usize::MAX);
        let bytes = whole.get(at(before)..at(after)).unwrap_or_default();
        if self.st.trim {
            let skipped = bytes
                .iter()
                .position(|&b| !is_quick_xml_space(b))
                .unwrap_or(bytes.len());
            &bytes[skipped..]
        } else {
            bytes
        }
    }
}

/// An event of [`NextEvent::next_read_event`], which says what its text
/// borrows: a caller can keep a piece of an [`Input`](Self::Input) event
/// across the next read, where a [`Buffered`](Self::Buffered) one must be
/// copied first.
pub(crate) enum ReadEvent<'i, 'b> {
    /// Of a slice source: the event borrows the input, for `'i`.
    Input(Event<'i>),
    /// Of a buffered source: the event borrows the buffer it was read into,
    /// which the next read overwrites.
    Buffered(Event<'b>),
}

/// Where a caller's read loop takes its checked events from: a buffered
/// [`WfReader`] or a [`SliceWfReader`]. Implemented by both, so a loop body
/// is written once and monomorphized per source.
///
/// `'i` is the input's lifetime for a slice source (any lifetime for a
/// buffered one). Events borrow `buf` (or, from a slice, the input), and the
/// same buffer is passed to every call.
pub(crate) trait NextEvent<'i> {
    /// The next event, checked.
    fn next_event<'b>(&mut self, buf: &'b mut Vec<u8>) -> Result<Event<'b>, WfError>
    where
        'i: 'b;

    /// The next event, checked, as [`next_event`](Self::next_event) returns
    /// it, with what it borrows ([`ReadEvent`]).
    fn next_read_event<'b>(&mut self, buf: &'b mut Vec<u8>) -> Result<ReadEvent<'i, 'b>, WfError>
    where
        'i: 'b;

    /// Checks the keyword of the document type declaration just returned,
    /// on its markup (in `buf`, the buffer it was read into, before the next
    /// read; a slice source looks at the input). A caller that reports the
    /// declaration calls this first.
    fn confirm_doctype(&mut self, buf: &[u8]) -> Result<(), WfError>;
}

impl<'i, B: BufRead> NextEvent<'i> for WfReader<B> {
    #[inline(always)]
    fn next_event<'b>(&mut self, buf: &'b mut Vec<u8>) -> Result<Event<'b>, WfError>
    where
        'i: 'b,
    {
        self.read_event_into(buf)
    }

    #[inline(always)]
    fn next_read_event<'b>(&mut self, buf: &'b mut Vec<u8>) -> Result<ReadEvent<'i, 'b>, WfError>
    where
        'i: 'b,
    {
        self.read_event_into(buf).map(ReadEvent::Buffered)
    }

    fn confirm_doctype(&mut self, buf: &[u8]) -> Result<(), WfError> {
        match self.st.doctype_pending.take() {
            Some(p) => self.st.check_doctype_markup(buf, p),
            None => Ok(()),
        }
    }
}

impl<'i> NextEvent<'i> for SliceWfReader<'i> {
    #[inline(always)]
    fn next_event<'b>(&mut self, _buf: &'b mut Vec<u8>) -> Result<Event<'b>, WfError>
    where
        'i: 'b,
    {
        self.read_event()
    }

    #[inline(always)]
    fn next_read_event<'b>(&mut self, _buf: &'b mut Vec<u8>) -> Result<ReadEvent<'i, 'b>, WfError>
    where
        'i: 'b,
    {
        self.read_event().map(ReadEvent::Input)
    }

    fn confirm_doctype(&mut self, _buf: &[u8]) -> Result<(), WfError> {
        match self.st.doctype_pending.take() {
            Some(p) => self
                .st
                .check_doctype_markup(self.markup(p.before, p.after), p),
            None => Ok(()),
        }
    }
}

impl<B: BufRead, W> WfReader<B, W> {
    /// A reader over the configured quick-xml reader `inner`, with the
    /// (empty) buffers `buffers`. `names_in_input`: the source keeps the
    /// whole input, so the names of the open elements are left in it.
    fn with_parts(
        inner: Reader<B>,
        whole: W,
        limits: &ParseLimits,
        buffers: WfBuffers,
        names_in_input: bool,
    ) -> Self {
        let trim = inner.config().trim_text_start;
        let WfBuffers {
            scope,
            attrs,
            open,
            open_at,
            decl_text,
        } = buffers;
        WfReader {
            inner,
            whole,
            st: WfState {
                trim,
                bom: 0,
                started: false,
                decl_at: 0,
                max: Max::of(limits),
                phase: Phase::Prolog,
                depth: 0,
                events: 0,
                count_event: true,
                seen_doctype: false,
                doctype_pending: None,
                nodes: 0,
                run: None,
                scope,
                attrs,
                name_colon: None,
                declarations: 0,
                version: XmlVersion::V1_0,
                declaration: None,
                decl_text,
                last_start: 0,
                last_text_flags: 0,
                open,
                open_at,
                names_in_input,
            },
        }
    }

    /// The reader's buffers, emptied, for the reader of the next document
    /// ([`SliceWfReader::from_slice_reusing`] / [`WfReader::new_reusing`]).
    pub(crate) fn into_buffers(self) -> WfBuffers {
        let WfState {
            mut scope,
            mut attrs,
            mut open,
            mut open_at,
            mut decl_text,
            ..
        } = self.st;
        scope.clear();
        attrs.clear();
        open.clear();
        open_at.clear();
        decl_text.clear();
        WfBuffers {
            scope,
            attrs,
            open,
            open_at,
            decl_text,
        }
    }

    /// Checks the event just read from the quick-xml offset `before` and
    /// counts it. The bytes of an event that quick-xml returns are UTF-8 (it
    /// holds them as `str`: [`Raw::of`]), so the checks do not look at the
    /// encoding again.
    #[inline(always)]
    fn accept(&mut self, event: &Event<'_>, before: u64) -> Result<(), WfError> {
        let after = self.inner.buffer_position();
        let st = &mut self.st;
        st.check(Raw::of(event), before, after, true)?;
        if st.count_event {
            st.events += 1;
        } else {
            st.count_event = true;
        }
        Ok(())
    }

    /// Of the text event returned last, inside the root element: whether it
    /// has a carriage return, and whether all of it is white space (space,
    /// tab, line feed, carriage return). For a text of an XML 1.1 document
    /// the answer is `(true, false)` whatever it holds: its line ends are for
    /// the caller to find.
    #[inline]
    pub(crate) fn last_text_has_cr_and_all_ws(&self) -> (bool, bool) {
        (
            self.st.last_text_flags & TEXT_CR != 0,
            self.st.last_text_flags & TEXT_NON_WS == 0,
        )
    }

    /// The attributes of the start tag returned last (offsets into its
    /// bytes), in document order.
    pub(crate) fn attributes(&self) -> &[AttrSpan] {
        &self.st.attrs
    }

    /// The offset of the colon in the name of the start tag returned last
    /// (into its bytes), when the name has a prefix: the name was scanned
    /// and is a qualified name.
    #[inline]
    pub(crate) fn name_colon(&self) -> Option<usize> {
        self.st.name_colon
    }

    /// How many of [`attributes`](Self::attributes) are namespace
    /// declarations.
    #[inline]
    pub(crate) fn namespace_declarations(&self) -> usize {
        self.st.declarations
    }

    /// The byte offset into the input (a leading BOM included) up to which
    /// the input has been read.
    pub(crate) fn buffer_position(&self) -> u64 {
        self.inner.buffer_position() + self.st.bom
    }

    /// The byte offset into the input (a leading BOM included) where the
    /// markup of the event returned last starts: the `<` of a tag or a
    /// declaration.
    pub(crate) fn event_start(&self) -> u64 {
        self.st.last_start + self.st.bom
    }

    /// The version whose rules apply (known once the XML declaration, if
    /// any, has been read).
    pub(crate) fn xml_version(&self) -> XmlVersion {
        self.st.version
    }

    /// The same, as quick-xml's normalization functions take it.
    pub(crate) fn quick_xml_version(&self) -> quick_xml::XmlVersion {
        self.st.quick_xml_version()
    }

    /// The XML declaration, once it has been read.
    pub(crate) fn declaration(&self) -> Option<XmlDeclRef<'_>> {
        let d = self.st.declaration?;
        let (version, encoding) = self.st.decl_text.split_at(d.version_len);
        Some(XmlDeclRef {
            version,
            encoding: d.has_encoding.then_some(encoding),
            standalone: d.standalone,
        })
    }

    /// For a caller decoding the event returned last: its start and the
    /// version, to report as this layer's error what its checks rule out
    /// ([`Recheck`]).
    pub(crate) fn recheck(&self) -> Recheck {
        self.st.recheck()
    }

    /// What quick-xml detected, as a well-formedness error at quick-xml's
    /// error position (I/O errors stay quick-xml's).
    #[cold]
    #[inline(never)]
    fn quick_xml_error(&self, e: quick_xml::Error) -> WfError {
        self.st.quick_xml_error_at(e, self.inner.error_position())
    }

    /// The bytes `raw` of an event quick-xml refused as not UTF-8, read from
    /// the quick-xml offset `before`: see [`WfState::not_utf8`].
    #[cold]
    #[inline(never)]
    fn refused(&mut self, raw: &[u8], before: u64, e: quick_xml::Error) -> WfError {
        let (after, at) = (self.inner.buffer_position(), self.inner.error_position());
        self.st.not_utf8(raw, before, after, at, e)
    }
}

impl WfState {
    /// See [`WfReader::quick_xml_version`].
    fn quick_xml_version(&self) -> quick_xml::XmlVersion {
        match self.version {
            XmlVersion::V1_1 => quick_xml::XmlVersion::Explicit1_1,
            _ => quick_xml::XmlVersion::Implicit1_0,
        }
    }

    // ── Errors ───────────────────────────────────────────────────────────

    #[cold]
    #[inline(never)]
    fn nwf(&self, rule: R, pos: u64, message: impl Into<Box<str>>) -> WfError {
        WfError::NotWellFormed(NotWellFormed::new(
            rule,
            pos + self.bom,
            message,
            self.version,
        ))
    }

    #[cold]
    #[inline(never)]
    fn limit(&self, limit: ParseLimit, max: usize, found: usize, pos: u64) -> WfError {
        WfError::Limit(LimitExceeded::new(limit, max, found, pos + self.bom))
    }

    /// What quick-xml detected, as a well-formedness error at the quick-xml
    /// offset `pos` (I/O errors stay quick-xml's).
    #[cold]
    #[inline(never)]
    fn quick_xml_error_at(&self, e: quick_xml::Error, pos: u64) -> WfError {
        match e {
            quick_xml::Error::Syntax(SyntaxError::InvalidBangMarkup) => self.nwf(
                R::Markup,
                pos,
                "'<!' starts no comment, CDATA section or document type declaration",
            ),
            quick_xml::Error::Syntax(s) => {
                let what = match s {
                    SyntaxError::UnclosedPI => "a processing instruction",
                    SyntaxError::UnclosedXmlDecl => "the XML declaration",
                    SyntaxError::UnclosedComment => "a comment",
                    SyntaxError::UnclosedDoctype => "the document type declaration",
                    SyntaxError::UnclosedCData => "a CDATA section",
                    SyntaxError::UnclosedTag => "a tag",
                    _ => "an attribute value",
                };
                let inside = self.open_elements_shown();
                let message = if inside.is_empty() {
                    format!("the input ends inside {what}")
                } else {
                    format!("the input ends inside {what} in {inside}")
                };
                self.nwf(R::Truncated, pos, message)
            }
            quick_xml::Error::IllFormed(i) => match i {
                IllFormedError::MismatchedEndTag { expected, found } => {
                    let trimmed = found.trim_end_matches(['\u{85}', '\u{2028}', ' ', '\t', '\r', '\n']);
                    if self.version == XmlVersion::V1_1
                        && trimmed == expected
                        && found.contains(['\u{85}', '\u{2028}'])
                    {
                        self.nwf(
                            R::Xml11LineEndInMarkup,
                            pos,
                            format!("the end tag '</{found}>' uses an XML 1.1 line end as white space"),
                        )
                    } else {
                        self.nwf(
                            R::ElementTypeMatch,
                            pos,
                            format!("the end tag '</{found}>' does not match the open element '<{expected}>'"),
                        )
                    }
                }
                IllFormedError::UnmatchedEndTag(name) => self.nwf(
                    R::ElementTypeMatch,
                    pos,
                    format!("the end tag '</{name}>' closes no open element"),
                ),
                IllFormedError::MissingDoctypeName => self.nwf(
                    R::DocumentTypeDeclaration,
                    pos,
                    "a document type declaration without a name",
                ),
                IllFormedError::UnclosedReference => self.nwf(
                    R::Reference,
                    pos,
                    "an '&' that starts no reference ('&' Name ';' or a character reference); a literal '&' is written '&amp;'",
                ),
                IllFormedError::MissingEndTag(_) => self.nwf(
                    R::Truncated,
                    pos,
                    format!("the input ends inside {}", self.open_elements_shown()),
                ),
                IllFormedError::DoubleHyphenInComment => {
                    self.nwf(R::Comment, pos, "'--' inside a comment")
                }
                other => self.nwf(R::XmlDeclaration, pos, other.to_string()),
            },
            // An I/O error, and what `read_event_into` does not raise (the
            // decoding and normalization errors), as a caller's decoding
            // reports them.
            other => decoding_refusal(other, pos + self.bom, self.version),
        }
    }

    /// An event quick-xml refused because its bytes, `raw` (all of its
    /// markup, or all of its text), are not UTF-8: reported as the checks
    /// report it, so the rule, message and position do not depend on which
    /// layer saw the bytes first. The event is taken apart the way quick-xml
    /// does before it decodes (`ReaderState::emit_*`), and what quick-xml
    /// would have refused on the way — an end tag that matches no open
    /// element, an unclosed reference, a misspelled `<!` keyword — is
    /// refused as it is then. `before` is where the read started, `after`
    /// where quick-xml stopped and `error_at` its error position.
    #[cold]
    #[inline(never)]
    fn not_utf8(
        &mut self,
        raw: &[u8],
        before: u64,
        after: u64,
        error_at: u64,
        e: quick_xml::Error,
    ) -> WfError {
        let Some(start) = after
            .checked_sub(raw.len() as u64)
            .filter(|_| !raw.is_empty())
        else {
            // Not an event's bytes (a source that reports an encoding error
            // as its I/O error): as a caller's decoding reports it.
            return self.quick_xml_error_at(e, error_at);
        };
        let len = raw.len();
        let refused = |e: quick_xml::Error, pos: u64| Err((e, pos));
        let event: Result<Raw<'_>, (quick_xml::Error, u64)> = match raw {
            [b'<', b'!', b'-', ..] if raw.starts_with(b"<!--") && len >= 7 => {
                Ok(Raw::Comment(&raw[4..len - 3]))
            }
            [b'<', b'!', b'-', ..] => refused(SyntaxError::UnclosedComment.into(), start),
            [b'<', b'!', b'[', ..] if raw.starts_with(b"<![CDATA[") && len >= 12 => {
                Ok(Raw::CData(&raw[9..len - 3]))
            }
            [b'<', b'!', b'[', ..] => refused(SyntaxError::UnclosedCData.into(), start),
            [b'<', b'!', b'D' | b'd', ..]
                if len >= 10 && raw[..9].eq_ignore_ascii_case(b"<!DOCTYPE") =>
            {
                match raw[9..len - 1].iter().position(|&b| !is_quick_xml_space(b)) {
                    Some(s) => Ok(Raw::DocType(&raw[9 + s..len - 1])),
                    None => refused(IllFormedError::MissingDoctypeName.into(), after - 1),
                }
            }
            [b'<', b'!', b'D' | b'd', ..] => refused(SyntaxError::UnclosedDoctype.into(), start),
            [b'<', b'/', ..] => {
                // quick-xml compared the name with the open element's and
                // named the end tag with its decoded name, which bytes that
                // are not UTF-8 left empty.
                match self.open_at.last() {
                    Some(&at) => refused(
                        IllFormedError::MismatchedEndTag {
                            expected: String::from_utf8_lossy(self.innermost_name(at)).into_owned(),
                            found: String::new(),
                        }
                        .into(),
                        start,
                    ),
                    None => refused(IllFormedError::UnmatchedEndTag(String::new()).into(), start),
                }
            }
            [b'<', b'?', ..] if len > 3 => {
                let content = &raw[2..len - 2];
                if content.starts_with(b"xml")
                    && (content.len() == 3 || is_quick_xml_space(content[3]))
                {
                    Ok(Raw::Decl(content))
                } else {
                    Ok(Raw::Pi(content))
                }
            }
            [b'<', ..] if raw.ends_with(b"/>") && len >= 3 => Ok(Raw::Empty(&raw[1..len - 2])),
            [b'<', ..] if len >= 2 => Ok(Raw::Start(&raw[1..len - 1])),
            [b'&', ..] if raw.ends_with(b";") && len >= 2 => Ok(Raw::Ref(&raw[1..len - 1])),
            [b'&', ..] => refused(IllFormedError::UnclosedReference.into(), start),
            // Markup quick-xml reads to its `>`, so not a lone `<`.
            [b'<', ..] => return self.bad_bytes(raw, start),
            _ => Ok(Raw::Text(raw)),
        };
        let found = match event {
            Ok(event) => self.check(event, before, after, false),
            Err((e, pos)) => Err(self.quick_xml_error_at(e, pos)),
        };
        match found {
            Err(e) => e,
            // Every check reads all of its event's bytes, so this is not
            // reached; were it, the bytes are still refused.
            Ok(()) => self.bad_bytes(raw, start),
        }
    }

    /// The first byte of `raw` (at `start`) that is not UTF-8, refused.
    #[cold]
    #[inline(never)]
    fn bad_bytes(&self, raw: &[u8], start: u64) -> WfError {
        self.bad_utf8(start + find_bad_utf8(raw).unwrap_or(0) as u64)
    }

    /// The name of the innermost open element, `at` being the last entry of
    /// `open_at`.
    fn innermost_name(&self, at: usize) -> &[u8] {
        if self.names_in_input {
            &self.open
        } else {
            &self.open[at..]
        }
    }

    /// The innermost open element and how many are open: "the element 'p:b'
    /// (2 elements not closed)"; empty when none is open.
    fn open_elements_shown(&self) -> String {
        match self.open_at.last() {
            None => String::new(),
            Some(&at) => format!(
                "the element '{}' ({} element{} not closed)",
                shown(self.innermost_name(at)),
                self.open_at.len(),
                if self.open_at.len() == 1 { "" } else { "s" }
            ),
        }
    }

    /// For a caller decoding the event returned last: its start and the
    /// version, to report as this layer's error what its checks rule out
    /// ([`Recheck`]).
    fn recheck(&self) -> Recheck {
        Recheck {
            pos: self.last_start + self.bom,
            version: self.version,
        }
    }

    #[cold]
    #[inline(never)]
    fn bad_utf8(&self, pos: u64) -> WfError {
        self.nwf(
            R::Encoding,
            pos,
            "bytes that are not UTF-8 (XML 1.0 §4.3.3: a fatal error; the readers read UTF-8)",
        )
    }

    /// The error for the byte at `c[j]`, which is neither the white space,
    /// the name character nor the delimiter that was expected: bytes that are
    /// not UTF-8, an XML 1.1 line end, or `otherwise`.
    #[cold]
    #[inline(never)]
    fn unexpected(&self, c: &[u8], j: usize, base: u64, otherwise: (R, String)) -> WfError {
        if j < c.len() && c[j] >= 0x80 && decode_at(c, j).is_none() {
            return self.bad_utf8(base + j as u64);
        }
        if self.version == XmlVersion::V1_1 && xml11_line_end_at(c, j).is_some() {
            return self.nwf(
                R::Xml11LineEndInMarkup,
                base + j as u64,
                "a NEL or LINE SEPARATOR used as white space inside markup (XML 1.1 reads it as a line feed; this reader does not support it there)",
            );
        }
        self.nwf(otherwise.0, base + j as u64, otherwise.1)
    }

    #[inline]
    fn count_node(&mut self, pos: u64) -> Result<(), WfError> {
        self.nodes += 1;
        if self.nodes > self.max.nodes {
            return Err(self.limit(ParseLimit::Nodes, self.max.nodes, self.nodes, pos));
        }
        Ok(())
    }

    #[inline]
    fn is_xml_char(&self, v: u32) -> bool {
        if self.version == XmlVersion::V1_1 {
            is_char11(v)
        } else {
            is_char(v)
        }
    }

    /// The first character of `b` that is not allowed raw.
    #[inline]
    fn find_raw_non_char(&self, b: &[u8]) -> Option<usize> {
        if self.version == XmlVersion::V1_1 {
            find_non_char11(b)
        } else {
            find_non_char(b)
        }
    }

    // ── Dispatch ─────────────────────────────────────────────────────────

    #[inline]
    fn check(
        &mut self,
        event: Raw<'_>,
        before: u64,
        after: u64,
        utf8_checked: bool,
    ) -> Result<(), WfError> {
        // Offsets of an event's content: quick-xml hands out what is between
        // the markup delimiters, so the start is the end less the length.
        let len = |b: &[u8]| b.len() as u64;
        match event {
            Raw::Text(t) => {
                self.last_start = after - len(t);
                self.check_text(t, self.last_start, utf8_checked)
            }
            Raw::Ref(r) => {
                self.last_start = after - len(r) - 2;
                self.check_reference_event(r, self.last_start)
            }
            Raw::Start(e) => {
                self.run = None;
                self.last_start = after - len(e) - 2;
                self.check_start(e, self.last_start, false, utf8_checked)
            }
            Raw::Empty(e) => {
                self.run = None;
                self.last_start = after - len(e) - 3;
                self.check_start(e, self.last_start, true, utf8_checked)
            }
            Raw::End => {
                self.run = None;
                self.last_start = before;
                if let Some(at) = self.open_at.pop() {
                    if !self.names_in_input {
                        self.open.truncate(at);
                    }
                }
                self.scope.pop(self.depth);
                self.depth = self.depth.saturating_sub(1);
                if self.depth == 0 {
                    self.phase = Phase::Epilog;
                }
                Ok(())
            }
            _ => {
                self.run = None;
                self.check_other(event, before, after, utf8_checked)
            }
        }
    }

    /// The events other than text, references and tags.
    fn check_other(
        &mut self,
        event: Raw<'_>,
        before: u64,
        after: u64,
        utf8_checked: bool,
    ) -> Result<(), WfError> {
        let len = |b: &[u8]| b.len() as u64;
        match event {
            Raw::CData(c) => {
                self.last_start = after - len(c) - 12;
                self.check_cdata(c, self.last_start, utf8_checked)
            }
            Raw::Comment(c) => {
                self.last_start = after - len(c) - 7;
                self.check_comment(c, self.last_start, utf8_checked)
            }
            Raw::Pi(p) => {
                self.last_start = after - len(p) - 4;
                self.check_pi(p, self.last_start, utf8_checked)
            }
            Raw::Decl(d) => {
                self.last_start = after - len(d) - 4;
                self.check_decl(d, self.last_start)
            }
            Raw::DocType(t) => {
                self.last_start = before;
                self.check_doctype(t, before, after, utf8_checked)
            }
            Raw::Eof => {
                self.last_start = after;
                if self.depth > 0 {
                    return Err(self.nwf(
                        R::Truncated,
                        after,
                        format!("the input ends inside {}", self.open_elements_shown()),
                    ));
                }
                if self.phase == Phase::Prolog {
                    return Err(self.nwf(R::Document, after, "the document has no root element"));
                }
                Ok(())
            }
            Raw::Text(_) | Raw::Ref(_) | Raw::Start(_) | Raw::Empty(_) | Raw::End => {
                unreachable!("handled by `check`")
            }
        }
    }

    // ── Character data ───────────────────────────────────────────────────

    #[inline]
    fn check_text(&mut self, t: &[u8], start: u64, utf8_checked: bool) -> Result<(), WfError> {
        if self.depth == 0 {
            return self.check_misc_space(t, start);
        }
        let issue = if self.version == XmlVersion::V1_1 {
            self.last_text_flags = TEXT_CR | TEXT_NON_WS;
            if !utf8_checked {
                if let Some(i) = find_bad_utf8(t) {
                    return Err(self.bad_utf8(start + i as u64));
                }
            }
            find_text_issue11(t)
        } else if utf8_checked {
            // One pass for the characters XML 1.0 refuses, `]]>`, and what
            // the driver asks of the text afterwards.
            let (issue, flags) = find_text_issue_utf8(t);
            self.last_text_flags = flags;
            issue
        } else {
            // Bytes that quick-xml refused to decode (`not_utf8`): the
            // encoding is checked here too.
            let (issue, high) = find_text_issue(t);
            if high {
                if let Some(i) = find_bad_utf8(t) {
                    return Err(self.bad_utf8(start + i as u64));
                }
            }
            issue
        };
        if let Some((i, rule)) = issue {
            let message = match rule {
                R::CharData => "']]>' in character data".to_string(),
                _ => non_char_message(t, i),
            };
            return Err(self.nwf(rule, start + i as u64, message));
        }
        self.extend_run(start, t.len())
    }

    /// Text outside the root element: white space only (\[27\] `Misc`), and a
    /// UTF-8 BOM at the very start that quick-xml did not remove.
    fn check_misc_space(&mut self, t: &[u8], start: u64) -> Result<(), WfError> {
        let (t, start) = if self.events == 0
            && start == 0
            && self.bom == 0
            && t.starts_with(&[0xEF, 0xBB, 0xBF])
        {
            // A BOM that arrived split across the source's first fills: it is
            // the encoding signature, not text (XML 1.0 §4.3.3), and an XML
            // declaration may follow it.
            self.decl_at = 3;
            if t.len() == 3 {
                self.count_event = false;
                return Ok(());
            }
            (&t[3..], start + 3)
        } else {
            (t, start)
        };
        let mut j = 0;
        while j < t.len() {
            if is_space(t[j]) {
                j += 1;
                continue;
            }
            // An XML 1.1 line end is a line feed there (XML 1.1 §2.11).
            match (self.version, xml11_line_end_at(t, j)) {
                (XmlVersion::V1_1, Some(n)) => j += n,
                _ => {
                    return Err(self.nwf(
                        R::Document,
                        start + j as u64,
                        "character data outside the root element",
                    ))
                }
            }
        }
        if t.len() > self.max.text {
            return Err(self.limit(ParseLimit::TextSize, self.max.text, t.len(), start));
        }
        Ok(())
    }

    #[inline]
    fn extend_run(&mut self, start: u64, bytes: usize) -> Result<(), WfError> {
        let (run_start, size) = match self.run {
            Some((s, n)) => (s, n + bytes),
            None => {
                self.count_node(start)?;
                (start, bytes)
            }
        };
        if size > self.max.text {
            return Err(self.limit(ParseLimit::TextSize, self.max.text, size, run_start));
        }
        self.run = Some((run_start, size));
        Ok(())
    }

    /// A reference in character data (`r` is between `&` and `;`).
    fn check_reference_event(&mut self, r: &[u8], start: u64) -> Result<(), WfError> {
        if self.depth == 0 {
            return Err(self.nwf(R::Document, start, "a reference outside the root element"));
        }
        if let Some(digits) = r.strip_prefix(b"#") {
            self.check_char_ref(digits, start)?;
        } else {
            self.check_entity_name(r, start)?;
        }
        self.extend_run(start, r.len() + 2)
    }

    /// The name of an entity reference at `start` (the `&`): a Name, and one
    /// of the five predefined entities (WFC: Entity Declared — no reader
    /// processes a DTD).
    fn check_entity_name(&self, name: &[u8], start: u64) -> Result<(), WfError> {
        if !is_name(name) {
            if find_bad_utf8(name).is_some() {
                return Err(self.bad_utf8(start + 1));
            }
            return Err(self.nwf(
                R::Reference,
                start,
                format!(
                    "'&{};' is not a reference ([68] EntityRef: '&' Name ';')",
                    shown(name)
                ),
            ));
        }
        if !matches!(name, b"amp" | b"lt" | b"gt" | b"apos" | b"quot") {
            return Err(self.nwf(
                R::EntityDeclared,
                start,
                format!(
                    "the entity '{}' is not declared (only amp, lt, gt, apos and quot are: the readers process no DTD)",
                    shown(name)
                ),
            ));
        }
        Ok(())
    }

    /// The digits of a character reference at `start` (the `&`).
    fn check_char_ref(&self, digits: &[u8], start: u64) -> Result<(), WfError> {
        match char_ref_value(digits) {
            None => Err(self.nwf(
                R::LegalCharacter,
                start,
                format!(
                    "'&#{};' is not a character reference ('&#' digits ';' or '&#x' hex digits ';')",
                    shown(digits)
                ),
            )),
            Some(v) if !self.is_xml_char(v) => Err(self.nwf(
                R::LegalCharacter,
                start,
                format!(
                    "'&#{};' refers to {}, which is not an XML character",
                    shown(digits),
                    code_point(v)
                ),
            )),
            Some(_) => Ok(()),
        }
    }

    fn check_cdata(&mut self, c: &[u8], start: u64, utf8_checked: bool) -> Result<(), WfError> {
        if self.depth == 0 {
            return Err(self.nwf(
                R::Document,
                start,
                "a CDATA section outside the root element",
            ));
        }
        if !utf8_checked {
            if let Some(i) = find_bad_utf8(c) {
                return Err(self.bad_utf8(start + 9 + i as u64));
            }
        }
        if let Some(i) = self.find_raw_non_char(c) {
            return Err(self.nwf(R::Char, start + 9 + i as u64, non_char_message(c, i)));
        }
        self.count_node(start)?;
        if c.len() > self.max.text {
            return Err(self.limit(ParseLimit::TextSize, self.max.text, c.len(), start));
        }
        Ok(())
    }

    fn check_comment(&mut self, c: &[u8], start: u64, utf8_checked: bool) -> Result<(), WfError> {
        if !utf8_checked {
            if let Some(i) = find_bad_utf8(c) {
                return Err(self.bad_utf8(start + 4 + i as u64));
            }
        }
        let issue = if self.version == XmlVersion::V1_1 {
            find_comment_issue11(c)
        } else {
            find_comment_issue(c)
        };
        if let Some((i, rule)) = issue {
            return Err(self.nwf(rule, start + 4 + i as u64, comment_message(c, i, rule)));
        }
        self.count_node(start)?;
        if c.len() > self.max.text {
            return Err(self.limit(ParseLimit::TextSize, self.max.text, c.len(), start));
        }
        Ok(())
    }

    fn check_pi(&mut self, p: &[u8], start: u64, utf8_checked: bool) -> Result<(), WfError> {
        let base = start + 2;
        if !utf8_checked {
            if let Some(i) = find_bad_utf8(p) {
                return Err(self.bad_utf8(base + i as u64));
            }
        }
        self.check_pi_content(p, base)?;
        let target_len = p.iter().position(|&b| is_space(b)).unwrap_or(p.len());
        if target_len > self.max.name {
            return Err(self.limit(ParseLimit::NameLength, self.max.name, target_len, base));
        }
        self.count_node(start)?;
        if p.len() > self.max.text {
            return Err(self.limit(ParseLimit::TextSize, self.max.text, p.len(), start));
        }
        Ok(())
    }

    /// \[16\] `PI`, \[17\] `PITarget` for the content between `<?` and `?>`
    /// (at `base`), as UTF-8.
    fn check_pi_content(&self, p: &[u8], base: u64) -> Result<(), WfError> {
        let Some(target) = scan_name(p, 0) else {
            return Err(self.nwf(
                R::Name,
                base,
                format!(
                    "the processing instruction target '{}' is not a Name",
                    shown(first_token(p))
                ),
            ));
        };
        if target.end < p.len() && !is_space(p[target.end]) {
            return Err(self.unexpected(
                p,
                target.end,
                base,
                (
                    R::ProcessingInstruction,
                    format!(
                        "the processing instruction target '{}' is followed by {}, not by white space",
                        shown(&p[..target.end]),
                        shown_at(p, target.end)
                    ),
                ),
            ));
        }
        let name = &p[..target.end];
        if name.eq_ignore_ascii_case(b"xml") {
            return Err(self.nwf(
                R::ProcessingInstruction,
                base,
                format!(
                    "'{}' is reserved: a processing instruction target is not 'xml' in any case",
                    shown(name)
                ),
            ));
        }
        if target.colons > 0 {
            return Err(self.nwf(
                R::QName,
                base,
                format!(
                    "the processing instruction target '{}' contains a colon (an NCName is required)",
                    shown(name)
                ),
            ));
        }
        if let Some(i) = self.find_raw_non_char(p) {
            return Err(self.nwf(R::Char, base + i as u64, non_char_message(p, i)));
        }
        Ok(())
    }

    // ── XML and document type declarations ───────────────────────────────

    /// `d` is the declaration between `<?` and `?>`, starting with `xml`.
    fn check_decl(&mut self, d: &[u8], start: u64) -> Result<(), WfError> {
        if self.events > 0 || start != self.decl_at {
            return Err(self.nwf(
                R::XmlDeclaration,
                start,
                "an XML declaration that is not at the start of the document",
            ));
        }
        let base = start + 2;
        let bad = |i: usize, m: &str| {
            let m = if d.windows(2).any(|w| w == [0xC2, 0x85])
                || d.windows(3).any(|w| w == [0xE2, 0x80, 0xA8])
            {
                "a NEL or LINE SEPARATOR inside the XML declaration (XML 1.1 §2.11: a fatal error)"
            } else {
                m
            };
            self.nwf(
                R::XmlDeclaration,
                base + i as u64,
                format!(
                    "{m} (the declaration is '<?xml' S version, then optionally S encoding, then optionally S standalone 'yes' or 'no')"
                ),
            )
        };
        let i = 3;
        let s = skip_space(d, i);
        if s == i || !d[s..].starts_with(b"version") {
            return Err(bad(s, "the XML declaration does not start with version"));
        }
        let (version, mut i) =
            pseudo_value(d, s + 7).ok_or_else(|| bad(s, "version has no quoted value"))?;
        let grammatical = version.len() > 2
            && version.starts_with(b"1.")
            && version[2..].iter().all(u8::is_ascii_digit);
        if !grammatical {
            return Err(bad(
                s,
                &format!(
                    "version '{}' is not a VersionNum ('1.' digits)",
                    shown(version)
                ),
            ));
        }
        let mut encoding = None;
        let s = skip_space(d, i);
        if s > i && d[s..].starts_with(b"encoding") {
            let (enc, j) =
                pseudo_value(d, s + 8).ok_or_else(|| bad(s, "encoding has no quoted value"))?;
            let grammatical = enc.first().is_some_and(u8::is_ascii_alphabetic)
                && enc
                    .iter()
                    .all(|&c| c.is_ascii_alphanumeric() || matches!(c, b'.' | b'_' | b'-'));
            if !grammatical {
                return Err(bad(
                    s,
                    &format!("encoding '{}' is not an EncName", shown(enc)),
                ));
            }
            encoding = Some(enc);
            i = j;
        }
        let mut standalone = None;
        let s = skip_space(d, i);
        if s > i && d[s..].starts_with(b"standalone") {
            let (sd, j) =
                pseudo_value(d, s + 10).ok_or_else(|| bad(s, "standalone has no quoted value"))?;
            standalone = match sd {
                b"yes" => Some(true),
                b"no" => Some(false),
                _ => {
                    return Err(bad(
                        s,
                        &format!("standalone is '{}', not 'yes' or 'no'", shown(sd)),
                    ))
                }
            };
            i = j;
        }
        let s = skip_space(d, i);
        if s != d.len() {
            return Err(bad(
                s,
                &format!("unexpected {} in the XML declaration", shown_at(d, s)),
            ));
        }
        // The grammar is ASCII, so these are UTF-8. Kept in one buffer, with
        // no string per pseudo-attribute.
        self.decl_text.clear();
        self.decl_text.push_str(&String::from_utf8_lossy(version));
        let version_len = self.decl_text.len();
        if let Some(encoding) = encoding {
            self.decl_text.push_str(&String::from_utf8_lossy(encoding));
        }
        self.version = if &self.decl_text[..version_len] == "1.1" {
            XmlVersion::V1_1
        } else {
            XmlVersion::V1_0
        };
        self.declaration = Some(DeclSeen {
            version_len,
            has_encoding: encoding.is_some(),
            standalone,
        });
        Ok(())
    }

    /// `t` is the declaration after `<!DOCTYPE` and white space, up to `>`.
    fn check_doctype(
        &mut self,
        t: &[u8],
        before: u64,
        after: u64,
        utf8_checked: bool,
    ) -> Result<(), WfError> {
        let name_pos = after - 1 - t.len() as u64;
        let trimming = self.trim;
        // With white space skipped before markup, `before` is where that
        // white space starts; the name's offset is exact either way.
        let pos = if trimming { name_pos } else { before };
        if self.phase != Phase::Prolog {
            return Err(self.nwf(
                R::DocumentTypeDeclaration,
                pos,
                "a document type declaration after the start of the root element (it belongs in the prolog)",
            ));
        }
        if self.seen_doctype {
            return Err(self.nwf(
                R::DocumentTypeDeclaration,
                pos,
                "a second document type declaration",
            ));
        }
        self.seen_doctype = true;
        if !trimming && after - before == t.len() as u64 + 10 {
            // `<!DOCTYPE` + content + `>`: no white space after the keyword
            // (an XML 1.1 line end there is named as such).
            return Err(self.unexpected(
                t,
                0,
                before + 9,
                (
                    R::DocumentTypeDeclaration,
                    "'<!DOCTYPE' is not followed by white space".into(),
                ),
            ));
        }
        if t.len() > self.max.text {
            return Err(self.limit(ParseLimit::TextSize, self.max.text, t.len(), name_pos));
        }
        if !utf8_checked {
            if let Some(i) = find_bad_utf8(t) {
                return Err(self.bad_utf8(name_pos + i as u64));
            }
        }
        if let Some(i) = self.find_raw_non_char(t) {
            return Err(self.nwf(R::Char, name_pos + i as u64, non_char_message(t, i)));
        }
        self.check_doctypedecl(t, name_pos)?;
        self.doctype_pending = Some(PendingDoctype {
            before,
            after,
            len: t.len(),
            hash: fnv1a(t),
        });
        Ok(())
    }

    /// \[28\] `doctypedecl` after `'<!DOCTYPE' S`: `Name (S ExternalID)? S?
    /// ('[' intSubset ']' S?)?` — the internal subset read for balance
    /// (literals, comments, PIs, markup declarations, parameter-entity
    /// references), its declarations not processed.
    fn check_doctypedecl(&self, t: &[u8], base: u64) -> Result<(), WfError> {
        let dtd = |i: usize, m: String| self.nwf(R::DocumentTypeDeclaration, base + i as u64, m);
        let Some(name) = scan_name(t, 0) else {
            return Err(self.nwf(
                R::Name,
                base,
                format!(
                    "the document type name '{}' is not a Name",
                    shown(first_token(t))
                ),
            ));
        };
        let mut i = name.end;
        if i < t.len() && !is_space(t[i]) && t[i] != b'[' {
            return Err(self.unexpected(
                t,
                i,
                base,
                (
                    R::DocumentTypeDeclaration,
                    format!("the document type name is followed by {}", shown_at(t, i)),
                ),
            ));
        }
        let s = skip_space(t, i);
        if s > i && (t[s..].starts_with(b"SYSTEM") || t[s..].starts_with(b"PUBLIC")) {
            let public = t[s..].starts_with(b"PUBLIC");
            let mut j = s + 6;
            let k = skip_space(t, j);
            if k == j {
                return Err(self.unexpected(
                    t,
                    j,
                    base,
                    (
                        R::DocumentTypeDeclaration,
                        format!(
                            "{} is not followed by white space and a literal",
                            if public { "PUBLIC" } else { "SYSTEM" }
                        ),
                    ),
                ));
            }
            j = k;
            if public {
                let Some((lit, end)) = quoted_literal(t, j) else {
                    return Err(dtd(
                        j,
                        "PUBLIC is not followed by a quoted public identifier ([12] PubidLiteral)"
                            .into(),
                    ));
                };
                if let Some(p) = lit.iter().position(|&c| !is_pubid_char(c)) {
                    return Err(dtd(
                        j + 1 + p,
                        format!(
                            "{} is not allowed in a public identifier ([13] PubidChar)",
                            shown_at(lit, p)
                        ),
                    ));
                }
                let k = skip_space(t, end);
                if k == end {
                    return Err(self.unexpected(
                        t,
                        end,
                        base,
                        (
                            R::DocumentTypeDeclaration,
                            "the public identifier is not followed by white space and a system literal"
                                .into(),
                        ),
                    ));
                }
                j = k;
            }
            let Some((_, end)) = quoted_literal(t, j) else {
                return Err(dtd(
                    j,
                    "a system literal is not quoted ([11] SystemLiteral)".into(),
                ));
            };
            i = end;
        } else if s < t.len() && t[s] != b'[' {
            return Err(self.unexpected(
                t,
                s,
                base,
                (
                    R::DocumentTypeDeclaration,
                    format!(
                        "{} where an external identifier or '[' was expected",
                        shown_at(t, s)
                    ),
                ),
            ));
        }
        let s = skip_space(t, i);
        if s < t.len() && t[s] == b'[' {
            i = self.check_internal_subset(t, s + 1, base)?;
        } else if s < t.len() {
            return Err(self.unexpected(
                t,
                s,
                base,
                (
                    R::DocumentTypeDeclaration,
                    format!("{} where '[' or '>' was expected", shown_at(t, s)),
                ),
            ));
        }
        let s = skip_space(t, i);
        if s != t.len() {
            return Err(self.unexpected(
                t,
                s,
                base,
                (
                    R::DocumentTypeDeclaration,
                    format!("{} after the internal subset", shown_at(t, s)),
                ),
            ));
        }
        Ok(())
    }

    /// The internal subset from `t[i]` (after `[`): the offset after its `]`.
    fn check_internal_subset(&self, t: &[u8], mut i: usize, base: u64) -> Result<usize, WfError> {
        let dtd = |i: usize, m: String| self.nwf(R::DocumentTypeDeclaration, base + i as u64, m);
        loop {
            i = skip_space(t, i);
            let rest = &t[i.min(t.len())..];
            if rest.is_empty() {
                return Err(dtd(i, "the internal subset is not closed by ']'".into()));
            }
            if rest[0] == b']' {
                return Ok(i + 1);
            }
            if rest[0] == b'%' {
                // [69] PEReference ::= '%' Name ';'
                match scan_name(t, i + 1) {
                    Some(n) if t.get(n.end) == Some(&b';') => i = n.end + 1,
                    _ => {
                        return Err(dtd(
                            i,
                            "'%' does not start a parameter-entity reference ('%' Name ';')".into(),
                        ))
                    }
                }
                continue;
            }
            if rest.starts_with(b"<!--") {
                let Some(end) = find(t, i + 4, b"-->") else {
                    return Err(dtd(
                        i,
                        "a comment in the internal subset is not closed".into(),
                    ));
                };
                let body = &t[i + 4..end];
                if let Some(p) = find(body, 0, b"--").or(if body.ends_with(b"-") {
                    Some(body.len() - 1)
                } else {
                    None
                }) {
                    return Err(self.nwf(
                        R::Comment,
                        base + (i + 4 + p) as u64,
                        comment_message(body, p, R::Comment),
                    ));
                }
                i = end + 3;
                continue;
            }
            if rest.starts_with(b"<?") {
                let Some(end) = find(t, i + 2, b"?>") else {
                    return Err(dtd(
                        i,
                        "a processing instruction in the internal subset is not closed".into(),
                    ));
                };
                self.check_pi_content(&t[i + 2..end], base + (i + 2) as u64)?;
                i = end + 2;
                continue;
            }
            let decl = [&b"<!ELEMENT"[..], b"<!ATTLIST", b"<!ENTITY", b"<!NOTATION"]
                .into_iter()
                .find(|k| rest.starts_with(k) && rest.get(k.len()).copied().is_some_and(is_space));
            let Some(keyword) = decl else {
                let what = (
                    R::DocumentTypeDeclaration,
                    format!(
                        "'{}' is not a markup declaration, comment, processing instruction or parameter-entity reference",
                        shown(first_token(rest))
                    ),
                );
                // A keyword followed by something other than white space: an
                // XML 1.1 line end there is named as such.
                if let Some(k) = [&b"<!ELEMENT"[..], b"<!ATTLIST", b"<!ENTITY", b"<!NOTATION"]
                    .into_iter()
                    .find(|k| rest.starts_with(k))
                {
                    let j = i + k.len();
                    if self.version == XmlVersion::V1_1 && xml11_line_end_at(t, j).is_some() {
                        return Err(self.unexpected(t, j, base, what));
                    }
                }
                return Err(self.nwf(what.0, base + i as u64, what.1));
            };
            // To the `>` that ends the declaration, past quoted literals.
            let mut j = i + keyword.len();
            loop {
                match t.get(j) {
                    None => return Err(dtd(i, "a markup declaration is not closed by '>'".into())),
                    Some(b'>') => break,
                    Some(&q @ (b'"' | b'\'')) => match t[j + 1..].iter().position(|&c| c == q) {
                        Some(p) => j += p + 2,
                        None => return Err(dtd(j, "a literal is not closed".into())),
                    },
                    Some(b'<') => return Err(dtd(j, "'<' inside a markup declaration".into())),
                    Some(_) => j += 1,
                }
            }
            i = j + 1;
        }
    }

    /// The markup of the declaration in `p`, if `buf` holds it.
    fn check_doctype_markup(&self, buf: &[u8], p: PendingDoctype) -> Result<(), WfError> {
        // Only the buffer the declaration was read into is looked at: one
        // that does not end in its content and `>` is another caller's.
        let fits = buf.len() >= p.len + 10
            && buf.last() == Some(&b'>')
            && fnv1a(&buf[buf.len() - 1 - p.len..buf.len() - 1]) == p.hash;
        if !fits {
            return Ok(());
        }
        let start = p.after.saturating_sub(buf.len() as u64);
        if !buf.starts_with(b"<!DOCTYPE") {
            return Err(self.nwf(
                R::DocumentTypeDeclaration,
                start,
                format!(
                    "'{}' is not '<!DOCTYPE' (the keyword is upper case)",
                    shown(&buf[..9])
                ),
            ));
        }
        if !is_space(buf[9]) {
            return Err(self.unexpected(
                buf,
                9,
                start,
                (
                    R::DocumentTypeDeclaration,
                    "'<!DOCTYPE' is not followed by white space".into(),
                ),
            ));
        }
        Ok(())
    }

    // ── Start tags ───────────────────────────────────────────────────────

    /// `c` is the tag between `<` and `>` (or `/>`); `start` is its `<`.
    fn check_start(
        &mut self,
        c: &[u8],
        start: u64,
        is_empty: bool,
        utf8_checked: bool,
    ) -> Result<(), WfError> {
        let base = start + 1;
        if self.depth == 0 && self.phase == Phase::Epilog {
            return Err(self.nwf(
                R::Document,
                start,
                "a second element after the root element",
            ));
        }
        let Some(name) = scan_name(c, 0) else {
            return Err(self.unexpected(
                c,
                0,
                base,
                (
                    R::Name,
                    format!(
                        "'<' is followed by {}, not by an element name; a literal '<' is written '&lt;'",
                        shown_at(c, 0)
                    ),
                ),
            ));
        };
        // A tag that is all name, without a prefix (`<price>`, `<item/>`):
        // there is no attribute to check, no namespace declaration, and no
        // prefix to find a binding for. The limits are checked in the order
        // of the general path below.
        if name.end == c.len() && name.first_colon.is_none() {
            if name.end > self.max.name {
                return Err(self.limit(ParseLimit::NameLength, self.max.name, name.end, base));
            }
            if self.depth + 1 > self.max.depth {
                return Err(self.limit(ParseLimit::Depth, self.max.depth, self.depth + 1, start));
            }
            self.count_node(start)?;
            if !self.attrs.is_empty() {
                self.attrs.clear();
            }
            self.name_colon = None;
            self.declarations = 0;
            if is_empty {
                if self.depth == 0 {
                    self.phase = Phase::Epilog;
                }
            } else {
                self.depth += 1;
                self.phase = Phase::Root;
                if self.names_in_input {
                    self.open_at.push((start + 1 + self.bom) as usize);
                } else {
                    self.open_at.push(self.open.len());
                    self.open.extend_from_slice(&c[..name.end]);
                }
            }
            return Ok(());
        }
        if name.end < c.len() && !is_space(c[name.end]) {
            return Err(self.unexpected(
                c,
                name.end,
                base,
                (
                    R::StartTag,
                    format!(
                        "the element name '{}' is followed by {}, not by white space, '>' or '/>'",
                        shown(&c[..name.end]),
                        shown_at(c, name.end)
                    ),
                ),
            ));
        }
        self.check_qname(c, 0, &name, "element", base)?;
        if name.colons == 1 && &c[..name.first_colon.unwrap_or(0)] == b"xmlns" {
            return Err(self.nwf(
                R::ReservedPrefix,
                base,
                "an element name with the prefix 'xmlns'",
            ));
        }
        if name.end > self.max.name {
            return Err(self.limit(ParseLimit::NameLength, self.max.name, name.end, base));
        }
        if self.depth + 1 > self.max.depth {
            return Err(self.limit(ParseLimit::Depth, self.max.depth, self.depth + 1, start));
        }
        self.count_node(start)?;

        self.attrs.clear();
        let mut attributes = 0usize;
        let mut declarations = 0usize;
        let mut prefixed = 0usize;
        let mut i = name.end;
        loop {
            let s = i;
            i = skip_space(c, i);
            if i >= c.len() {
                break;
            }
            if i == s {
                return Err(self.unexpected(
                    c,
                    i,
                    base,
                    (
                        R::StartTag,
                        format!(
                            "{} is not preceded by white space ([40] STag: (S Attribute)*)",
                            shown_at(c, i)
                        ),
                    ),
                ));
            }
            let key_start = i;
            let Some(key) = scan_name(c, i) else {
                // A name character that cannot start a name is a bad name;
                // anything else is a stray character in the tag.
                let rule = match decode_at_or_ascii(c, i) {
                    Some(cp) if is_name_char(cp) => R::Name,
                    _ => R::StartTag,
                };
                return Err(self.unexpected(
                    c,
                    i,
                    base,
                    (
                        rule,
                        format!("{} does not start an attribute name", shown_at(c, i)),
                    ),
                ));
            };
            i = skip_space(c, key.end);
            if c.get(i) != Some(&b'=') {
                return Err(self.unexpected(
                    c,
                    i,
                    base,
                    (
                        R::StartTag,
                        format!(
                            "the attribute name '{}' is followed by {}, not by '='",
                            shown(&c[key_start..key.end]),
                            shown_at(c, i)
                        ),
                    ),
                ));
            }
            i = skip_space(c, i + 1);
            let quote = match c.get(i) {
                Some(&q @ (b'"' | b'\'')) => q,
                _ => {
                    return Err(self.unexpected(
                        c,
                        i,
                        base,
                        (
                            R::StartTag,
                            format!(
                                "the value of attribute '{}' is not quoted",
                                shown(&c[key_start..key.end])
                            ),
                        ),
                    ))
                }
            };
            let value_start = i + 1;
            let (value_end, needs_normalization) = if self.version == XmlVersion::V1_1 {
                self.scan_value11(c, value_start, quote, base)?
            } else if utf8_checked {
                self.scan_value(c, value_start, quote, base)?
            } else {
                self.scan_value_unchecked_utf8(c, value_start, quote, base)?
            };
            i = value_end + 1;
            self.check_qname(c, key_start, &key, "attribute", base)?;
            let key_pos = base + key_start as u64;
            let qname = &c[key_start..key.end];
            let value_len = value_end - value_start;
            if value_len > self.max.value {
                return Err(self.limit(
                    ParseLimit::AttributeValueSize,
                    self.max.value,
                    value_len,
                    key_pos,
                ));
            }
            let kind = if key.colons == 0 && qname == b"xmlns" {
                AttrKind::DefaultNamespace
            } else if key.first_colon == Some(key_start + 5) && qname.starts_with(b"xmlns") {
                AttrKind::PrefixNamespace
            } else {
                AttrKind::Attribute
            };
            let span = AttrSpan {
                key: (key_start, key.end),
                colon: key.first_colon,
                value: (value_start, value_end),
                kind,
                needs_normalization,
            };
            if kind == AttrKind::Attribute {
                attributes += 1;
                if attributes > self.max.attributes {
                    return Err(self.limit(
                        ParseLimit::Attributes,
                        self.max.attributes,
                        attributes,
                        key_pos,
                    ));
                }
                if qname.len() > self.max.name {
                    return Err(self.limit(
                        ParseLimit::NameLength,
                        self.max.name,
                        qname.len(),
                        key_pos,
                    ));
                }
                if key.first_colon.is_some() {
                    prefixed += 1;
                }
            } else {
                declarations += 1;
                if declarations > self.max.declarations {
                    return Err(self.limit(
                        ParseLimit::NamespaceDeclarations,
                        self.max.declarations,
                        declarations,
                        key_pos,
                    ));
                }
                let prefix_len = span.prefix(c).len();
                if prefix_len > self.max.name {
                    return Err(self.limit(
                        ParseLimit::NameLength,
                        self.max.name,
                        prefix_len,
                        key_pos,
                    ));
                }
                if value_len > self.max.uri {
                    return Err(self.limit(
                        ParseLimit::NamespaceUriLength,
                        self.max.uri,
                        value_len,
                        key_pos,
                    ));
                }
                self.check_declaration(c, &span, key_pos)?;
            }
            self.count_node(key_pos)?;
            self.attrs.push(span);
        }

        if self.attrs.len() >= 2 {
            self.check_unique_att_spec(c, base)?;
        }
        self.name_colon = name.first_colon;
        self.declarations = declarations;
        let depth = self.depth + 1;
        if declarations > 0 {
            self.push_declarations(c, depth, start)?;
        }
        if name.colons == 1 || prefixed > 0 {
            self.check_prefixes_declared(c, &name, base)?;
        }
        if prefixed >= 2 {
            self.check_attributes_unique(c, base)?;
        }
        if is_empty {
            if declarations > 0 {
                self.scope.pop(depth);
            }
            if self.depth == 0 {
                self.phase = Phase::Epilog;
            }
        } else {
            self.depth = depth;
            self.phase = Phase::Root;
            if self.names_in_input {
                // The name starts after the `<`, in input offsets.
                self.open_at.push((start + 1 + self.bom) as usize);
            } else {
                self.open_at.push(self.open.len());
                self.open.extend_from_slice(&c[..name.end]);
            }
        }
        Ok(())
    }

    /// Namespaces in XML 1.0 §4 \[7\] `QName`: no colon, or one between two
    /// non-empty parts (each then an `NCName`, the name being a `Name`).
    fn check_qname(
        &self,
        c: &[u8],
        start: usize,
        name: &NameScan,
        what: &str,
        base: u64,
    ) -> Result<(), WfError> {
        // The prefix starts where the name does, with a NameStartChar; the
        // local part must start with one too ([4] NCName).
        let ok = match name.first_colon {
            None => true,
            Some(colon) => {
                name.colons == 1
                    && colon > start
                    && colon + 1 < name.end
                    && decode_at_or_ascii(c, colon + 1).is_some_and(is_name_start)
            }
        };
        if ok {
            return Ok(());
        }
        Err(self.nwf(
            R::QName,
            base + start as u64,
            format!(
                "the {what} name '{}' is not a qualified name (Prefix ':' LocalPart, each an NCName)",
                shown(&c[start..name.end])
            ),
        ))
    }

    /// An attribute value from `c[start]` to the closing `quote`, in bytes
    /// that are UTF-8: the offset of that quote, and whether the value needs
    /// normalization (it holds a reference, tab, line feed or carriage
    /// return). Checks `<`, every reference, and \[2\] `Char`: of the
    /// characters beyond ASCII only U+FFFE and U+FFFF are refused, and both
    /// start with the byte `0xEF`, so no other byte from `0x80` is looked at.
    #[inline]
    fn scan_value(
        &self,
        c: &[u8],
        start: usize,
        quote: u8,
        base: u64,
    ) -> Result<(usize, bool), WfError> {
        let stop = if quote == b'"' {
            &ATTR_DQUOTE_STOP
        } else {
            &ATTR_SQUOTE_STOP
        };
        let len = c.len();
        let mut j = start;
        let mut normalize = false;
        loop {
            // Sixteen bytes at a time while none of them needs a look (a
            // loop the compiler turns into vector instructions), then byte
            // by byte to the one that does.
            let (chunks, _) = c[j..].as_chunks::<16>();
            for chunk in chunks {
                let mut flag = false;
                for &b in chunk {
                    flag |= (b == quote) | (b == b'<') | (b == b'&') | (b < 0x20) | (b == 0xEF);
                }
                if flag {
                    break;
                }
                j += 16;
            }
            while j < len && stop[c[j] as usize] == 0 {
                j += 1;
            }
            if j >= len {
                return Err(self.nwf(
                    R::StartTag,
                    base + start as u64 - 1,
                    "an attribute value is not terminated",
                ));
            }
            let b = c[j];
            if b == quote {
                return Ok((j, normalize));
            }
            match b {
                b'<' => {
                    return Err(self.nwf(
                        R::AttributeValue,
                        base + j as u64,
                        "'<' in an attribute value (it is written '&lt;')",
                    ))
                }
                b'&' => {
                    normalize = true;
                    j = self.check_value_reference(c, j, quote, base)?;
                }
                b'\t' | b'\n' | b'\r' => {
                    normalize = true;
                    j += 1;
                }
                0..=0x1F => return Err(self.nwf(R::Char, base + j as u64, non_char_message(c, j))),
                0xEF => {
                    if c.get(j + 1) == Some(&0xBF) && matches!(c.get(j + 2), Some(0xBE | 0xBF)) {
                        return Err(self.nwf(R::Char, base + j as u64, non_char_message(c, j)));
                    }
                    j += 1;
                }
                _ => unreachable!("the stop table has no other byte"),
            }
        }
    }

    /// [`scan_value`](Self::scan_value) for bytes that quick-xml refused to
    /// decode (`not_utf8`): every sequence beyond ASCII is decoded, and the
    /// first that is not UTF-8 is reported where it starts (`R::Encoding`).
    #[cold]
    #[inline(never)]
    fn scan_value_unchecked_utf8(
        &self,
        c: &[u8],
        start: usize,
        quote: u8,
        base: u64,
    ) -> Result<(usize, bool), WfError> {
        let mut j = start;
        let mut normalize = false;
        loop {
            while j + 16 <= c.len() {
                let mut flag = false;
                for &b in &c[j..j + 16] {
                    // `b < 0x20 || b >= 0x80` in one comparison.
                    flag |=
                        (b == quote) | (b == b'<') | (b == b'&') | (b.wrapping_sub(0x20) >= 0x60);
                }
                if flag {
                    break;
                }
                j += 16;
            }
            let Some(&b) = c.get(j) else {
                return Err(self.nwf(
                    R::StartTag,
                    base + start as u64 - 1,
                    "an attribute value is not terminated",
                ));
            };
            match b {
                _ if b == quote => return Ok((j, normalize)),
                b'<' => {
                    return Err(self.nwf(
                        R::AttributeValue,
                        base + j as u64,
                        "'<' in an attribute value (it is written '&lt;')",
                    ))
                }
                b'&' => {
                    normalize = true;
                    j = self.check_value_reference(c, j, quote, base)?;
                }
                b'\t' | b'\n' | b'\r' => {
                    normalize = true;
                    j += 1
                }
                0..=0x1F => return Err(self.nwf(R::Char, base + j as u64, non_char_message(c, j))),
                0x80.. => match decode_at(c, j) {
                    Some((0xFFFE | 0xFFFF, _)) => {
                        return Err(self.nwf(R::Char, base + j as u64, non_char_message(c, j)))
                    }
                    Some((_, n)) => j += n,
                    None => return Err(self.bad_utf8(base + j as u64)),
                },
                _ => j += 1,
            }
        }
    }

    /// [`scan_value`](Self::scan_value) with the XML 1.1 rules: the
    /// restricted characters (\[2a\]) are refused raw, a NEL or LINE
    /// SEPARATOR is a line end (normalized to a space).
    #[cold]
    #[inline(never)]
    fn scan_value11(
        &self,
        c: &[u8],
        start: usize,
        quote: u8,
        base: u64,
    ) -> Result<(usize, bool), WfError> {
        let mut j = start;
        let mut normalize = false;
        loop {
            let Some(&b) = c.get(j) else {
                return Err(self.nwf(
                    R::StartTag,
                    base + start as u64 - 1,
                    "an attribute value is not terminated",
                ));
            };
            match b {
                _ if b == quote => return Ok((j, normalize)),
                b'<' => {
                    return Err(self.nwf(
                        R::AttributeValue,
                        base + j as u64,
                        "'<' in an attribute value (it is written '&lt;')",
                    ))
                }
                b'&' => {
                    normalize = true;
                    j = self.check_value_reference(c, j, quote, base)?;
                }
                b'\t' | b'\n' | b'\r' => {
                    normalize = true;
                    j += 1
                }
                0..=0x1F | 0x7F => {
                    return Err(self.nwf(R::Char, base + j as u64, non_char_message(c, j)))
                }
                0x80.. => match decode_at(c, j) {
                    Some((0x85 | 0x2028, n)) => {
                        normalize = true;
                        j += n
                    }
                    Some((0x80..=0x9F | 0xFFFE | 0xFFFF, _)) => {
                        return Err(self.nwf(R::Char, base + j as u64, non_char_message(c, j)))
                    }
                    Some((_, n)) => j += n,
                    None => return Err(self.bad_utf8(base + j as u64)),
                },
                _ => j += 1,
            }
        }
    }

    /// The reference at `c[at] == '&'` inside an attribute value; the offset
    /// after its `;`.
    fn check_value_reference(
        &self,
        c: &[u8],
        at: usize,
        quote: u8,
        base: u64,
    ) -> Result<usize, WfError> {
        let pos = base + at as u64;
        if c.get(at + 1) == Some(&b'#') {
            let mut k = at + 2;
            while k < c.len() && c[k].is_ascii_alphanumeric() {
                k += 1;
            }
            if c.get(k) != Some(&b';') {
                return Err(self.nwf(
                    R::LegalCharacter,
                    pos,
                    format!(
                        "'{}' is not a character reference ('&#' digits ';' or '&#x' hex digits ';')",
                        shown(&c[at..k.min(c.len())])
                    ),
                ));
            }
            self.check_char_ref(&c[at + 2..k], pos)?;
            return Ok(k + 1);
        }
        match scan_name(c, at + 1) {
            Some(n) if c.get(n.end) == Some(&b';') => {
                self.check_entity_name(&c[at + 1..n.end], pos)?;
                Ok(n.end + 1)
            }
            _ => {
                let end = c[at..]
                    .iter()
                    .position(|&b| b == quote || b == b';' || is_space(b))
                    .map_or(c.len(), |p| at + p);
                if find_bad_utf8(&c[at..end]).is_some() {
                    return Err(self.bad_utf8(pos + 1));
                }
                Err(self.nwf(
                    R::Reference,
                    pos,
                    format!(
                        "'{}' does not start a reference ('&' Name ';' or a character reference); a literal '&' is written '&amp;'",
                        shown(&c[at..end])
                    ),
                ))
            }
        }
    }

    /// The reserved prefixes and namespace names, and no prefix undeclaring
    /// (Namespaces in XML 1.0); in XML 1.1 a prefix other than `xml` and
    /// `xmlns` may be undeclared.
    fn check_declaration(&self, c: &[u8], d: &AttrSpan, pos: u64) -> Result<(), WfError> {
        let prefix = d.prefix(c);
        let value = self.namespace_name(c, d, pos)?;
        let value = value.as_bytes();
        let is_default = prefix.is_empty();
        let xml_ns = XML_NAMESPACE.as_bytes();
        let xmlns_ns = XMLNS_NAMESPACE.as_bytes();
        let fail = |m: String| Err(self.nwf(R::ReservedPrefix, pos, m));
        if !is_default && prefix == b"xmlns" {
            return fail("the prefix 'xmlns' is declared (it is bound by definition and must not be declared or undeclared)".into());
        }
        if !is_default && prefix == b"xml" {
            if value != xml_ns {
                return fail(format!(
                    "the prefix 'xml' is bound to '{}' (it may only be bound to {XML_NAMESPACE}, and not undeclared)",
                    shown(value)
                ));
            }
            return Ok(());
        }
        if value == xml_ns {
            return fail(format!(
                "{} is bound to the XML namespace {XML_NAMESPACE}, which only the prefix 'xml' is",
                if is_default {
                    "the default namespace".to_string()
                } else {
                    format!("the prefix '{}'", shown(prefix))
                }
            ));
        }
        if value == xmlns_ns {
            return fail(format!(
                "{} is bound to the xmlns namespace {XMLNS_NAMESPACE}, which no declaration may bind",
                if is_default {
                    "the default namespace".to_string()
                } else {
                    format!("the prefix '{}'", shown(prefix))
                }
            ));
        }
        if !is_default && value.is_empty() && self.version == XmlVersion::V1_0 {
            return Err(self.nwf(
                R::PrefixUndeclaring,
                pos,
                format!(
                    "xmlns:{}=\"\" undeclares a prefix (only the default namespace may be undeclared in XML 1.0)",
                    shown(prefix)
                ),
            ));
        }
        Ok(())
    }

    /// The namespace name a declaration binds: its value normalized as the
    /// readers hand attribute values to their callers (`AttrSpan::value`,
    /// with the document's version: XML 1.0 / 1.1 §3.3.3 with §2.11 line
    /// ends), so the scope, the reserved-name checks and NSC: Attributes
    /// Unique compare what the callers see. `pos` is the declaration's.
    fn namespace_name<'t>(
        &self,
        c: &'t [u8],
        d: &AttrSpan,
        pos: u64,
    ) -> Result<Cow<'t, str>, WfError> {
        d.value(c, self.quick_xml_version())
            .map_err(|e| decoding_refusal(e, pos + self.bom, self.version))
    }

    /// Brings this tag's declarations into scope, checking the
    /// namespaces-in-scope limit on the prefixes bound once they all apply
    /// (an undeclaration removes one). Linear in the declarations: refused
    /// as soon as the count, less the undeclarations still to come, is over
    /// the limit (`found` is then that lower bound of the element's count).
    fn push_declarations(&mut self, c: &[u8], depth: usize, start: u64) -> Result<(), WfError> {
        let limited = self.max.in_scope != usize::MAX;
        // Undeclarations (an empty value: normalization never empties one)
        // still to come on this tag.
        let mut undeclaring = if limited {
            self.attrs
                .iter()
                .filter(|d| d.kind != AttrKind::Attribute && d.value.0 == d.value.1)
                .count()
        } else {
            0
        };
        for n in 0..self.attrs.len() {
            let d = self.attrs[n];
            if d.kind == AttrKind::Attribute {
                continue;
            }
            let value = self.namespace_name(c, &d, start + 1 + d.key.0 as u64)?;
            self.scope.push(depth, d.prefix(c), value.as_bytes());
            if limited {
                if d.value.0 == d.value.1 {
                    undeclaring -= 1;
                }
                let at_least = self.scope.in_scope().saturating_sub(undeclaring);
                if at_least > self.max.in_scope {
                    return Err(self.limit(
                        ParseLimit::NamespacesInScope,
                        self.max.in_scope,
                        at_least,
                        start,
                    ));
                }
            }
        }
        Ok(())
    }

    /// NSC: Prefix Declared — the element's prefix and every attribute's,
    /// against the scope with this tag's declarations in it.
    fn check_prefixes_declared(&self, c: &[u8], name: &NameScan, base: u64) -> Result<(), WfError> {
        let unbound = |prefix: &[u8], pos: u64, what: &str| {
            Err(self.nwf(
                R::PrefixDeclared,
                pos,
                format!(
                    "the prefix '{}' of the {what} name is not bound to a namespace in scope",
                    shown(prefix)
                ),
            ))
        };
        if let Some(colon) = name.first_colon {
            let prefix = &c[..colon];
            if self.scope.resolve(prefix).is_none() {
                return unbound(prefix, base, "element");
            }
        }
        for a in &self.attrs {
            if a.kind != AttrKind::Attribute || a.colon.is_none() {
                continue;
            }
            let prefix = a.prefix(c);
            if self.scope.resolve(prefix).is_none() {
                return unbound(prefix, base + a.key.0 as u64, "attribute");
            }
        }
        Ok(())
    }

    /// XML 1.0 §3.1 WFC: Unique Att Spec — no attribute name twice in one
    /// tag (namespace declarations included).
    fn check_unique_att_spec(&self, c: &[u8], base: u64) -> Result<(), WfError> {
        let dup = |at: &AttrSpan| {
            Err(self.nwf(
                R::UniqueAttSpec,
                base + at.key.0 as u64,
                format!(
                    "the attribute '{}' appears twice in one tag",
                    shown(at.key(c))
                ),
            ))
        };
        let attrs = &self.attrs;
        if attrs.len() <= 16 {
            for (i, at) in attrs.iter().enumerate().skip(1) {
                if attrs[..i].iter().any(|p| p.key(c) == at.key(c)) {
                    return dup(at);
                }
            }
            return Ok(());
        }
        let mut seen: FastMap<&[u8], ()> = FastMap::default();
        seen.reserve(attrs.len());
        for at in attrs {
            if seen.insert(at.key(c), ()).is_some() {
                return dup(at);
            }
        }
        Ok(())
    }

    /// Namespaces in XML 1.0 §6.3: no two attributes with the same expanded
    /// name (every prefix is bound by now; identical qualified names were
    /// refused as duplicates).
    fn check_attributes_unique(&self, c: &[u8], base: u64) -> Result<(), WfError> {
        let resolve = |p: &AttrSpan| self.scope.resolve(p.prefix(c));
        let fail = |first: &AttrSpan, second: &AttrSpan| {
            Err(self.nwf(
                R::AttributesUnique,
                base + second.key.0 as u64,
                format!(
                    "the attributes '{}' and '{}' have the same expanded name",
                    shown(first.key(c)),
                    shown(second.key(c))
                ),
            ))
        };
        // The prefixed attributes, in document order (no list of them is
        // built: a tag with a few is the common case).
        let prefixed = || {
            self.attrs
                .iter()
                .filter(|a| a.kind == AttrKind::Attribute && a.colon.is_some())
        };
        let count = prefixed().count();
        if count <= 8 {
            for (i, a) in prefixed().enumerate() {
                for b in prefixed().skip(i + 1) {
                    if a.local(c) != b.local(c) {
                        continue;
                    }
                    if let (Some(x), Some(y)) = (resolve(a), resolve(b)) {
                        if x.0 == y.0 && x.1 == y.1 {
                            return fail(a, b);
                        }
                    }
                }
            }
            return Ok(());
        }
        // Keyed by the expanded name itself, so the work stays linear
        // whatever the names hash to.
        let mut seen: FastMap<(&[u8], &[u8]), &AttrSpan> = FastMap::default();
        seen.reserve(count);
        for b in prefixed() {
            let Some((_, uri)) = resolve(b) else {
                continue;
            };
            if let Some(a) = seen.insert((b.local(c), uri), b) {
                return fail(a, b);
            }
        }
        Ok(())
    }
}

// ── Scanning helpers ─────────────────────────────────────────────────────

/// The code point at `b[i]`, if it is well-formed UTF-8.
fn decode_at_or_ascii(b: &[u8], i: usize) -> Option<u32> {
    match b.get(i) {
        Some(&c) if c < 0x80 => Some(u32::from(c)),
        Some(_) => decode_at(b, i).map(|(cp, _)| cp),
        None => None,
    }
}

fn skip_space(b: &[u8], mut i: usize) -> usize {
    while i < b.len() && is_space(b[i]) {
        i += 1;
    }
    i
}

/// The first `needle` in `hay` at or after `from`.
fn find(hay: &[u8], from: usize, needle: &[u8]) -> Option<usize> {
    hay.get(from..)?
        .windows(needle.len())
        .position(|w| w == needle)
        .map(|p| p + from)
}

/// A quoted literal at `t[j]` (\[11\] `SystemLiteral`, \[12\]
/// `PubidLiteral`): its content and the offset after the closing quote.
fn quoted_literal(t: &[u8], j: usize) -> Option<(&[u8], usize)> {
    let q = *t.get(j)?;
    if q != b'"' && q != b'\'' {
        return None;
    }
    let len = t[j + 1..].iter().position(|&c| c == q)?;
    Some((&t[j + 1..j + 1 + len], j + len + 2))
}

/// \[13\] `PubidChar ::= #x20 | #xD | #xA | [a-zA-Z0-9] | [-'()+,./:=?;!*#@$_%]`
/// (the quote that delimits the literal never reaches here).
fn is_pubid_char(c: u8) -> bool {
    c.is_ascii_alphanumeric() || b" \r\n-'()+,./:=?;!*#@$_%".contains(&c)
}

/// `S? '=' S?` then a quoted value at `i` (\[25\] `Eq`): the value and the
/// offset after its closing quote.
fn pseudo_value(b: &[u8], i: usize) -> Option<(&[u8], usize)> {
    let i = skip_space(b, i);
    if b.get(i) != Some(&b'=') {
        return None;
    }
    let i = skip_space(b, i + 1);
    let q = *b.get(i)?;
    if q != b'"' && q != b'\'' {
        return None;
    }
    let len = b[i + 1..].iter().position(|&c| c == q)?;
    Some((&b[i + 1..i + 1 + len], i + len + 2))
}

/// What [`find_text_issue_utf8`] notes of a byte of text. A byte that may
/// start what the text must not have: a control character, `]` (of `]]>`),
/// or `0xEF` (the first byte of U+FFFE and U+FFFF).
const TEXT_SUSPECT: u8 = 1;
/// A byte that is not white space (space, tab, line feed, carriage return).
const TEXT_NON_WS: u8 = 2;
/// A carriage return.
const TEXT_CR: u8 = 4;

/// By byte of XML 1.0 text that is UTF-8, what [`find_text_issue_utf8`]
/// notes of it:
/// - space, tab, line feed: nothing;
/// - carriage return: `TEXT_CR`;
/// - another control character below `0x20`, `]`, `0xEF`:
///   `TEXT_SUSPECT | TEXT_NON_WS`;
/// - every other byte: `TEXT_NON_WS`.
const TEXT_CLASS: [u8; 256] = {
    let mut t = [TEXT_NON_WS; 256];
    t[b' ' as usize] = 0;
    t[b'\t' as usize] = 0;
    t[b'\n' as usize] = 0;
    t[b'\r' as usize] = TEXT_CR;
    let mut i = 0;
    while i < 0x20 {
        if i != b'\t' as usize && i != b'\n' as usize && i != b'\r' as usize {
            t[i] = TEXT_SUSPECT | TEXT_NON_WS;
        }
        i += 1;
    }
    t[b']' as usize] = TEXT_SUSPECT | TEXT_NON_WS;
    t[0xEF] = TEXT_SUSPECT | TEXT_NON_WS;
    t
};

/// By byte, whether [`WfState::scan_value`] stops at it in a value closed by
/// `quote`: the quote, `<`, `&`, a byte below `0x20`, and `0xEF`.
const fn attr_stop_table(quote: u8) -> [u8; 256] {
    let mut t = [0u8; 256];
    let mut i = 0;
    while i < 0x20 {
        t[i] = 1;
        i += 1;
    }
    t[quote as usize] = 1;
    t[b'<' as usize] = 1;
    t[b'&' as usize] = 1;
    t[0xEF] = 1;
    t
}

const ATTR_DQUOTE_STOP: [u8; 256] = attr_stop_table(b'"');
const ATTR_SQUOTE_STOP: [u8; 256] = attr_stop_table(b'\'');

/// Of XML 1.0 text that is UTF-8: the first character that is not a \[2\]
/// `Char`, or the first `]]>` (\[14\] `CharData`), and whether the text has
/// a byte that is not white space (`TEXT_NON_WS`) and a carriage return
/// (`TEXT_CR`). The flags are those of the whole text when nothing is found;
/// with a finding they are not to be used.
#[inline]
fn find_text_issue_utf8(b: &[u8]) -> (Option<(usize, R)>, u8) {
    if b.len() < 32 {
        let mut flags = 0u8;
        for &c in b {
            flags |= TEXT_CLASS[c as usize];
        }
        let issue = if flags & TEXT_SUSPECT != 0 {
            find_text_issue_slow(b, 0, b.len())
        } else {
            None
        };
        return (issue, flags);
    }
    let mut i = 0;
    let mut any_non_ws = false;
    let mut any_cr = false;
    let (chunks, rem) = b.as_chunks::<32>();
    for chunk in chunks {
        let mut suspect = false;
        let mut non_ws = false;
        let mut has_cr = false;
        for &c in chunk {
            let is_tab = c == b'\t';
            let is_lf = c == b'\n';
            let is_cr = c == b'\r';
            let is_ws = (c == b' ') | is_tab | is_lf | is_cr;
            suspect |= ((c < 0x20) & !(is_tab | is_lf | is_cr)) | (c == 0xEF) | (c == b']');
            non_ws |= !is_ws;
            has_cr |= is_cr;
        }
        any_non_ws |= non_ws;
        any_cr |= has_cr;
        if suspect {
            if let Some(issue) = find_text_issue_slow(b, i, i + 32) {
                return (Some(issue), TEXT_NON_WS | TEXT_CR);
            }
        }
        i += 32;
    }
    let mut flags = (if any_non_ws { TEXT_NON_WS } else { 0 }) | (if any_cr { TEXT_CR } else { 0 });
    if !rem.is_empty() {
        let mut rem_flags = 0u8;
        for &c in rem {
            rem_flags |= TEXT_CLASS[c as usize];
        }
        flags |= rem_flags;
        if rem_flags & TEXT_SUSPECT != 0 {
            if let Some(issue) = find_text_issue_slow(b, i, b.len()) {
                return (Some(issue), flags);
            }
        }
    }
    (None, flags)
}

#[cold]
#[inline(never)]
fn find_text_issue_slow(b: &[u8], start: usize, end: usize) -> Option<(usize, R)> {
    for j in start..end {
        match b[j] {
            b']' if b[j..].starts_with(b"]]>") => return Some((j, R::CharData)),
            b'\t' | b'\n' | b'\r' => {}
            0..=0x1F => return Some((j, R::Char)),
            0xEF if b.get(j + 1) == Some(&0xBF) && matches!(b.get(j + 2), Some(0xBE | 0xBF)) => {
                return Some((j, R::Char))
            }
            _ => {}
        }
    }
    None
}

/// The first character of a text run that is not a \[2\] `Char`, or the first
/// `]]>` (\[14\] `CharData`), in one pass — and whether the run has a byte
/// beyond ASCII (then its UTF-8 is checked). For bytes that quick-xml
/// refused to decode (`not_utf8`).
#[cold]
#[inline(never)]
fn find_text_issue(b: &[u8]) -> (Option<(usize, R)>, bool) {
    let mut i = 0;
    let mut high = 0u8;
    while i < b.len() {
        let end = (i + 32).min(b.len());
        let mut flag = false;
        for &c in &b[i..end] {
            flag |= ((c < 0x20) & (c != b'\t') & (c != b'\n') & (c != b'\r'))
                | (c == 0xEF)
                | (c == b']');
            high |= c;
        }
        if flag {
            for j in i..end {
                match b[j] {
                    b']' if b[j..].starts_with(b"]]>") => return (Some((j, R::CharData)), true),
                    b'\t' | b'\n' | b'\r' => {}
                    0..=0x1F => return (Some((j, R::Char)), true),
                    0xEF if b.get(j + 1) == Some(&0xBF)
                        && matches!(b.get(j + 2), Some(0xBE | 0xBF)) =>
                    {
                        return (Some((j, R::Char)), true)
                    }
                    _ => {}
                }
            }
        }
        i = end;
    }
    (None, high >= 0x80)
}

/// [`find_text_issue`] with the XML 1.1 rules (\[2a\] `RestrictedChar`
/// refused raw).
#[cold]
#[inline(never)]
fn find_text_issue11(b: &[u8]) -> Option<(usize, R)> {
    let char_issue = find_non_char11(b);
    let cdata_end = find(b, 0, b"]]>");
    match (char_issue, cdata_end) {
        (Some(a), Some(c)) if c < a => Some((c, R::CharData)),
        (Some(a), _) => Some((a, R::Char)),
        (None, Some(c)) => Some((c, R::CharData)),
        (None, None) => None,
    }
}

/// The first character of a comment that is not a \[2\] `Char`, the first
/// `--`, or a final `-` (\[15\] `Comment`), in one pass.
#[inline]
fn find_comment_issue(b: &[u8]) -> Option<(usize, R)> {
    let mut i = 0;
    while i < b.len() {
        let end = (i + 32).min(b.len());
        let mut flag = false;
        for &c in &b[i..end] {
            flag |= ((c < 0x20) & (c != b'\t') & (c != b'\n') & (c != b'\r'))
                | (c == 0xEF)
                | (c == b'-');
        }
        if flag {
            for j in i..end {
                match b[j] {
                    b'-' if j + 1 == b.len() || b[j + 1] == b'-' => return Some((j, R::Comment)),
                    b'\t' | b'\n' | b'\r' => {}
                    0..=0x1F => return Some((j, R::Char)),
                    0xEF if b.get(j + 1) == Some(&0xBF)
                        && matches!(b.get(j + 2), Some(0xBE | 0xBF)) =>
                    {
                        return Some((j, R::Char))
                    }
                    _ => {}
                }
            }
        }
        i = end;
    }
    None
}

/// [`find_comment_issue`] with the XML 1.1 rules.
#[cold]
#[inline(never)]
fn find_comment_issue11(b: &[u8]) -> Option<(usize, R)> {
    let char_issue = find_non_char11(b);
    let dashes = find(b, 0, b"--").or(if b.ends_with(b"-") {
        Some(b.len() - 1)
    } else {
        None
    });
    match (char_issue, dashes) {
        (Some(a), Some(d)) if d < a => Some((d, R::Comment)),
        (Some(a), _) => Some((a, R::Char)),
        (None, Some(d)) => Some((d, R::Comment)),
        (None, None) => None,
    }
}

#[cold]
fn comment_message(c: &[u8], i: usize, rule: R) -> String {
    match rule {
        R::Comment if c.get(i + 1) == Some(&b'-') => "'--' inside a comment".to_string(),
        R::Comment => "a comment ending in '-' ('--->')".to_string(),
        _ => non_char_message(c, i),
    }
}

/// At most 64 bytes of `b`, lossy, for a message.
#[cold]
fn shown(b: &[u8]) -> String {
    let mut end = b.len().min(64);
    while end < b.len() && (b[end] & 0xC0) == 0x80 {
        end += 1;
    }
    let s = String::from_utf8_lossy(&b[..end]);
    if end < b.len() {
        format!("{s}…")
    } else {
        s.into_owned()
    }
}

/// The character at `b[j]`, for a message.
#[cold]
fn shown_at(b: &[u8], j: usize) -> String {
    match b.get(j) {
        None => "the end of the tag".to_string(),
        Some(&c) if c < 0x80 => format!("'{}'", (c as char).escape_debug()),
        Some(_) => match decode_at(b, j) {
            Some((cp, _)) => match char::from_u32(cp) {
                Some(ch) => format!("'{}' ({})", ch.escape_debug(), code_point(cp)),
                None => code_point(cp),
            },
            None => "a byte that is not UTF-8".to_string(),
        },
    }
}

/// The token at the start of `b` (up to white space), for a message.
#[cold]
fn first_token(b: &[u8]) -> &[u8] {
    let end = b.iter().position(|&c| is_space(c)).unwrap_or(b.len());
    &b[..end]
}

#[cold]
fn code_point(v: u32) -> String {
    if v > 0x10FFFF {
        "a code point above U+10FFFF".to_string()
    } else {
        format!("U+{v:04X}")
    }
}

/// The message for the character at `b[j]` that is not allowed.
#[cold]
fn non_char_message(b: &[u8], j: usize) -> String {
    let cp = match b[j] {
        c if c < 0x80 => u32::from(c),
        _ => decode_at(b, j).map_or(0xFFFF, |(cp, _)| cp),
    };
    format!("{} is not allowed as a character here", code_point(cp))
}

#[cfg(test)]
mod scope_tests {
    use super::*;

    /// The scope as a stack of bindings per prefix: what the flat [`Scope`]
    /// is compared with.
    #[derive(Default)]
    struct Reference {
        bindings: HashMap<Vec<u8>, Vec<Vec<u8>>>,
        declared: Vec<Vec<u8>>,
        marks: Vec<(usize, usize)>,
    }

    impl Reference {
        fn push(&mut self, depth: usize, prefix: &[u8], uri: &[u8]) {
            if self.marks.last().map(|m| m.0) != Some(depth) {
                self.marks.push((depth, self.declared.len()));
            }
            self.bindings
                .entry(prefix.to_vec())
                .or_default()
                .push(uri.to_vec());
            self.declared.push(prefix.to_vec());
        }

        fn pop(&mut self, depth: usize) {
            if self.marks.last().map(|m| m.0) != Some(depth) {
                return;
            }
            let (_, mark) = self.marks.pop().unwrap();
            while self.declared.len() > mark {
                let prefix = self.declared.pop().unwrap();
                let stack = self.bindings.get_mut(&prefix).unwrap();
                stack.pop();
                if stack.is_empty() {
                    self.bindings.remove(&prefix);
                }
            }
        }

        fn resolve(&self, prefix: &[u8]) -> Option<&[u8]> {
            if prefix == b"xml" {
                return Some(XML_NAMESPACE.as_bytes());
            }
            let top = self.bindings.get(prefix)?.last()?;
            (!top.is_empty()).then_some(top.as_slice())
        }

        fn in_scope(&self) -> usize {
            self.bindings
                .iter()
                .filter(|(p, stack)| {
                    p.as_slice() != b"xml" && stack.last().is_some_and(|u| !u.is_empty())
                })
                .count()
        }
    }

    #[test]
    fn the_flat_scope_follows_the_reference() {
        let prefixes: [&[u8]; 7] = [b"", b"a", b"b", b"xml", b"a-long-prefix", b"p1", b"p2"];
        let uris: [&[u8]; 5] = [
            b"",
            b"urn:a",
            b"urn:b",
            XML_NAMESPACE.as_bytes(),
            b"http://example.org/a/rather/long/namespace/name",
        ];
        let mut seed = 0x2545_F491_4F6C_DD1Du64;
        let mut next = |n: usize| {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            (seed % n as u64) as usize
        };
        for _ in 0..200 {
            let (mut flat, mut reference) = (Scope::default(), Reference::default());
            let mut depth = 0usize;
            for _ in 0..400 {
                if depth == 0 || (depth < 40 && next(3) > 0) {
                    // A start tag: up to three declarations, of distinct
                    // prefixes (an empty name undeclares one).
                    depth += 1;
                    let (n, first) = (next(4), next(prefixes.len()));
                    for k in 0..n {
                        let prefix = prefixes[(first + k) % prefixes.len()];
                        let uri = uris[next(uris.len())];
                        flat.push(depth, prefix, uri);
                        reference.push(depth, prefix, uri);
                    }
                } else {
                    flat.pop(depth);
                    reference.pop(depth);
                    depth -= 1;
                }
                assert_eq!(flat.in_scope(), reference.in_scope());
                for prefix in prefixes {
                    let found = flat.resolve(prefix);
                    assert_eq!(found.map(|f| f.1), reference.resolve(prefix));
                    assert!(found.is_none_or(|(hash, uri)| hash == fnv1a(uri)));
                }
            }
            while depth > 0 {
                flat.pop(depth);
                depth -= 1;
            }
            // Nothing is left of the declarations of closed elements.
            assert!(flat.bindings.is_empty() && flat.bytes.is_empty() && flat.heads.is_empty());
            assert!(flat.marks.is_empty() && flat.in_scope() == 0);
        }
    }
}

/// The text of a CDATA section with its line ends normalized as text's are
/// (XML 1.0 and XML 1.1 §2.11, by the document's version): CR LF and a lone
/// CR become LF, and in an XML 1.1 document so do U+0085 (also after a CR)
/// and U+2028. A section that holds none of these is returned as it is,
/// borrowed: it costs no copy.
pub(crate) fn cdata_content<'a, 'i: 'a>(
    section: &'a BytesCData<'i>,
    version: quick_xml::XmlVersion,
) -> Cow<'a, str> {
    let raw: &str = section;
    let has_line_end = match version {
        quick_xml::XmlVersion::Explicit1_1 => raw.contains(['\r', '\u{85}', '\u{2028}']),
        _ => raw.as_bytes().contains(&b'\r'),
    };
    if has_line_end {
        section.xml_content(version)
    } else {
        Cow::Borrowed(raw)
    }
}

#[cfg(test)]
mod cdata_tests {
    use super::*;

    /// A section is copied only when it holds a line end to translate; the
    /// rest come back borrowed from the reader's buffer, as before.
    #[test]
    fn a_section_is_copied_only_when_a_line_end_needs_translating() {
        use quick_xml::XmlVersion::{Explicit1_1, Implicit1_0};
        let cases: &[(&str, quick_xml::XmlVersion, &str, bool)] = &[
            ("a\nb", Implicit1_0, "a\nb", false),
            ("a\u{85}b\u{2028}", Implicit1_0, "a\u{85}b\u{2028}", false),
            (
                "\u{A0}\u{2013}\u{20AC}",
                Explicit1_1,
                "\u{A0}\u{2013}\u{20AC}",
                false,
            ),
            ("a\r\nb", Implicit1_0, "a\nb", true),
            ("a\rb\r", Implicit1_0, "a\nb\n", true),
            ("a\r\nb", Explicit1_1, "a\nb", true),
            ("a\u{85}b", Explicit1_1, "a\nb", true),
            ("a\r\u{85}b", Explicit1_1, "a\nb", true),
            ("a\u{2028}b", Explicit1_1, "a\nb", true),
        ];
        for (text, version, want, copied) in cases {
            let section = BytesCData::new(*text);
            let got = cdata_content(&section, *version);
            assert_eq!(got, *want, "{text:?} {version:?}");
            assert_eq!(
                matches!(got, Cow::Owned(_)),
                *copied,
                "{text:?} {version:?}"
            );
        }
    }
}

#[cfg(test)]
mod scan_tests {
    use super::*;

    /// A sequence of numbers that is the same in every run (xorshift64).
    struct Rng(u64);

    impl Rng {
        fn below(&mut self, n: usize) -> usize {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 7;
            self.0 ^= self.0 << 17;
            (self.0 % n as u64) as usize
        }

        /// A string of up to `max` of `pieces`: UTF-8, as every piece is.
        fn string(&mut self, pieces: &[&str], max: usize) -> String {
            let count = self.below(max + 1);
            (0..count)
                .map(|_| pieces[self.below(pieces.len())])
                .collect()
        }
    }

    /// What a text or an attribute value is made of here: mostly bytes the
    /// scans pass over in blocks, then every byte they stop at, alone and in
    /// the sequences they look for, and characters of two, three and four
    /// bytes (some starting with `0xEF`).
    const PIECES: &[&str] = &[
        "a",
        "a",
        "a",
        "a",
        "bcdefgh",
        " ",
        " ",
        " ",
        "    ",
        "\t",
        "\n",
        "\r",
        "\r\n",
        "]",
        "]]",
        "]]>",
        ">",
        "]>",
        "\u{0}",
        "\u{1}",
        "\u{8}",
        "\u{b}",
        "\u{c}",
        "\u{1f}",
        "\u{7f}",
        "\u{e9}",
        "\u{85}",
        "\u{20ac}",
        "\u{2028}",
        "\u{f000}",
        "\u{feff}",
        "\u{fffd}",
        "\u{fffe}",
        "\u{ffff}",
        "\u{1f600}",
    ];

    /// The scan of text that is UTF-8 finds what the scan for undecoded
    /// bytes finds, and its two flags are those of the whole text: over
    /// 40,000 texts of every length up to some 300 bytes, so with a finding
    /// at every place of a block of 32, of the rest, and across their ends,
    /// and with white space alone, with a carriage return, and with neither.
    #[test]
    fn the_scan_of_decoded_text_agrees_with_the_scan_of_bytes() {
        // Nothing to find, unless `]`, `]` and `>` come together.
        let clean: &[&str] = &[
            "a", "a", " ", "\t", "\n", "bcdefgh", "\u{e9}", "\u{20ac}", "\u{f000}", "\u{fffd}",
            "]", ">",
        ];
        let space: &[&str] = &[" ", " ", "\t", "\n", "    "];
        let mut rng = Rng(0x9E37_79B9_7F4A_7C15);
        let (mut found, mut all_space, mut with_cr) = (0, 0, 0);
        for round in 0..40_000 {
            let text = match round % 4 {
                0 => rng.string(PIECES, 70),
                // A finding after blocks that have none.
                1 => rng.string(clean, 90) + &rng.string(PIECES, 8),
                2 => rng.string(clean, 120) + ["", "", "\r", "\r\n"][rng.below(4)],
                _ => rng.string(space, 80) + ["", "", "", "\r", "\r\n ", "a"][rng.below(6)],
            };
            let bytes = text.as_bytes();
            let (issue, flags) = find_text_issue_utf8(bytes);
            let (want, _) = find_text_issue(bytes);
            assert_eq!(issue, want, "{text:?}");
            if want.is_some() {
                found += 1;
                continue;
            }
            let has_cr = bytes.contains(&b'\r');
            let is_space_only = bytes.iter().all(|&b| is_space(b));
            assert_eq!(flags & TEXT_CR != 0, has_cr, "{text:?}");
            assert_eq!(flags & TEXT_NON_WS == 0, is_space_only, "{text:?}");
            with_cr += usize::from(has_cr);
            all_space += usize::from(is_space_only);
        }
        assert!(found > 10_000 && found < 25_000, "{found}");
        assert!(
            all_space > 5_000 && with_cr > 5_000,
            "{all_space} {with_cr}"
        );
    }

    /// The scan of an attribute value in bytes that are UTF-8 returns what
    /// the scan that decodes returns (the end, whether to normalize, or the
    /// same error at the same place), for both quotes.
    #[test]
    fn the_scan_of_a_decoded_value_agrees_with_the_scan_that_decodes() {
        let limits = ParseLimits::none();
        let reader = SliceWfReader::from_slice(b"", &limits, false);
        let st = &reader.st;
        let extra = &[
            "\"", "\"", "'", "<", "&", "&amp;", "&lt;", "&#9;", "&#x41;", "&#0;", "&#xFFFE;",
            "&x;", "&amp", ";",
        ];
        let pieces: Vec<&str> = PIECES.iter().chain(extra).copied().collect();
        let mut rng = Rng(0xD1B5_4A32_D192_ED03);
        let (mut ends, mut errors) = (0, 0);
        for round in 0..40_000 {
            let mut value = if round % 4 == 0 {
                rng.string(&["a", " ", "\u{e9}", "\u{20ac}", "bcdefgh"], 60)
            } else {
                String::new()
            };
            value.push_str(&rng.string(&pieces, 40));
            let bytes = value.as_bytes();
            for &quote in b"\"'" {
                let got = st.scan_value(bytes, 0, quote, 100);
                let want = st.scan_value_unchecked_utf8(bytes, 0, quote, 100);
                assert_eq!(
                    format!("{got:?}"),
                    format!("{want:?}"),
                    "{value:?} {}",
                    quote as char
                );
                match got {
                    Ok(_) => ends += 1,
                    Err(_) => errors += 1,
                }
            }
        }
        assert!(ends > 5_000 && errors > 5_000, "{ends} {errors}");
    }

    #[test]
    fn find_text_issue_utf8_matches_reference_and_flags() {
        let samples: Vec<Vec<u8>> = vec![
            b"".to_vec(),
            b"   \t\n  ".to_vec(),
            b"   \r\n  ".to_vec(),
            b"hello world".to_vec(),
            b"hello\rworld".to_vec(),
            "Açúcar Café \u{FEFF}\u{FFFD}".as_bytes().to_vec(),
            b"abc]]>def".to_vec(),
            b"abc\x00def".to_vec(),
            b"abc\x0Bdef".to_vec(),
            b"abc\xEF\xBF\xBEdef".to_vec(),
            b"abc\xEF\xBF\xBFdef".to_vec(),
            // 32-byte chunk boundary cases:
            [b' '; 32].to_vec(),
            [b' '; 33].to_vec(),
            [&[b' '; 31][..], b"\r"].concat(),
            [&[b' '; 31][..], b"]]>"].concat(),
            [&[b'a'; 30][..], b"]]>tail"].concat(),
            [&[b'a'; 31][..], b"\xEF\xBF\xBE"].concat(),
            [&[b'a'; 64][..], b"\xEF\xBF\xBD"].concat(),
            [&[b'a'; 63][..], b"\x08"].concat(),
        ];
        for s in &samples {
            let (got_issue, flags) = find_text_issue_utf8(s);
            let (want_issue, _) = find_text_issue(s);
            assert_eq!(got_issue, want_issue, "issue mismatch for {s:?}");
            if want_issue.is_none() {
                let want_cr = s.contains(&b'\r');
                let want_all_ws = s.iter().all(|&b| is_space(b));
                assert_eq!(flags & TEXT_CR != 0, want_cr, "has_cr mismatch for {s:?}");
                assert_eq!(
                    flags & TEXT_NON_WS == 0,
                    want_all_ws,
                    "all_ws mismatch for {s:?}"
                );
            }
        }
    }

    #[test]
    fn wf_buffer_pool_reuses_normal_and_drops_oversized() {
        let pool = WfBufferPool::default();
        let mut buf = pool.lend();
        buf.open_at.reserve(32);
        let cap = buf.open_at.capacity();
        pool.give_back(buf);
        let reused = pool.lend();
        assert_eq!(reused.open_at.capacity(), cap);

        // Oversized open_at is dropped.
        let mut deep = WfBuffers::default();
        deep.open_at
            .reserve(MAX_POOLED_WF_RETAINED_BYTES / std::mem::size_of::<usize>() + 16);
        pool.give_back(deep);
        assert_eq!(pool.lend().open_at.capacity(), 0);

        // Oversized namespace scope (4,096 nested elements redeclaring 8
        // single-character prefixes each) is dropped rather than pinned.
        let mut xml = String::new();
        for _ in 0..4_096 {
            xml.push_str(
                "<a xmlns:a=\"u\" xmlns:b=\"u\" xmlns:c=\"u\" xmlns:d=\"u\" \
                 xmlns:e=\"u\" xmlns:f=\"u\" xmlns:g=\"u\" xmlns:h=\"u\">",
            );
        }
        for _ in 0..4_096 {
            xml.push_str("</a>");
        }
        let limits = ParseLimits::none();
        let mut reader = SliceWfReader::from_slice(xml.as_bytes(), &limits, false);
        while !matches!(reader.read_event().unwrap(), Event::Eof) {}
        let ns_heavy = reader.into_buffers();
        assert!(ns_heavy.retained_bytes() > MAX_POOLED_WF_RETAINED_BYTES);
        pool.give_back(ns_heavy);
        assert_eq!(pool.lend().retained_bytes(), 0);

        // XML 1.1 document with 32 nested elements × 28 distinct namespace
        // undeclarations each: `remove()` tombstones shrink `heads.capacity()`
        // while keeping the bucket table allocated, so `heads_cap_peak` must
        // keep `retained_bytes()` honest against the 64 KiB budget.
        let mut xml11 = String::from("<?xml version=\"1.1\"?>");
        for lvl in 0..32 {
            xml11.push_str("<a");
            for p in 0..28 {
                use std::fmt::Write;
                let _ = write!(xml11, " xmlns:p{lvl}_{p}=\"\"");
            }
            xml11.push('>');
        }
        for _ in 0..32 {
            xml11.push_str("</a>");
        }
        let mut reader11 = SliceWfReader::from_slice(xml11.as_bytes(), &limits, false);
        while !matches!(reader11.read_event().unwrap(), Event::Eof) {}
        let undecl_bufs = reader11.into_buffers();
        assert!(
            undecl_bufs.retained_bytes() > MAX_POOLED_WF_RETAINED_BYTES,
            "expected XML 1.1 undeclaration buffers ({}) to exceed {} B budget",
            undecl_bufs.retained_bytes(),
            MAX_POOLED_WF_RETAINED_BYTES
        );
        pool.give_back(undecl_bufs);
        assert_eq!(pool.lend().retained_bytes(), 0);
    }
}
