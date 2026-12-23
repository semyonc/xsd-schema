//! What a validation run prepares of the types it meets, so that the next
//! value of a simple type and the next element of a complex type do not ask
//! the schema set again.
//!
//! - [`PreparedSimpleType`]: the primitive type, the white space and the
//!   effective facets of a simple type, and the check of a value's lexical
//!   form alone ([`validate_lexical_only`](PreparedSimpleType::validate_lexical_only))
//!   for a caller that needs the verdict and not the value. The simple content
//!   of a complex type has the record of the simple type that decides it
//!   ([`PreparedTypeCache::get_simple_content`]).
//! - [`ComplexAttrSummary`]: whether a complex type has an attribute use that
//!   matters when the attribute is absent.
//! - [`PreparedAttrTable`]: the attribute uses of a complex type by name, the
//!   answers of [`SchemaSet::find_attribute_in_type`].
//!
//! Each is prepared when a run first meets the type
//! ([`PreparedTypeCache`]): building a validator prepares nothing, and a
//! document pays for the types it uses, whatever the size of the schema set.
//! A validator keeps the cache between its runs ([`TypePlanPool`]).
//!
//! Nothing here decides validity on its own terms. The lookup table and the
//! summary repeat what the walks of `schema::attribute_uses` answer; the
//! lexical check accepts a value only when full validation accepts it, and
//! leaves every other value (and, outside the string types, every error) to
//! full validation.

use std::collections::hash_map::Entry;
use std::collections::HashMap;
use std::hash::BuildHasherDefault;
use std::sync::{Arc, Mutex, PoisonError};

use ahash::AHasher;
use rust_decimal::Decimal;

use crate::ids::{AttributeKey, ComplexTypeKey, NameId, SimpleTypeKey, TypeKey};
use crate::parser::frames::{
    AttributeUseKind, ComplexContentResult, DerivationMethod, SimpleTypeVariety,
};
use crate::parser::location::SourceRef;
use crate::schema::attribute_uses::AttrNames;
use crate::schema::SchemaSet;
use crate::types::exact_decimal::EXACT_DIGITS;
use crate::types::facets::{normalize_whitespace, FacetSet, WhitespaceMode};
use crate::types::validators::VALIDATOR_REGISTRY;
use crate::types::XmlTypeCode;

use super::errors::{self, ValidationError};
use super::simple::{
    integer_lexical_value, is_numeric_fast_eligible, resolve_type_code, validate_numeric_lexical,
};

type FastHashMap<K, V> = HashMap<K, V, BuildHasherDefault<AHasher>>;

/// Linear-scan threshold for `PreparedAttrTable::entries` before binary search.
const LINEAR_ATTR_THRESHOLD: usize = 16;

// ============================================================================
// PreparedSimpleType
// ============================================================================

/// Pre-resolved `i128` value-facet plan for integer-hierarchy datatypes.
///
/// Built-in integer types always carry `fractionDigits = 0` (and bounded
/// subtypes carry `minInclusive`/`maxInclusive` in their effective `FacetSet`).
/// Folding built-in ranges, user `min*`/`max*` integer bounds, and `totalDigits`
/// into this `Copy` struct lets the fast path validate all 13 integer-hierarchy
/// types (including 29–38 digit `i128` values and user-bounded restrictions)
/// without ever parsing a `rust_decimal::Decimal` or allocating a `BigInt`.
#[derive(Clone, Copy, Debug)]
pub(crate) struct PreparedIntegerPlan {
    /// Effective inclusive lower bound (intersection of built-in range and
    /// user `minInclusive` / `minExclusive`), or `i128::MIN`.
    min: i128,
    /// Effective inclusive upper bound (intersection of built-in range and
    /// user `maxInclusive` / `maxExclusive`), or `i128::MAX`.
    max: i128,
    /// Optional `totalDigits` cap (`u32::MAX` when unconstrained).
    max_total_digits: u32,
}

/// What validating a value needs to know of one simple type, worked out when
/// a run first meets the type: the next value of the type does not walk the
/// base chain for the primitive type (`resolve_type_code`), does not take the
/// lock of the schema set's facet cache (`SchemaSet::effective_facets`), and
/// does not ask again which white space and which XSD 1.0 adjustments apply.
#[derive(Clone)]
pub(crate) struct PreparedSimpleType {
    pub(crate) variety: SimpleTypeVariety,
    pub(crate) type_code: Option<XmlTypeCode>,
    pub(crate) effective_ws: WhitespaceMode,
    pub(crate) facets: Arc<FacetSet>,
    /// True iff `facets.is_empty()` (including no `whiteSpace` facet) — used
    /// by the full materializing path (`validate_atomic_type_core`).
    pub(crate) facets_empty: bool,
    /// True iff `facets` carries any constraining facet beyond `whiteSpace` —
    /// used by the verdict-only path so unconstrained `xs:string`,
    /// `xs:normalizedString`, `xs:token`, `xs:boolean`, `xs:date`, and
    /// `xs:decimal` skip redundant facet checks and whitespace allocations.
    pub(crate) has_non_whitespace_facets: bool,
    pub(crate) has_value_facets: bool,
    pub(crate) has_lexical_facets: bool,
    /// Direct `i128` plan for integer-hierarchy types whose bounds fit `i128`.
    pub(crate) integer_plan: Option<PreparedIntegerPlan>,
    #[cfg(feature = "xsd11")]
    pub(crate) has_assertions: bool,
    /// Whether `validate_atomic_type` can need XSD 1.0 NaN-bound or
    /// negative-year facet overrides (`Float`/`Double`/`Date`/`DateTime`/
    /// `GYear`/`GYearMonth` with bound/enum facets).
    pub(crate) may_need_xsd10_adjust: bool,
    /// Whether this type can take the allocation-free verdict-only lexical
    /// fast path (`String`/`NormalizedString`/`Token`/`Boolean`/`Date`/
    /// `Decimal`/integer hierarchy, atomic, no XSD 1.1 assertions).
    pub(crate) lexical_fast_eligible: bool,
}

impl PreparedSimpleType {
    pub(crate) fn build(sk: SimpleTypeKey, schema_set: &SchemaSet) -> Option<Self> {
        let st = schema_set.arenas.simple_types.get(sk)?;
        let variety = st.variety;
        let facets = schema_set.effective_facets(sk);
        let has_non_whitespace_facets = facets.has_non_whitespace_facets();
        let facets_empty = facets.whitespace.is_none() && !has_non_whitespace_facets;
        let type_code = if variety == SimpleTypeVariety::Atomic {
            resolve_type_code(sk, schema_set)
        } else {
            None
        };

        let effective_ws = match type_code {
            Some(XmlTypeCode::String) => facets
                .whitespace
                .as_ref()
                .map(|w| w.value)
                .unwrap_or(WhitespaceMode::Preserve),
            Some(XmlTypeCode::NormalizedString) => {
                match facets.whitespace.as_ref().map(|w| w.value) {
                    Some(WhitespaceMode::Collapse) => WhitespaceMode::Collapse,
                    _ => WhitespaceMode::Replace,
                }
            }
            Some(XmlTypeCode::Token) => WhitespaceMode::Collapse,
            Some(code) => facets
                .whitespace
                .as_ref()
                .map(|w| w.value)
                .or_else(|| VALIDATOR_REGISTRY.get_by_code(code).map(|v| v.whitespace()))
                .unwrap_or(WhitespaceMode::Preserve),
            None => WhitespaceMode::Preserve,
        };

        let has_bounds = facets.min_inclusive.is_some()
            || facets.max_inclusive.is_some()
            || facets.min_exclusive.is_some()
            || facets.max_exclusive.is_some();
        let has_value_facets = has_bounds
            || facets.total_digits.is_some()
            || facets.fraction_digits.is_some()
            || facets.explicit_timezone.is_some();
        let has_lexical_facets =
            facets.patterns.iter().any(|s| !s.is_empty()) || facets.enumeration.is_some();

        let integer_plan = type_code.and_then(|c| build_integer_plan(c, &facets));

        #[cfg(feature = "xsd11")]
        let has_assertions = !facets.assertions.is_empty();
        #[cfg(not(feature = "xsd11"))]
        let has_assertions = false;

        let may_need_xsd10_adjust = has_non_whitespace_facets
            && matches!(
                type_code,
                Some(
                    XmlTypeCode::Float
                        | XmlTypeCode::Double
                        | XmlTypeCode::Date
                        | XmlTypeCode::DateTime
                        | XmlTypeCode::GYear
                        | XmlTypeCode::GYearMonth
                )
            )
            && (has_bounds || facets.enumeration.is_some());

        let lexical_fast_eligible = variety == SimpleTypeVariety::Atomic
            && !has_assertions
            && type_code.is_some_and(is_prepared_lexical_eligible);

        Some(PreparedSimpleType {
            variety,
            type_code,
            effective_ws,
            facets,
            facets_empty,
            has_non_whitespace_facets,
            has_value_facets,
            has_lexical_facets,
            integer_plan,
            #[cfg(feature = "xsd11")]
            has_assertions,
            may_need_xsd10_adjust,
            lexical_fast_eligible,
        })
    }

    /// The verdict on `value` from its lexical form, for a caller that reads
    /// neither the typed value nor the normalized value. No `XmlValue` is
    /// built; white space is normalized into a new string only where the
    /// value has white space to normalize and a facet reads the result.
    ///
    /// Returns:
    /// - `Some(Ok(()))` when the value is valid: full validation accepts it,
    ///   and raises no notice about precision for it;
    /// - `Some(Err(err))` for a string type whose facet the value violates,
    ///   with the error `StringValidator` / `NormalizedStringValidator` /
    ///   `TokenValidator` report;
    /// - `None` when it does not decide, and the caller validates in full: a
    ///   type outside the check, a number, date or boolean that is not valid
    ///   (so that its error is worded in one place), a value beyond `i128`
    ///   or [`EXACT_DIGITS`], an enumeration to compare by value, a date
    ///   with bounds.
    #[inline]
    pub(crate) fn validate_lexical_only(&self, value: &str) -> Option<Result<(), ValidationError>> {
        if !self.lexical_fast_eligible {
            return None;
        }
        let code = self.type_code?;
        match code {
            XmlTypeCode::String | XmlTypeCode::NormalizedString | XmlTypeCode::Token => {
                // Any whitespace-normalized string is lexically valid for these
                // three types; when no facet beyond `whiteSpace` applies, the
                // verdict cannot depend on the normalized text, so skip
                // normalization completely.
                if !self.has_non_whitespace_facets {
                    return Some(Ok(()));
                }
                let normalized = normalize_whitespace(value, self.effective_ws);
                match self.facets.validate_normalized_string(&normalized) {
                    Ok(()) => Some(Ok(())),
                    Err(facet_err) => {
                        let code = errors::facet_constraint_code(&facet_err);
                        Some(Err(errors::from_facet_error(code, facet_err, None)))
                    }
                }
            }
            XmlTypeCode::Boolean => {
                let normalized = normalize_whitespace(value, WhitespaceMode::Collapse);
                if !matches!(normalized.as_ref(), "true" | "false" | "1" | "0") {
                    return None;
                }
                if !self.has_non_whitespace_facets {
                    return Some(Ok(()));
                }
                if self.has_value_facets {
                    return None;
                }
                if self.has_lexical_facets
                    && self
                        .facets
                        .validate_normalized_patterns_enums(&normalized)
                        .is_err()
                {
                    return None;
                }
                Some(Ok(()))
            }
            XmlTypeCode::Date => {
                if self.has_value_facets {
                    return None;
                }
                let normalized = normalize_whitespace(value, WhitespaceMode::Collapse);
                if !is_valid_fast_date(&normalized) {
                    return None;
                }
                if !self.has_non_whitespace_facets {
                    return Some(Ok(()));
                }
                if self.has_lexical_facets
                    && self
                        .facets
                        .validate_normalized_patterns_enums(&normalized)
                        .is_err()
                {
                    return None;
                }
                Some(Ok(()))
            }
            XmlTypeCode::Decimal => {
                let normalized = normalize_whitespace(value, WhitespaceMode::Collapse);
                if !is_valid_xsd_decimal_within_exact_digits(&normalized) {
                    return None;
                }
                if !self.has_non_whitespace_facets {
                    return Some(Ok(()));
                }
                if self.has_value_facets {
                    let d = normalized.parse::<Decimal>().ok()?;
                    if self.facets.validate_decimal(&d).is_err() {
                        return None;
                    }
                }
                if self.has_lexical_facets
                    && self
                        .facets
                        .validate_normalized_patterns_enums(&normalized)
                        .is_err()
                {
                    return None;
                }
                Some(Ok(()))
            }
            code if is_numeric_fast_eligible(code) => {
                let normalized = normalize_whitespace(value, WhitespaceMode::Collapse);
                let val = fast_parse_i128(&normalized)?;
                if let Some(plan) = self.integer_plan {
                    if val < plan.min || val > plan.max {
                        return None;
                    }
                    if plan.max_total_digits != u32::MAX
                        && integer_total_digits(val) > plan.max_total_digits
                    {
                        return None;
                    }
                    if self.has_lexical_facets
                        && self
                            .facets
                            .validate_normalized_patterns_enums(&normalized)
                            .is_err()
                    {
                        return None;
                    }
                    return Some(Ok(()));
                }
                validate_numeric_lexical(code, &normalized, &self.facets).map(|()| Ok(()))
            }
            _ => None,
        }
    }
}

#[inline]
fn is_prepared_lexical_eligible(code: XmlTypeCode) -> bool {
    matches!(
        code,
        XmlTypeCode::String
            | XmlTypeCode::NormalizedString
            | XmlTypeCode::Token
            | XmlTypeCode::Boolean
            | XmlTypeCode::Date
    ) || is_numeric_fast_eligible(code)
}

