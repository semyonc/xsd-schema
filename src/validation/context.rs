//! Per-element validation state and validator state machine
//!
//! A run of [`ValidationRuntime`](super::ValidationRuntime) keeps a
//! `RuntimeElementState` (private) for each open element. What few elements
//! have (an error, a value that is kept, a base URI, a notation and, under
//! XSD 1.1, what type alternatives, assertions and inheritable attributes
//! need) is in an `ElementColdState`, allocated when it is first written.
//! [`ElementValidationState`] is the public struct with the same fields in
//! one piece; the runtime does not use it. [`ValidatorState`] enforces the
//! correct sequence of push-API calls.

use std::collections::HashSet;

#[cfg(feature = "xsd11")]
use std::collections::HashMap;

use std::hash::BuildHasherDefault;

use ahash::AHasher;

#[cfg(feature = "xsd11")]
use crate::ids::AttributeKey;
use crate::ids::{ElementKey, NameId, TypeKey};
use crate::types::value::XmlValue;

use super::content::ContentValidatorState;
use super::info::{ContentProcessing, ContentType, SchemaValidity, TypeSource};

/// Set of `(namespace, local-name)` attribute identities, hashed with `ahash`.
///
/// The keys are tuples of dense interned-name integers (`Option<NameId>`,
/// `NameId`), so `ahash` is used instead of SipHash to cheapen the per-element
/// `seen_attributes` inserts and required-attribute checks.
///
/// The build-hasher is the zero-sized [`BuildHasherDefault<AHasher>`] (ahash's
/// fixed-key default), **not** `RandomState`. A fresh `ElementValidationState`
/// is created for every element, and `RandomState`'s `Default` re-seeds a
/// hasher (an `ahash::RandomState::from_keys` fold) on *each* construction —
/// ~2.2% of pure-validation CPU, almost all of it on maps that stay empty (the
/// leaf elements carry no attributes). `BuildHasherDefault` is a ZST whose
/// `Default` is free, so empty per-element maps cost nothing to construct. The
/// keys are interned `NameId`s minted by our own name table (not attacker-
/// controlled hash bytes) in maps of at most a handful of entries, so the
/// HashDoS surface that motivates a randomized seed is negligible here.
pub type AttrNameSet = HashSet<(Option<NameId>, NameId), BuildHasherDefault<AHasher>>;

/// Map keyed by `(namespace, local-name)` attribute identity, hashed with the
/// same zero-sized fixed-key `ahash` build-hasher as [`AttrNameSet`].
#[cfg(feature = "xsd11")]
pub type AttrNameMap<V> = HashMap<(Option<NameId>, NameId), V, BuildHasherDefault<AHasher>>;

/// An inherited attribute value flowing from an ancestor element (XSD 1.1).
///
/// Stored in [`ElementValidationState::incoming_inherited`] and propagated
/// from parent to child on element open. See §3.3.5.6 *Inherited Attributes*.
#[cfg(feature = "xsd11")]
#[derive(Debug, Clone)]
pub struct InheritedAttributeValue {
    /// The attribute value (string form)
    pub value: String,
    /// The governing attribute declaration key, if known
    pub attribute_key: Option<AttributeKey>,
}

