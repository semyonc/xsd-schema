//! Reusable driver that wires a [`quick_xml::Reader`] event stream into a
//! [`ValidationRuntime`].
//!
//! Two layers are provided:
//!
//! * [`drive_quick_xml`] / [`drive_quick_xml_in`] — turn-key, all you want is
//!   for the runtime's [`ValidationSink`] to receive every diagnostic. The
//!   helper calls [`ValidationRuntime::end_validation`] for you.
//! * [`drive_quick_xml_with`] / [`drive_quick_xml_with_in`] — callback-driven,
//!   for callers that need to interleave work between validator events
//!   (typed-document construction, source-span tracking, etc). The caller is
//!   responsible for `end_validation` on this path; see the
//!   [`ValidationEventHandler`] trait for hook ordering.
//!
//! Each layer has a counterpart for a document that is in memory as a whole,
//! [`drive_quick_xml_bytes`] and [`drive_quick_xml_with_bytes`]: they read the
//! byte slice in place, without copying each event into a buffer first, and
//! are otherwise the same — the same checks, events, hooks, diagnostics and
//! byte positions. The `BufRead` functions accept a slice too (`&[u8]` is a
//! `BufRead`) but read it through a buffer.
//!
//! The text is read through the crate's well-formedness layer
//! ([`crate::xml`]): a document that is not well-formed is refused with
//! [`DriveWithError::NotWellFormed`], and the runtime's
//! [`ParseLimits`](crate::xml::ParseLimits) are checked before anything of
//! the markup that breaks one is interned
//! ([`ValidationRuntime::set_parse_limits`]). A document type declaration in
//! the prolog is reported to [`ValidationEventHandler::on_doctype`] and not
//! processed; the XML declaration is checked and dropped. Comments and
//! processing instructions flow through the layer-2 hooks; layer 1 passes
//! over them.
//!
//! Layer 1 hands out nothing, so its loop does less than layer 2 does with a
//! handler that ignores every hook ([`NoopHandler`]): it builds no view of an
//! element or an attribute and no [`SchemaInfo`], has an attribute and the
//! text of a leaf element checked in their lexical form where the run itself
//! reads no value, and validates the text of `<e>text</e>` and ends the
//! element in one step. The sink receives the same diagnostics and the
//! [`DriveOutcome`] is the same.
//!
//! Namespace scoping (xmlns push/pop), `xsi:type`/`xsi:nil` discovery, and
//! [`NamespaceContextSnapshot`] construction are handled internally so the
//! caller does not have to. The names of the document are interned in the
//! name table of the schema set the runtime was built on, which is the set
//! to pass as `schema_set`.

use std::borrow::Cow;
use std::collections::HashMap;
use std::convert::Infallible;
use std::io::BufRead;

use quick_xml::events::{BytesStart, BytesText, Event};
use thiserror::Error;

use crate::ids::NameId;
use crate::namespace::context::NamespaceContextSnapshot;
use crate::namespace::table::{well_known, XML_NAMESPACE, XSI_NAMESPACE};
use crate::schema::SchemaSet;
use crate::validation::errors::ValidationError;
use crate::validation::info::{SchemaInfo, SchemaValidity};
use crate::validation::runtime::ValidationRuntime;
use crate::validation::validator::ValidationSink;
use crate::xml::reader::{
    AttrKind, AttrSpan, NextEvent, ReadEvent, Recheck, SliceWfReader, WfError, WfReader,
};
use crate::xml::{LimitExceeded, NotWellFormed};
use crate::xml_entity::resolve_general_ref;

/// One namespace binding: the namespace name and its interned id (`None` for
/// the empty name, which undeclares).
type NsBinding = (String, Option<NameId>);

/// Prefix bytes → the stack of its bindings, the one in scope on top. Keyed
/// `ahash`: prefixes come from the instance. The lookup runs for prefixed
/// names only; the default namespace is in `NsState::default_ns`.
type PrefixMap = HashMap<Vec<u8>, Vec<NsBinding>, ahash::RandomState>;

// ── Public types ──────────────────────────────────────────────────────────

/// Final outcome of a successful drive call.
///
/// Validation diagnostics are reported through the runtime's
/// [`ValidationSink`], not through this struct.
#[derive(Debug, Clone)]
pub struct DriveOutcome {
    /// Validity of the root element after `validate_end_element`.
    /// `None` if the stream contained no elements.
    pub root_validity: Option<SchemaValidity>,
    /// Maximum element depth observed.
    pub max_depth: usize,
}

/// Errors raised by the layer-1 helpers.
#[derive(Debug, Error)]
#[non_exhaustive]
pub enum DriveError {
    /// An I/O error of the source (its own `std::io::Error`, also as
    /// [`source`](std::error::Error::source)).
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),
    /// The document is not well-formed or not namespace-well-formed (XML
    /// 1.0 / 1.1 and Namespaces in XML; see [`crate::xml`]): every
    /// refusal of the text — bytes that are not UTF-8, an unbound prefix,
    /// input that ends inside an element included — with its rule and byte
    /// position.
    #[error("{0}")]
    NotWellFormed(NotWellFormed),
    /// The document broke one of the run's
    /// [`ParseLimits`](crate::xml::ParseLimits).
    #[error("{0}")]
    LimitExceeded(LimitExceeded),
    /// `runtime.end_validation()` returned `Err` after the stream was driven.
    #[error("end_validation failed: {0}")]
    Validation(ValidationError),
}

/// Errors raised by the layer-2 helpers.
#[derive(Debug, Error)]
#[non_exhaustive]
pub enum DriveWithError<E> {
    /// An I/O error of the source (see [`DriveError::Io`]).
    #[error("I/O error: {0}")]
    Io(#[source] std::io::Error),
    /// The document is not well-formed or not namespace-well-formed (see
    /// [`DriveError::NotWellFormed`]).
    #[error("{0}")]
    NotWellFormed(NotWellFormed),
    /// The document broke one of the run's
    /// [`ParseLimits`](crate::xml::ParseLimits).
    #[error("{0}")]
    LimitExceeded(LimitExceeded),
    /// A handler hook returned an error.
    #[error("hook error")]
    Hook(E),
}

/// View of an element-start (or empty) event passed to handler hooks.
///
/// Borrowed slices live until the driver reads the next event, so hooks must
/// not retain references past their return.
#[derive(Clone, Copy)]
pub struct ElementStartView<'a> {
    pub local_name: &'a str,
    pub namespace_uri: &'a str,
    pub prefix: &'a str,
    /// Lexical value of `xsi:type`, if present.
    pub xsi_type: Option<&'a str>,
    /// Lexical value of `xsi:nil`, if present.
    pub xsi_nil: Option<&'a str>,
    /// Pre-built snapshot used for QName resolution inside the runtime.
    pub ns_context: &'a NamespaceContextSnapshot,
    /// xmlns declarations on THIS element (prefix, uri). Empty prefix is the
    /// default-namespace declaration.
    pub namespace_decls: &'a [(&'a str, &'a str)],
    /// `true` if this came from `Event::Empty`.
    pub is_empty: bool,
}

/// View of a non-xmlns attribute.
#[derive(Clone, Copy)]
pub struct AttributeView<'a> {
    pub local_name: &'a str,
    pub namespace_uri: &'a str,
    pub prefix: &'a str,
    /// Already unescaped (entity references resolved by quick-xml).
    pub value: &'a str,
}

/// Payload for [`ValidationEventHandler::after_end_of_attributes`].
#[non_exhaustive]
pub struct EndOfAttributesView<'a> {
    pub info: &'a SchemaInfo,
    /// The defaulted attributes of the element (Structures §3.4.4.2) — the
    /// optional attribute uses of its governing complex type with a `default`
    /// or `fixed` value that the element does not carry, which §3.4.5.1 adds
    /// to its \[attributes\] — with their value constraints' lexical forms as
    /// the schema writes them
    /// ([`ValidationRuntime::take_default_attributes`]). Empty for an element
    /// without a complex type.
    pub default_attributes: &'a [crate::validation::info::DefaultAttribute],
    /// Drained `take_deferred_attribute_results()` payload, in original
    /// attribute encounter order. Empty whenever no CTA reselection occurred.
    #[cfg(feature = "xsd11")]
    pub deferred_attribute_results: &'a [SchemaInfo],
}

/// A document type declaration in the prolog, passed to
/// [`ValidationEventHandler::on_doctype`].
///
/// Reported only once it is known to be well-formed: in the prolog, written
/// `<!DOCTYPE` S Name, with a well-formed external identifier and an internal
/// subset whose markup is balanced (literals, comments, processing
/// instructions, markup declarations, parameter-entity references). The
/// driver does not process it: it reads no external subset, and an entity the
/// internal subset declares is still undeclared when the document refers to
/// it (`EntityDeclared`).
#[derive(Clone, Copy, Debug)]
#[non_exhaustive]
pub struct DoctypeView<'a> {
    /// The declared root element name (\[28\] `doctypedecl ::= '<!DOCTYPE' S
    /// Name ...`).
    pub name: &'a str,
    /// Everything between `<!DOCTYPE` and the closing `>`, leading white
    /// space removed: the name, the external identifier and the internal
    /// subset as written.
    pub text: &'a str,
    /// Byte offset of the declaration's `<` in the input (a leading
    /// byte-order mark included), in the same system as
    /// [`ValidationEventHandler::on_element_start_offset`].
    pub byte_pos: usize,
}

/// What the runtime returned from `validate_end_element`: the element's
/// `[validity]` and `[validation attempted]` (Structures §3.3.5.1).
#[derive(Debug, Clone, Copy)]
#[non_exhaustive]
pub struct EndElementInfo {
    /// The element's `[validity]`.
    pub validity: SchemaValidity,
    /// The element's `[validation attempted]`: `full` when it and everything
    /// below it was strictly assessed, `none` when nothing was, `partial`
    /// otherwise — e.g. an element no declaration governs (laxly assessed)
    /// with an assessed attribute or descendant.
    pub validation_attempted: crate::validation::info::ValidationAttempted,
}

/// What the run found for the element that has just ended, lent to
/// [`ValidationEventHandler::after_end_element_values`] for the duration of
/// the call: the values are the run's own, so what a handler builds from them
/// agrees with the run's verdict — also for a type whose XSD 1.1 assertions
/// read the current dateTime, which a second validation of the content could
/// read at another instant.
///
/// Both are absent for an element whose content is not a valid value of its
/// type, that is nilled, or that has no simple content (a complex type with
/// element-only, mixed or empty content; an element no type governs). An
/// element that is not valid for another reason — a `fixed` value it does not
/// match, an ID that occurs twice — keeps the values its content gave: its
/// `[validity]` is in the [`EndElementInfo`] beside them.
#[derive(Debug, Clone, Copy)]
#[non_exhaustive]
pub struct EndElementValues<'a> {
    /// The element's typed value — its \[schema actual value\] — exactly as
    /// [`SchemaInfo::typed_value`] holds it after
    /// [`ValidationRuntime::validate_end_element`]: of the governing type, a
    /// union's value carrying the member type that accepted it, a QName /
    /// NOTATION resolved with the bindings in scope. As there, it can be
    /// `None` for a valid element with simple content when the run retains no
    /// typed values
    /// ([`ValidationFlags::BUILD_PSVI_TYPED_VALUES`](crate::validation::ValidationFlags::BUILD_PSVI_TYPED_VALUES)
    /// cleared) and nothing needed the value: a string, boolean, date,
    /// decimal or integer type validated in its lexical form alone. It is
    /// present whenever the value decides anything a tree needs beyond the
    /// type's own `whiteSpace` — a list, a union, an `xs:ID` / `xs:IDREF` /
    /// `xs:QName` / `xs:NOTATION` type, a type with an assertion, a
    /// `default` / `fixed` value taken.
    pub typed_value: Option<&'a crate::types::value::XmlValue>,
    /// The element's \[schema normalized value\] (Structures §3.3.5.4) as
    /// [`SchemaInfo::normalized_value`] holds it: for an element that took
    /// its declaration's `default` / `fixed` value (clause 5.1 of Element
    /// Locally Valid (Element)), the {lexical form} of the value constraint.
    /// `None` where the run validated the lexical form alone, as for
    /// `typed_value`.
    pub normalized_value: Option<&'a str>,
}

/// How a text/CDATA event was dispatched into the runtime.
#[derive(Debug, Clone, Copy)]
pub enum TextKind {
    /// `Event::Text` whose unescaped content is all XML white space (#x20,
    /// #x9, #xD, #xA) — forwarded to `runtime.validate_whitespace`.
    Whitespace,
    /// `Event::Text` with any other character — for example a no-break space,
    /// or U+0085 or U+2028 in an XML 1.0 document or as a character reference
    /// (a literal one in an XML 1.1 document has become #xA) — forwarded to
    /// `runtime.validate_text`.
    Character,
    /// `Event::CData` — always forwarded to `runtime.validate_text`.
    CData,
}

// ── Handler trait ─────────────────────────────────────────────────────────

/// Handler invoked at each validator-event boundary.
///
/// Every method has a default implementation that does nothing, so a
/// handler that only cares about (say) end-of-element fires exactly that
/// one method.
///
/// Before the root element, a document type declaration in the prolog is
/// reported to `on_doctype` (comments and PIs there to their hooks).
///
/// Hook ordering for one element:
/// 1. `on_element_start_offset`
/// 2. `before_element`
/// 3. (internal) `runtime.validate_element`
/// 4. `after_element`
/// 5. For each non-xmlns attribute, in document order:
///    1. `before_attribute`
///    2. `skip_attribute` (not for attributes in the XML Schema instance
///       namespace)
///    3. (internal) `runtime.validate_attribute`, or `runtime.skip_attribute`
///       when the handler asked to skip it
///    4. `after_attribute`
/// 6. (internal) `runtime.validate_end_of_attributes`
/// 7. (internal, xsd11) `runtime.take_deferred_attribute_results`
/// 8. `after_end_of_attributes`
/// 9. Body events: `on_text`, `on_comment`, `on_processing_instruction`.
/// 10. On the closing event:
///     1. (internal) `runtime.validate_end_element`
///     2. `after_end_element` — or, for a handler whose `wants_typed_values`
///        is `true`, `after_end_element_values` in its place
///     3. `on_element_end_offset`
///
/// `wants_typed_values` is asked once, before the first event.
pub trait ValidationEventHandler {
    /// Caller's hook-error type. Reported through
    /// [`DriveWithError::Hook`].
    type Error;