/// Built-in inclusive `i128` range for each of the 13 integer-hierarchy types.
#[inline]
fn builtin_integer_i128_bounds(code: XmlTypeCode) -> Option<(i128, i128)> {
    Some(match code {
        XmlTypeCode::Integer => (i128::MIN, i128::MAX),
        XmlTypeCode::Long => (i128::from(i64::MIN), i128::from(i64::MAX)),
        XmlTypeCode::Int => (i128::from(i32::MIN), i128::from(i32::MAX)),
        XmlTypeCode::Short => (i128::from(i16::MIN), i128::from(i16::MAX)),
        XmlTypeCode::Byte => (i128::from(i8::MIN), i128::from(i8::MAX)),
        XmlTypeCode::NonNegativeInteger => (0, i128::MAX),
        XmlTypeCode::PositiveInteger => (1, i128::MAX),
        XmlTypeCode::NonPositiveInteger => (i128::MIN, 0),
        XmlTypeCode::NegativeInteger => (i128::MIN, -1),
        XmlTypeCode::UnsignedLong => (0, i128::from(u64::MAX)),
        XmlTypeCode::UnsignedInt => (0, i128::from(u32::MAX)),
        XmlTypeCode::UnsignedShort => (0, i128::from(u16::MAX)),
        XmlTypeCode::UnsignedByte => (0, i128::from(u8::MAX)),
        _ => return None,
    })
}

/// Build a direct `i128` plan for an integer-hierarchy type, returning `None`
/// if any user bound is non-integer / out of `i128` (in which case validation
/// falls back to `validate_numeric_lexical` / the full path).
fn build_integer_plan(code: XmlTypeCode, facets: &FacetSet) -> Option<PreparedIntegerPlan> {
    let (mut min, mut max) = builtin_integer_i128_bounds(code)?;
    if facets.explicit_timezone.is_some() {
        return None;
    }
    if let Some(ref f) = facets.min_inclusive {
        let v = f.value.trim().parse::<i128>().ok()?;
        min = min.max(v);
    }
    if let Some(ref f) = facets.min_exclusive {
        let v = f.value.trim().parse::<i128>().ok()?;
        let v_inc = v.checked_add(1)?;
        min = min.max(v_inc);
    }
    if let Some(ref f) = facets.max_inclusive {
        let v = f.value.trim().parse::<i128>().ok()?;
        max = max.min(v);
    }
    if let Some(ref f) = facets.max_exclusive {
        let v = f.value.trim().parse::<i128>().ok()?;
        let v_inc = v.checked_sub(1)?;
        max = max.min(v_inc);
    }
    let max_total_digits = facets
        .total_digits
        .as_ref()
        .map(|td| td.value)
        .unwrap_or(u32::MAX);
    // Any integer has scale 0, which satisfies every `fractionDigits: u32`.
    Some(PreparedIntegerPlan {
        min,
        max,
        max_total_digits,
    })
}

/// Significant decimal digits of an integer value (`totalDigits` per Datatypes
/// §4.3.11.3: `0` has 1 digit; leading zeros in the lexical form are ignored).
#[inline]
fn integer_total_digits(val: i128) -> u32 {
    if val == 0 {
        1
    } else {
        val.unsigned_abs().ilog10() + 1
    }
}

/// Fast 64-bit integer parser for up to 18 ASCII digits (optional sign),
/// falling back to `integer_lexical_value` (`str::parse::<i128>`) for longer
/// literals. Mirrors `plan::values::integer_value`.
#[inline]
fn fast_parse_i128(v: &str) -> Option<i128> {
    let b = v.as_bytes();
    let (negative, digits) = match b.first() {
        Some(b'-') => (true, &b[1..]),
        Some(b'+') => (false, &b[1..]),
        _ => (false, b),
    };
    if digits.is_empty() || digits.len() > 18 {
        return integer_lexical_value(v);
    }
    let mut n = 0i64;
    for &d in digits {
        let d = d.wrapping_sub(b'0');
        if d > 9 {
            return None;
        }
        n = n * 10 + i64::from(d);
    }
    Some(i128::from(if negative { -n } else { n }))
}

/// Single-pass `xs:decimal` lexical check that also guarantees total ASCII
/// digits `<= EXACT_DIGITS` (28), so the value fits `rust_decimal::Decimal`
/// exactly and can never raise `DECIMAL_CAPACITY_WARNING`.
#[inline]
fn is_valid_xsd_decimal_within_exact_digits(s: &str) -> bool {
    let bytes = s.as_bytes();
    if bytes.is_empty() {
        return false;
    }
    let mut i = 0;
    if bytes[i] == b'+' || bytes[i] == b'-' {
        i += 1;
    }
    let int_start = i;
    while i < bytes.len() && bytes[i].is_ascii_digit() {
        i += 1;
    }
    let int_digits = i - int_start;
    let mut frac_digits = 0usize;
    if i < bytes.len() && bytes[i] == b'.' {
        i += 1;
        let frac_start = i;
        while i < bytes.len() && bytes[i].is_ascii_digit() {
            i += 1;
        }
        frac_digits = i - frac_start;
    }
    let total_digits = int_digits + frac_digits;
    i == bytes.len() && total_digits > 0 && total_digits <= EXACT_DIGITS
}

/// Allocation-free lexical check for the common 4-digit positive `xs:date`
/// form `YYYY-MM-DD[Z|±hh:mm]` (`0001 <= YYYY <= 9999`, so XSD 1.0 and 1.1
/// year rules agree). Negative years, year `0000`, `> 4`-digit years, and any
/// invalid date return `false` so the caller defers to the full path.
#[inline]
fn is_valid_fast_date(s: &str) -> bool {
    let b = s.as_bytes();
    if b.len() < 10 || b[4] != b'-' || b[7] != b'-' {
        return false;
    }
    let d = |idx: usize| -> Option<u32> {
        let v = b[idx].wrapping_sub(b'0');
        (v <= 9).then_some(u32::from(v))
    };
    let (Some(y0), Some(y1), Some(y2), Some(y3)) = (d(0), d(1), d(2), d(3)) else {
        return false;
    };
    let year = y0 * 1000 + y1 * 100 + y2 * 10 + y3;
    if year == 0 {
        return false;
    }
    let (Some(m0), Some(m1)) = (d(5), d(6)) else {
        return false;
    };
    let month = m0 * 10 + m1;
    if !(1..=12).contains(&month) {
        return false;
    }
    let (Some(d0), Some(d1)) = (d(8), d(9)) else {
        return false;
    };
    let day = d0 * 10 + d1;
    let max_day = match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 => {
            if (year % 4 == 0 && year % 100 != 0) || year % 400 == 0 {
                29
            } else {
                28
            }
        }
        _ => return false,
    };
    if day < 1 || day > max_day {
        return false;
    }
    match b.len() {
        10 => true,
        11 => b[10] == b'Z',
        16 => {
            if (b[10] != b'+' && b[10] != b'-') || b[13] != b':' {
                return false;
            }
            let (Some(h0), Some(h1), Some(n0), Some(n1)) = (d(11), d(12), d(14), d(15)) else {
                return false;
            };
            let hh = h0 * 10 + h1;
            let mm = n0 * 10 + n1;
            (hh < 14 && mm <= 59) || (hh == 14 && mm == 0)
        }
        _ => false,
    }
}

// ============================================================================
// The simple content of a complex type
// ============================================================================

/// The simple type that alone decides the content of `ct_key`, a complex type
/// with simple content; `None` where there is more to the content than one
/// simple type, or no simple type.
///
/// An element of such a type is valid only if "the ·initial value· of E is
/// ·valid· with respect to T.{content type}.{simple type definition}"
/// (Structures 1.1 §3.4.4.2 clause 1.2), and §3.4.2.2 gives that {simple type
/// definition}:
///
///  - for an `<extension>`, "3 If the {base type definition} is a complex type
///    definition whose own {content type} has {variety} simple …, then the
///    {simple type definition} of the {content type} of that complex type
///    definition; 4 If the {base type definition} is a simple type
///    definition …, then that simple type definition": an extension adds
///    nothing to the content;
///  - for a `<restriction>`, a new simple type whose base type B is "1.1 the
///    simple type definition corresponding to the `<simpleType>` among the
///    \[children\] of `<restriction>` if there is one; 1.2 otherwise …, the
///    simple type definition which is the {simple type definition} of the
///    {content type} of the {base type definition}", with "a set of facet
///    components corresponding to the appropriate element information items
///    among the `<restriction>`'s \[children\]". Without such facets its
///    values are those of B.
///
/// So the chain is followed to its first simple type, as full validation
/// follows it (`simple::validate_simple_type_in`). `None` for a restriction
/// step with facets of its own, which full validation checks one step after
/// another (a value may violate those of two steps, and the first is
/// reported), and for a chain that leaves simple content or ends without a
/// simple type (clauses 2 and 5: `xs:anySimpleType`).
fn sole_simple_content_type(
    ct_key: ComplexTypeKey,
    schema_set: &SchemaSet,
) -> Option<SimpleTypeKey> {
    let mut current = ct_key;
    let mut steps = 0;
    while !schema_set.past_type_chain(steps) {
        steps += 1;
        let ct_data = schema_set.arenas.complex_types.get(current)?;
        let ComplexContentResult::Simple(content) = &ct_data.content else {
            return None;
        };
        if content.derivation == DerivationMethod::Restriction && !content.facets.is_empty() {
            return None;
        }
        match ct_data
            .resolved_simple_content_type
            .or(ct_data.resolved_base_type)?
        {
            TypeKey::Simple(sk) => return Some(sk),
            TypeKey::Complex(base) => current = base,
        }
    }
    None
}

/// Whether `ct_key` or a type it derives from has an assertion (Structures
/// 1.1 §3.4.2.1: the {assertions} of a type start with "the {assertions} of
/// the {base type definition}").
#[inline]
fn has_assertions(ct_key: ComplexTypeKey, schema_set: &SchemaSet) -> bool {
    #[cfg(feature = "xsd11")]
    {
        super::assertions::has_inherited_assertions(ct_key, &schema_set.arenas)
    }
    #[cfg(not(feature = "xsd11"))]
    {
        let _ = (ct_key, schema_set);
        false
    }
}

// ============================================================================
// ComplexAttrSummary & PreparedAttrTable (separated & inheritance-sharing)
// ============================================================================

/// Whether the {attribute uses} of a complex type hold a use that matters
/// when the instance does not carry the attribute. The end-of-attributes step
/// reads it to skip the walk of the uses
/// ([`SchemaSet::for_each_attribute_use`]) for a type that has none.
///
/// A flag is never `false` for a type whose walk visits such a use: a `false`
/// skips the walk, so it has to be exact. It can be `true` for a type whose
/// walk visits none (a use of the base type that the derived type declares
/// again without its value constraint is counted with the base's); the walk
/// then runs and finds nothing, as it did for every type before.
///
/// Computed from the summary of the base type and the type's own uses, so a
/// derived type that adds optional attributes is summarized without walking
/// the uses it inherits.
#[derive(Clone, Copy, Default, Debug, PartialEq, Eq)]
pub(crate) struct ComplexAttrSummary {
    /// `false` only if the walk visits no `required` use and no use with a
    /// `default` or `fixed` value: the end-of-attributes step
    /// (`process_absent_attribute_uses`) then has nothing to report, to
    /// default or to hand to an identity constraint.
    pub(crate) has_required_or_default_attrs: bool,
    /// `false` only if the walk visits no optional `inheritable` use with a
    /// value constraint (`record_inheritable_defaults`).
    #[cfg(feature = "xsd11")]
    pub(crate) has_inheritable_defaults: bool,
}

impl ComplexAttrSummary {
    /// The summary that skips nothing.
    const EVERY_USE: Self = Self {
        has_required_or_default_attrs: true,
        #[cfg(feature = "xsd11")]
        has_inheritable_defaults: true,
    };

    #[inline]
    fn any_set(self) -> bool {
        #[cfg(feature = "xsd11")]
        {
            self.has_required_or_default_attrs || self.has_inheritable_defaults
        }
        #[cfg(not(feature = "xsd11"))]
        {
            self.has_required_or_default_attrs
        }
    }

    #[inline]
    fn or(self, other: Self) -> Self {
        Self {
            has_required_or_default_attrs: self.has_required_or_default_attrs
                || other.has_required_or_default_attrs,
            #[cfg(feature = "xsd11")]
            has_inheritable_defaults: self.has_inheritable_defaults
                || other.has_inheritable_defaults,
        }
    }

    fn from_full_walk(ct_key: ComplexTypeKey, schema_set: &SchemaSet) -> Self {
        let mut summary = Self::default();
        schema_set.for_each_attribute_use(ct_key, |u| {
            if u.use_kind == AttributeUseKind::Required || u.value.is_some() {
                summary.has_required_or_default_attrs = true;
            }
            #[cfg(feature = "xsd11")]
            if u.inheritable && u.use_kind == AttributeUseKind::Optional && u.value.is_some() {
                summary.has_inheritable_defaults = true;
            }
        });
        summary
    }
}

/// One pre-resolved entry of a complex type's attribute lookup table, matching
/// [`SchemaSet::find_attribute_in_type`] (including XSD 1.0 `use="prohibited"`
/// with `fixed`, Bugzilla #4043 transparent group prohibitions, and base-chain
/// inheritance).
pub(crate) struct PreparedAttrEntry {
    pub(crate) namespace: Option<NameId>,
    pub(crate) name: NameId,
    pub(crate) attr_key: Option<AttributeKey>,
    pub(crate) type_key: Option<TypeKey>,
    pub(crate) fixed_value: Option<String>,
    pub(crate) fixed_source: Option<SourceRef>,
    pub(crate) inheritable: bool,
    pub(crate) prohibited: bool,
}

/// Borrowed result of [`PreparedAttrTable::lookup`].
pub(crate) enum PreparedAttrLookup<'a> {
    Found {
        attr_key: Option<AttributeKey>,
        type_key: Option<TypeKey>,
        fixed_value: Option<&'a str>,
        fixed_source: Option<&'a SourceRef>,
        inheritable: bool,
    },
    Prohibited,
    NotFound,
}

/// The attribute uses of one complex type by name: the answers of
/// [`SchemaSet::find_attribute_in_type`].
///
/// A table holds what the type itself declares, and points to the table of
/// its base type, which every type derived from that base shares: a lookup
/// goes level by level, as the reference walk does, and no inherited use is
/// copied. Built when an element of the type first carries an attribute.
pub(crate) struct PreparedAttrTable {
    entries: Box<[PreparedAttrEntry]>,
    parent: Option<Arc<PreparedAttrTable>>,
}