/// The state of one open element, as a public type.
///
/// A run of [`ValidationRuntime`](super::ValidationRuntime) keeps the same
/// information in a smaller private form and hands out no value of this type.
/// The type is kept so that code that names it still compiles.
#[derive(Debug, Clone)]
pub struct ElementValidationState {
    /// Local name of the element
    pub local_name: NameId,
    /// Namespace URI of the element (None for no-namespace)
    pub namespace: Option<NameId>,
    /// Resolved element declaration, if found
    pub element_decl: Option<ElementKey>,
    /// Resolved schema type (simple or complex)
    pub schema_type: Option<TypeKey>,
    /// Content model state placeholder kept for public-struct compatibility.
    ///
    /// [`ValidationRuntime`](super::ValidationRuntime) tracks active
    /// content-model execution state on its own internal stack (avoiding
    /// per-element `Arc` cloning), so this field stays
    /// [`ContentValidatorState::Empty`] during runtime validation.
    pub content_state: ContentValidatorState,
    /// Content type classification (Empty, TextOnly, ElementOnly, Mixed)
    pub content_type: Option<ContentType>,
    /// Whether xsi:nil="true" was specified
    pub is_nil: bool,
    /// Whether the element value came from a default declaration
    pub is_default: bool,
    /// For union types: the actual member type that matched the value
    pub member_type: Option<TypeKey>,
    /// The parsed typed value from simple-type validation
    pub typed_value: Option<XmlValue>,
    /// The whitespace-normalized value (PSVI `[schema normalized value]`)
    pub normalized_value: Option<String>,
    /// Current validity status
    pub validity: SchemaValidity,
    /// Accumulated constraint codes for PSVI `[schema error code]`
    pub error_codes: Vec<&'static str>,
    /// True if any child element has `[validation attempted]` != Full
    pub any_child_not_full: bool,
    /// True if any child element has `[validation attempted]` != None
    pub any_child_not_none: bool,
    /// True if any attribute has `[validation attempted]` != Full
    pub any_attr_not_full: bool,
    /// True if any attribute has `[validation attempted]` != None
    pub any_attr_not_none: bool,
    /// Whether this element was strictly assessed (§5.2 key-sva)
    pub strictly_assessed: bool,
    /// Notation declaration resolved from a NOTATION-typed attribute (§3.14.5)
    pub notation: Option<crate::ids::NotationKey>,
    /// Namespace context snapshot for resolving NOTATION QNames during attribute validation
    pub ns_context: Option<crate::namespace::context::NamespaceContextSnapshot>,
    /// Unique serial number for this element (monotonically increasing).
    /// Used for XSD 1.1 ID/IDREF binding: same ID on the same owner element is
    /// allowed (§3.17.5.2).
    pub element_serial: u64,
    /// How to process wildcard-matched content
    pub process_contents: ContentProcessing,
    /// Effective base URI for this element (inherited from parent, possibly
    /// overridden by `xml:base`). Used to resolve relative schema-location
    /// hints in `xsi:schemaLocation` / `xsi:noNamespaceSchemaLocation`.
    pub base_uri: String,
    /// Whether `xml:base` has already been applied on this element.
    /// Prevents a duplicate `xml:base` attribute from overwriting the valid one.
    pub base_uri_set_by_xml_base: bool,
    /// Start index of this element's `xsi:schemaLocation` hints in the runtime buffer.
    pub schema_location_hint_start: usize,
    /// Start index of this element's `xsi:noNamespaceSchemaLocation` hints in the runtime buffer.
    pub no_namespace_schema_location_hint_start: usize,
    /// Set of (namespace, local_name) pairs for attributes already seen
    pub seen_attributes: AttrNameSet,
    /// Whether an ID-typed attribute has already been seen on this element.
    /// Used to enforce the "at most one ID-type attribute per element" rule
    /// (XSD 1.0 §3.4.4 / §3.5.6 ct-props-correct.5) at runtime, after
    /// wildcard-matched globals contribute.
    pub seen_id_attr: bool,
    /// Accumulated text content for the element
    pub text_content: String,
    /// Whether any text nodes have been seen
    pub has_text: bool,
    /// Whether any child element nodes have been seen
    pub has_element_children: bool,
    /// How the schema_type was determined
    pub type_source: Option<TypeSource>,
    /// Whether CTA selected a type (XSD 1.1)
    #[cfg(feature = "xsd11")]
    pub cta_selected: bool,
    /// Whether this element owns an assertion buffer frame (XSD 1.1)
    #[cfg(feature = "xsd11")]
    pub owns_assertion_buffer: bool,
    /// Whether this element has type alternatives (XSD 1.1)
    #[cfg(feature = "xsd11")]
    pub has_type_alternatives: bool,
    /// Collected attributes for type alternative XPath evaluation (XSD 1.1)
    #[cfg(feature = "xsd11")]
    pub collected_attributes: Vec<(Option<NameId>, NameId, String)>,
    /// Node ref of this element in the assertion fragment document (XSD 1.1).
    /// Saved during `detect_assertions_on_element` for CTA re-detection.
    #[cfg(feature = "xsd11")]
    pub assertion_element_ref: Option<u32>,
    /// **Incoming** inherited attributes: the PSVI `[inherited attributes]`
    /// for this element (XSD 1.1 §3.3.5.6, structures.html line 5200).
    ///
    /// Snapshot of potentially-inherited attribute values from ancestors,
    /// frozen at element open. This is what `get_inherited_attributes()`
    /// returns and what CTA XDM construction reads. Never mutated after
    /// `push_element()`.
    #[cfg(feature = "xsd11")]
    pub incoming_inherited: AttrNameMap<InheritedAttributeValue>,
    /// **Outgoing** inherited attributes: the propagation map for this
    /// element's descendants.
    ///
    /// Starts as a clone of `incoming_inherited`, then updated when this
    /// element has explicit or defaulted inheritable attributes (which
    /// shadow ancestor values per the nearest-owner rule,
    /// structures.html line 5205). Children clone this map as their
    /// `incoming_inherited`.
    #[cfg(feature = "xsd11")]
    pub outgoing_inherited: AttrNameMap<InheritedAttributeValue>,
}

impl ElementValidationState {
    /// Create a new element validation state with defaults
    pub fn new(local_name: NameId, namespace: Option<NameId>) -> Self {
        ElementValidationState {
            local_name,
            namespace,
            element_decl: None,
            schema_type: None,
            content_state: ContentValidatorState::Empty,
            content_type: None,
            is_nil: false,
            is_default: false,
            member_type: None,
            typed_value: None,
            normalized_value: None,
            validity: SchemaValidity::NotKnown,
            error_codes: Vec::new(),
            any_child_not_full: false,
            any_child_not_none: false,
            any_attr_not_full: false,
            any_attr_not_none: false,
            strictly_assessed: false,
            notation: None,
            ns_context: None,
            element_serial: 0,
            process_contents: ContentProcessing::Strict,
            base_uri: String::new(),
            base_uri_set_by_xml_base: false,
            schema_location_hint_start: 0,
            no_namespace_schema_location_hint_start: 0,
            seen_attributes: AttrNameSet::default(),
            seen_id_attr: false,
            text_content: String::new(),
            has_text: false,
            has_element_children: false,
            type_source: None,
            #[cfg(feature = "xsd11")]
            cta_selected: false,
            #[cfg(feature = "xsd11")]
            owns_assertion_buffer: false,
            #[cfg(feature = "xsd11")]
            has_type_alternatives: false,
            #[cfg(feature = "xsd11")]
            collected_attributes: Vec::new(),
            #[cfg(feature = "xsd11")]
            assertion_element_ref: None,
            #[cfg(feature = "xsd11")]
            incoming_inherited: AttrNameMap::default(),
            #[cfg(feature = "xsd11")]
            outgoing_inherited: AttrNameMap::default(),
        }
    }