    fn before_element(&mut self, _view: ElementStartView<'_>) -> Result<(), Self::Error> {
        Ok(())
    }

    fn after_element(
        &mut self,
        _view: ElementStartView<'_>,
        _info: &SchemaInfo,
    ) -> Result<(), Self::Error> {
        Ok(())
    }

    fn before_attribute(&mut self, _view: AttributeView<'_>) -> Result<(), Self::Error> {
        Ok(())
    }

    fn after_attribute(
        &mut self,
        _view: AttributeView<'_>,
        _info: &SchemaInfo,
    ) -> Result<(), Self::Error> {
        Ok(())
    }

    /// Whether the driver should skip validating this attribute, if the
    /// element's governing type does not declare it. The default is `false`:
    /// every attribute is validated.
    ///
    /// When it returns `true`, the driver calls
    /// [`ValidationRuntime::skip_attribute`]: an attribute that no attribute
    /// use of the governing type matches is recorded without being assessed —
    /// treated as if a `processContents="skip"` attribute wildcard had matched
    /// it (that method documents what this means for the PSVI, identity
    /// constraints and ID/IDREF checks) — while a **declared** attribute is
    /// validated as usual, whatever the handler answered (a wildcard never
    /// governs an attribute an attribute use matches, Structures §3.4.4.2
    /// clause 2.1). `after_attribute` receives the resulting [`SchemaInfo`]:
    /// no type and `[validity]` notKnown for a skipped attribute.
    ///
    /// Called after `before_attribute`, for every attribute except
    /// namespace declarations and attributes in the XML Schema instance
    /// namespace (`xsi:type` and `xsi:nil` take effect at the element start,
    /// before any attribute event). The quick-xml drivers
    /// ([`drive_quick_xml_with`], and the typed build over it) honour it;
    /// [`drive_quick_xml`] runs no handler, and the tree-walking drivers
    /// (`drive_navigator`, `drive_buffer_document`) take none — they validate
    /// every attribute.
    fn skip_attribute(&mut self, _view: AttributeView<'_>) -> Result<bool, Self::Error> {
        Ok(false)
    }

    fn after_end_of_attributes(
        &mut self,
        _view: EndOfAttributesView<'_>,
    ) -> Result<(), Self::Error> {
        Ok(())
    }

    /// `depth` is the depth at which the element existed (1 = root close).
    ///
    /// Not called for a handler whose
    /// [`wants_typed_values`](Self::wants_typed_values) is `true`: such a
    /// handler gets
    /// [`after_end_element_values`](Self::after_end_element_values) in its
    /// place (whose default calls this one).
    fn after_end_element(
        &mut self,
        _info: &EndElementInfo,
        _depth: usize,
    ) -> Result<(), Self::Error> {
        Ok(())
    }

    /// Whether the handler wants the typed values the run finds, to build
    /// from them — a typed tree, typed records — rather than from a second
    /// validation of the lexical forms. The default is `false`: the handler
    /// gets verdicts only, and the driver ends each element on the runtime's
    /// value-free path.
    ///
    /// When it returns `true`, the driver
    ///
    /// * ends each element on the runtime's value-returning path and calls
    ///   [`after_end_element_values`](Self::after_end_element_values) in
    ///   place of [`after_end_element`](Self::after_end_element), lending it
    ///   the element's typed value and \[schema normalized value\]
    ///   ([`EndElementValues`]);
    /// * gives every defaulted attribute that has a type its typed value
    ///   ([`DefaultAttribute::typed_value`](crate::validation::DefaultAttribute::typed_value)
    ///   in [`EndOfAttributesView::default_attributes`]), which is otherwise
    ///   present only under
    ///   [`ValidationFlags::BUILD_PSVI_TYPED_VALUES`](crate::validation::ValidationFlags::BUILD_PSVI_TYPED_VALUES)
    ///   or for a type with `xs:QName` / `xs:NOTATION` values.
    ///
    /// Neither changes what is validated or reported: the errors, the
    /// warnings and every `[validity]` are those of a handler that does not
    /// ask. The request costs each element end what the runtime's value path
    /// costs over its value-free one (the element's normalized value is
    /// kept), and a defaulted attribute the reading of its literal.
    ///
    /// The driver asks once, before the first event of the document. A
    /// handler that wraps another one forwards both this method and
    /// `after_end_element_values` to it — a wrapper that forwards neither
    /// hides the request, and the inner handler then gets `after_end_element`
    /// without the values. The quick-xml drivers ([`drive_quick_xml_with`]
    /// and its `_in` / `_bytes` forms, and the typed build over them) honour
    /// it.
    fn wants_typed_values(&self) -> bool {
        false
    }

    /// The end of an element for a handler whose
    /// [`wants_typed_values`](Self::wants_typed_values) is `true`: `info`
    /// and `depth` as [`after_end_element`](Self::after_end_element) gets
    /// them, and `values`, the element's typed value and \[schema normalized
    /// value\] as the run found them, borrowed from the runtime for the
    /// duration of the call ([`EndElementValues`]).
    ///
    /// The default forwards to `after_end_element(info, depth)`, so a handler
    /// that only asks for the typed values of defaulted attributes keeps its
    /// end hook.
    fn after_end_element_values(
        &mut self,
        info: &EndElementInfo,
        _values: EndElementValues<'_>,
        depth: usize,
    ) -> Result<(), Self::Error> {
        self.after_end_element(info, depth)
    }

    fn on_text(&mut self, _kind: TextKind, _text: &str) -> Result<(), Self::Error> {
        Ok(())
    }

    fn on_comment(&mut self, _text: &str) -> Result<(), Self::Error> {
        Ok(())
    }

    fn on_processing_instruction(&mut self, _target: &str, _data: &str) -> Result<(), Self::Error> {
        Ok(())
    }

    /// A document type declaration in the prolog. The default accepts it and
    /// does nothing — the declaration is not processed (see
    /// [`DoctypeView`]); return an error to refuse documents that carry one.
    ///
    /// A document type declaration anywhere but in the prolog — after or
    /// inside the root element, or a second one — is not well-formed and is
    /// refused by the driver ([`DriveWithError::NotWellFormed`]) without
    /// calling this hook.
    fn on_doctype(&mut self, _doctype: DoctypeView<'_>) -> Result<(), Self::Error> {
        Ok(())
    }

    /// The document's XML declaration, before anything else of the document
    /// (see [`XmlDeclaration`](crate::xml::XmlDeclaration)). The default
    /// accepts it; return an error to refuse, for example, an `encoding` the
    /// host did not decode the text from. Not called for a document without
    /// one.
    fn on_xml_declaration(
        &mut self,
        _declaration: &crate::xml::XmlDeclaration,
    ) -> Result<(), Self::Error> {
        Ok(())
    }

    /// Byte offset into the input (a leading byte-order mark included) of
    /// the `<` of the element about to be reported to `before_element`.
    /// Default impl is a no-op; override only when building a span-aware
    /// DOM.
    fn on_element_start_offset(&mut self, _byte_pos: usize) -> Result<(), Self::Error> {
        Ok(())
    }

    /// Byte offset into the input (a leading byte-order mark included) just
    /// past the `>` of the closing tag. Default impl is a no-op; override
    /// only when building a span-aware DOM.
    fn on_element_end_offset(&mut self, _byte_pos: usize) -> Result<(), Self::Error> {
        Ok(())
    }
}

/// Zero-sized handler whose every method is the trait default.
#[derive(Debug, Default, Clone, Copy)]
pub struct NoopHandler;

impl ValidationEventHandler for NoopHandler {
    type Error = Infallible;
}

// ── Layer 1: turn-key ─────────────────────────────────────────────────────

/// Drive a quick-xml stream into `runtime`, then call
/// `runtime.end_validation()`.
///
/// Validation diagnostics arrive through the sink the runtime was built with.
/// A document that is not well-formed, or breaks the runtime's parse limits,
/// is refused ([`DriveError::NotWellFormed`], [`DriveError::LimitExceeded`]).
/// A document type declaration in the prolog is accepted and not processed;
/// comments and PIs are dropped.
///
/// For a document that is already in memory as a whole, prefer
/// [`drive_quick_xml_bytes`]: the same validation, reading the bytes in place
/// instead of through a buffer.
pub fn drive_quick_xml<R, S>(
    reader: R,
    runtime: &mut ValidationRuntime<'_, S>,
    schema_set: &SchemaSet,
) -> Result<DriveOutcome, DriveError>
where
    R: BufRead,
    S: ValidationSink,
{
    let mut buf = Vec::new();
    drive_quick_xml_in(reader, runtime, schema_set, &mut buf)
}

/// [`drive_quick_xml`] variant that reuses a caller-supplied buffer.
pub fn drive_quick_xml_in<R, S>(
    reader: R,
    runtime: &mut ValidationRuntime<'_, S>,
    schema_set: &SchemaSet,
    buf: &mut Vec<u8>,
) -> Result<DriveOutcome, DriveError>
where
    R: BufRead,
    S: ValidationSink,
{
    let xml_reader = WfReader::new_reusing(
        reader,
        runtime.parse_limits(),
        false,
        runtime.lend_wf_buffers(),
    );
    let mut handler = NoopHandler;
    let outcome =
        drive_events::<_, _, _, _, true>(xml_reader, runtime, schema_set, &mut handler, buf)
            .map_err(layer_1_error)?;
    runtime.end_validation().map_err(DriveError::Validation)?;
    Ok(outcome)
}

/// [`drive_quick_xml`] for a document that is in memory as a whole: the
/// bytes are read in place, each event borrowing `input` instead of being
/// copied into a buffer first.
///
/// What is checked and reported is the same as for [`drive_quick_xml`] over
/// the same bytes: the well-formedness rules and parse limits, the
/// diagnostics the runtime's sink receives, the outcome and every error
/// (with its byte position). Calls `runtime.end_validation()`.
///
/// ```
/// use xsd_schema::validation::{
///     drive_quick_xml_bytes, CollectingValidationSink, SchemaValidator, SchemaValidity,
///     ValidationFlags,
/// };
/// use xsd_schema::SchemaSetBuilder;
///
/// let schema_set = SchemaSetBuilder::new()
///     .add_source(
///         r#"<xs:schema xmlns:xs="http://www.w3.org/2001/XMLSchema">
///              <xs:element name="qty" type="xs:positiveInteger"/>
///            </xs:schema>"#,
///         "qty.xsd",
///     )?
///     .compile()?
///     .into_schema_set();
/// let validator = SchemaValidator::new(&schema_set, ValidationFlags::default());
///
/// // A message received whole.
/// let message: Vec<u8> = b"<qty>0</qty>".to_vec();
/// let (mut errors, mut warnings) = (Vec::new(), Vec::new());
/// let mut runtime = validator.start_run(CollectingValidationSink {
///     errors: &mut errors,
///     warnings: &mut warnings,
/// });
/// let outcome = drive_quick_xml_bytes(&message, &mut runtime, &schema_set)?;
/// drop(runtime);
/// assert_eq!(outcome.root_validity, Some(SchemaValidity::Invalid));
/// assert_eq!(errors[0].instance_path().unwrap().to_string(), "/Q{}qty[1]");
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
pub fn drive_quick_xml_bytes<S>(
    input: &[u8],
    runtime: &mut ValidationRuntime<'_, S>,
    schema_set: &SchemaSet,
) -> Result<DriveOutcome, DriveError>
where
    S: ValidationSink,
{
    let xml_reader = SliceWfReader::from_slice_reusing(
        input,
        runtime.parse_limits(),
        false,
        runtime.lend_wf_buffers(),
    );
    let mut buf = Vec::new();
    let mut handler = NoopHandler;
    let outcome =
        drive_events::<_, _, _, _, true>(xml_reader, runtime, schema_set, &mut handler, &mut buf)
            .map_err(layer_1_error)?;
    runtime.end_validation().map_err(DriveError::Validation)?;
    Ok(outcome)
}

/// A layer-2 error of the layer-1 helpers, whose handler is infallible.
fn layer_1_error(e: DriveWithError<Infallible>) -> DriveError {
    match e {
        DriveWithError::Io(e) => DriveError::Io(e),
        DriveWithError::NotWellFormed(e) => DriveError::NotWellFormed(e),
        DriveWithError::LimitExceeded(e) => DriveError::LimitExceeded(e),
        DriveWithError::Hook(never) => match never {},
    }
}

// ── Layer 2: handler-driven ───────────────────────────────────────────────

/// Drive a quick-xml stream into `runtime`, invoking `handler` at each
/// validator-event boundary.
///
/// **Does NOT call `runtime.end_validation()`.** The caller must do so after
/// any post-stream state collection (e.g. `runtime.schema_location_hints()`).
///
/// For a document that is already in memory as a whole, prefer
/// [`drive_quick_xml_with_bytes`]: the same hooks in the same order, reading
/// the bytes in place instead of through a buffer.
pub fn drive_quick_xml_with<R, S, H>(
    reader: R,
    runtime: &mut ValidationRuntime<'_, S>,
    schema_set: &SchemaSet,
    handler: &mut H,
) -> Result<DriveOutcome, DriveWithError<H::Error>>
where
    R: BufRead,
    S: ValidationSink,
    H: ValidationEventHandler,
{
    let mut buf = Vec::new();
    drive_quick_xml_with_in(reader, runtime, schema_set, handler, &mut buf)
}