#[inline]
fn attr_sort_key(name: NameId, ns: Option<NameId>) -> (u32, Option<u32>) {
    (name.0, ns.map(|id| id.0))
}

impl PreparedAttrTable {
    #[inline]
    fn empty() -> Self {
        Self {
            entries: Box::new([]),
            parent: None,
        }
    }

    #[inline]
    fn find_local(
        &self,
        local_name: NameId,
        namespace: Option<NameId>,
    ) -> Option<&PreparedAttrEntry> {
        let len = self.entries.len();
        if len == 0 {
            return None;
        }
        if len <= LINEAR_ATTR_THRESHOLD {
            self.entries
                .iter()
                .find(|e| e.name == local_name && e.namespace == namespace)
        } else {
            let key = attr_sort_key(local_name, namespace);
            self.entries
                .binary_search_by_key(&key, |e| attr_sort_key(e.name, e.namespace))
                .ok()
                .map(|idx| &self.entries[idx])
        }
    }

    #[inline]
    pub(crate) fn lookup(
        &self,
        local_name: NameId,
        namespace: Option<NameId>,
    ) -> PreparedAttrLookup<'_> {
        let mut cur = Some(self);
        while let Some(table) = cur {
            if let Some(entry) = table.find_local(local_name, namespace) {
                return if entry.prohibited {
                    PreparedAttrLookup::Prohibited
                } else {
                    PreparedAttrLookup::Found {
                        attr_key: entry.attr_key,
                        type_key: entry.type_key,
                        fixed_value: entry.fixed_value.as_deref(),
                        fixed_source: entry.fixed_source.as_ref(),
                        inheritable: entry.inheritable,
                    }
                };
            }
            cur = table.parent.as_deref();
        }
        PreparedAttrLookup::NotFound
    }
}

/// Materialize the attribute entries declared directly on `ct_key` (its own
/// `<attribute>` uses, its own `<attributeGroup>` uses, and — for
/// restrictions — its own non-fixed `use="prohibited"` overrides).
fn build_own_attr_entries(
    ct_key: ComplexTypeKey,
    schema_set: &SchemaSet,
) -> Vec<PreparedAttrEntry> {
    let Some(ct_data) = schema_set.arenas.complex_types.get(ct_key) else {
        return Vec::new();
    };
    if ct_data.attributes.is_empty() && ct_data.resolved_attribute_groups.is_empty() {
        return Vec::new();
    }

    let mut entries: Vec<PreparedAttrEntry> = Vec::with_capacity(ct_data.attributes.len());
    let mut decided = AttrNames::new();
    let mut prohibited_here: Vec<(Option<NameId>, NameId)> = Vec::new();

    for (i, attr_use) in ct_data.attributes.iter().enumerate() {
        let resolved = ct_data.resolved_attributes.get(i);
        let (attr_name, attr_ns) =
            schema_set.resolve_attr_use_name_ns(attr_use, resolved, ct_data.target_namespace);
        if decided.contains(&(attr_ns, attr_name)) {
            continue;
        }
        let attr_key = resolved.and_then(|r| r.resolved_ref);
        let attr_type = resolved.and_then(|r| r.resolved_type).or_else(|| {
            attr_key
                .and_then(|k| schema_set.arenas.attributes.get(k))
                .and_then(|d| d.resolved_type)
        });
        let (fixed, fixed_source) = schema_set.attribute_use_fixed(attr_use, attr_key);
        let inheritable =
            attr_use.use_inheritable(attr_key.and_then(|k| schema_set.arenas.attributes.get(k)));

        if attr_use.use_kind == AttributeUseKind::Prohibited {
            if fixed.is_some() && schema_set.is_xsd10() {
                decided.insert((attr_ns, attr_name));
                entries.push(PreparedAttrEntry {
                    namespace: attr_ns,
                    name: attr_name,
                    attr_key,
                    type_key: attr_type,
                    fixed_value: fixed,
                    fixed_source,
                    inheritable,
                    prohibited: false,
                });
            } else {
                prohibited_here.push((attr_ns, attr_name));
            }
            continue;
        }

        decided.insert((attr_ns, attr_name));
        entries.push(PreparedAttrEntry {
            namespace: attr_ns,
            name: attr_name,
            attr_key,
            type_key: attr_type,
            fixed_value: fixed,
            fixed_source,
            inheritable,
            prohibited: false,
        });
    }

    if !ct_data.resolved_attribute_groups.is_empty() {
        for ga in schema_set.collect_group_attributes(ct_data) {
            if ga.use_kind == AttributeUseKind::Prohibited
                || decided.contains(&(ga.namespace, ga.name))
            {
                continue;
            }
            #[cfg(feature = "xsd11")]
            let inheritable = ga.inheritable;
            #[cfg(not(feature = "xsd11"))]
            let inheritable = false;
            decided.insert((ga.namespace, ga.name));
            entries.push(PreparedAttrEntry {
                namespace: ga.namespace,
                name: ga.name,
                attr_key: ga.attr_key,
                type_key: ga.type_key,
                fixed_value: ga.fixed_value,
                fixed_source: ga.fixed_source,
                inheritable,
                prohibited: false,
            });
        }
    }

    let extension = matches!(ct_data.derivation_method, Some(DerivationMethod::Extension));
    if !extension {
        for &(ns, name) in &prohibited_here {
            if decided.insert((ns, name)) {
                entries.push(PreparedAttrEntry {
                    namespace: ns,
                    name,
                    attr_key: None,
                    type_key: None,
                    fixed_value: None,
                    fixed_source: None,
                    inheritable: false,
                    prohibited: true,
                });
            }
        }
    }

    if entries.len() > LINEAR_ATTR_THRESHOLD {
        entries.sort_unstable_by_key(|e| attr_sort_key(e.name, e.namespace));
    }
    entries
}

/// Scan only `ct_key`'s own `<attribute>` uses and own `<attributeGroup>` uses
/// for required/default/inheritable-default summary flags.
fn scan_own_attr_summary(ct_key: ComplexTypeKey, schema_set: &SchemaSet) -> ComplexAttrSummary {
    let Some(ct_data) = schema_set.arenas.complex_types.get(ct_key) else {
        return ComplexAttrSummary::default();
    };
    let mut summary = ComplexAttrSummary::default();

    for (i, attr_use) in ct_data.attributes.iter().enumerate() {
        if attr_use.use_kind == AttributeUseKind::Prohibited {
            continue;
        }
        let attr_key = ct_data
            .resolved_attributes
            .get(i)
            .and_then(|r| r.resolved_ref);
        let (value, _) = schema_set.effective_value_constraint(attr_use, attr_key);
        if attr_use.use_kind == AttributeUseKind::Required || value.is_some() {
            summary.has_required_or_default_attrs = true;
        }
        #[cfg(feature = "xsd11")]
        if attr_use.use_kind == AttributeUseKind::Optional
            && value.is_some()
            && attr_use.use_inheritable(attr_key.and_then(|k| schema_set.arenas.attributes.get(k)))
        {
            summary.has_inheritable_defaults = true;
        }
    }

    if !ct_data.resolved_attribute_groups.is_empty() {
        for ga in schema_set.collect_group_attributes(ct_data) {
            if ga.use_kind == AttributeUseKind::Prohibited {
                continue;
            }
            if ga.use_kind == AttributeUseKind::Required || ga.value.is_some() {
                summary.has_required_or_default_attrs = true;
            }
            #[cfg(feature = "xsd11")]
            if ga.inheritable && ga.use_kind == AttributeUseKind::Optional && ga.value.is_some() {
                summary.has_inheritable_defaults = true;
            }
        }
    }

    summary
}

// ============================================================================
// PreparedTypeCache (lent to a run by its validator)
// ============================================================================

/// The prepared simple types, each in the map itself. A validator made for
/// one document prepares every type that document meets: sharing an entry
/// with `simple_content` would take an allocation for each, which cost such a
/// validator 0.3 to 0.5 % more instructions on small NF-e and FatturaPA
/// documents.
type SimpleTypes = FastHashMap<SimpleTypeKey, Option<PreparedSimpleType>>;

/// The entry of `sk` in `simple`, prepared at the first call.
#[inline]
fn prepared_simple<'c>(
    simple: &'c mut SimpleTypes,
    sk: SimpleTypeKey,
    schema_set: &SchemaSet,
) -> Option<&'c PreparedSimpleType> {
    simple
        .entry(sk)
        .or_insert_with(|| PreparedSimpleType::build(sk, schema_set))
        .as_ref()
}

/// A copy of the entry of `simple` whose lexical check decides the content of
/// `ct_key` ([`PreparedTypeCache::get_simple_content`]). The copy has the
/// facets of the entry (an `Arc`) and its few scalars.
#[cold]
fn prepare_simple_content(
    simple: &mut SimpleTypes,
    ct_key: ComplexTypeKey,
    schema_set: &SchemaSet,
) -> Option<PreparedSimpleType> {
    let sk = sole_simple_content_type(ct_key, schema_set)?;
    if has_assertions(ct_key, schema_set) {
        return None;
    }
    prepared_simple(simple, sk, schema_set)
        .filter(|prepared| prepared.lexical_fast_eligible)
        .cloned()
}

/// What has been prepared of the types of a schema set: a
/// [`PreparedSimpleType`] for each simple type a value was validated against,
/// the one that decides the simple content of each complex type whose content
/// was checked, a [`ComplexAttrSummary`] for each complex type an element had,
/// and a [`PreparedAttrTable`] for each complex type an attribute was looked
/// up in.
///
/// Nothing is prepared before a run meets the type, so a validator of a large
/// schema set costs no more to build, and a document pays only for the types
/// it uses. The summary is separate from the lookup table, so an element
/// without attributes builds no table.
///
/// Every entry is a function of the schema set alone, which a validator
/// borrows for its whole life: an entry prepared in one run holds in every
/// later run. A run therefore takes the cache from its validator and gives
/// it back ([`TypePlanPool`], [`RunTypePlans`]).
#[derive(Default)]
pub(crate) struct PreparedTypeCache {
    simple: SimpleTypes,
    /// By complex type: a copy of the entry of `simple` that decides its
    /// content, or `None` where full validation does. A copy, so that the
    /// end of an element finds it in one lookup.
    simple_content: FastHashMap<ComplexTypeKey, Option<PreparedSimpleType>>,
    complex_summary: FastHashMap<ComplexTypeKey, ComplexAttrSummary>,
    complex_attrs: FastHashMap<ComplexTypeKey, Arc<PreparedAttrTable>>,
    empty_attrs: Option<Arc<PreparedAttrTable>>,
}

/// The complex base type of `ct_key` that a walk of its base chain goes to
/// next: `None` at the end of the chain (`xs:anyType`, a simple base type, no
/// base).
#[inline]
fn complex_base(ct_key: ComplexTypeKey, schema_set: &SchemaSet) -> Option<ComplexTypeKey> {
    match schema_set
        .arenas
        .complex_types
        .get(ct_key)?
        .resolved_base_type
    {
        Some(TypeKey::Complex(base)) if base != schema_set.any_type_key() && base != ct_key => {
            Some(base)
        }
        _ => None,
    }
}

impl PreparedTypeCache {
    /// Whether nothing has been prepared.
    fn is_empty(&self) -> bool {
        self.simple.is_empty()
            && self.simple_content.is_empty()
            && self.complex_summary.is_empty()
            && self.complex_attrs.is_empty()
    }

    #[inline]
    pub(crate) fn get_simple(
        &mut self,
        sk: SimpleTypeKey,
        schema_set: &SchemaSet,
    ) -> Option<&PreparedSimpleType> {
        prepared_simple(&mut self.simple, sk, schema_set)
    }

    /// The prepared type whose lexical check
    /// ([`validate_lexical_only`](PreparedSimpleType::validate_lexical_only))
    /// decides the content of `ct_key`, a complex type with simple content:
    /// a copy of that of the simple type its content is
    /// ([`sole_simple_content_type`]).
    ///
    /// `None`, for full validation to decide, where that check alone would
    /// not: a type with other content, a restriction with facets of its own,
    /// a type with an assertion (it reads the element's value, and is
    /// evaluated at the element's end), and a simple type that the lexical
    /// check does not cover.
    ///
    /// Kept out of line. Inlined into the end of an element, the lookup made
    /// every end cost more, that of an element without text too: about 1 %
    /// more instructions on documents of such elements. The call is paid
    /// only where an element with text has a complex type.
    #[inline(never)]
    pub(crate) fn get_simple_content(
        &mut self,
        ct_key: ComplexTypeKey,
        schema_set: &SchemaSet,
    ) -> Option<&PreparedSimpleType> {
        match self.simple_content.entry(ct_key) {
            Entry::Occupied(entry) => entry.into_mut(),
            Entry::Vacant(slot) => {
                slot.insert(prepare_simple_content(&mut self.simple, ct_key, schema_set))
            }
        }
        .as_ref()
    }

    /// The prepared type whose lexical check decides the text of an element
    /// that `type_key` governs: the simple type itself
    /// ([`get_simple`](Self::get_simple)), or the simple content of a complex
    /// type ([`get_simple_content`](Self::get_simple_content)).
    #[inline]
    pub(crate) fn get_text_type(
        &mut self,
        type_key: TypeKey,
        schema_set: &SchemaSet,
    ) -> Option<&PreparedSimpleType> {
        match type_key {
            TypeKey::Simple(sk) => self.get_simple(sk, schema_set),
            TypeKey::Complex(ct_key) => self.get_simple_content(ct_key, schema_set),
        }
    }

    /// The prepared type of `sk` if [`get_simple`](Self::get_simple) was
    /// called for it; for a caller that holds the runtime by `&self`.
    #[inline]
    pub(crate) fn peek_simple(&self, sk: SimpleTypeKey) -> Option<&PreparedSimpleType> {
        self.simple.get(&sk).and_then(|o| o.as_ref())
    }