    /// Reset this state for reuse, leaving it exactly as a fresh
    /// [`new`](Self::new) for `local_name`/`namespace` — but keeping the heap
    /// capacity of the per-element collections.
    ///
    /// Implemented by rebuilding through `Self::new` and then re-injecting only
    /// the (cleared) capacity-bearing collections. This is deliberately robust
    /// against future struct changes: any field added later is reset correctly
    /// by `Self::new` with no edit here.
    pub fn reset(&mut self, local_name: NameId, namespace: Option<NameId>) {
        // Salvage the capacity-bearing allocations before the wholesale reset,
        // clearing each so no value survives into the next element.
        let mut error_codes = std::mem::take(&mut self.error_codes);
        error_codes.clear();
        let mut base_uri = std::mem::take(&mut self.base_uri);
        base_uri.clear();
        let mut seen_attributes = std::mem::take(&mut self.seen_attributes);
        seen_attributes.clear();
        let mut text_content = std::mem::take(&mut self.text_content);
        text_content.clear();
        #[cfg(feature = "xsd11")]
        let collected_attributes = {
            let mut v = std::mem::take(&mut self.collected_attributes);
            v.clear();
            v
        };
        #[cfg(feature = "xsd11")]
        let incoming_inherited = {
            let mut m = std::mem::take(&mut self.incoming_inherited);
            m.clear();
            m
        };
        #[cfg(feature = "xsd11")]
        let outgoing_inherited = {
            let mut m = std::mem::take(&mut self.outgoing_inherited);
            m.clear();
            m
        };

        *self = Self::new(local_name, namespace);

        self.error_codes = error_codes;
        self.base_uri = base_uri;
        self.seen_attributes = seen_attributes;
        self.text_content = text_content;
        #[cfg(feature = "xsd11")]
        {
            self.collected_attributes = collected_attributes;
            self.incoming_inherited = incoming_inherited;
            self.outgoing_inherited = outgoing_inherited;
        }
    }
}

/// The fields of a [`RuntimeElementState`] that few elements write.
///
/// An element has none (`RuntimeElementState::cold` is `None`) until it gets
/// an error code, a typed or normalized value that is kept, a base URI (from
/// the run's `instance_base_uri` or an `xml:base`), a `schemaLocation` hint
/// before it, a notation or, under XSD 1.1, an attribute held for a type
/// alternative, an assertion or an inheritable attribute. A state taken from
/// the pool keeps the box and the capacity of its collections
/// ([`reset`](Self::reset)).
#[derive(Debug, Default)]
pub(crate) struct ElementColdState {
    pub(crate) member_type: Option<TypeKey>,
    pub(crate) typed_value: Option<XmlValue>,
    pub(crate) normalized_value: Option<String>,
    pub(crate) error_codes: Vec<&'static str>,
    pub(crate) notation: Option<crate::ids::NotationKey>,
    pub(crate) base_uri: String,
    pub(crate) base_uri_set_by_xml_base: bool,
    pub(crate) schema_location_hint_start: usize,
    pub(crate) no_namespace_schema_location_hint_start: usize,
    #[cfg(feature = "xsd11")]
    pub(crate) collected_attributes: Vec<(Option<NameId>, NameId, String)>,
    #[cfg(feature = "xsd11")]
    pub(crate) assertion_element_ref: Option<u32>,
    #[cfg(feature = "xsd11")]
    pub(crate) incoming_inherited: AttrNameMap<InheritedAttributeValue>,
    #[cfg(feature = "xsd11")]
    pub(crate) outgoing_inherited: AttrNameMap<InheritedAttributeValue>,
}

impl ElementColdState {
    /// Every field as in a new value, the capacity of the collections kept.
    pub(crate) fn reset(&mut self) {
        self.member_type = None;
        self.typed_value = None;
        self.normalized_value = None;
        if !self.error_codes.is_empty() {
            self.error_codes.clear();
        }
        self.notation = None;
        if !self.base_uri.is_empty() {
            self.base_uri.clear();
        }
        self.base_uri_set_by_xml_base = false;
        self.schema_location_hint_start = 0;
        self.no_namespace_schema_location_hint_start = 0;
        #[cfg(feature = "xsd11")]
        {
            if !self.collected_attributes.is_empty() {
                self.collected_attributes.clear();
            }
            self.assertion_element_ref = None;
            if !self.incoming_inherited.is_empty() {
                self.incoming_inherited.clear();
            }
            if !self.outgoing_inherited.is_empty() {
                self.outgoing_inherited.clear();
            }
        }
    }
}