/// [`drive_quick_xml_with`] variant that reuses a caller-supplied buffer.
pub fn drive_quick_xml_with_in<R, S, H>(
    reader: R,
    runtime: &mut ValidationRuntime<'_, S>,
    schema_set: &SchemaSet,
    handler: &mut H,
    buf: &mut Vec<u8>,
) -> Result<DriveOutcome, DriveWithError<H::Error>>
where
    R: BufRead,
    S: ValidationSink,
    H: ValidationEventHandler,
{
    let xml_reader = WfReader::new_reusing(
        reader,
        runtime.parse_limits(),
        false,
        runtime.lend_wf_buffers(),
    );
    drive_events::<_, _, _, _, false>(xml_reader, runtime, schema_set, handler, buf)
}

/// [`drive_quick_xml_with`] for a document that is in memory as a whole: the
/// bytes are read in place, each event borrowing `input` instead of being
/// copied into a buffer first.
///
/// The hooks are called in the same order with the same views, byte offsets
/// and errors as [`drive_quick_xml_with`] over the same bytes. **Does NOT
/// call `runtime.end_validation()`**, like [`drive_quick_xml_with`].
///
/// ```
/// use xsd_schema::validation::{
///     drive_quick_xml_with_bytes, CollectingValidationSink, SchemaValidator,
///     ValidationEventHandler, ValidationFlags,
/// };
/// use xsd_schema::SchemaSetBuilder;
///
/// /// Records where each element starts in the input.
/// #[derive(Default)]
/// struct Starts(Vec<usize>);
///
/// impl ValidationEventHandler for Starts {
///     type Error = std::convert::Infallible;
///     fn on_element_start_offset(&mut self, byte_pos: usize) -> Result<(), Self::Error> {
///         self.0.push(byte_pos);
///         Ok(())
///     }
/// }
///
/// let schema_set = SchemaSetBuilder::new()
///     .add_source(
///         r#"<xs:schema xmlns:xs="http://www.w3.org/2001/XMLSchema">
///              <xs:element name="list">
///                <xs:complexType><xs:sequence>
///                  <xs:element name="item" type="xs:string" maxOccurs="unbounded"/>
///                </xs:sequence></xs:complexType>
///              </xs:element>
///            </xs:schema>"#,
///         "list.xsd",
///     )?
///     .compile()?
///     .into_schema_set();
/// let validator = SchemaValidator::new(&schema_set, ValidationFlags::default());
///
/// let document = b"<list><item>a</item><item>b</item></list>";
/// let (mut errors, mut warnings) = (Vec::new(), Vec::new());
/// let mut runtime = validator.start_run(CollectingValidationSink {
///     errors: &mut errors,
///     warnings: &mut warnings,
/// });
/// let mut starts = Starts::default();
/// drive_quick_xml_with_bytes(document, &mut runtime, &schema_set, &mut starts)?;
/// runtime.end_validation()?;
/// drop(runtime);
/// assert!(errors.is_empty());
/// assert_eq!(starts.0, [0, 6, 20]);
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
pub fn drive_quick_xml_with_bytes<S, H>(
    input: &[u8],
    runtime: &mut ValidationRuntime<'_, S>,
    schema_set: &SchemaSet,
    handler: &mut H,
) -> Result<DriveOutcome, DriveWithError<H::Error>>
where
    S: ValidationSink,
    H: ValidationEventHandler,
{
    let xml_reader = SliceWfReader::from_slice_reusing(
        input,
        runtime.parse_limits(),
        false,
        runtime.lend_wf_buffers(),
    );
    // Not written to: the events borrow `input`.
    let mut buf = Vec::new();
    drive_events::<_, _, _, _, false>(xml_reader, runtime, schema_set, handler, &mut buf)
}

/// The drivers' loop, over either source of the well-formedness layer.
///
/// `NOOP` is true for layer 1, whose handler ignores every hook and takes no
/// value (`handler` is then a [`NoopHandler`] and is not called). The loop
/// then builds no view, no list of declarations and no `SchemaInfo`; goes
/// through the runtime's verdict steps for the element start, the attributes
/// and the end of the attributes; validates the text of `<e>text</e>` and
/// ends the element in one step; and passes over comments, processing
/// instructions and the XML declaration. The run reports the same either
/// way.
fn drive_events<'i, B, W, S, H, const NOOP: bool>(
    mut xml_reader: WfReader<B, W>,
    runtime: &mut ValidationRuntime<'_, S>,
    schema_set: &SchemaSet,
    handler: &mut H,
    buf: &mut Vec<u8>,
) -> Result<DriveOutcome, DriveWithError<H::Error>>
where
    B: BufRead,
    WfReader<B, W>: NextEvent<'i>,
    S: ValidationSink,
    H: ValidationEventHandler,
{
    let result =
        drive_events_loop::<_, _, _, _, NOOP>(&mut xml_reader, runtime, schema_set, handler, buf);
    // The reader's buffers go back to the validator for the reader of the
    // next document, also when this one stopped at an error.
    runtime.return_wf_buffers(xml_reader.into_buffers());
    result
}

/// The loop of [`drive_events`], which keeps the reader to take its buffers
/// when the loop is done.
fn drive_events_loop<'i, B, W, S, H, const NOOP: bool>(
    xml_reader: &mut WfReader<B, W>,
    runtime: &mut ValidationRuntime<'_, S>,
    _schema_set: &SchemaSet,
    handler: &mut H,
    buf: &mut Vec<u8>,
) -> Result<DriveOutcome, DriveWithError<H::Error>>
where
    B: BufRead,
    WfReader<B, W>: NextEvent<'i>,
    S: ValidationSink,
    H: ValidationEventHandler,
{
    // The names are interned in the schema set the runtime validates against,
    // whatever set the caller passed: a `NameId` of another set's table would
    // name something else in the runtime's.
    let schema_set = runtime.schema_set();
    // Every check of the shared well-formedness layer, and the run's parse
    // limits, hold for an event before it reaches this loop.
    let mut ns = NsState::new();
    let mut name_cache = LocalNameCache::new();

    let mut depth: usize = 0;
    let mut max_depth: usize = 0;
    let mut root_validity: Option<SchemaValidity> = None;
    // Character data is reported in pieces: a run containing `&amp;` arrives as
    // Text / GeneralRef / Text. A whole run is collected here so it is
    // classified and validated as one chunk, the way a single unsplit text
    // event would be. A run that is one text event of a slice source, with
    // nothing to normalize, is kept as that slice of the input; any other
    // is copied together (`PendingText`).
    let mut pending_text = PendingText::new();

    // The reader clears the buffer itself before each read.
    buf.clear();

    // Asked once: whether element ends go through the runtime's value path
    // and defaulted attributes come with their typed values.
    let wants_values = !NOOP && handler.wants_typed_values();

    // The events are taken apart by value: each arm then drops only the
    // payload it holds, which the compiler sees whole. Matched by reference,
    // the whole `Result<Event, _>` was dropped after every event, through a
    // drop function that the release build did not always inline.
    loop {
        let read_event = xml_reader.next_read_event(buf);
        // Where the event starts: for the offset hooks, which layer 1 has
        // none of.
        let event_start = if NOOP {
            0
        } else {
            xml_reader.event_start() as usize
        };
        let read_event = match read_event {
            Ok(event) => event,
            Err(e) => {
                // The text gathered so far is validated before the error, as
                // before any other event.
                flush_text_run::<_, _, NOOP>(&mut pending_text, runtime, handler)?;
                return Err(drive_error(e));
            }
        };

        // A run of character data containing `&amp;` or `&#65;` is reported as
        // Text / GeneralRef / Text, so gather the whole run before validating
        // it — splitting it would classify the pieces separately and report a
        // single ill-placed run more than once. A text event of a slice
        // source borrows the input, not `buf`, so it can be kept across the
        // next read.
        let event = match read_event {
            ReadEvent::Input(Event::Text(e)) if depth > 0 => {
                let (has_cr, all_ws) = xml_reader.last_text_has_cr_and_all_ws();
                pending_text.push_input_text(e, xml_reader.quick_xml_version(), has_cr, all_ws);
                continue;
            }
            ReadEvent::Buffered(Event::Text(e)) if depth > 0 => {
                let (has_cr, all_ws) = xml_reader.last_text_has_cr_and_all_ws();
                pending_text.push_buffered_text(e, xml_reader.quick_xml_version(), has_cr, all_ws);
                continue;
            }
            ReadEvent::Input(Event::GeneralRef(e)) | ReadEvent::Buffered(Event::GeneralRef(e))
                if depth > 0 =>
            {
                let resolved = resolve_general_ref(&e)
                    .map_err(|e| drive_error(xml_reader.recheck().decoding(e)))?;
                pending_text.push_str(&resolved);
                continue;
            }
            ReadEvent::Input(event) => event,
            ReadEvent::Buffered(event) => event,
        };

        if let Event::End(_end) = event {
            if NOOP {
                // Layer 1: the text before the end tag and the end of the
                // element in one step of the runtime, which does not copy the
                // text of a valid leaf element of a simple type.
                let end_validity = if let Some((text, all_ws)) = pending_text.as_slice() {
                    let (validity, _) = runtime.validate_text_and_end_element_verdict(text, all_ws);
                    pending_text.clear();
                    validity
                } else {
                    runtime.validate_end_element_verdict().0
                };
                if depth == 1 {
                    root_validity = Some(end_validity);
                }
                ns.pop_if_declared(depth);
                depth = depth.saturating_sub(1);
                continue;
            }

            // Layer 2: the text is validated before `on_text` sees it, so
            // its diagnostics are reported even when the hook fails.
            flush_text_run::<_, _, false>(&mut pending_text, runtime, handler)?;
            let end_validity = close_element::<_, _, _, _, false>(
                runtime,
                handler,
                wants_values,
                depth,
                xml_reader,
            )?;
            if depth == 1 {
                root_validity = Some(end_validity);
            }
            ns.pop_if_declared(depth);
            depth = depth.saturating_sub(1);
            continue;
        }

        flush_text_run::<_, _, NOOP>(&mut pending_text, runtime, handler)?;

        match event {
            Event::Start(e) => {
                handle_start_or_empty::<_, _, _, _, NOOP>(
                    &e,
                    false,
                    event_start,
                    xml_reader,
                    runtime,
                    schema_set,
                    handler,
                    wants_values,
                    &mut ns,
                    &mut name_cache,
                    &mut depth,
                    &mut max_depth,
                    &mut root_validity,
                )?;
            }
            Event::Empty(e) => {
                handle_start_or_empty::<_, _, _, _, NOOP>(
                    &e,
                    true,
                    event_start,
                    xml_reader,
                    runtime,
                    schema_set,
                    handler,
                    wants_values,
                    &mut ns,
                    &mut name_cache,
                    &mut depth,
                    &mut max_depth,
                    &mut root_validity,
                )?;
            }
            Event::End(_) => unreachable!("handled above"),
            Event::CData(e) if depth > 0 => {
                // XML 1.0 / 1.1 line-end normalization (§2.11), as for text.
                let s = crate::xml::reader::cdata_content(&e, xml_reader.quick_xml_version());
                runtime.validate_text(&s);
                if !NOOP {
                    handler
                        .on_text(TextKind::CData, &s)
                        .map_err(DriveWithError::Hook)?;
                }
            }
            Event::Text(_) | Event::GeneralRef(_) | Event::CData(_) => {
                // Outside any element: white space (the reader refuses
                // anything else there) — significant for neither validator
                // nor handler.
            }
            Event::Comment(e) => {
                if !NOOP {
                    handler.on_comment(&e).map_err(DriveWithError::Hook)?;
                }
            }
            Event::PI(e) => {
                if !NOOP {
                    let (target, data) = parse_pi_content(&e);
                    handler
                        .on_processing_instruction(target, data)
                        .map_err(DriveWithError::Hook)?;
                }
            }
            Event::DocType(e) => {
                // In the prolog (the reader refuses one anywhere else). The
                // keyword is checked on the markup before the hook sees it.
                if NOOP {
                    xml_reader.confirm_doctype(buf).map_err(drive_error)?;
                } else {
                    let text = String::from(&*e);
                    xml_reader.confirm_doctype(buf).map_err(drive_error)?;
                    let name_end = text
                        .find([' ', '\t', '\n', '\r', '['])
                        .unwrap_or(text.len());
                    handler
                        .on_doctype(DoctypeView {
                            name: &text[..name_end],
                            text: &text,
                            byte_pos: event_start,
                        })
                        .map_err(DriveWithError::Hook)?;
                }
            }
            Event::Decl(_) => {
                if !NOOP {
                    if let Some(declaration) = xml_reader.declaration() {
                        handler
                            .on_xml_declaration(&declaration.to_declaration())
                            .map_err(DriveWithError::Hook)?;
                    }
                }
            }
            Event::Eof => {
                if depth != 0 {
                    // The reader refuses input that ends inside an element
                    // before it returns `Eof`.
                    return Err(drive_error(xml_reader.recheck().truncated(depth)));
                }
                break;
            }
        }
    }

    Ok(DriveOutcome {
        root_validity,
        max_depth,
    })
}

// ── Internals ─────────────────────────────────────────────────────────────

/// The slots of a [`LocalNameCache`]; a power of two.
const NAME_CACHE_SIZE: usize = 128;
const NAME_CACHE_MASK: usize = NAME_CACHE_SIZE - 1;