    /// The summary of `ct_key`, computed at the first call from the summary
    /// of its base type; no attribute lookup table is built.
    #[inline]
    pub(crate) fn get_complex_summary(
        &mut self,
        ct_key: ComplexTypeKey,
        schema_set: &SchemaSet,
    ) -> ComplexAttrSummary {
        if let Some(&summary) = self.complex_summary.get(&ct_key) {
            return summary;
        }
        self.compute_complex_summary(ct_key, schema_set)
    }

    /// Summarizes `ct_key` and every type of its base chain that has no
    /// summary yet. The chain is walked by a loop, base type first: it is as
    /// long as the schema's deepest derivation
    /// ([`SchemaSet::max_depth`](crate::schema::SchemaSet), which a host can
    /// turn off).
    fn compute_complex_summary(
        &mut self,
        ct_key: ComplexTypeKey,
        schema_set: &SchemaSet,
    ) -> ComplexAttrSummary {
        // The types without a summary, most derived first, and the summary
        // of the base type above them.
        let mut chain: Vec<ComplexTypeKey> = Vec::new();
        let mut summary = ComplexAttrSummary::default();
        let mut current = ct_key;
        loop {
            if let Some(&known) = self.complex_summary.get(&current) {
                summary = known;
                break;
            }
            if !schema_set.arenas.complex_types.contains_key(current) {
                break;
            }
            chain.push(current);
            if schema_set.past_type_chain(chain.len()) {
                // A chain longer than the number of types: a broken arena.
                // Claim every kind of use, so that the walk decides.
                summary = ComplexAttrSummary::EVERY_USE;
                break;
            }
            match complex_base(current, schema_set) {
                Some(base) => current = base,
                None => break,
            }
        }
        for &key in chain.iter().rev() {
            let ct_data = &schema_set.arenas.complex_types[key];
            let has_own =
                !ct_data.attributes.is_empty() || !ct_data.resolved_attribute_groups.is_empty();
            let extension = matches!(ct_data.derivation_method, Some(DerivationMethod::Extension));
            summary = if !has_own {
                // Every use is the base type's.
                summary
            } else if extension || !summary.any_set() {
                // An extension removes no use of its base, and there is
                // nothing for a restriction to remove: the uses of the base
                // and the type's own.
                summary.or(scan_own_attr_summary(key, schema_set))
            } else {
                // A restriction can prohibit a use of its base, or declare it
                // again without its value constraint: ask the walk itself.
                ComplexAttrSummary::from_full_walk(key, schema_set)
            };
            self.complex_summary.insert(key, summary);
        }
        summary
    }

    /// The attribute lookup table of `ct_key`, built at the first call.
    /// Called only when an element of that type carries an attribute.
    #[inline]
    pub(crate) fn get_complex_attrs(
        &mut self,
        ct_key: ComplexTypeKey,
        schema_set: &SchemaSet,
    ) -> &PreparedAttrTable {
        if !self.complex_attrs.contains_key(&ct_key) {
            self.build_complex_attrs(ct_key, schema_set);
        }
        &self.complex_attrs[&ct_key]
    }

    fn empty_attrs(&mut self) -> Arc<PreparedAttrTable> {
        Arc::clone(
            self.empty_attrs
                .get_or_insert_with(|| Arc::new(PreparedAttrTable::empty())),
        )
    }

    /// Builds the table of `ct_key` and of every type of its base chain that
    /// has none yet, base type first, by a loop (see
    /// [`compute_complex_summary`](Self::compute_complex_summary)). A type
    /// that declares no attribute shares the table of its base type.
    fn build_complex_attrs(&mut self, ct_key: ComplexTypeKey, schema_set: &SchemaSet) {
        // The types without a table, most derived first, and the table of
        // the base type above them.
        let mut chain: Vec<ComplexTypeKey> = Vec::new();
        let mut table: Option<Arc<PreparedAttrTable>> = None;
        let mut current = ct_key;
        loop {
            if let Some(known) = self.complex_attrs.get(&current) {
                table = Some(Arc::clone(known));
                break;
            }
            chain.push(current);
            if schema_set.past_type_chain(chain.len()) {
                break;
            }
            match complex_base(current, schema_set) {
                Some(base) => current = base,
                None => break,
            }
        }
        for &key in chain.iter().rev() {
            let own_entries = build_own_attr_entries(key, schema_set);
            let level = if own_entries.is_empty() {
                match table.take() {
                    Some(base) => base,
                    None => self.empty_attrs(),
                }
            } else {
                Arc::new(PreparedAttrTable {
                    entries: own_entries.into_boxed_slice(),
                    // A table without entries is the shared empty one: a
                    // lookup has nothing to find past this level.
                    parent: table.take().filter(|base| !base.entries.is_empty()),
                })
            };
            self.complex_attrs.insert(key, Arc::clone(&level));
            table = Some(level);
        }
    }
}

// ============================================================================
// TypePlanPool (kept by a validator between its runs)
// ============================================================================

/// How many idle [`PreparedTypeCache`]s a validator keeps: what as many
/// overlapping runs give back.
const MAX_POOLED_TYPE_CACHES: usize = 4;

/// The [`PreparedTypeCache`]s a validator keeps between its runs.
///
/// A run on a small document would otherwise prepare, for a few dozen
/// elements, the same types the run before it prepared. So a run borrows a
/// cache ([`RunTypePlans`]) and gives it back at its end. Runs that overlap
/// each get their own: one of the idle caches, or an empty one.
///
/// A cache holds at most one entry per type of the schema set and one table
/// entry per attribute use, so what is kept is bounded by the schema set; the
/// pool by [`MAX_POOLED_TYPE_CACHES`].
///
/// As with the pool of lazy DFA tables
/// ([`LazyDfaPool`](super::content_fast::LazyDfaPool)), the lock is never
/// contended today, and a cache holds nothing that could not move to another
/// thread.
#[derive(Default)]
pub(crate) struct TypePlanPool {
    idle: Mutex<Vec<PreparedTypeCache>>,
}

impl TypePlanPool {
    fn idle(&self) -> std::sync::MutexGuard<'_, Vec<PreparedTypeCache>> {
        // The guarded code only moves caches in and out.
        self.idle.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// A cache for one run: one an earlier run gave back, or an empty one.
    fn lend(&self) -> PreparedTypeCache {
        self.idle().pop().unwrap_or_default()
    }

    /// Take back the cache of a run that ended.
    fn give_back(&self, cache: PreparedTypeCache) {
        if cache.is_empty() {
            return;
        }
        let mut idle = self.idle();
        if idle.len() < MAX_POOLED_TYPE_CACHES {
            idle.push(cache);
        }
    }
}

/// The [`PreparedTypeCache`] of one run, on loan from the [`TypePlanPool`] of
/// its validator; given back when the run is dropped.
pub(crate) struct RunTypePlans<'a> {
    cache: PreparedTypeCache,
    pool: &'a TypePlanPool,
}

impl<'a> RunTypePlans<'a> {
    pub(crate) fn new(pool: &'a TypePlanPool) -> Self {
        RunTypePlans {
            cache: pool.lend(),
            pool,
        }
    }
}

impl std::ops::Deref for RunTypePlans<'_> {
    type Target = PreparedTypeCache;

    #[inline]
    fn deref(&self) -> &PreparedTypeCache {
        &self.cache
    }
}

impl std::ops::DerefMut for RunTypePlans<'_> {
    #[inline]
    fn deref_mut(&mut self) -> &mut PreparedTypeCache {
        &mut self.cache
    }
}