/// What a run of [`ValidationRuntime`](super::ValidationRuntime) keeps for an
/// open element, one after the other in its stack.
///
/// It has the fields of the public [`ElementValidationState`] without
/// `content_state` (the content model's state is on a stack of its own), and
/// with those that few elements write behind one pointer
/// ([`ElementColdState`]). On a 64-bit target it takes about 160 bytes where
/// the public struct takes some 550; a test bounds it at 192.
#[derive(Debug)]
pub(crate) struct RuntimeElementState {
    pub(crate) ns_context: Option<crate::namespace::context::NamespaceContextSnapshot>,
    pub(crate) seen_attributes: AttrNameSet,
    pub(crate) text_content: String,
    pub(crate) schema_type: Option<TypeKey>,
    pub(crate) element_decl: Option<ElementKey>,
    pub(crate) namespace: Option<NameId>,
    pub(crate) element_serial: u64,
    pub(crate) cold: Option<Box<ElementColdState>>,
    pub(crate) local_name: NameId,
    pub(crate) content_type: Option<ContentType>,
    pub(crate) validity: SchemaValidity,
    pub(crate) process_contents: ContentProcessing,
    pub(crate) type_source: Option<TypeSource>,
    pub(crate) is_nil: bool,
    pub(crate) is_default: bool,
    pub(crate) strictly_assessed: bool,
    pub(crate) any_child_not_full: bool,
    pub(crate) any_child_not_none: bool,
    pub(crate) any_attr_not_full: bool,
    pub(crate) any_attr_not_none: bool,
    pub(crate) seen_id_attr: bool,
    pub(crate) has_text: bool,
    pub(crate) has_element_children: bool,
    #[cfg(feature = "xsd11")]
    pub(crate) cta_selected: bool,
    #[cfg(feature = "xsd11")]
    pub(crate) owns_assertion_buffer: bool,
    #[cfg(feature = "xsd11")]
    pub(crate) has_type_alternatives: bool,
}

impl RuntimeElementState {
    #[inline]
    pub(crate) fn new(
        local_name: NameId,
        namespace: Option<NameId>,
        ns_context: &crate::namespace::context::NamespaceContextSnapshot,
    ) -> Self {
        Self {
            ns_context: Some(ns_context.clone()),
            seen_attributes: AttrNameSet::default(),
            text_content: String::new(),
            schema_type: None,
            element_decl: None,
            namespace,
            element_serial: 0,
            cold: None,
            local_name,
            content_type: None,
            validity: SchemaValidity::NotKnown,
            process_contents: ContentProcessing::Strict,
            type_source: None,
            is_nil: false,
            is_default: false,
            strictly_assessed: false,
            any_child_not_full: false,
            any_child_not_none: false,
            any_attr_not_full: false,
            any_attr_not_none: false,
            seen_id_attr: false,
            has_text: false,
            has_element_children: false,
            #[cfg(feature = "xsd11")]
            cta_selected: false,
            #[cfg(feature = "xsd11")]
            owns_assertion_buffer: false,
            #[cfg(feature = "xsd11")]
            has_type_alternatives: false,
        }
    }

    /// Makes this state, taken from the runtime's pool, the state of a newly
    /// opened element: every field as [`new`](Self::new) gives it, in the
    /// capacity that `ns_context.bindings`, `seen_attributes`, `text_content`
    /// and the `cold` box already have. A field added to the struct is added
    /// here too: `test_runtime_element_state_reset_and_size` names every
    /// field and changes it before a reset, and does not compile until it
    /// names the new one.
    #[inline]
    pub(crate) fn reset(
        &mut self,
        local_name: NameId,
        namespace: Option<NameId>,
        ns_context: &crate::namespace::context::NamespaceContextSnapshot,
    ) {
        if let Some(ref mut ctx) = self.ns_context {
            ctx.default_ns = ns_context.default_ns;
            ctx.bindings.clear();
            if !ns_context.bindings.is_empty() {
                ctx.bindings.extend_from_slice(&ns_context.bindings);
            }
        } else {
            self.ns_context = Some(ns_context.clone());
        }
        if !self.seen_attributes.is_empty() {
            self.seen_attributes.clear();
        }
        if !self.text_content.is_empty() {
            self.text_content.clear();
        }
        self.schema_type = None;
        self.element_decl = None;
        self.namespace = namespace;
        self.element_serial = 0;
        if let Some(ref mut cold) = self.cold {
            cold.reset();
        }
        self.local_name = local_name;
        self.content_type = None;
        self.validity = SchemaValidity::NotKnown;
        self.process_contents = ContentProcessing::Strict;
        self.type_source = None;
        self.is_nil = false;
        self.is_default = false;
        self.strictly_assessed = false;
        self.any_child_not_full = false;
        self.any_child_not_none = false;
        self.any_attr_not_full = false;
        self.any_attr_not_none = false;
        self.seen_id_attr = false;
        self.has_text = false;
        self.has_element_children = false;
        #[cfg(feature = "xsd11")]
        {
            self.cta_selected = false;
            self.owns_assertion_buffer = false;
            self.has_type_alternatives = false;
        }
    }