/// The local names a run met last, with their ids: a direct-mapped cache in
/// front of the schema set's name table, on the stack. A name that is in its
/// slot costs one comparison, with no borrow of the table and no hashing of
/// the whole name; any other is interned as before and takes the slot. Each
/// slot holds the table's own copy of the name, which lives as long as the
/// schema set, so the cache allocates nothing.
struct LocalNameCache<'s> {
    slots: [(&'s str, NameId); NAME_CACHE_SIZE],
}

impl<'s> LocalNameCache<'s> {
    #[inline]
    fn new() -> Self {
        Self {
            slots: [("", well_known::EMPTY); NAME_CACHE_SIZE],
        }
    }

    /// The id of `name` in `schema_set`'s name table, interning it there if
    /// it is new.
    #[inline]
    fn get_or_add(&mut self, name: &str, schema_set: &'s SchemaSet) -> NameId {
        // The slot: a few bytes of the name and its length. The slot's name
        // is compared whole, so a collision only costs the table lookup.
        let b = name.as_bytes();
        let len = b.len();
        let h = if len == 0 {
            0usize
        } else {
            let first = b[0] as usize;
            let second = b[1.min(len - 1)] as usize;
            let mid = b[len >> 1] as usize;
            let last = b[len - 1] as usize;
            (first
                .wrapping_mul(31)
                .wrapping_add(second)
                .wrapping_mul(31)
                .wrapping_add(mid)
                .wrapping_mul(31)
                .wrapping_add(last)
                .wrapping_add(len.wrapping_mul(17)))
                & NAME_CACHE_MASK
        };
        let slot = &mut self.slots[h];
        if slot.0 == name {
            return slot.1;
        }
        let id = schema_set.name_table.add(name);
        *slot = (schema_set.name_table.resolve_ref(id), id);
        id
    }
}

/// Where the run of character data gathered so far is, and whether it is
/// XML white space only.
#[derive(Clone, Copy)]
enum PendingTextState<'i> {
    Empty,
    /// One text event of a slice source that needs no normalization: the
    /// bytes of the input themselves.
    Borrowed {
        text: &'i str,
        all_ws: bool,
    },
    /// Copied together in `PendingText::owned`: more than one piece, a piece
    /// read through a buffer, or a piece whose line ends were normalized.
    Owned {
        all_ws: bool,
    },
}

/// The run of character data before the next markup that ends it. Never an
/// empty run: `as_slice` is `None` until something was pushed.
struct PendingText<'i> {
    state: PendingTextState<'i>,
    /// Kept between runs for its capacity.
    owned: String,
}

impl<'i> PendingText<'i> {
    #[inline]
    fn new() -> Self {
        Self {
            state: PendingTextState::Empty,
            owned: String::new(),
        }
    }

    /// The run and whether it is white space only; `None` if there is none.
    #[inline]
    fn as_slice(&self) -> Option<(&str, bool)> {
        match self.state {
            PendingTextState::Empty => None,
            PendingTextState::Borrowed { text, all_ws } => Some((text, all_ws)),
            PendingTextState::Owned { all_ws } => Some((&self.owned, all_ws)),
        }
    }

    #[inline]
    fn clear(&mut self) {
        if matches!(self.state, PendingTextState::Owned { .. }) {
            self.owned.clear();
        }
        self.state = PendingTextState::Empty;
    }

    /// A text event of a slice source. XML 1.0 / 1.1 line-end normalization
    /// (§2.11) is applied where it can change the text: to a text with a
    /// `\r`, and to any text of an XML 1.1 document (which also normalizes
    /// U+0085 and U+2028). `has_cr` and `all_ws` are what the reader found in
    /// the text as it checked it
    /// ([`WfReader::last_text_has_cr_and_all_ws`]); the text is not scanned
    /// for them again.
    #[inline]
    fn push_input_text(
        &mut self,
        e: BytesText<'i>,
        version: quick_xml::XmlVersion,
        has_cr: bool,
        all_ws: bool,
    ) {
        if e.is_empty() {
            return;
        }
        if !has_cr && version != quick_xml::XmlVersion::Explicit1_1 {
            let inner = e.into_inner();
            if matches!(self.state, PendingTextState::Empty) {
                if let Cow::Borrowed(s) = inner {
                    self.state = PendingTextState::Borrowed { text: s, all_ws };
                    return;
                }
            }
            self.append_str(&inner, all_ws);
        } else {
            let norm = e.xml_content(version);
            let norm_ws = crate::validation::is_xml_white_space(&norm);
            self.append_str(&norm, norm_ws);
        }
    }

    /// A text event read through a buffer, which the next read overwrites:
    /// always copied. Normalized as [`push_input_text`](Self::push_input_text)
    /// does.
    #[inline]
    fn push_buffered_text(
        &mut self,
        e: BytesText<'_>,
        version: quick_xml::XmlVersion,
        has_cr: bool,
        all_ws: bool,
    ) {
        if e.is_empty() {
            return;
        }
        if !has_cr && version != quick_xml::XmlVersion::Explicit1_1 {
            let inner = e.into_inner();
            self.append_str(&inner, all_ws);
        } else {
            let norm = e.xml_content(version);
            let norm_ws = crate::validation::is_xml_white_space(&norm);
            self.append_str(&norm, norm_ws);
        }
    }

    /// The replacement text of a character or entity reference.
    #[inline]
    fn push_str(&mut self, s: &str) {
        if s.is_empty() {
            return;
        }
        let s_ws = crate::validation::is_xml_white_space(s);
        self.append_str(s, s_ws);
    }

    fn append_str(&mut self, s: &str, s_ws: bool) {
        let combined_ws = match self.state {
            PendingTextState::Empty => {
                self.owned.clear();
                s_ws
            }
            PendingTextState::Borrowed { text, all_ws } => {
                self.owned.clear();
                self.owned.push_str(text);
                all_ws && s_ws
            }
            PendingTextState::Owned { all_ws } => all_ws && s_ws,
        };
        self.owned.push_str(s);
        self.state = PendingTextState::Owned {
            all_ws: combined_ws,
        };
    }
}

/// The namespace bindings in scope during one run.
///
/// - Nothing is allocated before the document declares a namespace.
/// - Each binding keeps the id of its namespace name, interned once when the
///   declaration is read and not again for each element or attribute.
/// - `scope_stack` has an entry only for an element that declares bindings
///   (with its depth), so an element that declares none pushes and pops
///   nothing.
/// - `xsi_bound_count` counts the prefixes in scope that are bound to the
///   `xsi` namespace: while there is none, no attribute can be `xsi:type` or
///   `xsi:nil`, and the attributes are not searched for them.
struct NsState {
    prefix_map: PrefixMap,
    default_ns: Vec<NsBinding>,
    scope_stack: Vec<(usize, Vec<Vec<u8>>)>,
    /// The bindings in scope as the runtime takes them, as of the last
    /// [`refresh_snapshot`](Self::refresh_snapshot).
    snapshot: NamespaceContextSnapshot,
    /// Set when a scope that declares bindings is pushed or popped.
    snapshot_stale: bool,
    xsi_bound_count: usize,
}

impl NsState {
    #[inline]
    fn new() -> Self {
        Self {
            prefix_map: PrefixMap::default(),
            default_ns: Vec::new(),
            scope_stack: Vec::new(),
            snapshot: NamespaceContextSnapshot::default(),
            snapshot_stale: false,
            xsi_bound_count: 0,
        }
    }

    #[inline]
    fn current_default_ns(&self) -> (&str, Option<NameId>) {
        match self.default_ns.last() {
            Some((uri, id)) => (uri.as_str(), *id),
            None => ("", None),
        }
    }

    #[inline]
    fn has_xsi_binding(&self) -> bool {
        self.xsi_bound_count > 0
    }

    #[inline]
    fn resolve_prefix(&self, prefix: &[u8]) -> Option<(&str, Option<NameId>)> {
        if prefix == b"xml" {
            return Some((XML_NAMESPACE, Some(well_known::XML_NAMESPACE)));
        }
        self.prefix_map
            .get(prefix)
            .and_then(|stack| stack.last())
            .filter(|(uri, _)| !uri.is_empty())
            .map(|(uri, id)| (uri.as_str(), *id))
    }

    /// Pushes the bindings the start tag declares, for a tag that has
    /// namespace declarations. Returns them as (prefix, namespace name) for
    /// the handler's view; layer 1 (`NOOP`) has no view and gets an empty
    /// list.
    fn push_scope<E, const NOOP: bool>(
        &mut self,
        tag: &str,
        spans: &[AttrSpan],
        version: quick_xml::XmlVersion,
        at: Recheck,
        depth: usize,
        schema_set: &SchemaSet,
    ) -> Result<Vec<(String, String)>, DriveWithError<E>> {
        let mut declared: Vec<Vec<u8>> = Vec::new();
        let mut decls_owned: Vec<(String, String)> = Vec::new();

        for span in spans {
            if span.kind == AttrKind::Attribute {
                continue;
            }
            let prefix_str = span.prefix_in(tag).ok_or_else(|| drive_error(at.utf8()))?;
            let prefix_bytes = prefix_str.as_bytes();
            let uri = span
                .value_in(tag, version)
                .map_err(|e| drive_error(at.decoding(e)))?
                .into_owned();
            let ns_id = if uri.is_empty() {
                None
            } else {
                Some(schema_set.name_table.add(&uri))
            };
            if prefix_bytes.is_empty() {
                if !NOOP {
                    decls_owned.push((String::new(), uri.clone()));
                }
                self.default_ns.push((uri, ns_id));
                declared.push(Vec::new());
            } else {
                if uri == XSI_NAMESPACE {
                    self.xsi_bound_count += 1;
                }
                if !NOOP {
                    decls_owned.push((prefix_str.to_string(), uri.clone()));
                }
                self.prefix_map
                    .entry(prefix_bytes.to_vec())
                    .or_default()
                    .push((uri, ns_id));
                declared.push(prefix_bytes.to_vec());
            }
        }

        if !declared.is_empty() {
            self.scope_stack.push((depth, declared));
            self.snapshot_stale = true;
        }
        Ok(decls_owned)
    }

    #[inline(always)]
    fn pop_if_declared(&mut self, depth: usize) {
        if self.scope_stack.last().is_some_and(|(d, _)| *d == depth) {
            self.pop_declared();
        }
    }

    #[cold]
    #[inline(never)]
    fn pop_declared(&mut self) {
        if let Some((_, declared)) = self.scope_stack.pop() {
            self.snapshot_stale = true;
            for prefix in declared {
                if prefix.is_empty() {
                    self.default_ns.pop();
                } else if let Some(stack) = self.prefix_map.get_mut(&prefix) {
                    if let Some((uri, _)) = stack.pop() {
                        if uri == XSI_NAMESPACE {
                            self.xsi_bound_count -= 1;
                        }
                    }
                    if stack.is_empty() {
                        self.prefix_map.remove(&prefix);
                    }
                }
            }
        }
    }

    /// Brings [`snapshot`](Self::snapshot) up to date with the bindings in
    /// scope. The snapshot is rebuilt only after a scope that declares
    /// bindings was pushed or popped.
    #[inline]
    fn refresh_snapshot(&mut self, schema_set: &SchemaSet) {
        if self.snapshot_stale {
            self.rebuild_snapshot(schema_set);
        }
    }

    /// The bindings in scope, as of the last
    /// [`refresh_snapshot`](Self::refresh_snapshot).
    #[inline]
    fn snapshot(&self) -> &NamespaceContextSnapshot {
        &self.snapshot
    }

    #[cold]
    #[inline(never)]
    fn rebuild_snapshot(&mut self, schema_set: &SchemaSet) {
        self.snapshot.default_ns = self.current_default_ns().1;
        self.snapshot.bindings.clear();
        for (prefix_bytes, stack) in &self.prefix_map {
            // A prefix bound to the empty name is undeclared (Namespaces in
            // XML 1.1 §5): it is not in scope.
            let Some((_, Some(uri_id))) = stack.last() else {
                continue;
            };
            if let Ok(prefix_str) = std::str::from_utf8(prefix_bytes) {
                if prefix_str == "xml" || prefix_str == "xmlns" {
                    continue;
                }
                let prefix_id = schema_set.name_table.add(prefix_str);
                self.snapshot.bindings.push((prefix_id, *uri_id));
            }
        }
        self.snapshot_stale = false;
    }
}

/// The driver's error for an error of the well-formedness layer.
fn drive_error<E>(e: WfError) -> DriveWithError<E> {
    match e {
        WfError::Io(e) => DriveWithError::Io(e),
        WfError::NotWellFormed(e) => DriveWithError::NotWellFormed(e),
        WfError::Limit(e) => DriveWithError::LimitExceeded(e),
    }
}

/// Validate and forward an accumulated run of character data, then reset it.
///
/// Runs of XML white space only go through the whitespace path, which
/// element-only content models ignore; anything else is character content.
/// The run was classified while it was gathered. Layer 1 (`NOOP`) has no
/// text hook.
// Inlined into each instance of the loop (`drive_events` runs once per
// source and layer): with several callers LLVM would keep these out of line,
// which costs the buffered path about 2 % of its instructions on many small
// elements.
#[inline(always)]
fn flush_text_run<S, H, const NOOP: bool>(
    pending: &mut PendingText<'_>,
    runtime: &mut ValidationRuntime<'_, S>,
    handler: &mut H,
) -> Result<(), DriveWithError<H::Error>>
where
    S: ValidationSink,
    H: ValidationEventHandler,
{
    let Some((text, all_ws)) = pending.as_slice() else {
        return Ok(());
    };

    let kind = if all_ws {
        runtime.validate_whitespace_known(text);
        TextKind::Whitespace
    } else {
        runtime.validate_text_known(text, true);
        TextKind::Character
    };
    let result = if NOOP {
        Ok(())
    } else {
        handler.on_text(kind, text).map_err(DriveWithError::Hook)
    };
    pending.clear();
    result
}