impl Drop for RunTypePlans<'_> {
    fn drop(&mut self) {
        self.pool.give_back(std::mem::take(&mut self.cache));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::schema::attribute_uses::AttributeLookup;
    use crate::validation::simple::validate_simple_type;
    use crate::validation::SchemaValidator;
    use crate::SchemaSetBuilder;

    fn compile_xsd(xsd: &str, xsd11: bool) -> SchemaSet {
        let b = if xsd11 {
            SchemaSetBuilder::xsd11()
        } else {
            SchemaSetBuilder::new()
        };
        b.add_source(xsd, "test.xsd")
            .unwrap()
            .compile()
            .unwrap()
            .into_schema_set()
    }

    fn complex_type(set: &SchemaSet, name: &str) -> ComplexTypeKey {
        set.arenas
            .complex_types
            .iter()
            .find(|(_, ct)| ct.name.is_some_and(|n| set.name_table.resolve(n) == name))
            .map(|(k, _)| k)
            .unwrap_or_else(|| panic!("no complex type {name}"))
    }

    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    enum ExpectedFast {
        Ok,
        Err,
        Defer,
    }

    #[test]
    fn prepared_simple_lexical_only_matches_full_validation_with_participation() {
        let xsd = r#"
        <xs:schema xmlns:xs="http://www.w3.org/2001/XMLSchema">
          <xs:simpleType name="patStr">
            <xs:restriction base="xs:string">
              <xs:pattern value="[A-Z]{2}[0-9]{3}"/>
              <xs:length value="5"/>
            </xs:restriction>
          </xs:simpleType>
          <xs:simpleType name="normStr">
            <xs:restriction base="xs:normalizedString">
              <xs:minLength value="2"/>
            </xs:restriction>
          </xs:simpleType>
          <xs:simpleType name="tokEnum">
            <xs:restriction base="xs:token">
              <xs:enumeration value="alpha"/>
              <xs:enumeration value="beta"/>
            </xs:restriction>
          </xs:simpleType>
          <xs:simpleType name="smallInt">
            <xs:restriction base="xs:integer">
              <xs:minInclusive value="-10"/>
              <xs:maxInclusive value="100"/>
            </xs:restriction>
          </xs:simpleType>
          <xs:simpleType name="exclInt">
            <xs:restriction base="xs:integer">
              <xs:minExclusive value="0"/>
              <xs:maxExclusive value="10"/>
            </xs:restriction>
          </xs:simpleType>
          <xs:simpleType name="tdInt">
            <xs:restriction base="xs:integer">
              <xs:totalDigits value="3"/>
            </xs:restriction>
          </xs:simpleType>
          <xs:simpleType name="patInt">
            <xs:restriction base="xs:integer">
              <xs:pattern value="[0-9]{4}"/>
            </xs:restriction>
          </xs:simpleType>
          <xs:simpleType name="price">
            <xs:restriction base="xs:decimal">
              <xs:fractionDigits value="2"/>
              <xs:minInclusive value="0"/>
            </xs:restriction>
          </xs:simpleType>
          <xs:simpleType name="patDate">
            <xs:restriction base="xs:date">
              <xs:pattern value="20[0-9]{2}-[0-9]{2}-[0-9]{2}"/>
            </xs:restriction>
          </xs:simpleType>
          <xs:simpleType name="boundedDate">
            <xs:restriction base="xs:date">
              <xs:minInclusive value="2020-01-01"/>
            </xs:restriction>
          </xs:simpleType>
          <xs:element name="s" type="xs:string"/>
          <xs:element name="unorm" type="xs:normalizedString"/>
          <xs:element name="utok" type="xs:token"/>
          <xs:element name="ps" type="patStr"/>
          <xs:element name="ns" type="normStr"/>
          <xs:element name="te" type="tokEnum"/>
          <xs:element name="i" type="xs:integer"/>
          <xs:element name="l" type="xs:long"/>
          <xs:element name="int32" type="xs:int"/>
          <xs:element name="sh" type="xs:short"/>
          <xs:element name="b" type="xs:byte"/>
          <xs:element name="nni" type="xs:nonNegativeInteger"/>
          <xs:element name="pi" type="xs:positiveInteger"/>
          <xs:element name="npi" type="xs:nonPositiveInteger"/>
          <xs:element name="ni" type="xs:negativeInteger"/>
          <xs:element name="ul" type="xs:unsignedLong"/>
          <xs:element name="ui" type="xs:unsignedInt"/>
          <xs:element name="us" type="xs:unsignedShort"/>
          <xs:element name="ub" type="xs:unsignedByte"/>
          <xs:element name="si" type="smallInt"/>
          <xs:element name="ei" type="exclInt"/>
          <xs:element name="tdi" type="tdInt"/>
          <xs:element name="pati" type="patInt"/>
          <xs:element name="d" type="xs:decimal"/>
          <xs:element name="pr" type="price"/>
          <xs:element name="bool" type="xs:boolean"/>
          <xs:element name="dt" type="xs:date"/>
          <xs:element name="pdt" type="patDate"/>
          <xs:element name="bdt" type="boundedDate"/>
        </xs:schema>"#;

        let set = compile_xsd(xsd, false);
        let mut cache = PreparedTypeCache::default();

        // Unrestricted built-in string/normalizedString/token/boolean/date/decimal
        // must have `has_non_whitespace_facets == false` (despite carrying a
        // built-in `whiteSpace` facet).
        for elem in ["s", "unorm", "utok", "bool", "dt", "d"] {
            let nid = set.name_table.get(elem).unwrap();
            let ek = set.lookup_element(None, nid).unwrap();
            let TypeKey::Simple(sk) = set.arenas.elements[ek].resolved_type.unwrap() else {
                panic!("expected simple type for {elem}");
            };
            let prep = cache.get_simple(sk, &set).unwrap();
            assert!(
                !prep.has_non_whitespace_facets,
                "{elem} should have no non-whitespace facets"
            );
        }

        // All 13 integer-hierarchy types (and integer-bounded restrictions)
        // must obtain a direct `PreparedIntegerPlan` (never falling back to Decimal).
        for elem in [
            "i", "l", "int32", "sh", "b", "nni", "pi", "npi", "ni", "ul", "ui", "us", "ub", "si",
            "ei", "tdi", "pati",
        ] {
            let nid = set.name_table.get(elem).unwrap();
            let ek = set.lookup_element(None, nid).unwrap();
            let TypeKey::Simple(sk) = set.arenas.elements[ek].resolved_type.unwrap() else {
                panic!("expected simple type for {elem}");
            };
            let prep = cache.get_simple(sk, &set).unwrap();
            assert!(
                prep.integer_plan.is_some(),
                "{elem} should build a direct PreparedIntegerPlan"
            );
        }

        use ExpectedFast::{Defer, Err, Ok};
        let cases: &[(&str, &[(&str, ExpectedFast)])] = &[
            (
                "s",
                &[("", Ok), ("hello", Ok), ("  spaces  ", Ok), ("a\tb\nc", Ok)],
            ),
            ("unorm", &[("", Ok), ("a\tb\nc", Ok)]),
            ("utok", &[("", Ok), ("  multiple   internal\tspaces  ", Ok)]),
            (
                "ps",
                &[
                    ("AB123", Ok),
                    ("ab123", Err),
                    ("AB12", Err),
                    ("AB1234", Err),
                    ("", Err),
                ],
            ),
            ("ns", &[("a", Err), ("ab", Ok), ("a\tb", Ok), ("   ", Ok)]),
            (
                "te",
                &[("alpha", Ok), ("  beta  ", Ok), ("gamma", Err), ("", Err)],
            ),
            (
                "i",
                &[
                    ("0", Ok),
                    ("42", Ok),
                    ("-999999999999999999", Ok),
                    ("+12345", Ok),
                    (" 7 ", Ok),
                    // 29-digit integer fits i128 (> 28-digit Decimal cap) -> still fast-accepted!
                    ("12345678901234567890123456789", Ok),
                    ("-12345678901234567890123456789", Ok),
                    // 40-digit integer overflows i128 -> defers to BigInt full path
                    ("99999999999999999999999999999999999999999", Defer),
                    ("12.3", Defer),
                    ("1_000", Defer),
                    ("", Defer),
                    ("abc", Defer),
                ],
            ),
            (
                "l",
                &[
                    ("-9223372036854775808", Ok),
                    ("9223372036854775807", Ok),
                    ("9223372036854775808", Defer),
                ],
            ),
            (
                "int32",
                &[
                    ("-2147483648", Ok),
                    ("2147483647", Ok),
                    ("2147483648", Defer),
                ],
            ),
            ("sh", &[("-32768", Ok), ("32767", Ok), ("32768", Defer)]),
            (
                "b",
                &[
                    ("-128", Ok),
                    ("0", Ok),
                    ("127", Ok),
                    ("128", Defer),
                    ("-129", Defer),
                    ("abc", Defer),
                ],
            ),
            (
                "nni",
                &[
                    ("0", Ok),
                    ("12345678901234567890123456789", Ok),
                    ("-1", Defer),
                ],
            ),
            (
                "pi",
                &[("1", Ok), ("999999", Ok), ("0", Defer), ("-1", Defer)],
            ),
            (
                "npi",
                &[
                    ("0", Ok),
                    ("-12345678901234567890123456789", Ok),
                    ("1", Defer),
                ],
            ),
            (
                "ni",
                &[("-1", Ok), ("-999", Ok), ("0", Defer), ("1", Defer)],
            ),
            (
                "ul",
                &[
                    ("0", Ok),
                    ("18446744073709551615", Ok),
                    ("18446744073709551616", Defer),
                    ("-1", Defer),
                ],
            ),
            (
                "ui",
                &[
                    ("0", Ok),
                    ("4294967295", Ok),
                    ("4294967296", Defer),
                    ("-1", Defer),
                ],
            ),
            (
                "us",
                &[("0", Ok), ("65535", Ok), ("65536", Defer), ("-1", Defer)],
            ),
            (
                "ub",
                &[("0", Ok), ("255", Ok), ("256", Defer), ("-1", Defer)],
            ),
            (
                "si",
                &[
                    ("-10", Ok),
                    ("0", Ok),
                    ("100", Ok),
                    ("-11", Defer),
                    ("101", Defer),
                    ("abc", Defer),
                ],
            ),
            ("ei", &[("1", Ok), ("9", Ok), ("0", Defer), ("10", Defer)]),
            (
                "tdi",
                &[
                    ("0", Ok),
                    ("-000", Ok),
                    ("00042", Ok),
                    ("999", Ok),
                    ("1000", Defer),
                    ("-1000", Defer),
                ],
            ),
            (
                "pati",
                &[
                    ("2026", Ok),
                    ("0001", Ok),
                    ("123", Defer),
                    ("12345", Defer),
                    ("-123", Defer),
                ],
            ),
            (
                "d",
                &[
                    ("0", Ok),
                    ("-12.34", Ok),
                    ("+.5", Ok),
                    ("5.", Ok),
                    (" 19.99 ", Ok),
                    ("123456789012345678901234567890.12", Defer),
                    ("1e5", Defer),
                    (".", Defer),
                    ("", Defer),
                    ("abc", Defer),
                ],
            ),
            (
                "pr",
                &[
                    ("0", Ok),
                    ("12.34", Ok),
                    ("12.340", Ok),
                    ("12.345", Defer),
                    ("-0.01", Defer),
                    ("abc", Defer),
                ],
            ),
            (
                "bool",
                &[
                    ("true", Ok),
                    ("false", Ok),
                    ("1", Ok),
                    ("0", Ok),
                    (" true ", Ok),
                    ("TRUE", Defer),
                    ("2", Defer),
                    ("", Defer),
                ],
            ),
            (
                "dt",
                &[
                    ("2026-12-22", Ok),
                    ("2000-02-29", Ok),
                    ("2024-02-29Z", Ok),
                    ("2026-06-15+14:00", Ok),
                    ("2026-06-15-05:30", Ok),
                    ("1900-02-29", Defer),
                    ("2025-02-29", Defer),
                    ("2026-06-15+14:01", Defer),
                    ("0000-01-01", Defer),
                    ("-2026-01-01", Defer),
                    ("2026-13-01", Defer),
                    ("2026-00-01", Defer),
                    ("not-a-date", Defer),
                ],
            ),
            (
                "pdt",
                &[
                    ("2026-12-22", Ok),
                    ("1999-12-31", Defer),
                    ("2026-12-22Z", Defer),
                ],
            ),
            ("bdt", &[("2026-12-22", Defer), ("2019-12-31", Defer)]),
        ];

        for &(elem_name, samples) in cases {
            let name_id = set.name_table.get(elem_name).unwrap();
            let elem_key = set.lookup_element(None, name_id).unwrap();
            let TypeKey::Simple(sk) = set.arenas.elements[elem_key].resolved_type.unwrap() else {
                panic!("expected simple type for {elem_name}");
            };
            let prep = cache.get_simple(sk, &set).unwrap();

            for &(sample, expected) in samples {
                let full = validate_simple_type(sample, TypeKey::Simple(sk), &set);
                let fast = prep.validate_lexical_only(sample);
                let actual = match &fast {
                    Some(std::result::Result::Ok(())) => Ok,
                    Some(std::result::Result::Err(_)) => Err,
                    None => Defer,
                };
                assert_eq!(
                    actual, expected,
                    "unexpected fast-path participation for {elem_name} on {sample:?}: fast={fast:?}"
                );
                if let Some(fast_res) = fast {
                    assert_eq!(
                        fast_res.is_ok(),
                        full.is_ok(),
                        "fast vs full mismatch for {elem_name} on {sample:?}: fast={fast_res:?}, full={full:?}"
                    );
                    if let (std::result::Result::Err(fe), std::result::Result::Err(fulle)) =
                        (fast_res, full)
                    {
                        assert_eq!(
                            fe.constraint, fulle.constraint,
                            "constraint code mismatch for {elem_name} on {sample:?}"
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn prepared_complex_attrs_match_reference_lookup_summary_binary_search_and_sharing() {
        // Include a wide base (> LINEAR_ATTR_THRESHOLD = 16) to exercise the
        // binary-search path, lazy summary separation, and table sharing.
        let mut wide_attrs = String::new();
        for i in 0..24 {
            wide_attrs.push_str(&format!(
                r#"<xs:attribute name="w{i:02}" type="xs:string"/>"#
            ));
        }

        let xsd = format!(
            r#"
        <xs:schema xmlns:xs="http://www.w3.org/2001/XMLSchema">
          <xs:attributeGroup name="g1">
            <xs:attribute name="gAttr" type="xs:string" default="def"/>
            <xs:attribute name="gProhib" type="xs:string" use="prohibited"/>
          </xs:attributeGroup>
          <xs:complexType name="base">
            <xs:attribute name="a" type="xs:string" use="required"/>
            <xs:attribute name="b" type="xs:string" fixed="B"/>
            <xs:attribute name="c" type="xs:string"/>
            <xs:attribute name="gAttr" type="xs:string"/>
            <xs:attribute name="gProhib" type="xs:string"/>
          </xs:complexType>
          <xs:complexType name="restr">
            <xs:complexContent>
              <xs:restriction base="base">
                <xs:attribute name="b" type="xs:string" use="prohibited"/>
                <xs:attribute name="c" type="xs:string" use="prohibited" fixed="C"/>
                <xs:attributeGroup ref="g1"/>
              </xs:restriction>
            </xs:complexContent>
          </xs:complexType>
          <xs:complexType name="restrDropsDefault">
            <xs:complexContent>
              <xs:restriction base="defOnlyBase">
                <xs:attribute name="optDef" type="xs:string" use="prohibited"/>
              </xs:restriction>
            </xs:complexContent>
          </xs:complexType>
          <xs:complexType name="defOnlyBase">
            <xs:attribute name="optDef" type="xs:string" default="x"/>
          </xs:complexType>
          <xs:complexType name="ext">
            <xs:complexContent>
              <xs:extension base="base">
                <xs:attribute name="c" type="xs:string" use="prohibited"/>
                <xs:attribute name="d" type="xs:integer"/>
              </xs:extension>
            </xs:complexContent>
          </xs:complexType>
          <xs:complexType name="wideBase">
            {wide_attrs}
          </xs:complexType>
          <xs:complexType name="wideDerivedEmpty">
            <xs:complexContent>
              <xs:extension base="wideBase"/>
            </xs:complexContent>
          </xs:complexType>
          <xs:complexType name="wideDerivedExtra">
            <xs:complexContent>
              <xs:extension base="wideBase">
                <xs:attribute name="extra" type="xs:integer"/>
              </xs:extension>
            </xs:complexContent>
          </xs:complexType>
          <xs:complexType name="emptyAttrs">
            <xs:attribute name="optOnly" type="xs:string"/>
          </xs:complexType>
        </xs:schema>"#
        );

        let set = compile_xsd(&xsd, false);
        let mut cache = PreparedTypeCache::default();

        // 1. Querying summaries for every type must NOT build any attr tables.
        for (ct_key, _) in set.arenas.complex_types.iter() {
            let summary = cache.get_complex_summary(ct_key, &set);
            let mut ref_req_or_def = false;
            set.for_each_attribute_use(ct_key, |u| {
                if u.use_kind == AttributeUseKind::Required || u.value.is_some() {
                    ref_req_or_def = true;
                }
            });
            assert_eq!(summary.has_required_or_default_attrs, ref_req_or_def);
        }
        assert!(
            cache.complex_attrs.is_empty(),
            "summarizing complex types must not eagerly build attribute lookup tables"
        );

        // 2. Verify lookup parity (including binary-search wideBase & derived types).
        let mut probe_names: Vec<String> = vec![
            "a", "b", "c", "d", "gAttr", "gProhib", "optOnly", "optDef", "extra", "missing",
        ]
        .into_iter()
        .map(String::from)
        .collect();
        for i in 0..24 {
            probe_names.push(format!("w{i:02}"));
        }

        for (ct_key, ct_data) in set.arenas.complex_types.iter() {
            let table = cache.get_complex_attrs(ct_key, &set);
            for pname in &probe_names {
                let Some(nid) = set.name_table.get(pname) else {
                    continue;
                };
                let ref_res = set.find_attribute_in_type(ct_data, nid, None);
                let fast_res = table.lookup(nid, None);
                match (fast_res, ref_res) {
                    (
                        PreparedAttrLookup::Found {
                            attr_key: fk,
                            type_key: ft,
                            fixed_value: ff,
                            inheritable: fi,
                            ..
                        },
                        AttributeLookup::Found(rk, rt, rf, _, ri),
                    ) => {
                        assert_eq!(fk, rk, "attr_key mismatch for {pname}");
                        assert_eq!(ft, rt, "type_key mismatch for {pname}");
                        assert_eq!(ff, rf.as_deref(), "fixed mismatch for {pname}");
                        assert_eq!(fi, ri, "inheritable mismatch for {pname}");
                    }
                    (PreparedAttrLookup::Prohibited, AttributeLookup::Prohibited) => {}
                    (PreparedAttrLookup::NotFound, AttributeLookup::NotFound) => {}
                    (f, r) => panic!(
                        "lookup mismatch for {pname} on {:?}: fast={}, ref={}",
                        ct_data.name,
                        match f {
                            PreparedAttrLookup::Found { .. } => "Found",
                            PreparedAttrLookup::Prohibited => "Prohibited",
                            PreparedAttrLookup::NotFound => "NotFound",
                        },
                        match r {
                            AttributeLookup::Found(..) => "Found",
                            AttributeLookup::Prohibited => "Prohibited",
                            AttributeLookup::NotFound => "NotFound",
                        },
                    ),
                }
            }
        }

        // 3. Sharing: wideDerivedEmpty has wideBase's table itself, and
        // wideDerivedExtra points to it without copying its 24 entries.
        let find_ct = |name: &str| {
            let nid = set.name_table.get(name).unwrap();
            set.arenas
                .complex_types
                .iter()
                .find(|(_, d)| d.name == Some(nid))
                .map(|(k, _)| k)
                .unwrap()
        };
        let wb = find_ct("wideBase");
        let wde = find_ct("wideDerivedEmpty");
        let wdx = find_ct("wideDerivedExtra");
        assert!(Arc::ptr_eq(
            &cache.complex_attrs[&wb],
            &cache.complex_attrs[&wde]
        ));
        assert_eq!(cache.complex_attrs[&wdx].entries.len(), 1);
        assert!(Arc::ptr_eq(
            cache.complex_attrs[&wdx].parent.as_ref().unwrap(),
            &cache.complex_attrs[&wb]
        ));
    }

    #[test]
    fn identity_constraint_field_guard_preserves_attr_and_elem_keys_on_verdict_path() {
        use crate::validation::quick_xml_driver::drive_quick_xml_bytes;
        use crate::validation::{ErrorOnlySink, ValidationFlags};

        let xsd = r#"
        <xs:schema xmlns:xs="http://www.w3.org/2001/XMLSchema">
          <xs:element name="root">
            <xs:complexType>
              <xs:sequence>
                <xs:element name="item" maxOccurs="unbounded">
                  <xs:complexType>
                    <xs:sequence>
                      <xs:element name="code" type="xs:integer"/>
                      <xs:element name="tag" type="xs:integer"/>
                      <xs:element name="label" type="xs:token"/>
                    </xs:sequence>
                    <xs:attribute name="id" type="xs:integer" use="required"/>
                  </xs:complexType>
                </xs:element>
              </xs:sequence>
            </xs:complexType>
            <xs:unique name="uniq_attr_id">
              <xs:selector xpath="item"/>
              <xs:field xpath="@id"/>
            </xs:unique>
            <xs:unique name="uniq_elem_code">
              <xs:selector xpath="item"/>
              <xs:field xpath="code"/>
            </xs:unique>
            <xs:unique name="uniq_self_tag">
              <xs:selector xpath="item/tag"/>
              <xs:field xpath="."/>
            </xs:unique>
          </xs:element>
        </xs:schema>"#;

        let set = compile_xsd(xsd, false);
        let run = |xml: &[u8], flags: ValidationFlags| {
            let validator = SchemaValidator::new(&set, flags);
            let mut errs = Vec::new();
            let mut rt = validator.start_run(ErrorOnlySink { errors: &mut errs });
            drive_quick_xml_bytes(xml, &mut rt, &set).unwrap();
            drop(rt);
            errs
        };

        let valid_xml = br#"<root>
            <item id="1"><code>01</code><tag>10</tag><label>  alpha   one  </label></item>
            <item id="2"><code>2</code><tag>20</tag><label>beta</label></item>
        </root>"#;
        // Value-space duplicate in child element IC field (`01` == `+1` as xs:integer):
        let dup_elem_xml = br#"<root>
            <item id="1"><code>01</code><tag>10</tag><label>alpha</label></item>
            <item id="2"><code>+1</code><tag>20</tag><label>beta</label></item>
        </root>"#;
        // Value-space duplicate in bare `.` element IC field (`10` == `+10`):
        let dup_self_xml = br#"<root>
            <item id="1"><code>1</code><tag>10</tag><label>alpha</label></item>
            <item id="2"><code>2</code><tag>+10</tag><label>beta</label></item>
        </root>"#;
        // Value-space duplicate in attribute IC field (`1` == `01`):
        let dup_attr_xml = br#"<root>
            <item id="1"><code>10</code><tag>1</tag><label>alpha</label></item>
            <item id="01"><code>20</code><tag>2</tag><label>beta</label></item>
        </root>"#;

        for flags in [
            ValidationFlags::default(),
            ValidationFlags::default() - ValidationFlags::BUILD_PSVI_TYPED_VALUES,
        ] {
            let errs = run(valid_xml, flags);
            assert!(errs.is_empty(), "expected valid ({flags:?}), got {errs:?}");

            for (label, xml) in [
                ("dup_elem", dup_elem_xml.as_slice()),
                ("dup_self", dup_self_xml.as_slice()),
                ("dup_attr", dup_attr_xml.as_slice()),
            ] {
                let errs = run(xml, flags);
                assert!(
                    errs.iter()
                        .any(|e| e.constraint.starts_with("cvc-identity-constraint")),
                    "{label} ({flags:?}) expected IC error, got {errs:?}"
                );
            }
        }
    }

    /// `PreparedTypeCache` holds nothing that ties it to a thread, so the
    /// pool is not what keeps a validator on one.
    #[test]
    fn a_prepared_type_cache_can_move_between_threads() {
        fn assert_send<T: Send>() {}
        assert_send::<PreparedTypeCache>();
        assert_send::<TypePlanPool>();
    }

    #[test]
    fn prepared_types_of_a_run_serve_the_next_run() {
        let set = compile_xsd(
            r#"<xs:schema xmlns:xs="http://www.w3.org/2001/XMLSchema">
              <xs:simpleType name="code">
                <xs:restriction base="xs:token"><xs:maxLength value="4"/></xs:restriction>
              </xs:simpleType>
              <xs:complexType name="item">
                <xs:attribute name="id" type="xs:integer" use="required"/>
              </xs:complexType>
            </xs:schema>"#,
            false,
        );
        let code = set
            .arenas
            .simple_types
            .iter()
            .find(|(_, st)| st.name.is_some_and(|n| set.name_table.resolve(n) == "code"))
            .map(|(k, _)| k)
            .unwrap();
        let item = set
            .arenas
            .complex_types
            .iter()
            .find(|(_, ct)| ct.name.is_some_and(|n| set.name_table.resolve(n) == "item"))
            .map(|(k, _)| k)
            .unwrap();
        let id = set.name_table.get("id").unwrap();
        let pool = TypePlanPool::default();

        // An unused cache is not kept.
        drop(RunTypePlans::new(&pool));
        assert!(pool.idle().is_empty());

        let mut first = RunTypePlans::new(&pool);
        assert!(first.peek_simple(code).is_none());
        assert!(first.get_simple(code, &set).is_some());
        assert!(
            first
                .get_complex_summary(item, &set)
                .has_required_or_default_attrs
        );
        assert!(matches!(
            first.get_complex_attrs(item, &set).lookup(id, None),
            PreparedAttrLookup::Found { .. }
        ));
        drop(first);
        assert_eq!(pool.idle().len(), 1);

        // The next run starts with what the first prepared.
        let second = RunTypePlans::new(&pool);
        assert!(pool.idle().is_empty());
        assert!(second.peek_simple(code).is_some());
        assert!(second.complex_summary.contains_key(&item));
        assert!(second.complex_attrs.contains_key(&item));

        // A run that overlaps it gets a cache of its own.
        let mut overlapping = RunTypePlans::new(&pool);
        assert!(overlapping.is_empty());
        overlapping.get_simple(code, &set);
        drop(second);
        drop(overlapping);
        assert_eq!(pool.idle().len(), 2);

        // The pool is bounded.
        let mut runs: Vec<RunTypePlans<'_>> = (0..MAX_POOLED_TYPE_CACHES + 2)
            .map(|_| RunTypePlans::new(&pool))
            .collect();
        for run in &mut runs {
            run.get_simple(code, &set);
        }
        drop(runs);
        assert_eq!(pool.idle().len(), MAX_POOLED_TYPE_CACHES);
    }

    /// What is known of the content of a complex type is kept for the next
    /// run too, also when all that is known is that full validation decides.
    #[test]
    fn prepared_simple_content_of_a_run_serves_the_next_run() {
        let set = compile_xsd(CONTENTS, false);
        for (name, decided) in [("ext", true), ("ownFacet", false)] {
            let ct_key = complex_type(&set, name);
            let pool = TypePlanPool::default();
            let mut first = RunTypePlans::new(&pool);
            assert_eq!(first.get_simple_content(ct_key, &set).is_some(), decided);
            drop(first);
            assert_eq!(pool.idle().len(), 1, "{name}");
            let second = RunTypePlans::new(&pool);
            assert_eq!(second.simple_content[&ct_key].is_some(), decided, "{name}");
        }
    }

    /// Complex types with simple content of every shape, and with other
    /// content.
    const CONTENTS: &str = r#"<xs:schema xmlns:xs="http://www.w3.org/2001/XMLSchema">
      <xs:simpleType name="code">
        <xs:restriction base="xs:token"><xs:maxLength value="4"/></xs:restriction>
      </xs:simpleType>
      <xs:simpleType name="either"><xs:union memberTypes="xs:int xs:token"/></xs:simpleType>

      <xs:complexType name="ext">
        <xs:simpleContent>
          <xs:extension base="xs:token"><xs:attribute name="a" type="xs:string"/></xs:extension>
        </xs:simpleContent>
      </xs:complexType>
      <xs:complexType name="extCode">
        <xs:simpleContent><xs:extension base="code"/></xs:simpleContent>
      </xs:complexType>
      <xs:complexType name="extExt">
        <xs:simpleContent>
          <xs:extension base="ext"><xs:attribute name="b" type="xs:string"/></xs:extension>
        </xs:simpleContent>
      </xs:complexType>
      <xs:complexType name="attrsOnly">
        <xs:simpleContent>
          <xs:restriction base="extExt"><xs:attribute name="a" type="xs:string" use="required"/></xs:restriction>
        </xs:simpleContent>
      </xs:complexType>
      <xs:complexType name="extAttrsOnly">
        <xs:simpleContent><xs:extension base="attrsOnly"/></xs:simpleContent>
      </xs:complexType>

      <xs:complexType name="ownFacet">
        <xs:simpleContent>
          <xs:restriction base="ext"><xs:maxLength value="4"/></xs:restriction>
        </xs:simpleContent>
      </xs:complexType>
      <xs:complexType name="ownWhiteSpace">
        <xs:simpleContent>
          <xs:restriction base="extString"><xs:whiteSpace value="collapse"/></xs:restriction>
        </xs:simpleContent>
      </xs:complexType>
      <xs:complexType name="extString">
        <xs:simpleContent><xs:extension base="xs:string"/></xs:simpleContent>
      </xs:complexType>
      <xs:complexType name="extOwnFacet">
        <xs:simpleContent><xs:extension base="ownFacet"/></xs:simpleContent>
      </xs:complexType>
      <xs:complexType name="attrsOnlyOwnFacet">
        <xs:simpleContent><xs:restriction base="extOwnFacet"/></xs:simpleContent>
      </xs:complexType>

      <xs:complexType name="inline">
        <xs:simpleContent>
          <xs:restriction base="ext">
            <xs:simpleType><xs:restriction base="xs:token"><xs:maxLength value="2"/></xs:restriction></xs:simpleType>
          </xs:restriction>
        </xs:simpleContent>
      </xs:complexType>
      <xs:complexType name="extInline">
        <xs:simpleContent><xs:extension base="inline"/></xs:simpleContent>
      </xs:complexType>
      <xs:complexType name="inlineOwnFacet">
        <xs:simpleContent>
          <xs:restriction base="ext">
            <xs:simpleType><xs:restriction base="xs:token"><xs:maxLength value="3"/></xs:restriction></xs:simpleType>
            <xs:minLength value="1"/>
          </xs:restriction>
        </xs:simpleContent>
      </xs:complexType>
      <xs:complexType name="mixed" mixed="true">
        <xs:sequence><xs:element name="e" type="xs:string" minOccurs="0"/></xs:sequence>
      </xs:complexType>
      <xs:complexType name="ofMixed">
        <xs:simpleContent>
          <xs:restriction base="mixed">
            <xs:simpleType><xs:restriction base="code"/></xs:simpleType>
          </xs:restriction>
        </xs:simpleContent>
      </xs:complexType>

      <xs:complexType name="extDouble">
        <xs:simpleContent><xs:extension base="xs:double"/></xs:simpleContent>
      </xs:complexType>
      <xs:complexType name="extID">
        <xs:simpleContent><xs:extension base="xs:ID"/></xs:simpleContent>
      </xs:complexType>
      <xs:complexType name="extQName">
        <xs:simpleContent><xs:extension base="xs:QName"/></xs:simpleContent>
      </xs:complexType>
      <xs:complexType name="extList">
        <xs:simpleContent><xs:extension base="xs:NMTOKENS"/></xs:simpleContent>
      </xs:complexType>
      <xs:complexType name="extUnion">
        <xs:simpleContent><xs:extension base="either"/></xs:simpleContent>
      </xs:complexType>
      <xs:complexType name="extAny">
        <xs:simpleContent><xs:extension base="xs:anySimpleType"/></xs:simpleContent>
      </xs:complexType>

      <xs:complexType name="empty"><xs:attribute name="a" type="xs:string"/></xs:complexType>
      <xs:complexType name="elements">
        <xs:sequence><xs:element name="e" type="xs:string"/></xs:sequence>
      </xs:complexType>
    </xs:schema>"#;

    /// The record of a complex type's content is a copy of that of the simple
    /// type its {content type} has; there is none where the lexical check of
    /// one simple type does not decide.
    #[test]
    fn the_simple_content_of_a_complex_type_is_prepared_as_its_simple_type() {
        let set = compile_xsd(CONTENTS, false);
        let builtin = |code| set.get_built_in_simple_type_by_code(code).unwrap();
        let named = |name: &str| {
            set.arenas
                .simple_types
                .iter()
                .find(|(_, st)| st.name.is_some_and(|n| set.name_table.resolve(n) == name))
                .map(|(k, _)| k)
                .unwrap()
        };
        let inline = |name: &str| {
            let ct_data = &set.arenas.complex_types[complex_type(&set, name)];
            let Some(TypeKey::Simple(sk)) = ct_data.resolved_simple_content_type else {
                panic!("{name} has a <simpleType>");
            };
            sk
        };
        let token = builtin(XmlTypeCode::Token);

        let mut cache = PreparedTypeCache::default();
        for (name, expected) in [
            ("ext", token),
            ("extCode", named("code")),
            ("extExt", token),
            ("attrsOnly", token),
            ("extAttrsOnly", token),
            ("extString", builtin(XmlTypeCode::String)),
            ("inline", inline("inline")),
            ("extInline", inline("inline")),
            ("ofMixed", inline("ofMixed")),
        ] {
            let ct_key = complex_type(&set, name);
            assert_eq!(
                sole_simple_content_type(ct_key, &set),
                Some(expected),
                "{name}"
            );
            assert!(cache.get_simple_content(ct_key, &set).is_some(), "{name}");
            // What was prepared for the simple type, not prepared again.
            let content = cache.simple_content[&ct_key].as_ref().unwrap();
            let simple = cache.simple[&expected].as_ref().unwrap();
            assert!(Arc::ptr_eq(&content.facets, &simple.facets), "{name}");
            assert!(content.type_code == simple.type_code, "{name}");
            assert!(content.effective_ws == simple.effective_ws, "{name}");
            assert!(
                content.integer_plan.is_some() == simple.integer_plan.is_some(),
                "{name}"
            );
            assert!(content.lexical_fast_eligible, "{name}");
        }

        for name in [
            // Facets of the restriction itself, here or further up.
            "ownFacet",
            "ownWhiteSpace",
            "extOwnFacet",
            "attrsOnlyOwnFacet",
            "inlineOwnFacet",
            // Simple types that the lexical check does not cover.
            "extDouble",
            "extID",
            "extQName",
            "extList",
            "extUnion",
            "extAny",
            // Other content.
            "empty",
            "mixed",
            "elements",
        ] {
            let ct_key = complex_type(&set, name);
            assert!(cache.get_simple_content(ct_key, &set).is_none(), "{name}");
            // Asked again, from the record.
            assert!(cache.simple_content[&ct_key].is_none(), "{name}");
            assert!(cache.get_simple_content(ct_key, &set).is_none(), "{name}");
        }
        let any_type = set.any_type_key();
        assert!(cache.get_simple_content(any_type, &set).is_none());

        // The two kinds of type an element can have, by one call.
        for type_key in [
            TypeKey::Simple(token),
            TypeKey::Complex(complex_type(&set, "ext")),
        ] {
            let prepared = cache.get_text_type(type_key, &set).unwrap();
            assert!(prepared.type_code == Some(XmlTypeCode::Token));
            let facets = Arc::clone(&prepared.facets);
            assert!(Arc::ptr_eq(
                &facets,
                &cache.peek_simple(token).unwrap().facets
            ));
        }
    }

    /// A type with an assertion, its own or one of a type it derives from,
    /// goes through full validation, whether the run evaluates assertions or
    /// not. An assertion on the simple type of the content does too.
    #[cfg(feature = "xsd11")]
    #[test]
    fn simple_content_with_an_assertion_is_not_prepared() {
        let set = compile_xsd(
            r#"<xs:schema xmlns:xs="http://www.w3.org/2001/XMLSchema">
              <xs:simpleType name="even">
                <xs:restriction base="xs:integer"><xs:assertion test="$value mod 2 = 0"/></xs:restriction>
              </xs:simpleType>
              <xs:complexType name="plain">
                <xs:simpleContent><xs:extension base="xs:integer"/></xs:simpleContent>
              </xs:complexType>
              <xs:complexType name="asserted">
                <xs:simpleContent>
                  <xs:extension base="plain"><xs:assert test="$value ge 0"/></xs:extension>
                </xs:simpleContent>
              </xs:complexType>
              <xs:complexType name="extAsserted">
                <xs:simpleContent>
                  <xs:extension base="asserted"><xs:attribute name="a" type="xs:string"/></xs:extension>
                </xs:simpleContent>
              </xs:complexType>
              <xs:complexType name="inlineOfAsserted">
                <xs:simpleContent>
                  <xs:restriction base="extAsserted">
                    <xs:simpleType><xs:restriction base="xs:integer"/></xs:simpleType>
                  </xs:restriction>
                </xs:simpleContent>
              </xs:complexType>
              <xs:complexType name="extEven">
                <xs:simpleContent><xs:extension base="even"/></xs:simpleContent>
              </xs:complexType>
              <xs:complexType name="ownAssertion">
                <xs:simpleContent>
                  <xs:restriction base="plain"><xs:assertion test="$value mod 2 = 0"/></xs:restriction>
                </xs:simpleContent>
              </xs:complexType>
            </xs:schema>"#,
            true,
        );
        let mut cache = PreparedTypeCache::default();
        let plain = complex_type(&set, "plain");
        assert!(cache.get_simple_content(plain, &set).is_some());
        for name in [
            "asserted",
            "extAsserted",
            "inlineOfAsserted",
            "extEven",
            "ownAssertion",
        ] {
            let ct_key = complex_type(&set, name);
            assert!(cache.get_simple_content(ct_key, &set).is_none(), "{name}");
        }
    }

    /// A validator gives the same verdicts and messages in its second run,
    /// which starts with the prepared types of the first, as in its first.
    #[test]
    fn a_second_run_of_a_validator_reports_what_the_first_reported() {
        use crate::validation::quick_xml_driver::drive_quick_xml_bytes;
        use crate::validation::{ErrorOnlySink, ValidationFlags};

        let set = compile_xsd(
            r#"<xs:schema xmlns:xs="http://www.w3.org/2001/XMLSchema">
              <xs:simpleType name="code">
                <xs:restriction base="xs:token"><xs:maxLength value="4"/></xs:restriction>
              </xs:simpleType>
              <xs:complexType name="base">
                <xs:attribute name="id" type="xs:integer" use="required"/>
                <xs:attribute name="kind" type="xs:token" default="plain"/>
              </xs:complexType>
              <xs:complexType name="item">
                <xs:complexContent>
                  <xs:extension base="base">
                    <xs:sequence>
                      <xs:element name="code" type="code"/>
                      <xs:element name="n" type="xs:unsignedByte" minOccurs="0"/>
                    </xs:sequence>
                    <xs:attribute name="note" type="xs:string"/>
                  </xs:extension>
                </xs:complexContent>
              </xs:complexType>
              <xs:element name="root">
                <xs:complexType>
                  <xs:sequence>
                    <xs:element name="item" type="item" maxOccurs="unbounded"/>
                  </xs:sequence>
                </xs:complexType>
              </xs:element>
            </xs:schema>"#,
            false,
        );
        let documents: [&[u8]; 3] = [
            br#"<root><item id="1" note="x"><code> ab </code><n>7</n></item></root>"#,
            br#"<root><item note="x" other="y"><code>abcde</code><n>256</n></item></root>"#,
            br#"<root><item id="x"><code>ab</code><n>-1</n></item><item id="2"><code/></item></root>"#,
        ];
        for flags in [
            ValidationFlags::default(),
            ValidationFlags::default() - ValidationFlags::BUILD_PSVI_TYPED_VALUES,
        ] {
            let shared = SchemaValidator::new(&set, flags);
            let run = |validator: &SchemaValidator<'_>, xml: &[u8]| {
                let mut errs = Vec::new();
                let mut rt = validator.start_run(ErrorOnlySink { errors: &mut errs });
                drive_quick_xml_bytes(xml, &mut rt, &set).unwrap();
                drop(rt);
                errs.iter()
                    .map(|e| format!("{} {}", e.constraint, e.message))
                    .collect::<Vec<_>>()
            };
            for round in 0..2 {
                for (i, xml) in documents.iter().enumerate() {
                    let fresh = run(&SchemaValidator::new(&set, flags), xml);
                    let again = run(&shared, xml);
                    assert_eq!(again, fresh, "document {i}, round {round}, {flags:?}");
                    assert_eq!(fresh.is_empty(), i == 0, "document {i}: {fresh:?}");
                }
            }
        }
    }

    /// A long derivation chain: the summary and the lookup table of the most
    /// derived type are those of the reference walks, level by level.
    #[test]
    fn a_long_base_chain_is_summarized_and_looked_up_as_the_walks_do() {
        const DEPTH: usize = 100;
        let mut xsd = String::from(
            r#"<xs:schema xmlns:xs="http://www.w3.org/2001/XMLSchema">
              <xs:complexType name="t0">
                <xs:attribute name="a0" type="xs:string" use="required"/>
              </xs:complexType>"#,
        );
        for i in 1..=DEPTH {
            // Every third level adds nothing of its own; one level in ten
            // restricts, and prohibits the attribute of the level below it.
            let body = if i % 10 == 0 {
                format!(
                    r#"<xs:restriction base="t{}"><xs:attribute name="a{}" use="prohibited"/></xs:restriction>"#,
                    i - 1,
                    i - 1
                )
            } else if i % 3 == 0 {
                format!(r#"<xs:extension base="t{}"/>"#, i - 1)
            } else {
                format!(
                    r#"<xs:extension base="t{}"><xs:attribute name="a{i}" type="xs:int"/></xs:extension>"#,
                    i - 1
                )
            };
            xsd.push_str(&format!(
                r#"<xs:complexType name="t{i}"><xs:complexContent>{body}</xs:complexContent></xs:complexType>"#
            ));
        }
        xsd.push_str("</xs:schema>");
        let set = compile_xsd(&xsd, false);
        let key_of = |name: &str| {
            set.arenas
                .complex_types
                .iter()
                .find(|(_, ct)| ct.name.is_some_and(|n| set.name_table.resolve(n) == name))
                .map(|(k, _)| k)
                .unwrap()
        };

        // Asked for the most derived type first: the whole chain is prepared
        // in one call.
        let mut cache = PreparedTypeCache::default();
        let top = key_of(&format!("t{DEPTH}"));
        assert!(
            cache
                .get_complex_summary(top, &set)
                .has_required_or_default_attrs
        );
        assert_eq!(cache.complex_summary.len(), DEPTH + 1);
        cache.get_complex_attrs(top, &set);
        assert_eq!(cache.complex_attrs.len(), DEPTH + 1);

        for i in 0..=DEPTH {
            let ct_key = key_of(&format!("t{i}"));
            let ct_data = &set.arenas.complex_types[ct_key];
            assert_eq!(
                cache.get_complex_summary(ct_key, &set),
                ComplexAttrSummary::from_full_walk(ct_key, &set),
                "summary of t{i}"
            );
            for j in 0..=DEPTH {
                let Some(name) = set.name_table.get(&format!("a{j}")) else {
                    continue;
                };
                let prepared = match cache.get_complex_attrs(ct_key, &set).lookup(name, None) {
                    PreparedAttrLookup::Found {
                        attr_key, type_key, ..
                    } => {
                        format!("found {attr_key:?} {type_key:?}")
                    }
                    PreparedAttrLookup::Prohibited => "prohibited".to_string(),
                    PreparedAttrLookup::NotFound => "not found".to_string(),
                };
                let reference = match set.find_attribute_in_type(ct_data, name, None) {
                    AttributeLookup::Found(attr_key, type_key, ..) => {
                        format!("found {attr_key:?} {type_key:?}")
                    }
                    AttributeLookup::Prohibited => "prohibited".to_string(),
                    AttributeLookup::NotFound => "not found".to_string(),
                };
                assert_eq!(prepared, reference, "a{j} in t{i}");
            }
        }
    }

    /// Inside the subtree an assertion buffers, a child whose lexical form
    /// alone was checked is read by the assertion as its type gives it: with
    /// its white space normalized and by its typed value.
    #[cfg(feature = "xsd11")]
    #[test]
    fn an_assertion_reads_children_whose_lexical_form_alone_was_checked() {
        use crate::validation::quick_xml_driver::drive_quick_xml_bytes;
        use crate::validation::{ErrorOnlySink, ValidationFlags};

        let set = compile_xsd(
            r#"<xs:schema xmlns:xs="http://www.w3.org/2001/XMLSchema">
              <xs:element name="order">
                <xs:complexType>
                  <xs:sequence>
                    <xs:element name="label" type="xs:token"/>
                    <xs:element name="qty" type="xs:integer" maxOccurs="unbounded"/>
                    <xs:element name="total" type="xs:decimal"/>
                    <xs:element name="from" type="xs:date"/>
                    <xs:element name="to" type="xs:date"/>
                    <xs:element name="open" type="xs:boolean"/>
                  </xs:sequence>
                  <xs:assert test="label = 'two words'"/>
                  <xs:assert test="sum(qty) = total"/>
                  <xs:assert test="from le to"/>
                  <xs:assert test="open = true()"/>
                </xs:complexType>
              </xs:element>
            </xs:schema>"#,
            true,
        );
        let run = |xml: &[u8], flags: ValidationFlags| {
            let validator = SchemaValidator::new_fragment_buffer(&set, flags);
            let mut errs = Vec::new();
            let mut rt = validator.start_run(ErrorOnlySink { errors: &mut errs });
            drive_quick_xml_bytes(xml, &mut rt, &set).unwrap();
            drop(rt);
            errs.iter()
                .map(|e| format!("{} {}", e.constraint, e.message))
                .collect::<Vec<_>>()
        };
        let valid = br#"<order><label>  two
            words </label><qty> +01 </qty><qty>2</qty><total>3.0</total>
            <from>2026-01-31</from><to>2026-02-01Z</to><open> 1 </open></order>"#;
        let wrong_sum = br#"<order><label>two words</label><qty>1</qty><qty>2</qty>
            <total>4</total><from>2026-01-31</from><to>2026-02-01</to><open>true</open></order>"#;
        let wrong_order = br#"<order><label>two words</label><qty>3</qty><total>3</total>
            <from>2026-03-01</from><to>2026-02-01</to><open>true</open></order>"#;
        for flags in [
            ValidationFlags::default(),
            ValidationFlags::default() - ValidationFlags::BUILD_PSVI_TYPED_VALUES,
        ] {
            let errs = run(valid, flags);
            assert!(errs.is_empty(), "{flags:?}: {errs:?}");
            for (name, xml) in [
                ("sum", wrong_sum.as_slice()),
                ("order", wrong_order.as_slice()),
            ] {
                let errs = run(xml, flags);
                assert_eq!(errs.len(), 1, "{name}, {flags:?}: {errs:?}");
                assert!(errs[0].starts_with("cvc-assertion"), "{name}: {errs:?}");
            }
        }
    }

    /// A generator that repeats (xorshift64*), so that the test below needs
    /// no dependency and fails on the same value every time.
    struct Repeatable(u64);

    impl Repeatable {
        fn next(&mut self) -> u64 {
            self.0 ^= self.0 >> 12;
            self.0 ^= self.0 << 25;
            self.0 ^= self.0 >> 27;
            self.0.wrapping_mul(0x2545_F491_4F6C_DD1D)
        }

        fn below(&mut self, bound: usize) -> usize {
            (self.next() % bound as u64) as usize
        }

        fn pick<'a>(&mut self, items: &[&'a str]) -> &'a str {
            items[self.below(items.len())]
        }

        fn digits(&mut self, counts: &[usize]) -> String {
            let count = counts[self.below(counts.len())];
            (0..count)
                .map(|_| char::from(b'0' + self.below(10) as u8))
                .collect()
        }
    }

    /// A value that some type of the test below accepts, or nearly accepts.
    fn made_up_value(rng: &mut Repeatable) -> String {
        const SIGNS: &[&str] = &["", "", "-", "+"];
        const EDGES: &[&str] = &[
            "0",
            "1",
            "5",
            "9",
            "10",
            "50",
            "99",
            "100",
            "120",
            "121",
            "127",
            "128",
            "199",
            "200",
            "255",
            "256",
            "999",
            "1000",
            "32767",
            "32768",
            "65535",
            "65536",
            "2147483647",
            "2147483648",
            "4294967295",
            "4294967296",
            "9223372036854775807",
            "9223372036854775808",
            "18446744073709551615",
            "18446744073709551616",
            "170141183460469231731687303715884105727",
            "170141183460469231731687303715884105728",
        ];
        const YEARS: &[&str] = &[
            "2026", "2024", "2023", "2020", "2019", "2030", "2031", "1999", "1900", "0001", "0000",
            "9999", "10000", "-0001", "-0010", "-0011", "-2026", "26",
        ];
        const MONTHS: &[&str] = &["01", "02", "02", "06", "12", "13", "00", "1"];
        const DAYS: &[&str] = &["01", "28", "29", "30", "31", "32", "00", "1"];
        const ZONES: &[&str] = &[
            "", "", "", "Z", "+00:00", "-05:00", "+14:00", "-14:00", "+14:01", "+15:00", "+5:00",
            "z", "+0530",
        ];
        const PIECES: &[&str] = &[
            "a", "b", "x", "A", "C", "D", "1", "9", " ", " ", "\t", "\n", "-", ".", "é", "<", "  ",
        ];
        const ODD: &[&str] = &[
            "a b",
            "x",
            "CD",
            "AB 12",
            "1.0",
            "2.50",
            "2.5",
            "02",
            "+3",
            "3",
            "2026-01-01",
            "2026-12-31Z",
            "2026-12-31+00:00",
            "12.34",
            "0.5",
            "1e2",
            "INF",
            "NaN",
            "0x1F",
            "1_000",
            "1,000",
            "１２",
            "١٢",
            "0.00",
            "-0",
            "+0",
            "-0.0",
            "--1",
            "+-1",
            ".",
            "-",
            "+",
            "1.",
            ".5",
            "true",
            "false",
            "1",
            "0",
            "TRUE",
            "yes",
            "01",
            "true false",
            "1 2",
            "2026-02-29",
            "2024-02-29",
            "2000",
            "-0001",
            "-0005",
            "-0011",
        ];
        const AROUND: &[&str] = &["", " ", "  ", "\t", "\n", " \t\n "];

        let value = match rng.below(8) {
            0 => format!(
                "{}{}{}",
                rng.pick(SIGNS),
                rng.pick(&["", "", "0", "000"]),
                rng.digits(&[1, 1, 2, 3, 5, 9, 10, 18, 19, 20, 28, 29, 38, 39, 40, 45]),
            ),
            1 | 2 => format!("{}{}", rng.pick(SIGNS), rng.pick(EDGES)),
            3 => {
                let whole = rng.digits(&[0, 1, 2, 3, 5, 14, 27, 28, 29]);
                let fraction = rng.digits(&[0, 1, 2, 2, 3, 10, 14, 28]);
                let sign = rng.pick(SIGNS);
                match rng.below(5) {
                    0 => format!("{sign}{whole}"),
                    1 => format!("{sign}.{fraction}"),
                    2 => format!("{sign}{whole}."),
                    _ => format!("{sign}{whole}.{fraction}"),
                }
            }
            4 => format!(
                "{}-{}-{}{}",
                rng.pick(YEARS),
                rng.pick(MONTHS),
                rng.pick(DAYS),
                rng.pick(ZONES),
            ),
            5 | 6 => {
                let count = [0, 1, 2, 3, 3, 4, 5, 6, 7, 12][rng.below(10)];
                (0..count).map(|_| rng.pick(PIECES)).collect()
            }
            _ => rng.pick(ODD).to_owned(),
        };
        if rng.below(10) < 3 {
            format!("{}{value}{}", rng.pick(AROUND), rng.pick(AROUND))
        } else {
            value
        }
    }

    /// The lexical check and the prepared full validation against
    /// `validate_simple_type`, which prepares nothing: over types of every
    /// built-in type the check covers, with every kind of facet, and a few
    /// thousand values per schema version, most of them near a boundary.
    /// Each value is also read as the content of a complex type that extends
    /// the simple type, and of one that restricts that type without a facet.
    #[test]
    fn made_up_values_get_what_validation_without_preparation_gives() {
        use crate::validation::simple::validate_atomic_type_prepared;
        use std::fmt::Write;

        const TYPES: &[(&str, &str)] = &[
            ("xs:integer", ""),
            ("xs:long", ""),
            ("xs:int", ""),
            ("xs:short", ""),
            ("xs:byte", ""),
            ("xs:nonNegativeInteger", ""),
            ("xs:positiveInteger", ""),
            ("xs:nonPositiveInteger", ""),
            ("xs:negativeInteger", ""),
            ("xs:unsignedLong", ""),
            ("xs:unsignedInt", ""),
            ("xs:unsignedShort", ""),
            ("xs:unsignedByte", ""),
            (
                "xs:integer",
                r#"<xs:minInclusive value="-5"/><xs:maxInclusive value="120"/>"#,
            ),
            (
                "xs:integer",
                r#"<xs:minExclusive value="0"/><xs:maxExclusive value="1000"/>"#,
            ),
            ("xs:integer", r#"<xs:totalDigits value="3"/>"#),
            ("xs:integer", r#"<xs:pattern value="[0-9]{2,4}"/>"#),
            (
                "xs:integer",
                r#"<xs:enumeration value="1"/><xs:enumeration value="02"/><xs:enumeration value="+3"/>"#,
            ),
            (
                "xs:int",
                r#"<xs:minInclusive value="10"/><xs:totalDigits value="5"/><xs:pattern value="\d+"/>"#,
            ),
            ("xs:unsignedByte", r#"<xs:maxExclusive value="200"/>"#),
            (
                "xs:long",
                r#"<xs:minInclusive value="-9223372036854775808"/><xs:maxInclusive value="9223372036854775807"/>"#,
            ),
            (
                "xs:integer",
                r#"<xs:minInclusive value="-99999999999999999999999999999999999999"/><xs:maxInclusive value="99999999999999999999999999999999999999"/>"#,
            ),
            (
                "xs:integer",
                r#"<xs:minInclusive value="-999999999999999999999999999999999999999999"/>"#,
            ),
            (
                "xs:nonNegativeInteger",
                r#"<xs:whiteSpace value="collapse"/><xs:fractionDigits value="0"/>"#,
            ),
            ("xs:decimal", ""),
            (
                "xs:decimal",
                r#"<xs:totalDigits value="5"/><xs:fractionDigits value="2"/>"#,
            ),
            ("xs:decimal", r#"<xs:fractionDigits value="0"/>"#),
            (
                "xs:decimal",
                r#"<xs:minInclusive value="-1.5"/><xs:maxExclusive value="100.25"/>"#,
            ),
            ("xs:decimal", r#"<xs:pattern value="[0-9]+\.[0-9]{2}"/>"#),
            (
                "xs:decimal",
                r#"<xs:enumeration value="1.0"/><xs:enumeration value="2.50"/>"#,
            ),
            ("xs:decimal", r#"<xs:totalDigits value="28"/>"#),
            (
                "xs:decimal",
                r#"<xs:totalDigits value="30"/><xs:fractionDigits value="10"/>"#,
            ),
            ("xs:boolean", ""),
            ("xs:boolean", r#"<xs:pattern value="true|false"/>"#),
            ("xs:boolean", r#"<xs:pattern value="[01]"/>"#),
            ("xs:date", ""),
            ("xs:date", r#"<xs:pattern value="20\d\d-.*"/>"#),
            (
                "xs:date",
                r#"<xs:minInclusive value="2020-01-01"/><xs:maxInclusive value="2030-12-31"/>"#,
            ),
            (
                "xs:date",
                r#"<xs:enumeration value="2026-01-01"/><xs:enumeration value="2026-12-31Z"/>"#,
            ),
            ("xs:date", r#"<xs:minExclusive value="0001-01-01"/>"#),
            ("xs:string", ""),
            ("xs:string", r#"<xs:maxLength value="5"/>"#),
            (
                "xs:string",
                r#"<xs:minLength value="2"/><xs:pattern value="[a-z ]*"/>"#,
            ),
            ("xs:string", r#"<xs:length value="3"/>"#),
            (
                "xs:string",
                r#"<xs:enumeration value="a b"/><xs:enumeration value="x"/><xs:enumeration value=""/>"#,
            ),
            (
                "xs:string",
                r#"<xs:whiteSpace value="replace"/><xs:maxLength value="4"/>"#,
            ),
            (
                "xs:string",
                r#"<xs:whiteSpace value="collapse"/><xs:enumeration value="a b"/><xs:enumeration value="x"/>"#,
            ),
            ("xs:normalizedString", ""),
            (
                "xs:normalizedString",
                r#"<xs:maxLength value="6"/><xs:pattern value="\S.*|"/>"#,
            ),
            (
                "xs:normalizedString",
                r#"<xs:whiteSpace value="collapse"/><xs:length value="3"/>"#,
            ),
            ("xs:token", ""),
            ("xs:token", r#"<xs:maxLength value="4"/>"#),
            ("xs:token", r#"<xs:pattern value="[A-Z]{2}( [0-9]+)?"/>"#),
            (
                "xs:token",
                r#"<xs:enumeration value="a b"/><xs:enumeration value="CD"/>"#,
            ),
            ("xs:token", r#"<xs:minLength value="1"/>"#),
            // Types the lexical check leaves alone: their full validation is
            // prepared all the same.
            ("xs:language", ""),
            ("xs:NCName", r#"<xs:maxLength value="3"/>"#),
            ("xs:anyURI", ""),
            (
                "xs:double",
                r#"<xs:minInclusive value="-1"/><xs:maxInclusive value="1E3"/>"#,
            ),
            ("xs:float", r#"<xs:enumeration value="1.0"/>"#),
            // XSD 1.0 reads a NaN bound and a year before year 1 in its own
            // way; the prepared type has to say that the adjustment applies.
            ("xs:double", r#"<xs:maxInclusive value="NaN"/>"#),
            (
                "xs:gYear",
                r#"<xs:minInclusive value="-0010"/><xs:maxInclusive value="2030"/>"#,
            ),
            ("xs:date", r#"<xs:minInclusive value="-0010-01-01"/>"#),
            ("xs:hexBinary", r#"<xs:length value="1"/>"#),
        ];

        let mut xsd = String::from(r#"<xs:schema xmlns:xs="http://www.w3.org/2001/XMLSchema">"#);
        for (index, (base, facets)) in TYPES.iter().enumerate() {
            write!(
                xsd,
                r#"<xs:simpleType name="t{index}"><xs:restriction base="{base}">{facets}</xs:restriction></xs:simpleType><xs:element name="e{index}" type="t{index}"/>
                <xs:complexType name="x{index}"><xs:simpleContent><xs:extension base="t{index}"><xs:attribute name="a" type="xs:string"/></xs:extension></xs:simpleContent></xs:complexType>
                <xs:complexType name="r{index}"><xs:simpleContent><xs:restriction base="x{index}"><xs:attribute name="a" type="xs:token"/></xs:restriction></xs:simpleContent></xs:complexType>"#
            )
            .unwrap();
        }
        xsd.push_str("</xs:schema>");

        let versions: &[bool] = if cfg!(feature = "xsd11") {
            &[false, true]
        } else {
            &[false]
        };
        for &xsd11 in versions {
            let set = compile_xsd(&xsd, xsd11);
            let mut cache = PreparedTypeCache::default();
            let mut contents = PreparedTypeCache::default();
            let mut rng = Repeatable(0x9E37_79B9_7F4A_7C15);
            let (mut accepted, mut refused, mut left) = (0_u32, 0_u32, 0_u32);
            for (index, (base, facets)) in TYPES.iter().enumerate() {
                let name = set.name_table.get(&format!("e{index}")).unwrap();
                let element = set.lookup_element(None, name).unwrap();
                let TypeKey::Simple(sk) = set.arenas.elements[element].resolved_type.unwrap()
                else {
                    panic!("e{index} has a simple type");
                };
                let prep = cache.get_simple(sk, &set).unwrap();
                let complex = [
                    complex_type(&set, &format!("x{index}")),
                    complex_type(&set, &format!("r{index}")),
                ];
                for _ in 0..250 {
                    let value = made_up_value(&mut rng);
                    let what = format!("{value:?} as {base} {facets} (xsd11: {xsd11})");
                    let full = validate_simple_type(&value, TypeKey::Simple(sk), &set);
                    match prep.validate_lexical_only(&value) {
                        Some(Ok(())) => {
                            accepted += 1;
                            assert!(full.is_ok(), "accepted by its form alone: {what}: {full:?}");
                        }
                        Some(Err(error)) => {
                            refused += 1;
                            let full = full.as_ref().expect_err(&what);
                            assert_eq!(
                                (error.constraint, &error.message),
                                (full.constraint, &full.message),
                                "{what}"
                            );
                        }
                        None => left += 1,
                    }
                    let prepared =
                        validate_atomic_type_prepared(&value, sk, prep, &set, None, true, None);
                    assert_eq!(format!("{prepared:?}"), format!("{full:?}"), "{what}");

                    let alone = prep.validate_lexical_only(&value);
                    for ct_key in complex {
                        let content = contents
                            .get_simple_content(ct_key, &set)
                            .and_then(|prep| prep.validate_lexical_only(&value));
                        assert_eq!(format!("{content:?}"), format!("{alone:?}"), "{what}");
                        let full = validate_simple_type(&value, TypeKey::Complex(ct_key), &set);
                        match (content, full) {
                            (None, _) | (Some(Ok(())), Ok(_)) => {}
                            (Some(Err(error)), Err(full)) => assert_eq!(
                                (error.constraint, &error.message),
                                (full.constraint, &full.message),
                                "content: {what}"
                            ),
                            (content, full) => {
                                panic!("content: {what}: {content:?} by its form, {full:?} in full")
                            }
                        }
                    }
                }
            }
            // Each of the three answers is exercised.
            assert!(
                accepted > 1_500 && refused > 300 && left > 1_500,
                "accepted {accepted}, refused {refused}, left to full validation {left}"
            );
        }
    }
}