    #[inline]
    pub(crate) fn cold(&self) -> Option<&ElementColdState> {
        self.cold.as_deref()
    }

    #[inline]
    pub(crate) fn cold_mut(&mut self) -> &mut ElementColdState {
        self.cold
            .get_or_insert_with(|| Box::new(ElementColdState::default()))
    }

    #[inline]
    pub(crate) fn typed_value(&self) -> Option<&XmlValue> {
        self.cold.as_deref().and_then(|c| c.typed_value.as_ref())
    }

    #[inline]
    pub(crate) fn normalized_value(&self) -> Option<&str> {
        self.cold
            .as_deref()
            .and_then(|c| c.normalized_value.as_deref())
    }

    #[inline]
    pub(crate) fn notation(&self) -> Option<crate::ids::NotationKey> {
        self.cold.as_deref().and_then(|c| c.notation)
    }

    #[inline]
    pub(crate) fn error_codes(&self) -> &[&'static str] {
        self.cold
            .as_deref()
            .map_or(&[], |c| c.error_codes.as_slice())
    }

    #[inline]
    pub(crate) fn error_codes_len(&self) -> usize {
        self.cold.as_deref().map_or(0, |c| c.error_codes.len())
    }

    #[inline]
    pub(crate) fn push_error_code(&mut self, code: &'static str) {
        self.cold_mut().error_codes.push(code);
    }

    #[inline]
    pub(crate) fn take_error_codes_from(&mut self, start: usize) -> Vec<&'static str> {
        let Some(cold) = self.cold.as_deref_mut() else {
            return Vec::new();
        };
        if cold.error_codes.len() > start {
            let sliced = cold.error_codes[start..].to_vec();
            cold.error_codes.truncate(start);
            sliced
        } else {
            Vec::new()
        }
    }

    #[inline]
    pub(crate) fn base_uri(&self) -> &str {
        self.cold.as_deref().map_or("", |c| c.base_uri.as_str())
    }

    /// Sets the base URI to `uri`, in the capacity it has; an empty `uri`
    /// allocates nothing.
    #[inline]
    pub(crate) fn set_base_uri(&mut self, uri: &str) {
        if uri.is_empty() {
            if let Some(cold) = self.cold.as_deref_mut() {
                if !cold.base_uri.is_empty() {
                    cold.base_uri.clear();
                }
            }
            return;
        }
        let cold = self.cold_mut();
        cold.base_uri.clear();
        cold.base_uri.push_str(uri);
    }

    /// Where this element's `xsi:schemaLocation` and
    /// `xsi:noNamespaceSchemaLocation` hints start in the run's lists. Zero
    /// for both, the case of a document without a hint so far, allocates
    /// nothing: a `cold` created later starts at zero.
    #[inline]
    pub(crate) fn set_hint_starts(&mut self, sl_start: usize, nnsl_start: usize) {
        if sl_start == 0 && nnsl_start == 0 {
            if let Some(cold) = self.cold.as_deref_mut() {
                cold.schema_location_hint_start = 0;
                cold.no_namespace_schema_location_hint_start = 0;
            }
            return;
        }
        let cold = self.cold_mut();
        cold.schema_location_hint_start = sl_start;
        cold.no_namespace_schema_location_hint_start = nnsl_start;
    }

    #[cfg(feature = "xsd11")]
    #[inline]
    pub(crate) fn assertion_element_ref(&self) -> Option<u32> {
        self.cold.as_deref().and_then(|c| c.assertion_element_ref)
    }

    #[cfg(feature = "xsd11")]
    #[inline]
    pub(crate) fn has_outgoing_inherited(&self) -> bool {
        self.cold
            .as_deref()
            .is_some_and(|c| !c.outgoing_inherited.is_empty())
    }
}

/// State machine for the validator's call sequence
///
/// Enforces that push-API methods are called in the correct order.
/// The valid transitions are:
///
/// ```text
/// None → Start → Element → Attribute* → EndOfAttributes → (Text|Whitespace)* → EndElement → ... → Finish
///                                                          ↑                      |
///                                                          └── (Element cycle) ────┘
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ValidatorState {
    /// Initial state, no validation has started
    None,
    /// `validate_element` has been called for the root element
    Start,
    /// Inside an element (after `validate_element`)
    Element,
    /// Processing attributes (after `validate_attribute`)
    Attribute,
    /// After `validate_end_of_attributes`
    EndOfAttributes,
    /// After `validate_text`
    Text,
    /// After `validate_whitespace`
    Whitespace,
    /// After `validate_end_element`
    EndElement,
    /// After `end_validation` — no further calls allowed
    Finish,
}

impl ValidatorState {
    /// Check if `validate_element` can be called in this state
    pub fn can_start_element(&self) -> bool {
        matches!(
            self,
            ValidatorState::None
                | ValidatorState::Start
                | ValidatorState::EndOfAttributes
                | ValidatorState::Text
                | ValidatorState::Whitespace
                | ValidatorState::EndElement
        )
    }

    /// Check if `validate_attribute` can be called in this state
    pub fn can_validate_attribute(&self) -> bool {
        matches!(self, ValidatorState::Element | ValidatorState::Attribute)
    }