#[allow(clippy::too_many_arguments)]
fn handle_start_or_empty<'s, R, W, S, H, const NOOP: bool>(
    e: &BytesStart<'_>,
    is_empty: bool,
    event_start: usize,
    xml_reader: &WfReader<R, W>,
    runtime: &mut ValidationRuntime<'_, S>,
    schema_set: &'s SchemaSet,
    handler: &mut H,
    wants_values: bool,
    ns: &mut NsState,
    name_cache: &mut LocalNameCache<'s>,
    depth: &mut usize,
    max_depth: &mut usize,
    root_validity: &mut Option<SchemaValidity>,
) -> Result<(), DriveWithError<H::Error>>
where
    R: BufRead,
    S: ValidationSink,
    H: ValidationEventHandler,
{
    *depth += 1;
    if *depth > *max_depth {
        *max_depth = *depth;
    }

    let tag: &str = e;
    let spans = xml_reader.attributes();
    let decl_count = xml_reader.namespace_declarations();
    let version = xml_reader.quick_xml_version();
    // The reader checked the tag (UTF-8, bound prefixes, references): `at`
    // reports what still fails as the refusal it is (see `Recheck`).
    let at = xml_reader.recheck();

    // 1. Push the xmlns scope, for a tag that declares namespaces: the
    // reader counted its declarations while it checked the tag.
    let ns_decls_owned = if decl_count != 0 {
        match ns.push_scope::<_, NOOP>(tag, spans, version, at, *depth, schema_set) {
            Ok(v) => v,
            Err(err) => {
                *depth -= 1;
                return Err(err);
            }
        }
    } else {
        Vec::new()
    };

    // 2. Resolve the element's QName, split at the colon the reader found
    // while it scanned the name.
    let raw_name = e.name().0;
    let (elem_prefix, local_name) = match xml_reader.name_colon() {
        Some(colon) => match (raw_name.get(..colon), raw_name.get(colon + 1..)) {
            (Some(p), Some(l)) => (p, l),
            _ => split_prefix_local(raw_name),
        },
        None => ("", raw_name),
    };
    let namespace_id = if elem_prefix.is_empty() {
        ns.current_default_ns().1
    } else {
        match ns.resolve_prefix(elem_prefix.as_bytes()) {
            Some((_, id)) => id,
            None => {
                ns.pop_if_declared(*depth);
                *depth -= 1;
                return Err(drive_error(at.unbound(elem_prefix.as_bytes())));
            }
        }
    };
    let local_id = name_cache.get_or_add(local_name, schema_set);

    // 3. Look for xsi:type / xsi:nil, on a tag that has attributes other
    // than declarations, while a prefix is bound to the xsi namespace.
    let has_non_xmlns_attrs = spans.len() > decl_count;
    let (xsi_type, xsi_nil) = if has_non_xmlns_attrs && ns.has_xsi_binding() {
        match scan_xsi_attributes(tag, spans, version, at, ns) {
            Ok(v) => v,
            Err(err) => {
                ns.pop_if_declared(*depth);
                *depth -= 1;
                return Err(err);
            }
        }
    } else {
        (None, None)
    };

    ns.refresh_snapshot(schema_set);
    let ns_ctx = ns.snapshot();

    if NOOP {
        // Layer 1: the runtime's verdict steps, and no hook.
        runtime.validate_element_by_id_novalue(
            local_id,
            namespace_id,
            xsi_type.as_deref(),
            xsi_nil.as_deref(),
            ns_ctx,
        );

        if has_non_xmlns_attrs {
            for span in spans {
                if span.kind != AttrKind::Attribute {
                    continue;
                }
                let attr_local = span.local_in(tag).ok_or_else(|| drive_error(at.utf8()))?;
                let attr_prefix = span.prefix_in(tag).ok_or_else(|| drive_error(at.utf8()))?;
                let attr_ns_id = if attr_prefix.is_empty() {
                    None
                } else {
                    match ns.resolve_prefix(attr_prefix.as_bytes()) {
                        Some((_, id)) => id,
                        None => return Err(drive_error(at.unbound(attr_prefix.as_bytes()))),
                    }
                };
                let value = span
                    .value_in(tag, version)
                    .map_err(|e| drive_error(at.decoding(e)))?;
                let attr_local_id = name_cache.get_or_add(attr_local, schema_set);
                runtime.validate_attribute_by_id_novalue(attr_local_id, attr_ns_id, value.as_ref());
            }
        }

        runtime.validate_end_of_attributes_novalue();
        #[cfg(feature = "xsd11")]
        runtime.clear_deferred_attribute_results();
    } else {
        let ns_decls: Vec<(&str, &str)> = ns_decls_owned
            .iter()
            .map(|(p, u)| (p.as_str(), u.as_str()))
            .collect();
        let namespace_uri = if elem_prefix.is_empty() {
            ns.current_default_ns().0
        } else {
            ns.resolve_prefix(elem_prefix.as_bytes())
                .map_or("", |(u, _)| u)
        };

        let view = ElementStartView {
            local_name,
            namespace_uri,
            prefix: elem_prefix,
            xsi_type: xsi_type.as_deref(),
            xsi_nil: xsi_nil.as_deref(),
            ns_context: ns_ctx,
            namespace_decls: &ns_decls,
            is_empty,
        };

        // Spans + before_element.
        if let Err(err) = handler.on_element_start_offset(event_start) {
            ns.pop_if_declared(*depth);
            *depth -= 1;
            return Err(DriveWithError::Hook(err));
        }
        if let Err(err) = handler.before_element(view) {
            ns.pop_if_declared(*depth);
            *depth -= 1;
            return Err(DriveWithError::Hook(err));
        }

        // Element validation + after_element.
        let info = runtime.validate_element_by_id(
            local_id,
            namespace_id,
            xsi_type.as_deref(),
            xsi_nil.as_deref(),
            ns_ctx,
        );
        handler
            .after_element(view, &info)
            .map_err(DriveWithError::Hook)?;

        // Attributes.
        if has_non_xmlns_attrs {
            for span in spans {
                if span.kind != AttrKind::Attribute {
                    continue;
                }
                let attr_local = span.local_in(tag).ok_or_else(|| drive_error(at.utf8()))?;
                let attr_prefix = span.prefix_in(tag).ok_or_else(|| drive_error(at.utf8()))?;
                let (attr_ns, attr_ns_id): (&str, Option<NameId>) = if attr_prefix.is_empty() {
                    ("", None)
                } else {
                    match ns.resolve_prefix(attr_prefix.as_bytes()) {
                        Some(pair) => pair,
                        None => return Err(drive_error(at.unbound(attr_prefix.as_bytes()))),
                    }
                };
                let value = span
                    .value_in(tag, version)
                    .map_err(|e| drive_error(at.decoding(e)))?;

                let av = AttributeView {
                    local_name: attr_local,
                    namespace_uri: attr_ns,
                    prefix: attr_prefix,
                    value: value.as_ref(),
                };
                handler.before_attribute(av).map_err(DriveWithError::Hook)?;
                let skip = attr_ns != XSI_NAMESPACE
                    && handler.skip_attribute(av).map_err(DriveWithError::Hook)?;
                let attr_info = if skip {
                    runtime.skip_attribute(attr_local, attr_ns, value.as_ref())
                } else {
                    let attr_local_id = name_cache.get_or_add(attr_local, schema_set);
                    runtime.validate_attribute_by_id(attr_local_id, attr_ns_id, value.as_ref())
                };
                handler
                    .after_attribute(av, &attr_info)
                    .map_err(DriveWithError::Hook)?;
            }
        }

        // End-of-attributes.
        let eoa_info = runtime.validate_end_of_attributes();
        #[cfg(feature = "xsd11")]
        let deferred = runtime.take_deferred_attribute_results();
        let defaults = if wants_values {
            runtime.take_default_attributes_typed()
        } else {
            runtime.take_default_attributes()
        };
        let eoa_view = EndOfAttributesView {
            info: &eoa_info,
            default_attributes: &defaults,
            #[cfg(feature = "xsd11")]
            deferred_attribute_results: &deferred,
        };
        handler
            .after_end_of_attributes(eoa_view)
            .map_err(DriveWithError::Hook)?;
    }

    // For empty elements, close inline.
    if is_empty {
        let end_validity =
            close_element::<_, _, _, _, NOOP>(runtime, handler, wants_values, *depth, xml_reader)?;
        if *depth == 1 {
            *root_validity = Some(end_validity);
        }
        ns.pop_if_declared(*depth);
        *depth -= 1;
    }

    Ok(())
}

/// End the open element, for `<e/>` and `</e>` alike: the runtime's end step,
/// the handler's end hook, then its end offset. Returns the element's
/// `[validity]`. Layer 1 (`NOOP`) takes the verdict and calls no hook.
#[inline(always)]
fn close_element<R, W, S, H, const NOOP: bool>(
    runtime: &mut ValidationRuntime<'_, S>,
    handler: &mut H,
    wants_values: bool,
    depth: usize,
    xml_reader: &WfReader<R, W>,
) -> Result<SchemaValidity, DriveWithError<H::Error>>
where
    R: BufRead,
    S: ValidationSink,
    H: ValidationEventHandler,
{
    if NOOP {
        let (validity, _validation_attempted) = runtime.validate_end_element_verdict();
        return Ok(validity);
    }
    let end_validity = if !wants_values {
        let (validity, validation_attempted) = runtime.validate_end_element_verdict();
        let end = EndElementInfo {
            validity,
            validation_attempted,
        };
        handler
            .after_end_element(&end, depth)
            .map_err(DriveWithError::Hook)?;
        validity
    } else {
        runtime.validate_end_element_with(
            |validity, validation_attempted, typed_value, normalized_value| {
                let end = EndElementInfo {
                    validity,
                    validation_attempted,
                };
                let values = EndElementValues {
                    typed_value,
                    normalized_value,
                };
                handler
                    .after_end_element_values(&end, values, depth)
                    .map(|()| validity)
                    .map_err(DriveWithError::Hook)
            },
        )?
    };
    let end_pos = xml_reader.buffer_position() as usize;
    handler
        .on_element_end_offset(end_pos)
        .map_err(DriveWithError::Hook)?;
    Ok(end_validity)
}

/// The values of the tag's `xsi:type` and `xsi:nil` attributes, if it has
/// them: the attributes whose prefix is bound to the xsi namespace.
#[cold]
#[inline(never)]
fn scan_xsi_attributes<E>(
    tag: &str,
    spans: &[AttrSpan],
    version: quick_xml::XmlVersion,
    at: Recheck,
    ns: &NsState,
) -> Result<(Option<String>, Option<String>), DriveWithError<E>> {
    let mut xsi_type: Option<String> = None;
    let mut xsi_nil: Option<String> = None;
    for span in spans {
        if span.kind != AttrKind::Attribute {
            continue;
        }
        let prefix = span.prefix_in(tag).ok_or_else(|| drive_error(at.utf8()))?;
        if prefix.is_empty() {
            continue;
        }
        let Some((ns_uri, _)) = ns.resolve_prefix(prefix.as_bytes()) else {
            continue;
        };
        if ns_uri != XSI_NAMESPACE {
            continue;
        }
        let local = span.local_in(tag).ok_or_else(|| drive_error(at.utf8()))?;
        match local {
            "type" => {
                xsi_type = Some(
                    span.value_in(tag, version)
                        .map_err(|e| drive_error(at.decoding(e)))?
                        .into_owned(),
                )
            }
            "nil" => {
                xsi_nil = Some(
                    span.value_in(tag, version)
                        .map_err(|e| drive_error(at.decoding(e)))?
                        .into_owned(),
                )
            }
            _ => {}
        }
    }
    Ok((xsi_type, xsi_nil))
}

fn split_prefix_local(name: &str) -> (&str, &str) {
    match name.split_once(':') {
        Some((prefix, local)) => (prefix, local),
        None => ("", name),
    }
}

fn parse_pi_content(raw: &str) -> (&str, &str) {
    // `PI ::= '<?' PITarget (S (Char* - (Char* '?>')))? '?>'` (XML 1.0 §2.6):
    // only the `S` separating the target from the data is not data. Whatever
    // follows it — trailing whitespace included — is the data verbatim.
    let raw = raw.trim_start();
    match raw.find(|c: char| c.is_ascii_whitespace()) {
        Some(pos) => (&raw[..pos], raw[pos..].trim_start()),
        None => (raw, ""),
    }
}