    /// Check if `validate_end_of_attributes` can be called in this state
    pub fn can_end_attributes(&self) -> bool {
        matches!(self, ValidatorState::Element | ValidatorState::Attribute)
    }

    /// Check if `validate_text` / `validate_whitespace` can be called in this state
    pub fn can_validate_text(&self) -> bool {
        matches!(
            self,
            ValidatorState::EndOfAttributes
                | ValidatorState::Text
                | ValidatorState::Whitespace
                | ValidatorState::EndElement
        )
    }

    /// Check if `validate_end_element` can be called in this state
    pub fn can_end_element(&self) -> bool {
        matches!(
            self,
            ValidatorState::EndOfAttributes
                | ValidatorState::Text
                | ValidatorState::Whitespace
                | ValidatorState::EndElement
        )
    }

    /// Check if `end_validation` can be called in this state
    pub fn can_finish(&self) -> bool {
        matches!(self, ValidatorState::EndElement | ValidatorState::None)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_element_validation_state_defaults() {
        let state = ElementValidationState::new(NameId(1), None);
        assert_eq!(state.local_name, NameId(1));
        assert!(state.namespace.is_none());
        assert!(state.element_decl.is_none());
        assert!(state.schema_type.is_none());
        assert!(state.content_type.is_none());
        assert!(!state.is_nil);
        assert!(!state.is_default);
        assert_eq!(state.validity, SchemaValidity::NotKnown);
        assert_eq!(state.process_contents, ContentProcessing::Strict);
        assert!(state.seen_attributes.is_empty());
        assert!(state.text_content.is_empty());
        assert!(!state.has_text);
        assert!(!state.has_element_children);
        assert!(state.type_source.is_none());
        #[cfg(feature = "xsd11")]
        assert!(!state.cta_selected);
    }

    #[test]
    fn test_element_validation_state_with_namespace() {
        let state = ElementValidationState::new(NameId(5), Some(NameId(10)));
        assert_eq!(state.local_name, NameId(5));
        assert_eq!(state.namespace, Some(NameId(10)));
    }

    /// After every field is changed (scalars, options, and every
    /// capacity-bearing collection), `reset()` must leave the state observably
    /// identical to a fresh `new()` while retaining collection capacities.
    #[test]
    fn test_reset_matches_new() {
        let mut state = ElementValidationState::new(NameId(1), None);
        // Destructure every field so adding a field later fails to compile
        // unless this drift test mutates it too.
        {
            let ElementValidationState {
                local_name,
                namespace,
                element_decl,
                schema_type,
                content_state,
                content_type,
                is_nil,
                is_default,
                member_type,
                typed_value,
                normalized_value,
                validity,
                error_codes,
                any_child_not_full,
                any_child_not_none,
                any_attr_not_full,
                any_attr_not_none,
                strictly_assessed,
                notation,
                ns_context,
                element_serial,
                process_contents,
                base_uri,
                base_uri_set_by_xml_base,
                schema_location_hint_start,
                no_namespace_schema_location_hint_start,
                seen_attributes,
                seen_id_attr,
                text_content,
                has_text,
                has_element_children,
                type_source,
                #[cfg(feature = "xsd11")]
                cta_selected,
                #[cfg(feature = "xsd11")]
                owns_assertion_buffer,
                #[cfg(feature = "xsd11")]
                has_type_alternatives,
                #[cfg(feature = "xsd11")]
                collected_attributes,
                #[cfg(feature = "xsd11")]
                assertion_element_ref,
                #[cfg(feature = "xsd11")]
                incoming_inherited,
                #[cfg(feature = "xsd11")]
                outgoing_inherited,
            } = &mut state;

            *local_name = NameId(99);
            *namespace = Some(NameId(88));
            *element_decl = Some(ElementKey::default());
            *schema_type = Some(TypeKey::Simple(crate::ids::SimpleTypeKey::default()));
            *content_state = ContentValidatorState::Simple;
            *content_type = Some(ContentType::TextOnly);
            *is_nil = true;
            *is_default = true;
            *member_type = Some(TypeKey::Simple(crate::ids::SimpleTypeKey::default()));
            *typed_value = Some(XmlValue::string("v"));
            *normalized_value = Some("normalized".to_string());
            *validity = SchemaValidity::Invalid;
            error_codes.push("cvc-test");
            *any_child_not_full = true;
            *any_child_not_none = true;
            *any_attr_not_full = true;
            *any_attr_not_none = true;
            *strictly_assessed = true;
            *notation = Some(crate::ids::NotationKey::default());
            *ns_context = Some(crate::namespace::context::NamespaceContextSnapshot {
                default_ns: Some(NameId(7)),
                bindings: vec![(NameId(1), NameId(2))],
            });
            *element_serial = 42;
            *process_contents = ContentProcessing::Skip;
            base_uri.push_str("http://example.com/base");
            *base_uri_set_by_xml_base = true;
            *schema_location_hint_start = 7;
            *no_namespace_schema_location_hint_start = 9;
            seen_attributes.insert((None, NameId(100)));
            *seen_id_attr = true;
            text_content.push_str("some accumulated text");
            *has_text = true;
            *has_element_children = true;
            *type_source = Some(TypeSource::XsiType);
            #[cfg(feature = "xsd11")]
            {
                *cta_selected = true;
                *owns_assertion_buffer = true;
                *has_type_alternatives = true;
                collected_attributes.push((None, NameId(1), "v".to_string()));
                *assertion_element_ref = Some(3);
                incoming_inherited.insert(
                    (None, NameId(2)),
                    InheritedAttributeValue {
                        value: "a".to_string(),
                        attribute_key: None,
                    },
                );
                outgoing_inherited.insert(
                    (None, NameId(3)),
                    InheritedAttributeValue {
                        value: "b".to_string(),
                        attribute_key: None,
                    },
                );
            }
        }

        state.reset(NameId(5), Some(NameId(10)));

        // Observably identical to a fresh construction for the new identity.
        let fresh = ElementValidationState::new(NameId(5), Some(NameId(10)));
        assert_eq!(format!("{state:?}"), format!("{fresh:?}"));

        // No stale entries survive in any reused collection.
        assert!(state.error_codes.is_empty());
        assert!(state.base_uri.is_empty());
        assert!(state.text_content.is_empty());
        assert!(state.seen_attributes.is_empty());
        #[cfg(feature = "xsd11")]
        {
            assert!(state.collected_attributes.is_empty());
            assert!(state.incoming_inherited.is_empty());
            assert!(state.outgoing_inherited.is_empty());
        }

        // Capacity is retained — the reason the pool exists.
        assert!(state.text_content.capacity() > 0);
        assert!(state.base_uri.capacity() > 0);
    }

    /// The reset of a [`RuntimeElementState`] and its [`ElementColdState`]
    /// leaves what `new` gives, and the state stays under its size bound.
    #[test]
    fn test_runtime_element_state_reset_and_size() {
        assert!(
            std::mem::size_of::<RuntimeElementState>() <= 192,
            "RuntimeElementState grew unexpectedly: {} bytes",
            std::mem::size_of::<RuntimeElementState>()
        );
        assert!(
            std::mem::size_of::<RuntimeElementState>()
                < std::mem::size_of::<ElementValidationState>() / 2,
            "RuntimeElementState ({}) should be under half of ElementValidationState ({})",
            std::mem::size_of::<RuntimeElementState>(),
            std::mem::size_of::<ElementValidationState>()
        );

        let ns1 = crate::namespace::context::NamespaceContextSnapshot {
            default_ns: Some(NameId(7)),
            bindings: vec![(NameId(1), NameId(2)), (NameId(3), NameId(4))],
        };
        let mut state = RuntimeElementState::new(NameId(1), None, &ns1);
        // Every field of `RuntimeElementState` and `ElementColdState` is
        // named: with a new field this does not compile until the field is
        // named, and changed, here.
        {
            let RuntimeElementState {
                ns_context: _,
                seen_attributes,
                text_content,
                schema_type,
                element_decl,
                namespace: _,
                element_serial,
                cold,
                local_name: _,
                content_type,
                validity,
                process_contents,
                type_source,
                is_nil,
                is_default,
                strictly_assessed,
                any_child_not_full,
                any_child_not_none,
                any_attr_not_full,
                any_attr_not_none,
                seen_id_attr,
                has_text,
                has_element_children,
                #[cfg(feature = "xsd11")]
                cta_selected,
                #[cfg(feature = "xsd11")]
                owns_assertion_buffer,
                #[cfg(feature = "xsd11")]
                has_type_alternatives,
            } = &mut state;
            *element_decl = Some(ElementKey::default());
            *schema_type = Some(TypeKey::Simple(crate::ids::SimpleTypeKey::default()));
            *content_type = Some(ContentType::TextOnly);
            *is_nil = true;
            *is_default = true;
            *validity = SchemaValidity::Invalid;
            *any_child_not_full = true;
            *any_child_not_none = true;
            *any_attr_not_full = true;
            *any_attr_not_none = true;
            *strictly_assessed = true;
            *element_serial = 42;
            *process_contents = ContentProcessing::Skip;
            seen_attributes.insert((None, NameId(100)));
            *seen_id_attr = true;
            text_content.push_str("accumulated");
            *has_text = true;
            *has_element_children = true;
            *type_source = Some(TypeSource::XsiType);
            #[cfg(feature = "xsd11")]
            {
                *cta_selected = true;
                *owns_assertion_buffer = true;
                *has_type_alternatives = true;
            }
            let ElementColdState {
                member_type,
                typed_value,
                normalized_value,
                error_codes,
                notation,
                base_uri,
                base_uri_set_by_xml_base,
                schema_location_hint_start,
                no_namespace_schema_location_hint_start,
                #[cfg(feature = "xsd11")]
                collected_attributes,
                #[cfg(feature = "xsd11")]
                assertion_element_ref,
                #[cfg(feature = "xsd11")]
                incoming_inherited,
                #[cfg(feature = "xsd11")]
                outgoing_inherited,
            } = &mut **cold.get_or_insert_with(|| Box::new(ElementColdState::default()));
            *member_type = Some(TypeKey::Simple(crate::ids::SimpleTypeKey::default()));
            *typed_value = Some(XmlValue::string("v"));
            *normalized_value = Some("norm".to_string());
            error_codes.push("cvc-test");
            *notation = Some(crate::ids::NotationKey::default());
            base_uri.push_str("http://example.com/a/");
            *base_uri_set_by_xml_base = true;
            *schema_location_hint_start = 5;
            *no_namespace_schema_location_hint_start = 6;
            #[cfg(feature = "xsd11")]
            {
                collected_attributes.push((None, NameId(1), "v".to_string()));
                *assertion_element_ref = Some(9);
                incoming_inherited.insert(
                    (None, NameId(2)),
                    InheritedAttributeValue {
                        value: "a".to_string(),
                        attribute_key: None,
                    },
                );
                outgoing_inherited.insert(
                    (None, NameId(3)),
                    InheritedAttributeValue {
                        value: "b".to_string(),
                        attribute_key: None,
                    },
                );
            }
        }

        let ns2 = crate::namespace::context::NamespaceContextSnapshot {
            default_ns: Some(NameId(9)),
            bindings: vec![(NameId(5), NameId(6))],
        };
        state.reset(NameId(5), Some(NameId(10)), &ns2);

        // As a new state for the same element, which is given its `cold`
        // so that both print alike.
        let mut fresh = RuntimeElementState::new(NameId(5), Some(NameId(10)), &ns2);
        let _ = fresh.cold_mut();
        assert_eq!(format!("{state:?}"), format!("{fresh:?}"));

        // The reset kept the capacity of the collections.
        assert!(state.ns_context.as_ref().unwrap().bindings.capacity() >= 2);
        assert!(state.text_content.capacity() > 0);
        assert!(state.cold.as_ref().unwrap().base_uri.capacity() > 0);

        // `set_base_uri` writes into the capacity that is there.
        let cap_before = state.cold.as_ref().unwrap().base_uri.capacity();
        state.set_base_uri("http://example.com/");
        assert_eq!(state.base_uri(), "http://example.com/");
        assert_eq!(state.cold.as_ref().unwrap().base_uri.capacity(), cap_before);

        // The setters leave nothing of what was set before, and setting
        // what a new state has allocates nothing.
        state.set_hint_starts(3, 4);
        state.set_base_uri("");
        assert_eq!(state.base_uri(), "");
        state.set_hint_starts(0, 0);
        let cold = state.cold.as_ref().unwrap();
        assert_eq!(
            (
                cold.schema_location_hint_start,
                cold.no_namespace_schema_location_hint_start
            ),
            (0, 0)
        );
        let mut new = RuntimeElementState::new(NameId(5), None, &ns2);
        new.set_base_uri("");
        new.set_hint_starts(0, 0);
        assert!(new.cold.is_none());
        assert_eq!(new.base_uri(), "");
        new.set_hint_starts(0, 2);
        let cold = new.cold.as_ref().unwrap();
        assert_eq!(
            (
                cold.schema_location_hint_start,
                cold.no_namespace_schema_location_hint_start
            ),
            (0, 2)
        );
    }

    #[test]
    fn test_seen_attributes_dedup() {
        let mut state = ElementValidationState::new(NameId(1), None);
        let attr = (None, NameId(100));
        assert!(state.seen_attributes.insert(attr));
        // Second insert returns false — duplicate
        assert!(!state.seen_attributes.insert(attr));
        assert_eq!(state.seen_attributes.len(), 1);
    }

    #[test]
    fn test_validator_state_transitions() {
        // None -> can start element
        assert!(ValidatorState::None.can_start_element());
        assert!(!ValidatorState::None.can_validate_attribute());
        assert!(ValidatorState::None.can_finish());

        // Element -> can validate attribute, can end attributes
        assert!(ValidatorState::Element.can_validate_attribute());
        assert!(ValidatorState::Element.can_end_attributes());
        assert!(!ValidatorState::Element.can_validate_text());
        assert!(!ValidatorState::Element.can_end_element());

        // Attribute -> can continue attributes, can end attributes
        assert!(ValidatorState::Attribute.can_validate_attribute());
        assert!(ValidatorState::Attribute.can_end_attributes());

        // EndOfAttributes -> can have text, children, or end
        assert!(ValidatorState::EndOfAttributes.can_validate_text());
        assert!(ValidatorState::EndOfAttributes.can_start_element());
        assert!(ValidatorState::EndOfAttributes.can_end_element());

        // Text -> can have more text, children, or end
        assert!(ValidatorState::Text.can_validate_text());
        assert!(ValidatorState::Text.can_start_element());
        assert!(ValidatorState::Text.can_end_element());

        // EndElement -> can start sibling or end
        assert!(ValidatorState::EndElement.can_start_element());
        assert!(ValidatorState::EndElement.can_end_element());
        assert!(ValidatorState::EndElement.can_finish());

        // Finish -> nothing allowed
        assert!(!ValidatorState::Finish.can_start_element());
        assert!(!ValidatorState::Finish.can_validate_attribute());
        assert!(!ValidatorState::Finish.can_validate_text());
        assert!(!ValidatorState::Finish.can_end_element());
        assert!(!ValidatorState::Finish.can_finish());
    }
}