// ── Tests ─────────────────────────────────────────────────────────────────

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pipeline::load_and_process_schema;
    use crate::validation::{
        CollectingValidationSink, SchemaValidator, ValidationFlags, ValidationWarning,
    };

    fn load_schema(xsd: &str) -> SchemaSet {
        let mut ss = SchemaSet::new();
        load_and_process_schema(xsd.as_bytes(), "test.xsd", &mut ss, None).expect("schema parse");
        ss
    }

    fn run(xsd: &str, instance: &str) -> (DriveOutcome, Vec<String>) {
        let schema_set = load_schema(xsd);
        let validator = SchemaValidator::new(&schema_set, ValidationFlags::default());
        let mut errors = Vec::new();
        let mut warnings: Vec<ValidationWarning> = Vec::new();
        let sink = CollectingValidationSink {
            errors: &mut errors,
            warnings: &mut warnings,
        };
        let mut runtime = validator.start_run(sink);
        let outcome =
            drive_quick_xml(instance.as_bytes(), &mut runtime, &schema_set).expect("drive failed");
        (outcome, errors.iter().map(|e| e.to_string()).collect())
    }

    #[test]
    fn simple_valid_root() {
        let (outcome, errors) = run(
            r#"<xs:schema xmlns:xs="http://www.w3.org/2001/XMLSchema">
                <xs:element name="root" type="xs:string"/>
            </xs:schema>"#,
            "<root>hello</root>",
        );
        assert!(errors.is_empty(), "expected no errors, got {errors:?}");
        assert!(matches!(outcome.root_validity, Some(SchemaValidity::Valid)));
        assert_eq!(outcome.max_depth, 1);
    }

    /// The namespace snapshot is rebuilt only when a scope that declares
    /// bindings is pushed or popped: a binding is seen inside the element
    /// that declares it and not by the siblings after it, whether the
    /// declaring element closes with an end tag or is empty.
    #[test]
    fn a_binding_does_not_outlive_the_element_that_declares_it() {
        let (outcome, errors) = run(
            r#"<xs:schema xmlns:xs="http://www.w3.org/2001/XMLSchema">
                <xs:element name="r">
                    <xs:complexType>
                        <xs:choice maxOccurs="unbounded">
                            <xs:element name="q" type="xs:QName"/>
                            <xs:element name="e"><xs:complexType/></xs:element>
                        </xs:choice>
                    </xs:complexType>
                </xs:element>
            </xs:schema>"#,
            r#"<r><q xmlns:p="urn:x">p:v</q><q>p:v</q><e xmlns:p="urn:y"/><q>p:v</q><q xmlns:p="urn:z">p:v</q></r>"#,
        );
        let undeclared: Vec<&String> = errors
            .iter()
            .filter(|e| e.contains("undeclared prefix 'p'"))
            .collect();
        assert_eq!(
            undeclared.len(),
            2,
            "the second and third q see no binding of p: {errors:?}"
        );
        assert_eq!(errors.len(), 2, "{errors:?}");
        assert!(matches!(
            outcome.root_validity,
            Some(SchemaValidity::Invalid)
        ));
    }

    #[test]
    fn empty_root_element() {
        let (outcome, _errors) = run(
            r#"<xs:schema xmlns:xs="http://www.w3.org/2001/XMLSchema">
                <xs:element name="root">
                    <xs:complexType/>
                </xs:element>
            </xs:schema>"#,
            "<root/>",
        );
        assert!(matches!(outcome.root_validity, Some(SchemaValidity::Valid)));
        assert_eq!(outcome.max_depth, 1);
    }

    #[test]
    fn unexpected_eof_open_element() {
        let schema_set = load_schema(
            r#"<xs:schema xmlns:xs="http://www.w3.org/2001/XMLSchema">
                <xs:element name="root" type="xs:string"/>
            </xs:schema>"#,
        );
        let validator = SchemaValidator::new(&schema_set, ValidationFlags::default());
        let mut errors = Vec::new();
        let mut warnings: Vec<ValidationWarning> = Vec::new();
        let sink = CollectingValidationSink {
            errors: &mut errors,
            warnings: &mut warnings,
        };
        let mut runtime = validator.start_run(sink);
        // Truncated stream: open tag with no close.
        let res = drive_quick_xml("<root>".as_bytes(), &mut runtime, &schema_set);
        match res {
            Err(DriveError::NotWellFormed(e)) => {
                assert_eq!(e.rule(), crate::xml::WellFormednessRule::Truncated);
                assert!(e.message().contains("1 element"), "{e}");
            }
            other => panic!("expected NotWellFormed(Truncated), got {other:?}"),
        }
    }

    #[test]
    fn unbound_attribute_prefix_errors() {
        let schema_set = load_schema(
            r#"<xs:schema xmlns:xs="http://www.w3.org/2001/XMLSchema">
                <xs:element name="root">
                    <xs:complexType>
                        <xs:anyAttribute processContents="skip"/>
                    </xs:complexType>
                </xs:element>
            </xs:schema>"#,
        );
        let validator = SchemaValidator::new(&schema_set, ValidationFlags::default());
        let mut errors = Vec::new();
        let mut warnings: Vec<ValidationWarning> = Vec::new();
        let sink = CollectingValidationSink {
            errors: &mut errors,
            warnings: &mut warnings,
        };
        let mut runtime = validator.start_run(sink);
        let res = drive_quick_xml(
            r#"<root nope:x="1"/>"#.as_bytes(),
            &mut runtime,
            &schema_set,
        );
        match res {
            Err(DriveError::NotWellFormed(e)) => {
                assert_eq!(e.rule(), crate::xml::WellFormednessRule::PrefixDeclared);
                assert!(e.message().contains("'nope'"), "{e}");
            }
            other => panic!("expected NotWellFormed(PrefixDeclared), got {other:?}"),
        }
    }

    #[test]
    fn buffer_reuse_across_calls() {
        let schema_set = load_schema(
            r#"<xs:schema xmlns:xs="http://www.w3.org/2001/XMLSchema">
                <xs:element name="root" type="xs:string"/>
            </xs:schema>"#,
        );
        let validator = SchemaValidator::new(&schema_set, ValidationFlags::default());
        let mut buf = Vec::new();
        for _ in 0..2 {
            let mut errors = Vec::new();
            let mut warnings: Vec<ValidationWarning> = Vec::new();
            let sink = CollectingValidationSink {
                errors: &mut errors,
                warnings: &mut warnings,
            };
            let mut runtime = validator.start_run(sink);
            let outcome = drive_quick_xml_in(
                "<root>x</root>".as_bytes(),
                &mut runtime,
                &schema_set,
                &mut buf,
            )
            .expect("drive ok");
            assert!(matches!(outcome.root_validity, Some(SchemaValidity::Valid)));
            assert!(errors.is_empty());
        }
    }

    /// Handler that records every text run the driver reports, tagged with the
    /// dispatch path it took.
    struct TextRuns {
        runs: Vec<(&'static str, String)>,
    }

    impl ValidationEventHandler for TextRuns {
        type Error = Infallible;
        fn on_text(&mut self, kind: TextKind, text: &str) -> Result<(), Self::Error> {
            let tag = match kind {
                TextKind::Whitespace => "ws",
                TextKind::Character => "chars",
                TextKind::CData => "cdata",
            };
            self.runs.push((tag, text.to_string()));
            Ok(())
        }
    }

    fn text_runs(xsd: &str, instance: &str) -> (Vec<(&'static str, String)>, Vec<String>) {
        let schema_set = load_schema(xsd);
        let validator = SchemaValidator::new(&schema_set, ValidationFlags::default());
        let mut errors = Vec::new();
        let mut warnings: Vec<ValidationWarning> = Vec::new();
        let sink = CollectingValidationSink {
            errors: &mut errors,
            warnings: &mut warnings,
        };
        let mut runtime = validator.start_run(sink);
        let mut handler = TextRuns { runs: Vec::new() };
        drive_quick_xml_with(instance.as_bytes(), &mut runtime, &schema_set, &mut handler)
            .expect("drive ok");
        (handler.runs, errors.iter().map(|e| e.to_string()).collect())
    }

    #[test]
    fn general_references_rejoin_the_surrounding_text_run() {
        let (runs, errors) = text_runs(
            r#"<xs:schema xmlns:xs="http://www.w3.org/2001/XMLSchema">
                <xs:element name="root" type="xs:string"/>
            </xs:schema>"#,
            "<root>a &amp; b&#33;</root>",
        );
        assert!(errors.is_empty(), "expected no errors, got {errors:?}");
        assert_eq!(runs, vec![("chars", "a & b!".to_string())]);
    }

    #[test]
    fn character_reference_to_space_stays_whitespace() {
        // Element-only content ignores whitespace, so a run that resolves to
        // nothing but spaces must not be reported as character content.
        let (runs, errors) = text_runs(
            r#"<xs:schema xmlns:xs="http://www.w3.org/2001/XMLSchema">
                <xs:element name="root">
                    <xs:complexType>
                        <xs:sequence>
                            <xs:element name="b" type="xs:string"/>
                        </xs:sequence>
                    </xs:complexType>
                </xs:element>
            </xs:schema>"#,
            "<root> &#32; <b>x</b></root>",
        );
        assert!(errors.is_empty(), "expected no errors, got {errors:?}");
        assert_eq!(runs[0], ("ws", "   ".to_string()));
    }

    #[test]
    fn entity_in_element_only_content_is_reported_once() {
        let (_runs, errors) = text_runs(
            r#"<xs:schema xmlns:xs="http://www.w3.org/2001/XMLSchema">
                <xs:element name="root">
                    <xs:complexType>
                        <xs:sequence>
                            <xs:element name="b" type="xs:string"/>
                        </xs:sequence>
                    </xs:complexType>
                </xs:element>
            </xs:schema>"#,
            "<root> &amp; <b>x</b></root>",
        );
        assert_eq!(
            errors.len(),
            1,
            "one ill-placed text run must yield one error, got {errors:?}"
        );
    }

    #[test]
    fn unknown_entity_is_a_parse_error() {
        let schema_set = load_schema(
            r#"<xs:schema xmlns:xs="http://www.w3.org/2001/XMLSchema">
                <xs:element name="root" type="xs:string"/>
            </xs:schema>"#,
        );
        let validator = SchemaValidator::new(&schema_set, ValidationFlags::default());
        let mut errors = Vec::new();
        let mut warnings: Vec<ValidationWarning> = Vec::new();
        let sink = CollectingValidationSink {
            errors: &mut errors,
            warnings: &mut warnings,
        };
        let mut runtime = validator.start_run(sink);
        let res = drive_quick_xml("<root>&nope;</root>".as_bytes(), &mut runtime, &schema_set);
        assert!(
            matches!(&res, Err(DriveError::NotWellFormed(e))
                if e.rule() == crate::xml::WellFormednessRule::EntityDeclared),
            "got {res:?}"
        );
    }

    #[test]
    fn attribute_values_are_xml_normalized() {
        // XML attribute-value normalization (XML 1.0 §3.3.3) turns the literal
        // tab and newline into spaces before the value reaches the validator,
        // so the enumeration below matches.
        let (outcome, errors) = run(
            r#"<xs:schema xmlns:xs="http://www.w3.org/2001/XMLSchema">
                <xs:element name="root">
                    <xs:complexType>
                        <xs:attribute name="a">
                            <xs:simpleType>
                                <xs:restriction base="xs:string">
                                    <xs:enumeration value="x   y &amp; z"/>
                                </xs:restriction>
                            </xs:simpleType>
                        </xs:attribute>
                    </xs:complexType>
                </xs:element>
            </xs:schema>"#,
            "<root a='x	
 y &amp; z'/>",
        );
        assert!(errors.is_empty(), "expected no errors, got {errors:?}");
        assert!(matches!(outcome.root_validity, Some(SchemaValidity::Valid)));
    }

    #[test]
    fn comment_and_pi_forwarded_to_handler() {
        struct Capture {
            comments: Vec<String>,
            pis: Vec<(String, String)>,
        }
        impl ValidationEventHandler for Capture {
            type Error = Infallible;
            fn on_comment(&mut self, text: &str) -> Result<(), Self::Error> {
                self.comments.push(text.to_string());
                Ok(())
            }
            fn on_processing_instruction(
                &mut self,
                target: &str,
                data: &str,
            ) -> Result<(), Self::Error> {
                self.pis.push((target.to_string(), data.to_string()));
                Ok(())
            }
        }

        let schema_set = load_schema(
            r#"<xs:schema xmlns:xs="http://www.w3.org/2001/XMLSchema">
                <xs:element name="root">
                    <xs:complexType/>
                </xs:element>
            </xs:schema>"#,
        );
        let validator = SchemaValidator::new(&schema_set, ValidationFlags::default());
        let mut errors = Vec::new();
        let mut warnings: Vec<ValidationWarning> = Vec::new();
        let sink = CollectingValidationSink {
            errors: &mut errors,
            warnings: &mut warnings,
        };
        let mut runtime = validator.start_run(sink);

        let mut handler = Capture {
            comments: Vec::new(),
            pis: Vec::new(),
        };
        let _ = drive_quick_xml_with(
            "<root><!-- hi --><?pi target data?></root>".as_bytes(),
            &mut runtime,
            &schema_set,
            &mut handler,
        )
        .expect("drive ok");
        assert_eq!(handler.comments, vec![" hi ".to_string()]);
        assert_eq!(
            handler.pis,
            vec![("pi".to_string(), "target data".to_string())]
        );
    }

    #[test]
    fn span_offsets_bracket_each_element() {
        struct Spans {
            spans: Vec<(usize, usize)>,
            stack: Vec<usize>,
        }
        impl ValidationEventHandler for Spans {
            type Error = Infallible;
            fn on_element_start_offset(&mut self, byte_pos: usize) -> Result<(), Self::Error> {
                self.stack.push(byte_pos);
                Ok(())
            }
            fn on_element_end_offset(&mut self, byte_pos: usize) -> Result<(), Self::Error> {
                let start = self.stack.pop().expect("balanced span stack");
                self.spans.push((start, byte_pos));
                Ok(())
            }
        }

        let schema_set = load_schema(
            r#"<xs:schema xmlns:xs="http://www.w3.org/2001/XMLSchema">
                <xs:element name="root">
                    <xs:complexType>
                        <xs:sequence>
                            <xs:element name="b" type="xs:string"/>
                        </xs:sequence>
                    </xs:complexType>
                </xs:element>
            </xs:schema>"#,
        );
        let validator = SchemaValidator::new(&schema_set, ValidationFlags::default());
        let mut errors = Vec::new();
        let mut warnings: Vec<ValidationWarning> = Vec::new();
        let sink = CollectingValidationSink {
            errors: &mut errors,
            warnings: &mut warnings,
        };
        let mut runtime = validator.start_run(sink);

        let mut handler = Spans {
            spans: Vec::new(),
            stack: Vec::new(),
        };
        let xml = "<root><b>hi</b></root>";
        drive_quick_xml_with(xml.as_bytes(), &mut runtime, &schema_set, &mut handler)
            .expect("drive ok");
        // Inner <b> closes before <root>; spans are captured in close order.
        assert_eq!(handler.spans.len(), 2);
        for (start, end) in &handler.spans {
            assert!(end > start);
            assert!(*end <= xml.len());
        }
    }

    /// A run that is one text event of a slice source is kept as that slice;
    /// a second piece, or a line end to normalize, copies it.
    #[test]
    fn pending_text_borrows_slice_without_copy_and_handles_edge_cases() {
        let mut p = PendingText::new();
        assert!(p.as_slice().is_none());

        // One text event with nothing to normalize: borrowed, nothing allocated.
        p.push_input_text(
            BytesText::from_escaped("19.99"),
            quick_xml::XmlVersion::Implicit1_0,
            false,
            false,
        );
        assert!(matches!(
            p.state,
            PendingTextState::Borrowed {
                text: "19.99",
                all_ws: false
            }
        ));
        assert_eq!(p.owned.capacity(), 0);
        assert_eq!(p.as_slice(), Some(("19.99", false)));

        p.clear();
        assert!(p.as_slice().is_none());

        // White space only: borrowed too, and classified.
        p.push_input_text(
            BytesText::from_escaped(" \t\n "),
            quick_xml::XmlVersion::Implicit1_0,
            false,
            true,
        );
        assert!(matches!(
            p.state,
            PendingTextState::Borrowed {
                text: " \t\n ",
                all_ws: true
            }
        ));
        assert_eq!(p.owned.capacity(), 0);

        // The text of a reference after it: copied together; the run is white
        // space only while every piece is.
        p.push_str(" ");
        assert_eq!(p.as_slice(), Some((" \t\n  ", true)));
        p.push_str("&");
        assert_eq!(p.as_slice(), Some((" \t\n  &", false)));
        p.clear();

        // A text with a line end to normalize is copied, normalized.
        p.push_input_text(
            BytesText::from_escaped("a\r\nb"),
            quick_xml::XmlVersion::Implicit1_0,
            true,
            false,
        );
        assert_eq!(p.as_slice(), Some(("a\nb", false)));
    }

    /// The cache answers as the name table does, also for names that share a
    /// slot and for a name another one pushed out of its slot.
    #[test]
    fn local_name_cache_returns_exact_ids_across_collisions() {
        let schema_set = SchemaSet::new();
        let mut cache = LocalNameCache::new();

        // More names than the cache has slots.
        let names: Vec<String> = (0..260).map(|i| format!("field_{i:03}")).collect();
        for pass in 0..2 {
            for name in &names {
                let got = cache.get_or_add(name, &schema_set);
                let expected = schema_set.name_table.add(name);
                assert_eq!(got, expected, "pass {pass} mismatch for {name}");
            }
        }
        assert_eq!(cache.get_or_add("", &schema_set), well_known::EMPTY);
    }

    /// Layer 1, over a buffer and over the bytes, reports what layer 2
    /// reports with a handler that takes no values and with one that takes
    /// them (`tests/driver_layers.rs` compares them over many documents).
    #[test]
    fn noop_vs_handler_and_bytes_vs_stream_parity() {
        struct ValuesHandler;
        impl ValidationEventHandler for ValuesHandler {
            type Error = Infallible;
            fn wants_typed_values(&self) -> bool {
                true
            }
        }

        let xsd = r#"<xs:schema xmlns:xs="http://www.w3.org/2001/XMLSchema"
                        targetNamespace="urn:test"
                        xmlns:tns="urn:test"
                        elementFormDefault="qualified">
            <xs:complexType name="BaseItem">
                <xs:sequence>
                    <xs:element name="num" type="xs:integer"/>
                    <xs:element name="label" type="xs:token" nillable="true"/>
                    <xs:element name="fixedEl" type="xs:string" fixed="FIXED" minOccurs="0"/>
                </xs:sequence>
                <xs:attribute name="code" type="xs:token" use="required"/>
                <xs:attribute name="ver" type="xs:string" fixed="1" use="optional"/>
                <xs:attribute name="id1" type="xs:ID" use="optional"/>
            </xs:complexType>
            <xs:complexType name="ExtItem">
                <xs:complexContent>
                    <xs:extension base="tns:BaseItem">
                        <xs:sequence>
                            <xs:element name="extra" type="xs:decimal"/>
                        </xs:sequence>
                    </xs:extension>
                </xs:complexContent>
            </xs:complexType>
            <xs:element name="root">
                <xs:complexType>
                    <xs:sequence>
                        <xs:element name="item" type="tns:BaseItem" maxOccurs="unbounded"/>
                    </xs:sequence>
                </xs:complexType>
                <xs:unique name="u_code">
                    <xs:selector xpath="tns:item"/>
                    <xs:field xpath="@code"/>
                </xs:unique>
                <xs:unique name="u_num">
                    <xs:selector xpath="tns:item"/>
                    <xs:field xpath="tns:num"/>
                </xs:unique>
            </xs:element>
        </xs:schema>"#;

        let docs: &[(&str, &str)] = &[
            (
                "valid_rich",
                "<root xmlns=\"urn:test\" xmlns:xsi=\"http://www.w3.org/2001/XMLSchema-instance\" xmlns:t=\"urn:test\">\
                   <item code=\"A1\" ver=\"1\" id1=\"i1\"><num>10</num><label>a &amp; b</label><fixedEl>FIXED</fixedEl></item>\
                   <item code=\"A2\" xsi:type=\"t:ExtItem\"><num>2<!-- split -->0</num><label xsi:nil=\"true\"/><extra>3.14</extra></item>\
                   <item code=\"A3\" xmlns:xsi=\"urn:shadow\"><num>30</num><label>line1\r\nline2</label></item>\
                 </root>",
            ),
            (
                "invalid_leaf_and_attr",
                "<root xmlns=\"urn:test\" xmlns:xsi=\"http://www.w3.org/2001/XMLSchema-instance\">\
                   <item code=\"A1\" ver=\"2\" id1=\"d1\"><num>not_int</num><label xsi:nil=\"true\"> </label><fixedEl>WRONG</fixedEl></item>\
                   <item code=\"A1\" id1=\"d1\"><num>01</num><label>ok</label></item>\
                   <item code=\"A2\"><num>+1</num><label>ok</label></item>\
                 </root>",
            ),
        ];

        let schema_set = load_schema(xsd);
        for &(case_name, xml) in docs {
            let validator = SchemaValidator::new(&schema_set, ValidationFlags::default());

            let run_mode = |mode: usize| -> (Option<SchemaValidity>, usize, Vec<(String, String)>) {
                let mut errors = Vec::new();
                let mut warnings: Vec<ValidationWarning> = Vec::new();
                let sink = CollectingValidationSink {
                    errors: &mut errors,
                    warnings: &mut warnings,
                };
                let mut runtime = validator.start_run(sink);
                let outcome = match mode {
                    0 => drive_quick_xml(xml.as_bytes(), &mut runtime, &schema_set).unwrap(),
                    1 => drive_quick_xml_bytes(xml.as_bytes(), &mut runtime, &schema_set).unwrap(),
                    2 => {
                        let mut h = NoopHandler;
                        let o =
                            drive_quick_xml_with(xml.as_bytes(), &mut runtime, &schema_set, &mut h)
                                .unwrap();
                        runtime.end_validation().unwrap();
                        o
                    }
                    3 => {
                        let mut h = ValuesHandler;
                        let o = drive_quick_xml_with_bytes(
                            xml.as_bytes(),
                            &mut runtime,
                            &schema_set,
                            &mut h,
                        )
                        .unwrap();
                        runtime.end_validation().unwrap();
                        o
                    }
                    _ => unreachable!(),
                };
                drop(runtime);
                let diag = errors
                    .iter()
                    .map(|e| (e.constraint.to_string(), e.to_string()))
                    .collect();
                (outcome.root_validity, outcome.max_depth, diag)
            };

            let r0 = run_mode(0);
            let r1 = run_mode(1);
            let r2 = run_mode(2);
            let r3 = run_mode(3);
            assert_eq!(
                r0, r1,
                "{case_name}: layer 1 over a buffer and over the bytes"
            );
            assert_eq!(r0, r2, "{case_name}: layer 1 and layer 2 without values");
            assert_eq!(r0, r3, "{case_name}: layer 1 and layer 2 with values");
        }
    }

    /// `xsi:nil` is found by the bindings in scope, in both layers: after an
    /// element that declared other namespaces has ended, under a second
    /// prefix, and again after an element that bound the prefix to another
    /// namespace has ended; under that other binding it is an attribute like
    /// any other.
    #[test]
    fn xsi_attributes_are_found_by_the_bindings_in_scope() {
        const XSD: &str = r#"<xs:schema xmlns:xs="http://www.w3.org/2001/XMLSchema">
            <xs:element name="root">
                <xs:complexType>
                    <xs:sequence>
                        <xs:element name="n" type="xs:integer" nillable="true"
                                    maxOccurs="unbounded"/>
                    </xs:sequence>
                </xs:complexType>
            </xs:element>
        </xs:schema>"#;
        const XSI: &str = "http://www.w3.org/2001/XMLSchema-instance";

        // The constraints reported for `<root>` with these children, by
        // layer 1 over a buffer, which the other ways must report too.
        let constraints = |root_attributes: &str, children: &str| -> Vec<String> {
            let xml = format!("<root{root_attributes}>{children}</root>");
            let schema_set = load_schema(XSD);
            let validator = SchemaValidator::new(&schema_set, ValidationFlags::default());
            let drive = |way: usize| -> Vec<String> {
                let mut errors = Vec::new();
                let mut warnings: Vec<ValidationWarning> = Vec::new();
                let sink = CollectingValidationSink {
                    errors: &mut errors,
                    warnings: &mut warnings,
                };
                let mut runtime = validator.start_run(sink);
                match way {
                    0 => {
                        drive_quick_xml(xml.as_bytes(), &mut runtime, &schema_set).unwrap();
                    }
                    1 => {
                        drive_quick_xml_bytes(xml.as_bytes(), &mut runtime, &schema_set).unwrap();
                    }
                    _ => {
                        let mut handler = NoopHandler;
                        drive_quick_xml_with(
                            xml.as_bytes(),
                            &mut runtime,
                            &schema_set,
                            &mut handler,
                        )
                        .unwrap();
                        runtime.end_validation().unwrap();
                    }
                }
                drop(runtime);
                errors.iter().map(|e| e.constraint.to_string()).collect()
            };
            let first = drive(0);
            assert_eq!(first, drive(1), "over the bytes: {xml}");
            assert_eq!(first, drive(2), "layer 2: {xml}");
            first
        };
        let xsi = format!(" xmlns:xsi=\"{XSI}\"");
        let none: Vec<String> = Vec::new();

        // After an element that declared another namespace has ended.
        assert_eq!(
            constraints(&xsi, r#"<n xmlns:o="urn:o">1</n><n xsi:nil="true"/>"#),
            none
        );
        // The attribute is acted on, not passed over: a nilled element has
        // no content.
        assert_eq!(
            constraints(&xsi, r#"<n xmlns:o="urn:o">1</n><n xsi:nil="true">2</n>"#),
            ["cvc-elt.3.2.1"]
        );
        // Under a second prefix, and under the first after the second's
        // element has ended.
        assert_eq!(
            constraints(
                &xsi,
                &format!(r#"<n xmlns:i="{XSI}" i:nil="true"/><n xsi:nil="true"/>"#)
            ),
            none
        );
        // A binding declared further in, with none outside it.
        assert_eq!(
            constraints(
                "",
                &format!(r#"<n xmlns:xsi="{XSI}" xsi:nil="true"/><n>3</n>"#)
            ),
            none
        );
        // The prefix bound to another namespace: `xsi:nil` is then an
        // attribute the type does not allow, and the element is not nilled.
        let shadowed = constraints(&xsi, r#"<n xmlns:xsi="urn:shadow" xsi:nil="true"/>"#);
        assert!(
            shadowed.iter().any(|c| c == "cvc-datatype-valid"),
            "{shadowed:?}"
        );
        assert!(
            shadowed.iter().any(|c| c.starts_with("cvc-complex-type.3")),
            "{shadowed:?}"
        );
        // And the outer binding again once that element has ended.
        assert_eq!(
            constraints(
                &xsi,
                r#"<n xmlns:xsi="urn:shadow">4</n><n xsi:nil="true"/>"#
            ),
            none
        );
    }

    /// The names of the document are interned in the runtime's own schema
    /// set, whatever set the driver is passed: in another set's name table
    /// `y` could get the id that `x` has in the runtime's.
    #[test]
    fn mismatched_schema_set_does_not_collide_name_ids() {
        let schema_x = load_schema(
            r#"<xs:schema xmlns:xs="http://www.w3.org/2001/XMLSchema">
                <xs:element name="x" type="xs:string"/>
            </xs:schema>"#,
        );
        let schema_y = load_schema(
            r#"<xs:schema xmlns:xs="http://www.w3.org/2001/XMLSchema">
                <xs:element name="y" type="xs:string"/>
            </xs:schema>"#,
        );
        let validator = SchemaValidator::new(&schema_x, ValidationFlags::default());
        let mut errors = Vec::new();
        let mut warnings: Vec<ValidationWarning> = Vec::new();
        let sink = CollectingValidationSink {
            errors: &mut errors,
            warnings: &mut warnings,
        };
        let mut runtime = validator.start_run(sink);
        let outcome = drive_quick_xml_bytes(b"<y/>", &mut runtime, &schema_y).expect("drive ok");
        drop(runtime);
        assert_eq!(outcome.root_validity, Some(SchemaValidity::Invalid));
        assert!(
            !errors.is_empty(),
            "expected <y/> to fail against schema declaring only <x/>"
        );
    }

    /// Layer 2 validates a run of text before `on_text` sees it: the
    /// diagnostics of the text are reported even when the hook fails, before
    /// an end tag and before a comment alike.
    #[test]
    fn layer2_validates_text_before_on_text_hook_error() {
        struct FailOnText;
        impl ValidationEventHandler for FailOnText {
            type Error = &'static str;
            fn on_text(&mut self, _kind: TextKind, _text: &str) -> Result<(), Self::Error> {
                Err("stop")
            }
        }

        let schema_set = load_schema(
            r#"<xs:schema xmlns:xs="http://www.w3.org/2001/XMLSchema">
                <xs:element name="r"><xs:complexType/></xs:element>
            </xs:schema>"#,
        );
        let validator = SchemaValidator::new(&schema_set, ValidationFlags::default());
        for xml in [b"<r>x</r>".as_slice(), b"<r>x<!--comment--></r>".as_slice()] {
            let mut errors = Vec::new();
            let mut warnings: Vec<ValidationWarning> = Vec::new();
            let sink = CollectingValidationSink {
                errors: &mut errors,
                warnings: &mut warnings,
            };
            let mut runtime = validator.start_run(sink);
            let mut handler = FailOnText;
            let res = drive_quick_xml_with_bytes(xml, &mut runtime, &schema_set, &mut handler);
            assert!(matches!(res, Err(DriveWithError::Hook("stop"))));
            drop(runtime);
            assert_eq!(
                errors.len(),
                1,
                "expected text diagnostic before hook error for {:?}",
                std::str::from_utf8(xml)
            );
        }
    }

    /// XSD 1.1, an element with type alternatives: layer 1 leaves nothing
    /// behind in the run. The fragment that is built for the alternatives'
    /// tests is closed when the element is a leaf of a simple type, and the
    /// results of the attributes whose validation waited for the selected
    /// type are dropped, as no hook takes them.
    #[cfg(feature = "xsd11")]
    #[test]
    fn xsd11_cta_simple_leaf_cleans_up_fragment_builder_and_deferred_attrs() {
        let xsd = r#"<xs:schema xmlns:xs="http://www.w3.org/2001/XMLSchema">
            <xs:complexType name="Asserted">
                <xs:simpleContent>
                    <xs:extension base="xs:integer">
                        <xs:attribute name="kind" type="xs:string"/>
                        <xs:assert test="@kind = 'checked'"/>
                    </xs:extension>
                </xs:simpleContent>
            </xs:complexType>
            <xs:element name="val" type="xs:integer">
                <xs:alternative test="@kind = 'checked'" type="Asserted"/>
                <xs:alternative type="xs:integer"/>
            </xs:element>
        </xs:schema>"#;

        let schema_set = crate::SchemaSetBuilder::xsd11()
            .add_source(xsd, "cta.xsd")
            .unwrap()
            .compile()
            .unwrap()
            .into_schema_set();
        let validator = SchemaValidator::new(
            &schema_set,
            ValidationFlags::default() | ValidationFlags::PROCESS_ASSERTIONS,
        );
        let mut errors = Vec::new();
        let mut warnings: Vec<ValidationWarning> = Vec::new();
        let sink = CollectingValidationSink {
            errors: &mut errors,
            warnings: &mut warnings,
        };
        let mut runtime = validator.start_run(sink);
        // No alternative with a test selects another type: the element stays
        // an `xs:integer` leaf, and the fragment built for the tests is
        // closed before `end_validation` (which asserts that none is open).
        let outcome =
            drive_quick_xml_bytes(b"<val>42</val>", &mut runtime, &schema_set).expect("drive ok");
        assert!(runtime.take_deferred_attribute_results().is_empty());
        drop(runtime);
        assert!(errors.is_empty(), "expected no errors, got {errors:?}");
        assert_eq!(outcome.root_validity, Some(SchemaValidity::Valid));

        // The first alternative is selected by an attribute, whose
        // validation waited for the type.
        let mut errors2 = Vec::new();
        let mut warnings2: Vec<ValidationWarning> = Vec::new();
        let sink2 = CollectingValidationSink {
            errors: &mut errors2,
            warnings: &mut warnings2,
        };
        let mut runtime2 = validator.start_run(sink2);
        let outcome2 = drive_quick_xml_bytes(
            b"<val kind=\"checked\">42</val>",
            &mut runtime2,
            &schema_set,
        )
        .expect("drive ok");
        assert!(
            runtime2.take_deferred_attribute_results().is_empty(),
            "layer 1 keeps no deferred attribute result"
        );
        drop(runtime2);
        assert!(errors2.is_empty(), "expected no errors, got {errors2:?}");
        assert_eq!(outcome2.root_validity, Some(SchemaValidity::Valid));
    }

    /// White space between the children of an element with element-only
    /// content is passed, with a carriage return or without and in a run of
    /// any length, and other text there is refused (cvc-complex-type.2.3). In
    /// an XML 1.1 document U+0085 and U+2028 are line ends, so white space;
    /// in an XML 1.0 document they are characters like any other. Each of the
    /// four drivers says so, and a handler gets every run with its line ends
    /// as line feeds, named white space or characters.
    #[test]
    fn white_space_and_line_ends_between_children() {
        const XSD: &str = r#"<xs:schema xmlns:xs="http://www.w3.org/2001/XMLSchema">
            <xs:element name="r">
                <xs:complexType>
                    <xs:sequence>
                        <xs:element name="a" type="xs:string" maxOccurs="unbounded"/>
                    </xs:sequence>
                </xs:complexType>
            </xs:element>
        </xs:schema>"#;
        // Longer than two of the blocks the reader scans a text in.
        let long = " ".repeat(70);
        // The text before and after `<a>`, whether the document is XML 1.1,
        // and whether the text is white space there.
        let cases: Vec<(String, bool, bool)> = vec![
            (" ".into(), false, true),
            ("\n\t ".into(), false, true),
            ("\r".into(), false, true),
            ("\r\n\t".into(), false, true),
            (long.clone(), false, true),
            (format!("{long}\r"), false, true),
            (format!("\r{long}"), false, true),
            (format!("{long}\r\n{long}"), false, true),
            ("x".into(), false, false),
            (format!("{long}x"), false, false),
            (format!("x{long}"), false, false),
            (format!("{long}\r\nx"), false, false),
            ("\u{85}".into(), false, false),
            ("\u{2028}".into(), false, false),
            ("\u{a0}".into(), false, false),
            (" ".into(), true, true),
            ("\r\n".into(), true, true),
            ("\u{85}".into(), true, true),
            ("\r\u{85}".into(), true, true),
            ("\u{2028}".into(), true, true),
            (format!("{long}\u{85}{long}"), true, true),
            (format!("{long}\r"), true, true),
            (format!("{long}x"), true, false),
            ("\u{a0}".into(), true, false),
        ];
        let line_ends_as_line_feeds = |text: &str, xml11: bool| {
            let mut text = text.to_string();
            if xml11 {
                text = text
                    .replace("\r\u{85}", "\n")
                    .replace(['\u{85}', '\u{2028}'], "\n");
            }
            text.replace("\r\n", "\n").replace('\r', "\n")
        };

        let schema_set = load_schema(XSD);
        let validator = SchemaValidator::new(&schema_set, ValidationFlags::default());
        for (text, xml11, is_space) in &cases {
            let declaration = if *xml11 {
                "<?xml version=\"1.1\"?>"
            } else {
                ""
            };
            let xml = format!("{declaration}<r>{text}<a>v\r\nw</a>{text}</r>");
            let case = format!("{xml:?}");
            let delivered = line_ends_as_line_feeds(text, *xml11);
            let kind = if *is_space { "ws" } else { "chars" };
            let want_runs = vec![
                (kind, delivered.clone()),
                ("chars", "v\nw".to_string()),
                (kind, delivered),
            ];
            for mode in 0..4 {
                let mut errors = Vec::new();
                let mut warnings: Vec<ValidationWarning> = Vec::new();
                let mut runtime = validator.start_run(CollectingValidationSink {
                    errors: &mut errors,
                    warnings: &mut warnings,
                });
                let mut handler = TextRuns { runs: Vec::new() };
                let bytes = xml.as_bytes();
                let outcome = match mode {
                    0 => drive_quick_xml(bytes, &mut runtime, &schema_set)
                        .map_err(|e| format!("{e:?}")),
                    1 => drive_quick_xml_bytes(bytes, &mut runtime, &schema_set)
                        .map_err(|e| format!("{e:?}")),
                    2 => drive_quick_xml_with(bytes, &mut runtime, &schema_set, &mut handler)
                        .map_err(|e| format!("{e:?}")),
                    _ => drive_quick_xml_with_bytes(bytes, &mut runtime, &schema_set, &mut handler)
                        .map_err(|e| format!("{e:?}")),
                }
                .unwrap_or_else(|e| panic!("{case}: {e}"));
                drop(runtime);
                let constraints: Vec<&str> = errors.iter().map(|e| e.constraint).collect();
                if *is_space {
                    assert_eq!(
                        outcome.root_validity,
                        Some(SchemaValidity::Valid),
                        "{case} mode {mode}: {constraints:?}"
                    );
                    assert!(
                        constraints.is_empty(),
                        "{case} mode {mode}: {constraints:?}"
                    );
                } else {
                    assert_eq!(
                        outcome.root_validity,
                        Some(SchemaValidity::Invalid),
                        "{case} mode {mode}"
                    );
                    assert_eq!(
                        constraints,
                        ["cvc-complex-type.2.3", "cvc-complex-type.2.3"],
                        "{case} mode {mode}"
                    );
                }
                if mode >= 2 {
                    assert_eq!(handler.runs, want_runs, "{case} mode {mode}");
                }
            }
        }
    }

    /// The reader of a document gets the buffers of the reader before it and
    /// nothing of its document: a prefix the earlier document bound is not
    /// bound, its open elements are not open, and its XML declaration does
    /// not make the next document XML 1.1. Each driver reports of a document
    /// read second what it reports of it with a new validator.
    #[test]
    fn a_reader_knows_nothing_of_the_document_before_it() {
        const XSD: &str = r#"<xs:schema xmlns:xs="http://www.w3.org/2001/XMLSchema">
            <xs:element name="r">
                <xs:complexType>
                    <xs:sequence>
                        <xs:any processContents="skip" minOccurs="0" maxOccurs="unbounded"/>
                    </xs:sequence>
                    <xs:anyAttribute processContents="skip"/>
                </xs:complexType>
            </xs:element>
        </xs:schema>"#;
        // What a reader holds when it is done with each: bindings and open
        // elements of a document that stops inside them, at its end or at an
        // error; XML 1.1 and an undeclared prefix; nothing unusual.
        let first = [
            "<r xmlns:p='urn:p' xmlns='urn:d'><p:a xmlns:q='urn:q'><q:b>",
            "<r xmlns:p='urn:p'><p:a p:x='1'>&nope;</p:a></r>",
            "<?xml version='1.1'?><r xmlns:p='urn:p'><p:a xmlns:p=''/>\u{85}</r>",
            "<r xmlns:p='urn:p'><p:a/></r>",
        ];
        // What the next document must be told: a prefix is not bound, in an
        // element and in an attribute; two elements are open at the end; in
        // XML 1.0 U+0085 is not white space and a prefix is not undeclared;
        // and a valid document is valid.
        let second = [
            ("<r><p:a/></r>", "PrefixDeclared"),
            ("<r p:x='1'/>", "PrefixDeclared"),
            ("<r><a>", "2 elements"),
            ("<r>\u{85}</r>", "cvc-complex-type.2.3"),
            ("<r><a xmlns:p=''/></r>", "NotWellFormed"),
            ("<r><a/></r>", "Some(Valid)"),
        ];

        let schema_set = load_schema(XSD);
        let run = |validator: &SchemaValidator<'_>, mode: usize, xml: &str| -> String {
            let mut errors = Vec::new();
            let mut warnings: Vec<ValidationWarning> = Vec::new();
            let mut runtime = validator.start_run(CollectingValidationSink {
                errors: &mut errors,
                warnings: &mut warnings,
            });
            let bytes = xml.as_bytes();
            let mut handler = NoopHandler;
            let result = match mode {
                0 => format!("{:?}", drive_quick_xml(bytes, &mut runtime, &schema_set)),
                1 => format!(
                    "{:?}",
                    drive_quick_xml_bytes(bytes, &mut runtime, &schema_set)
                ),
                2 => format!(
                    "{:?}",
                    drive_quick_xml_with(bytes, &mut runtime, &schema_set, &mut handler)
                ),
                _ => format!(
                    "{:?}",
                    drive_quick_xml_with_bytes(bytes, &mut runtime, &schema_set, &mut handler)
                ),
            };
            drop(runtime);
            let constraints: Vec<&str> = errors.iter().map(|e| e.constraint).collect();
            format!("{result} {constraints:?}")
        };
        for mode in 0..4 {
            for (xml, expected) in second {
                let alone = run(
                    &SchemaValidator::new(&schema_set, ValidationFlags::default()),
                    mode,
                    xml,
                );
                assert!(alone.contains(expected), "{xml} mode {mode}: {alone}");
                for before in first {
                    let validator = SchemaValidator::new(&schema_set, ValidationFlags::default());
                    run(&validator, mode, before);
                    assert_eq!(
                        run(&validator, mode, xml),
                        alone,
                        "{xml} after {before}, mode {mode}"
                    );
                }
            }
        }
    }

    /// The reader's buffers go back to the validator also when the document
    /// is not well-formed and the loop stops at the error.
    #[test]
    fn wf_buffers_returned_on_early_error() {
        let xsd = r#"<xs:schema xmlns:xs="http://www.w3.org/2001/XMLSchema">
            <xs:element name="r" type="xs:string"/>
        </xs:schema>"#;
        let schema_set = crate::SchemaSetBuilder::new()
            .add_source(xsd, "r.xsd")
            .unwrap()
            .compile()
            .unwrap()
            .into_schema_set();
        let validator = SchemaValidator::new(&schema_set, ValidationFlags::default());

        // Not well-formed: the reader stops inside `<r>`, with its name kept.
        let (mut errors, mut warnings) = (Vec::new(), Vec::new());
        let mut rt = validator.start_run(CollectingValidationSink {
            errors: &mut errors,
            warnings: &mut warnings,
        });
        let err = drive_quick_xml_bytes(b"<r>bad &unknown;</r>", &mut rt, &schema_set);
        assert!(err.is_err());
        // The buffers the reader grew are the ones lent next.
        let pooled = rt.lend_wf_buffers();
        assert!(
            pooled.retained_bytes() > 0,
            "the buffers of the reader that stopped at the error were not kept"
        );
    }
}
