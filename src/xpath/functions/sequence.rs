//! XPath 2.0 sequence functions.
//!
//! This module implements sequence functions from the XPath 2.0 specification:
//! - fn:index-of
//! - fn:remove
//! - fn:insert-before
//! - fn:subsequence
//! - fn:unordered
//! - fn:deep-equal

use std::borrow::Cow;
use std::collections::HashMap;
use std::hash::{BuildHasherDefault, Hash, Hasher};

use ahash::AHasher;
use num_bigint::BigInt;
use rust_decimal::prelude::ToPrimitive;

use crate::types::value::{TimezoneOffset, XmlAtomicValue, XmlValue};
use crate::types::XmlTypeCode;
use crate::xpath::collation::{ActiveCollation, CollationRef};
use crate::xpath::context::DynamicContext;
use crate::xpath::error::XPathError;
use crate::xpath::general_compare::{self, Class, KeyHash, PairKind};
use crate::xpath::iterator::{VecNodeIterator, XmlItem};
use crate::xpath::tree_comparer::NodeComparer;
use crate::xpath::DomNavigator;

use super::numeric::round_half_toward_positive_infinity_f64;
use super::{
    atomize_sequence, atomize_to_single, atomize_to_single_opt, atomize_to_string_opt, convert,
    materialize, XPathValue,
};

/// The collation of a call: its `$collation` argument if it has one, and
/// otherwise the static context's default collation. The argument is taken off
/// the back of `args`.
///
/// `require` decides when a URI nothing supports becomes FOCH0002. These three
/// functions use the collation only "when string comparison is required"
/// (F&O §15.1.5, §15.1.6, §15.3.1), so a *defaulted* collation is carried into
/// the comparison and raises there — `distinct-values((1, 2, 3))` under an
/// unsupported default collation compares no strings and must not fail. An
/// **explicit** argument is different: the caller named a collation for this
/// call, so an unsupported one is reported at once, which is also what
/// `fn:deep-equal` has always done with it.
fn call_collation<N: DomNavigator>(
    context: &mut DynamicContext<'_, N>,
    args: &mut Vec<XPathValue<N>>,
    has_collation_arg: bool,
    require: bool,
) -> Result<ActiveCollation, XPathError> {
    let explicit = if has_collation_arg {
        atomize_to_string_opt(args.pop().unwrap())?
    } else {
        None
    };
    let active = crate::xpath::collation::resolve_collation_cached(context, explicit.as_deref());
    if require {
        return active.require();
    }
    Ok(active)
}

/// Apply the function conversion rules (XPath 2.0 §3.1.5) for an `xs:integer`
/// parameter and hand back the value as an `i64` position.
fn require_integer(value: XmlValue, function: &str) -> Result<i64, XPathError> {
    let value = convert::expect_atomic_as(value, XmlTypeCode::Integer, function)?;
    value
        .as_integer()
        .and_then(|i| i.to_i64())
        .ok_or_else(|| XPathError::XPTY0004 {
            expected: "xs:integer".to_string(),
            found: format!("{:?}", value.type_code),
        })
}

// ============================================================================
// fn:index-of($seq as xs:anyAtomicType*, $search as xs:anyAtomicType,
//             $collation as xs:string?) as xs:integer*
// ============================================================================

/// Implements fn:index-of - returns positions of matching items in a sequence.
///
/// Returns a sequence of positive integers giving the positions of items in $seq
/// that are equal to $search. F&O §15.1.5 compares them under the rules of the
/// `eq` operator and adds that "Values that cannot be compared, i.e. the eq
/// operator is not defined for their types, are considered to be distinct" — so
/// an incomparable pair is a non-match, never an error. `$search` is *not*
/// converted to the type of the sequence: it is an `xs:anyAtomicType`
/// parameter, and under `eq` an `xs:untypedAtomic` operand is cast to
/// `xs:string` (XPath 2.0 §3.5.1), which is what `values_equal` does. An
/// untyped `2` therefore matches no `xs:integer` and `index-of((1, 2, 3), $u)`
/// is the empty sequence.
///
/// The collation — the `$collation` argument, or the static context's default —
/// decides the string comparisons and nothing else, which is F&O §15.1.5's
/// "the collation is used when string comparison is required".
pub fn index_of<N: DomNavigator>(
    context: &mut DynamicContext<'_, N>,
    mut args: Vec<XPathValue<N>>,
) -> Result<XPathValue<N>, XPathError> {
    if args.len() < 2 || args.len() > 3 {
        return Err(XPathError::wrong_number_of_arguments(
            "index-of",
            2,
            args.len(),
        ));
    }

    let has_collation_arg = args.len() == 3;
    let collation = call_collation(context, &mut args, has_collation_arg, has_collation_arg)?;
    let tz = context.effective_implicit_timezone();

    // Get the sequence (arg 0) and search value (arg 1)
    let seq = args.remove(0);
    let search_arg = args.remove(0);

    // Atomize both
    let seq_values = atomize_sequence(seq)?;
    let search_value = match atomize_to_single_opt(search_arg)? {
        None => return Ok(XPathValue::Empty),
        Some(value) => value,
    };

    // Find matching positions (1-based)
    let mut positions = Vec::new();
    for (idx, item) in seq_values.iter().enumerate() {
        if values_equal(item, &search_value, collation.as_ref(), tz)? {
            positions.push(XmlItem::Atomic(XmlValue::integer(BigInt::from(idx + 1))));
        }
    }

    Ok(XPathValue::from_sequence(positions))
}

/// Compare two atomic values for equality (used by index-of and distinct-values).
///
/// F&O §15.1.5 (`fn:index-of`): "The items in the sequence $seqParam are
/// compared with $srchParam under the rules for the eq operator. Values of
/// type xs:untypedAtomic are compared as if they were of type xs:string.
/// Values that cannot be compared, i.e. the eq operator is not defined for
/// their types, are considered to be distinct." So this is the `eq` operator
/// itself ([`value_eq_collated`](crate::xpath::operators::value_eq_collated)),
/// under `collation`, with a pair `eq` is not defined for — an `xs:integer`
/// against an `xs:string`, say — answering `false` instead of raising. Two
/// string-like values compare by their string values whatever their types:
/// `xs:token('a')`, an `xs:NMTOKEN` list member and an `xs:ID` all equal the
/// `xs:string` `'a'`, as they do under `eq`.
///
/// Numeric pairs keep the exact promotion below (decimal↔integer compared as
/// decimals, float and double promoted), which is `eq`'s as well.
///
/// The only error this can raise is therefore FOCH0002 from an unsupported
/// collation, and only for a pair that actually needed one.
fn values_equal(
    left: &XmlValue,
    right: &XmlValue,
    collation: CollationRef<'_>,
    tz: TimezoneOffset,
) -> Result<bool, XPathError> {
    let left_norm = normalize_for_comparison(left);
    let right_norm = normalize_for_comparison(right);

    // Numeric type promotion: compare numerics as doubles
    if left_norm.type_code.is_numeric() && right_norm.type_code.is_numeric() {
        return Ok(numeric_values_equal(&left_norm, &right_norm));
    }

    eq_or_distinct(&left_norm, &right_norm, collation, tz)
}

/// `left eq right` under `collation`, where a pair the `eq` operator is not
/// defined for is simply unequal (F&O §15.1.5, §15.1.6: "considered to be
/// distinct"). Any other error — FOCH0002 for an unsupported collation — is
/// raised.
fn eq_or_distinct(
    left: &XmlValue,
    right: &XmlValue,
    collation: CollationRef<'_>,
    tz: TimezoneOffset,
) -> Result<bool, XPathError> {
    match crate::xpath::operators::value_eq_collated(left, right, collation, tz) {
        Ok(equal) => Ok(equal),
        Err(XPathError::BinaryOperatorNotDefined { .. }) => Ok(false),
        Err(err) => Err(err),
    }
}

/// Compare two numeric values for equality using XPath 2.0 type promotion.
/// Promotion: decimal→float→double. Uses the least common type.
/// NaN is not equal to NaN for value comparison per XPath spec.
fn numeric_values_equal(left: &XmlValue, right: &XmlValue) -> bool {
    numeric_values_equal_inner(left, right, false)
}

/// Inner implementation for numeric equality comparison.
/// If `nan_equal` is true, NaN == NaN (used by fn:distinct-values).
fn numeric_values_equal_inner(left: &XmlValue, right: &XmlValue, nan_equal: bool) -> bool {
    let lt = left.type_code;
    let rt = right.type_code;
    let is_decimal_or_int =
        |tc: XmlTypeCode| tc.is_numeric() && tc != XmlTypeCode::Float && tc != XmlTypeCode::Double;

    // If either operand is xs:double, promote both to double
    if lt == XmlTypeCode::Double || rt == XmlTypeCode::Double {
        if let (Some(l), Some(r)) = (left.as_double(), right.as_double()) {
            if nan_equal && l.is_nan() && r.is_nan() {
                return true;
            }
            if l.is_nan() || r.is_nan() {
                return false;
            }
            return l == r;
        }
        return false;
    }

    // If either operand is xs:float, promote the other to float
    if lt == XmlTypeCode::Float || rt == XmlTypeCode::Float {
        if let (Some(l), Some(r)) = (float_operand(left), float_operand(right)) {
            if nan_equal && l.is_nan() && r.is_nan() {
                return true;
            }
            if l.is_nan() || r.is_nan() {
                return false;
            }
            return l == r;
        }
        return false;
    }

    // Both are decimal/integer — compare as Decimal (exact), or by exact
    // value when one is beyond what `Decimal` holds (an xs:decimal carried in
    // lexical form, an xs:integer past `Decimal::MAX`).
    if is_decimal_or_int(lt) && is_decimal_or_int(rt) {
        if let (Some(l), Some(r)) = (left.as_decimal(), right.as_decimal()) {
            return l == r;
        }
        return crate::types::exact_decimal::decimal_values_equal(left, right) == Some(true);
    }

    false
}

/// The `f32` a numeric value is compared as when it meets an `xs:float` in
/// [`numeric_values_equal_inner`]: an `xs:float` as it is, an `xs:decimal` or
/// `xs:integer` promoted to its nearest float. An `xs:decimal` carried in
/// lexical form (beyond `rust_decimal`) has no `Decimal`; it promotes to its
/// nearest float exactly the same way. `None` for a value with neither payload,
/// which then equals nothing compared as a float.
fn float_operand(value: &XmlValue) -> Option<f32> {
    match &value.value {
        crate::types::value::XmlValueKind::Atomic(XmlAtomicValue::Float(f)) => Some(*f),
        _ => value.as_decimal().and_then(|d| d.to_f32()).or_else(|| {
            crate::types::exact_decimal::ExactDecimal::from_value(value).map(|d| d.to_f32())
        }),
    }
}

/// Compare two values for equality for fn:distinct-values.
///
/// F&O §15.1.6: "Equality must be defined for the type of the items … The
/// values are compared using the eq operator" with "xs:untypedAtomic …
/// compared as if they were of type xs:string", "Values that cannot be compared,
/// i.e. the eq operator is not defined for their types, are considered to be
/// distinct", and — unlike `eq` — NaN equal to NaN. So this is
/// [`values_equal`] except for the NaN rule.
fn distinct_values_equal(
    left: &XmlValue,
    right: &XmlValue,
    collation: CollationRef<'_>,
    tz: TimezoneOffset,
) -> Result<bool, XPathError> {
    let left_norm = normalize_for_comparison(left);
    let right_norm = normalize_for_comparison(right);

    // Numeric type promotion with NaN == NaN for fn:distinct-values
    if left_norm.type_code.is_numeric() && right_norm.type_code.is_numeric() {
        return Ok(numeric_values_equal_inner(&left_norm, &right_norm, true));
    }

    // Everything else is `eq`: durations compare across their subtypes
    // (`P0M eq PT0S`, `P12M eq P1Y`), dates and times by their timeline value,
    // QNames by expanded name, strings under the collation; a date/time value
    // without a timezone in the implicit timezone (F&O §15.1.8 compares "using
    // the eq operator").
    eq_or_distinct(&left_norm, &right_norm, collation, tz)
}

/// Normalize a value for comparison (UntypedAtomic and AnyUri become string).
fn normalize_for_comparison(value: &XmlValue) -> XmlValue {
    match value.type_code {
        XmlTypeCode::UntypedAtomic | XmlTypeCode::AnyUri => {
            XmlValue::string(value.to_string_value())
        }
        _ => value.clone(),
    }
}

// ============================================================================
// fn:reverse($arg as item()*) as item()*
// ============================================================================

/// Implements fn:reverse - reverses the order of items in a sequence.
pub fn reverse<N: DomNavigator>(
    _context: &mut DynamicContext<'_, N>,
    mut args: Vec<XPathValue<N>>,
) -> Result<XPathValue<N>, XPathError> {
    if args.len() != 1 {
        return Err(XPathError::wrong_number_of_arguments(
            "reverse",
            1,
            args.len(),
        ));
    }

    let mut items = materialize(args.remove(0));
    items.reverse();
    Ok(XPathValue::from_sequence(items))
}

// ============================================================================
// fn:zero-or-one($arg as item()*) as item()?
// ============================================================================

/// Implements fn:zero-or-one - returns the argument if it contains zero or one items.
///
/// Raises FORG0003 if the argument contains more than one item.
pub fn zero_or_one<N: DomNavigator>(
    _context: &mut DynamicContext<'_, N>,
    mut args: Vec<XPathValue<N>>,
) -> Result<XPathValue<N>, XPathError> {
    if args.len() != 1 {
        return Err(XPathError::wrong_number_of_arguments(
            "zero-or-one",
            1,
            args.len(),
        ));
    }

    let arg = args.remove(0);
    if arg.len() > 1 {
        return Err(XPathError::FORG0003);
    }
    Ok(arg)
}

// ============================================================================
// fn:one-or-more($arg as item()*) as item()+
// ============================================================================

/// Implements fn:one-or-more - returns the argument if it contains one or more items.
///
/// Raises FORG0004 if the argument is an empty sequence.
pub fn one_or_more<N: DomNavigator>(
    _context: &mut DynamicContext<'_, N>,
    mut args: Vec<XPathValue<N>>,
) -> Result<XPathValue<N>, XPathError> {
    if args.len() != 1 {
        return Err(XPathError::wrong_number_of_arguments(
            "one-or-more",
            1,
            args.len(),
        ));
    }

    let arg = args.remove(0);
    if arg.is_empty() {
        return Err(XPathError::FORG0004);
    }
    Ok(arg)
}

// ============================================================================
// fn:exactly-one($arg as item()*) as item()
// ============================================================================

/// Implements fn:exactly-one - returns the argument if it contains exactly one item.
///
/// Raises FORG0005 if the argument does not contain exactly one item.
pub fn exactly_one<N: DomNavigator>(
    _context: &mut DynamicContext<'_, N>,
    mut args: Vec<XPathValue<N>>,
) -> Result<XPathValue<N>, XPathError> {
    if args.len() != 1 {
        return Err(XPathError::wrong_number_of_arguments(
            "exactly-one",
            1,
            args.len(),
        ));
    }

    let arg = args.remove(0);
    if arg.len() != 1 {
        return Err(XPathError::FORG0005);
    }
    Ok(arg)
}

// ============================================================================
// fn:distinct-values($arg as xs:anyAtomicType*, $collation as xs:string?) as xs:anyAtomicType*
// ============================================================================

/// Implements fn:distinct-values - returns unique values from a sequence.
///
/// Returns the values that appear in the argument with duplicates removed.
/// Uses value equality with numeric type promotion.
///
/// The collation — the `$collation` argument, or the static context's default —
/// decides which strings count as duplicates, and governs nothing else
/// (F&O §15.1.6).
pub fn distinct_values<N: DomNavigator>(
    context: &mut DynamicContext<'_, N>,
    mut args: Vec<XPathValue<N>>,
) -> Result<XPathValue<N>, XPathError> {
    if args.is_empty() || args.len() > 2 {
        return Err(XPathError::wrong_number_of_arguments(
            "distinct-values",
            1,
            args.len(),
        ));
    }

    let has_collation_arg = args.len() == 2;
    let collation = call_collation(context, &mut args, has_collation_arg, has_collation_arg)?;
    let tz = context.effective_implicit_timezone();
    let seq = args.remove(0);

    // Atomize the sequence
    let values = atomize_sequence(seq)?;

    if values.is_empty() {
        return Ok(XPathValue::Empty);
    }

    let distinct = if values.len() >= DISTINCT_INDEX_FROM {
        match distinct_by_index(&values, collation.as_ref(), tz) {
            Some(keep) => values
                .into_iter()
                .zip(keep)
                .filter_map(|(value, kept)| kept.then_some(value))
                .collect(),
            None => distinct_pairwise(values, collation.as_ref(), tz)?,
        }
    } else {
        distinct_pairwise(values, collation.as_ref(), tz)?
    };

    // Convert back to XPathValue
    let items: Vec<XmlItem<N>> = distinct.into_iter().map(XmlItem::Atomic).collect();

    Ok(XPathValue::from_sequence(items))
}

/// From this many values on, `fn:distinct-values` looks a value's duplicates
/// up in a hash index ([`distinct_by_index`]) instead of comparing it with
/// every value kept before it. A shorter sequence is compared pairwise, which
/// costs less there than building the index.
const DISTINCT_INDEX_FROM: usize = 9;

/// The definition of `fn:distinct-values`: each value is compared with every
/// value kept before it, by [`distinct_values_equal`] (which treats NaN as
/// equal to NaN, unlike value comparison), and kept when none is equal to it.
fn distinct_pairwise(
    values: Vec<XmlValue>,
    collation: CollationRef<'_>,
    tz: TimezoneOffset,
) -> Result<Vec<XmlValue>, XPathError> {
    let mut distinct: Vec<XmlValue> = Vec::new();
    for value in values {
        let mut is_duplicate = false;
        for existing in &distinct {
            if distinct_values_equal(existing, &value, collation, tz)? {
                is_duplicate = true;
                break;
            }
        }
        if !is_duplicate {
            distinct.push(value);
        }
    }
    Ok(distinct)
}

/// Which of `values` [`distinct_pairwise`] keeps, found through a hash index in
/// linear time; `None` when the index does not model the sequence, and the
/// caller must run [`distinct_pairwise`].
///
/// # Why the answer is the same
///
/// [`distinct_pairwise`] keeps a value when no value kept before it is equal to
/// it under [`distinct_values_equal`]. Here every value gets keys such that
/// `distinct_values_equal(k, v)` implies that `k` and `v` share a key, and a
/// value is compared — by [`distinct_values_equal`] itself, with the kept value
/// on the left as there — only with the kept values that share a key with it.
/// So the same values are kept; a key collision costs one more comparison and
/// nothing else. The relation need not be transitive, and for numerics it is
/// not (a pair is compared at the higher of its two types): nothing here
/// assumes it is.
///
/// The keys of a non-numeric value are those of the general comparison
/// ([`general_compare::key_hash`]), whose obligation is the same one under the
/// same `eq`: after [`normalize_for_comparison`] (`xs:untypedAtomic` and
/// `xs:anyURI` become `xs:string`) a pair this function compares is a pair
/// that `eq` compares directly. Values of two classes never share a key, and
/// `eq` answers such a pair with the "not defined" error that
/// [`eq_or_distinct`] reads as distinct. A numeric value is keyed by the
/// operand [`numeric_values_equal_inner`] compares it as: see
/// [`numeric_key`].
///
/// # Why the errors are the same
///
/// [`distinct_pairwise`] can raise only where `eq` raises something other than
/// "not defined" for a pair: two strings under a collation nothing supports,
/// or a date/time value whose payload is not of its type. For each of those
/// the key cannot be computed ([`KeyHash::Failed`]), and the whole sequence
/// goes back to [`distinct_pairwise`], which raises what it always raised. So
/// does a value the general comparison does not classify (a union-typed value,
/// say). Every other pair answers true or false, so comparing fewer of them
/// changes nothing but the time.
fn distinct_by_index(
    values: &[XmlValue],
    collation: CollationRef<'_>,
    tz: TimezoneOffset,
) -> Option<Vec<bool>> {
    let classes = general_compare::classify_all(values)?;
    let mut index = KeyChains::with_capacity(values.len());
    let mut keep = Vec::with_capacity(values.len());
    // The kept numeric values, and the numeric ranks whose keys are indexed.
    // A rank is indexed from its first value on: before that no value is
    // compared at it.
    let mut kept_numerics: Vec<usize> = Vec::new();
    let mut indexed = [false; 3];
    let mut keys: Vec<IndexKey> = Vec::with_capacity(3);

    for (position, value) in values.iter().enumerate() {
        keys.clear();
        let numeric = value.type_code.is_numeric();
        if numeric {
            // A pair is compared at the higher rank of its two values, so this
            // value meets a kept value of a lower or equal rank at its own
            // rank, and one of a higher rank at that one.
            let rank = numeric_rank(value.type_code);
            if !indexed[rank] {
                indexed[rank] = true;
                for &kept in &kept_numerics {
                    if numeric_rank(values[kept].type_code) < rank {
                        if let Some(key) = numeric_key(&values[kept], rank) {
                            index.insert(key, kept);
                        }
                    }
                }
            }
            for (at, &is_indexed) in indexed.iter().enumerate().skip(rank) {
                if is_indexed {
                    keys.extend(numeric_key(value, at));
                }
            }
        } else {
            keys.push(other_key(value, classes[position], collation, tz)?);
        }

        let mut duplicate = false;
        'lookup: for key in &keys {
            for candidate in index.candidates(key) {
                // `distinct_values_equal` raises nothing for a pair whose keys
                // were computed; should it, the pairwise loop decides.
                if distinct_values_equal(&values[candidate], value, collation, tz).ok()? {
                    duplicate = true;
                    break 'lookup;
                }
            }
        }
        if !duplicate {
            for &key in &keys {
                index.insert(key, position);
            }
            if numeric {
                kept_numerics.push(position);
            }
        }
        keep.push(!duplicate);
    }
    Some(keep)
}

/// The three types [`numeric_values_equal_inner`] compares a numeric pair at,
/// in promotion order: a pair is compared at the higher rank of its two
/// values. `xs:decimal` and the `xs:integer` types are compared by exact
/// value.
const RANK_EXACT: usize = 0;
const RANK_FLOAT: usize = 1;
const RANK_DOUBLE: usize = 2;

/// The rank of a numeric value, from its type code, as
/// [`numeric_values_equal_inner`] takes it.
fn numeric_rank(code: XmlTypeCode) -> usize {
    match code {
        XmlTypeCode::Double => RANK_DOUBLE,
        XmlTypeCode::Float => RANK_FLOAT,
        _ => RANK_EXACT,
    }
}

/// The key of a numeric value compared at `rank`: the operand
/// [`numeric_values_equal_inner`] compares it as there — its exact value, its
/// [`float_operand`], or its `as_double` — with every NaN on one key (NaN
/// equals NaN in `fn:distinct-values`) and `-0` on the key of `0`. Two values
/// that comparison finds equal at `rank` therefore share the key. `None` when
/// the comparison has no operand for the value at `rank`, in which case it
/// finds the value equal to nothing there.
///
/// The exact value is an [`ExactDecimal`], which is normalized: it equals
/// another exactly when the values are equal, which is what both the `Decimal`
/// comparison and [`decimal_values_equal`] decide.
///
/// [`ExactDecimal`]: crate::types::exact_decimal::ExactDecimal
/// [`decimal_values_equal`]: crate::types::exact_decimal::decimal_values_equal
fn numeric_key(value: &XmlValue, rank: usize) -> Option<IndexKey> {
    match rank {
        RANK_EXACT => crate::types::exact_decimal::ExactDecimal::from_value(value).map(|exact| {
            let mut hasher = AHasher::default();
            exact.hash(&mut hasher);
            IndexKey::Exact(hasher.finish())
        }),
        RANK_FLOAT => float_operand(value).map(|f| {
            IndexKey::Float(if f.is_nan() {
                f32::NAN.to_bits()
            } else if f == 0.0 {
                0
            } else {
                f.to_bits()
            })
        }),
        _ => value.as_double().map(|d| {
            IndexKey::Double(if d.is_nan() {
                f64::NAN.to_bits()
            } else if d == 0.0 {
                0
            } else {
                d.to_bits()
            })
        }),
    }
}

/// The key of a non-numeric value: its class, and the hash of the general
/// comparison's key for it, taken from the value
/// [`distinct_values_equal`] compares (an `xs:untypedAtomic` or `xs:anyURI`
/// value as the `xs:string` it is normalized to). `None` when there is no
/// sound key.
fn other_key(
    value: &XmlValue,
    class: Class,
    collation: CollationRef<'_>,
    tz: TimezoneOffset,
) -> Option<IndexKey> {
    let (compared, class) = match value.type_code {
        XmlTypeCode::UntypedAtomic | XmlTypeCode::AnyUri => {
            (Cow::Owned(normalize_for_comparison(value)), Class::Str)
        }
        _ => (Cow::Borrowed(value), class),
    };
    let PairKind::Comparable(bucket) = general_compare::pair_kind(class, class) else {
        return None;
    };
    match general_compare::key_hash(&compared, class, bucket, collation, tz) {
        KeyHash::Found(hash) => Some(IndexKey::Other(class, hash)),
        KeyHash::Never | KeyHash::Failed => None,
    }
}

/// A key of [`distinct_by_index`]: numeric values per rank, every other value
/// per class. Keys of two variants never meet, nor do two classes.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum IndexKey {
    /// The hash of an exact `xs:decimal` value.
    Exact(u64),
    /// The bits of an `f32`.
    Float(u32),
    /// The bits of an `f64`.
    Double(u64),
    Other(Class, u64),
}

/// A multimap from [`IndexKey`] to value positions: one chain of positions per
/// key, newest first, in one vector.
struct KeyChains {
    /// The newest entry of each key.
    heads: HashMap<IndexKey, usize, BuildHasherDefault<AHasher>>,
    /// A position, and the entry before it with the same key ([`NO_ENTRY`]
    /// for none).
    entries: Vec<(usize, usize)>,
}

const NO_ENTRY: usize = usize::MAX;

impl KeyChains {
    fn with_capacity(capacity: usize) -> Self {
        Self {
            heads: HashMap::with_capacity_and_hasher(capacity, Default::default()),
            entries: Vec::with_capacity(capacity),
        }
    }

    fn insert(&mut self, key: IndexKey, position: usize) {
        let entry = self.entries.len();
        let previous = self.heads.insert(key, entry).unwrap_or(NO_ENTRY);
        self.entries.push((position, previous));
    }

    fn candidates(&self, key: &IndexKey) -> impl Iterator<Item = usize> + '_ {
        let mut at = self.heads.get(key).copied().unwrap_or(NO_ENTRY);
        std::iter::from_fn(move || {
            let (position, previous) = *self.entries.get(at)?;
            at = previous;
            Some(position)
        })
    }
}

// ============================================================================
// fn:remove($target as item()*, $position as xs:integer) as item()*
// ============================================================================

/// Implements fn:remove - removes an item from a sequence at a given position.
///
/// Returns a new sequence with the item at the specified position removed.
/// If $position is less than 1 or greater than the length of $target,
/// the sequence is returned unchanged.
pub fn remove<N: DomNavigator>(
    _context: &mut DynamicContext<'_, N>,
    mut args: Vec<XPathValue<N>>,
) -> Result<XPathValue<N>, XPathError> {
    if args.len() != 2 {
        return Err(XPathError::wrong_number_of_arguments(
            "remove",
            2,
            args.len(),
        ));
    }

    let target = args.remove(0);
    let position_arg = args.remove(0);

    // Get position as integer (function conversion rules, XPath 2.0 §3.1.5)
    let position = require_integer(atomize_to_single(position_arg)?, "remove")?;

    // Materialize target sequence
    let mut items = materialize(target);

    // If position is out of range, return sequence unchanged
    if position < 1 || position as usize > items.len() {
        return Ok(XPathValue::from_sequence(items));
    }

    // Remove item at position (convert 1-based to 0-based)
    items.remove((position - 1) as usize);

    Ok(XPathValue::from_sequence(items))
}

// ============================================================================
// fn:insert-before($target as item()*, $position as xs:integer,
//                  $inserts as item()*) as item()*
// ============================================================================

/// Implements fn:insert-before - inserts items into a sequence.
///
/// Returns a new sequence with $inserts inserted before the item at $position.
/// If $position < 1, inserts at the beginning.
/// If $position > length + 1, inserts at the end.
pub fn insert_before<N: DomNavigator>(
    _context: &mut DynamicContext<'_, N>,
    mut args: Vec<XPathValue<N>>,
) -> Result<XPathValue<N>, XPathError> {
    if args.len() != 3 {
        return Err(XPathError::wrong_number_of_arguments(
            "insert-before",
            3,
            args.len(),
        ));
    }

    let target = args.remove(0);
    let position_arg = args.remove(0);
    let inserts = args.remove(0);

    // Get position as integer (function conversion rules, XPath 2.0 §3.1.5)
    let position = require_integer(atomize_to_single(position_arg)?, "insert-before")?;

    // Materialize both sequences
    let mut target_items = materialize(target);
    let insert_items = materialize(inserts);

    // Adjust position: if < 1, use 1; if > len+1, use len+1
    let len = target_items.len();
    let adjusted_pos = if position < 1 {
        0
    } else if position as usize > len {
        len
    } else {
        (position - 1) as usize
    };

    // Build result: items[0..pos] + inserts + items[pos..]
    let mut result = Vec::with_capacity(target_items.len() + insert_items.len());
    result.extend(target_items.drain(..adjusted_pos));
    result.extend(insert_items);
    result.extend(target_items);

    Ok(XPathValue::from_sequence(result))
}

/// The `xs:double` of an argument declared `as xs:double`: one item, the
/// empty sequence being XPTY0004.
fn required_double<N: DomNavigator>(
    value: XPathValue<N>,
    parameter: &str,
) -> Result<f64, XPathError> {
    match atomize_to_single_opt(value)? {
        Some(atomic) => Ok(crate::xpath::atomize::to_number(&atomic)),
        None => Err(XPathError::XPTY0004 {
            expected: format!("xs:double for {parameter} of fn:subsequence"),
            found: "empty-sequence()".to_string(),
        }),
    }
}

// ============================================================================
// fn:subsequence($sourceSeq as item()*, $startingLoc as xs:double,
//                $length as xs:double?) as item()*
// ============================================================================

/// Implements fn:subsequence - returns a contiguous subsequence.
///
/// Returns items from $sourceSeq starting at position $startingLoc
/// and continuing for $length items (or to the end if $length is omitted).
///
/// F&O §15.1.10 defines the result as the items whose position `p` satisfies
/// `p >= fn:round($startingLoc)` and `p < fn:round($startingLoc) +
/// fn:round($length)`, so both arguments are rounded by `fn:round` — half
/// towards positive infinity, the same helper `fn:round` itself uses. A
/// fractional `$startingLoc` of -1.5 therefore begins at -1, not -2.
///
/// The remaining rules on the arguments, which are `xs:double`:
/// - NaN startingLoc or length -> empty
/// - +Infinity startingLoc -> empty
/// - -Infinity length -> empty
/// - the empty sequence for either -> XPTY0004 (outside XPath 1.0
///   compatibility mode, whose function conversion rules make it NaN)
pub fn subsequence<N: DomNavigator>(
    _context: &mut DynamicContext<'_, N>,
    mut args: Vec<XPathValue<N>>,
) -> Result<XPathValue<N>, XPathError> {
    if args.is_empty() || args.len() > 3 {
        return Err(XPathError::wrong_number_of_arguments(
            "subsequence",
            2,
            args.len(),
        ));
    }

    let source = args.remove(0);
    let starting_loc_arg = args.remove(0);
    let length_arg = if !args.is_empty() {
        Some(args.remove(0))
    } else {
        None
    };

    // F&O §15.1.10: `$startingLoc as xs:double` and `$length as xs:double`
    // take exactly one value — the empty sequence is a type error (XPath 2.0
    // §3.1.5, XPTY0004). In XPath 1.0 compatibility mode the function
    // conversion rules have already applied `fn:number`, so an empty argument
    // arrives here as NaN.
    let starting_loc = required_double(starting_loc_arg, "$startingLoc")?;

    // Get optional length as double
    let length = match length_arg {
        Some(arg) => Some(required_double(arg, "$length")?),
        None => None,
    };

    // Materialize source sequence
    let items = materialize(source);

    // F&O §15.1.10 defines the result as the items whose position `p`
    // satisfies `fn:round($startingLoc) <= p` and
    // `p < fn:round($startingLoc) + fn:round($length)`, with both comparisons
    // evaluated in xs:double arithmetic. Keeping the arithmetic in f64 makes
    // the infinite and NaN arguments fall out of the same two comparisons:
    // `-INF` to `+INF` sums to NaN, and every comparison with NaN is false, so
    // the result is empty.
    let start = round_half_toward_positive_infinity_f64(starting_loc);
    let end_exclusive = length.map(|len| start + round_half_toward_positive_infinity_f64(len));

    if start.is_nan() || end_exclusive.is_some_and(f64::is_nan) {
        return Ok(XPathValue::Empty);
    }

    let count = items.len() as f64;
    // Both bounds are integer-valued (or infinite), so `p < end` is
    // `p <= end - 1` over the integer positions.
    let first_position = start.max(1.0);
    let last_position = match end_exclusive {
        Some(end) => (end - 1.0).min(count),
        None => count,
    };
    if first_position > count || first_position > last_position {
        return Ok(XPathValue::Empty);
    }
    let start_idx = (first_position - 1.0) as usize;
    let end_idx = last_position as usize;

    // Extract subsequence
    let result: Vec<XmlItem<N>> = items
        .into_iter()
        .skip(start_idx)
        .take(end_idx.saturating_sub(start_idx))
        .collect();

    Ok(XPathValue::from_sequence(result))
}

// ============================================================================
// fn:unordered($sourceSeq as item()*) as item()*
// ============================================================================

/// Implements fn:unordered - returns the sequence in implementation-defined order.
///
/// This is an optimization hint; implementations may return items in any order.
/// Our implementation simply returns the input unchanged.
pub fn unordered<N: DomNavigator>(
    _context: &mut DynamicContext<'_, N>,
    mut args: Vec<XPathValue<N>>,
) -> Result<XPathValue<N>, XPathError> {
    if args.len() != 1 {
        return Err(XPathError::wrong_number_of_arguments(
            "unordered",
            1,
            args.len(),
        ));
    }

    // Simply return the input unchanged
    Ok(args.remove(0))
}

// ============================================================================
// fn:deep-equal($parameter1 as item()*, $parameter2 as item()*,
//               $collation as xs:string?) as xs:boolean
// ============================================================================

/// Implements fn:deep-equal - tests whether two sequences are deep-equal.
///
/// Two sequences are deep-equal if they have the same length and each pair
/// of corresponding items are deep-equal.
pub fn deep_equal<N: DomNavigator>(
    context: &mut DynamicContext<'_, N>,
    mut args: Vec<XPathValue<N>>,
) -> Result<XPathValue<N>, XPathError> {
    if args.len() < 2 || args.len() > 3 {
        return Err(XPathError::wrong_number_of_arguments(
            "deep-equal",
            2,
            args.len(),
        ));
    }

    // `fn:deep-equal` always requires its collation, defaulted or not: the
    // comparison engine behind it answers `bool` at every level and has nowhere
    // to carry an error to, so a collation it cannot use must be refused before
    // the walk starts rather than silently become the codepoint one.
    let has_collation_arg = args.len() == 3;
    let collation = call_collation(context, &mut args, has_collation_arg, true)?;
    let tz = context.effective_implicit_timezone();

    let param1 = args.remove(0);
    let param2 = args.remove(0);

    // Materialize both sequences
    let items1 = materialize(param1);
    let items2 = materialize(param2);

    // Create VecNodeIterators for comparison
    let iter1: VecNodeIterator<N> = VecNodeIterator::new(items1);
    let iter2: VecNodeIterator<N> = VecNodeIterator::new(items2);

    // The `fn:deep-equal` content model (F&O §15.3.1), not the stricter
    // comparison the published `TreeComparer` performs: comment and
    // processing-instruction *children* play no part, and an element is
    // compared according to its content — typed value for simple content,
    // child elements only for element-only content, `(*|text())` for mixed.
    // The static context's schema set is what makes the content kind of a
    // complex type readable; with none, every element is `xs:untyped`, hence
    // mixed, which is the unvalidated behaviour.
    //
    // The collation travels with the comparer: F&O §15.3.1 uses it wherever the
    // rule compares two strings — text and comment nodes, processing-instruction
    // contents, typed values of elements and attributes, and free-standing
    // atomic items — "but not when names are compared", so element, attribute
    // and PI *names* stay codepoint comparisons.
    let comparer = NodeComparer::deep_equal_function(
        context.static_context.schema_set,
        collation.as_ref(),
        tz,
    );
    let result = comparer.deep_equal_iter(&iter1, &iter2)?;

    Ok(XPathValue::boolean(result))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::namespace::table::NameTable;
    use crate::xpath::context::XPathContext;
    use crate::xpath::iterator::XmlItem;
    use crate::xpath::RoXmlNavigator;

    fn make_context<'a>() -> DynamicContext<'a, RoXmlNavigator<'a>> {
        let table = Box::leak(Box::new(NameTable::new()));
        let xpath_ctx = Box::leak(Box::new(XPathContext::new(table)));
        DynamicContext::new(xpath_ctx, 0)
    }

    fn integer_seq<N: DomNavigator>(values: &[i64]) -> XPathValue<N> {
        let items: Vec<XmlItem<N>> = values
            .iter()
            .map(|&v| XmlItem::Atomic(XmlValue::integer(BigInt::from(v))))
            .collect();
        XPathValue::from_sequence(items)
    }

    fn extract_integers<N: DomNavigator>(value: XPathValue<N>) -> Vec<i64> {
        match value {
            XPathValue::Empty => vec![],
            XPathValue::Item(item) => {
                if let XmlItem::Atomic(v) = item {
                    vec![v.as_integer().and_then(|i| i.to_i64()).unwrap()]
                } else {
                    vec![]
                }
            }
            XPathValue::Sequence(items) => items
                .into_iter()
                .filter_map(|item| {
                    if let XmlItem::Atomic(v) = item {
                        v.as_integer().and_then(|i| i.to_i64())
                    } else {
                        None
                    }
                })
                .collect(),
        }
    }

    fn extract_bool<N: DomNavigator>(value: XPathValue<N>) -> bool {
        match value {
            XPathValue::Item(XmlItem::Atomic(v)) => v.as_boolean().unwrap_or(false),
            _ => false,
        }
    }

    // ========== index-of tests ==========

    #[test]
    fn test_index_of_multiple_matches() {
        let mut ctx = make_context();
        let seq = integer_seq::<RoXmlNavigator>(&[10, 20, 30, 20]);
        let search = XPathValue::integer(20);
        let args = vec![seq, search];
        let result = index_of(&mut ctx, args).unwrap();
        assert_eq!(extract_integers(result), vec![2, 4]);
    }

    #[test]
    fn test_index_of_no_match() {
        let mut ctx = make_context();
        let seq = integer_seq::<RoXmlNavigator>(&[10, 20, 30]);
        let search = XPathValue::integer(40);
        let args = vec![seq, search];
        let result = index_of(&mut ctx, args).unwrap();
        assert_eq!(extract_integers(result), Vec::<i64>::new());
    }

    #[test]
    fn test_index_of_string_matches() {
        let mut ctx = make_context();
        let items: Vec<XmlItem<RoXmlNavigator>> = vec!["a", "b", "c", "b"]
            .into_iter()
            .map(|s| XmlItem::Atomic(XmlValue::string(s)))
            .collect();
        let seq = XPathValue::from_sequence(items);
        let search = XPathValue::string("b");
        let args = vec![seq, search];
        let result = index_of(&mut ctx, args).unwrap();
        assert_eq!(extract_integers(result), vec![2, 4]);
    }

    #[test]
    fn test_index_of_empty_sequence() {
        let mut ctx = make_context();
        let seq = XPathValue::<RoXmlNavigator>::Empty;
        let search = XPathValue::integer(1);
        let args = vec![seq, search];
        let result = index_of(&mut ctx, args).unwrap();
        assert!(result.is_empty());
    }

    // ========== remove tests ==========

    #[test]
    fn test_remove_middle() {
        let mut ctx = make_context();
        let seq = integer_seq::<RoXmlNavigator>(&[1, 2, 3]);
        let pos = XPathValue::integer(2);
        let args = vec![seq, pos];
        let result = remove(&mut ctx, args).unwrap();
        assert_eq!(extract_integers(result), vec![1, 3]);
    }

    #[test]
    fn test_remove_out_of_range_low() {
        let mut ctx = make_context();
        let seq = integer_seq::<RoXmlNavigator>(&[1, 2, 3]);
        let pos = XPathValue::integer(0);
        let args = vec![seq, pos];
        let result = remove(&mut ctx, args).unwrap();
        assert_eq!(extract_integers(result), vec![1, 2, 3]);
    }

    #[test]
    fn test_remove_out_of_range_high() {
        let mut ctx = make_context();
        let seq = integer_seq::<RoXmlNavigator>(&[1, 2, 3]);
        let pos = XPathValue::integer(10);
        let args = vec![seq, pos];
        let result = remove(&mut ctx, args).unwrap();
        assert_eq!(extract_integers(result), vec![1, 2, 3]);
    }

    // ========== insert-before tests ==========

    #[test]
    fn test_insert_before_middle() {
        let mut ctx = make_context();
        let target = integer_seq::<RoXmlNavigator>(&[1, 3]);
        let pos = XPathValue::integer(2);
        let inserts = XPathValue::integer(2);
        let args = vec![target, pos, inserts];
        let result = insert_before(&mut ctx, args).unwrap();
        assert_eq!(extract_integers(result), vec![1, 2, 3]);
    }

    #[test]
    fn test_insert_before_position_less_than_one() {
        let mut ctx = make_context();
        let target = integer_seq::<RoXmlNavigator>(&[2, 3]);
        let pos = XPathValue::integer(0);
        let inserts = XPathValue::integer(1);
        let args = vec![target, pos, inserts];
        let result = insert_before(&mut ctx, args).unwrap();
        assert_eq!(extract_integers(result), vec![1, 2, 3]);
    }

    #[test]
    fn test_insert_before_position_beyond_end() {
        let mut ctx = make_context();
        let target = integer_seq::<RoXmlNavigator>(&[1, 2]);
        let pos = XPathValue::integer(10);
        let inserts = XPathValue::integer(3);
        let args = vec![target, pos, inserts];
        let result = insert_before(&mut ctx, args).unwrap();
        assert_eq!(extract_integers(result), vec![1, 2, 3]);
    }

    // ========== subsequence tests ==========

    #[test]
    fn test_subsequence_with_length() {
        let mut ctx = make_context();
        let seq = integer_seq::<RoXmlNavigator>(&[1, 2, 3, 4, 5]);
        let start = XPathValue::double(2.0);
        let len = XPathValue::double(3.0);
        let args = vec![seq, start, len];
        let result = subsequence(&mut ctx, args).unwrap();
        assert_eq!(extract_integers(result), vec![2, 3, 4]);
    }

    #[test]
    fn test_subsequence_without_length() {
        let mut ctx = make_context();
        let seq = integer_seq::<RoXmlNavigator>(&[1, 2, 3, 4, 5]);
        let start = XPathValue::double(3.0);
        let args = vec![seq, start];
        let result = subsequence(&mut ctx, args).unwrap();
        assert_eq!(extract_integers(result), vec![3, 4, 5]);
    }

    #[test]
    fn test_subsequence_negative_start() {
        let mut ctx = make_context();
        let seq = integer_seq::<RoXmlNavigator>(&[1, 2, 3]);
        let start = XPathValue::double(-1.0);
        let len = XPathValue::double(4.0);
        let args = vec![seq, start, len];
        let result = subsequence(&mut ctx, args).unwrap();
        // start=-1, len=4: positions where -1 <= pos < 3, i.e., pos 1 and 2
        assert_eq!(extract_integers(result), vec![1, 2]);
    }

    #[test]
    fn test_subsequence_nan_start() {
        let mut ctx = make_context();
        let seq = integer_seq::<RoXmlNavigator>(&[1, 2, 3]);
        let start = XPathValue::double(f64::NAN);
        let len = XPathValue::double(2.0);
        let args = vec![seq, start, len];
        let result = subsequence(&mut ctx, args).unwrap();
        assert!(result.is_empty());
    }

    #[test]
    fn test_subsequence_rounding() {
        let mut ctx = make_context();
        // subsequence((1,2,3,4,5), 1.5, 2.6) should round to start=2, len=3 -> items 2,3,4
        let seq = integer_seq::<RoXmlNavigator>(&[1, 2, 3, 4, 5]);
        let start = XPathValue::double(1.5);
        let len = XPathValue::double(2.6);
        let args = vec![seq, start, len];
        let result = subsequence(&mut ctx, args).unwrap();
        assert_eq!(extract_integers(result), vec![2, 3, 4]);
    }

    /// Evaluate `fn:subsequence` over `(1, 2, 3, 4, 5)`.
    fn subsequence_of_five(start: f64, length: Option<f64>) -> Vec<i64> {
        let mut ctx = make_context();
        let mut args = vec![
            integer_seq::<RoXmlNavigator>(&[1, 2, 3, 4, 5]),
            XPathValue::double(start),
        ];
        if let Some(length) = length {
            args.push(XPathValue::double(length));
        }
        extract_integers(subsequence(&mut ctx, args).expect("numeric arguments"))
    }

    /// A half `$startingLoc` or `$length` rounds towards positive infinity,
    /// because F&O §15.1.10 rounds both through `fn:round`.
    ///
    /// The spec's own arithmetic for `subsequence((1,2,3,4,5), -1.5, 4.5)`:
    /// `fn:round(-1.5)` is -1 and `fn:round(4.5)` is 5, so the result is the
    /// items whose position satisfies `p >= -1` and `p < 4` — items 1, 2 and 3.
    #[test]
    fn test_subsequence_takes_halves_toward_positive_infinity() {
        assert_eq!(subsequence_of_five(-1.5, Some(4.5)), vec![1, 2, 3]);
        // round(2.5) = 3: positions 3 to the end.
        assert_eq!(subsequence_of_five(2.5, None), vec![3, 4, 5]);
        // round(1.5) = 2 and round(2.5) = 3: 2 <= p < 5.
        assert_eq!(subsequence_of_five(1.5, Some(2.5)), vec![2, 3, 4]);
        // round(-2.5) = -2 and round(4.5) = 5: -2 <= p < 3.
        assert_eq!(subsequence_of_five(-2.5, Some(4.5)), vec![1, 2]);
    }

    /// The integral cases are unchanged, and stay exactly on the §15.1.10
    /// arithmetic.
    #[test]
    fn test_subsequence_integral_positions_are_unchanged() {
        assert_eq!(subsequence_of_five(2.0, Some(3.0)), vec![2, 3, 4]);
        assert_eq!(subsequence_of_five(3.0, None), vec![3, 4, 5]);
        assert_eq!(subsequence_of_five(1.0, None), vec![1, 2, 3, 4, 5]);
        assert_eq!(subsequence_of_five(-1.0, Some(4.0)), vec![1, 2]);
        assert_eq!(subsequence_of_five(6.0, None), Vec::<i64>::new());
        assert_eq!(subsequence_of_five(2.0, Some(0.0)), Vec::<i64>::new());
    }

    /// NaN and the infinities behave as they did: `fn:round` returns them
    /// unchanged, so the argument guards still decide the result.
    #[test]
    fn test_subsequence_nan_and_infinite_arguments() {
        assert_eq!(subsequence_of_five(f64::NAN, None), Vec::<i64>::new());
        assert_eq!(subsequence_of_five(f64::NAN, Some(2.0)), Vec::<i64>::new());
        assert_eq!(subsequence_of_five(2.0, Some(f64::NAN)), Vec::<i64>::new());
        assert_eq!(subsequence_of_five(f64::INFINITY, None), Vec::<i64>::new());
        assert_eq!(
            subsequence_of_five(2.0, Some(f64::NEG_INFINITY)),
            Vec::<i64>::new()
        );
        // -Infinity start with a finite length leaves no room for any position.
        assert_eq!(
            subsequence_of_five(f64::NEG_INFINITY, Some(4.0)),
            Vec::<i64>::new()
        );
        // -Infinity start without a length keeps the whole sequence, and an
        // infinite length runs to the end.
        assert_eq!(
            subsequence_of_five(f64::NEG_INFINITY, None),
            vec![1, 2, 3, 4, 5]
        );
        assert_eq!(
            subsequence_of_five(2.0, Some(f64::INFINITY)),
            vec![2, 3, 4, 5]
        );
    }

    // ========== unordered tests ==========

    #[test]
    fn test_unordered_passthrough() {
        let mut ctx = make_context();
        let seq = integer_seq::<RoXmlNavigator>(&[1, 2, 3]);
        let args = vec![seq];
        let result = unordered(&mut ctx, args).unwrap();
        assert_eq!(extract_integers(result), vec![1, 2, 3]);
    }

    // ========== index-of with numeric type promotion tests ==========

    #[test]
    fn test_index_of_integer_matches_double() {
        let mut ctx = make_context();
        // Sequence of integers
        let seq = integer_seq::<RoXmlNavigator>(&[10, 20, 30]);
        // Search for 20.0 (double)
        let search = XPathValue::double(20.0);
        let args = vec![seq, search];
        let result = index_of(&mut ctx, args).unwrap();
        // Should find 20 at position 2
        assert_eq!(extract_integers(result), vec![2]);
    }

    #[test]
    fn test_index_of_double_matches_integer() {
        let mut ctx = make_context();
        // Sequence with a double
        let items: Vec<XmlItem<RoXmlNavigator>> = vec![
            XmlItem::Atomic(XmlValue::double(10.0)),
            XmlItem::Atomic(XmlValue::double(20.0)),
            XmlItem::Atomic(XmlValue::double(30.0)),
        ];
        let seq = XPathValue::from_sequence(items);
        // Search for 20 (integer)
        let search = XPathValue::integer(20);
        let args = vec![seq, search];
        let result = index_of(&mut ctx, args).unwrap();
        // Should find 20.0 at position 2
        assert_eq!(extract_integers(result), vec![2]);
    }

    #[test]
    fn test_index_of_nan_not_equal() {
        let mut ctx = make_context();
        // Sequence with NaN
        let items: Vec<XmlItem<RoXmlNavigator>> = vec![
            XmlItem::Atomic(XmlValue::double(f64::NAN)),
            XmlItem::Atomic(XmlValue::double(1.0)),
        ];
        let seq = XPathValue::from_sequence(items);
        // Search for NaN
        let search = XPathValue::double(f64::NAN);
        let args = vec![seq, search];
        let result = index_of(&mut ctx, args).unwrap();
        // NaN should not match NaN for value comparison
        assert!(result.is_empty());
    }

    // ========== reverse tests ==========

    #[test]
    fn test_reverse_sequence() {
        let mut ctx = make_context();
        let seq = integer_seq::<RoXmlNavigator>(&[1, 2, 3, 4, 5]);
        let args = vec![seq];
        let result = reverse(&mut ctx, args).unwrap();
        assert_eq!(extract_integers(result), vec![5, 4, 3, 2, 1]);
    }

    #[test]
    fn test_reverse_empty() {
        let mut ctx = make_context();
        let seq = XPathValue::<RoXmlNavigator>::Empty;
        let args = vec![seq];
        let result = reverse(&mut ctx, args).unwrap();
        assert!(result.is_empty());
    }

    #[test]
    fn test_reverse_single() {
        let mut ctx = make_context();
        let seq = XPathValue::integer(42);
        let args = vec![seq];
        let result = reverse(&mut ctx, args).unwrap();
        assert_eq!(extract_integers(result), vec![42]);
    }

    // ========== zero-or-one tests ==========

    #[test]
    fn test_zero_or_one_empty() {
        let mut ctx = make_context();
        let seq = XPathValue::<RoXmlNavigator>::Empty;
        let args = vec![seq];
        let result = zero_or_one(&mut ctx, args).unwrap();
        assert!(result.is_empty());
    }

    #[test]
    fn test_zero_or_one_single() {
        let mut ctx = make_context();
        let seq = XPathValue::integer(42);
        let args = vec![seq];
        let result = zero_or_one(&mut ctx, args).unwrap();
        assert_eq!(extract_integers(result), vec![42]);
    }

    #[test]
    fn test_zero_or_one_multiple_fails() {
        let mut ctx = make_context();
        let seq = integer_seq::<RoXmlNavigator>(&[1, 2]);
        let args = vec![seq];
        let result = zero_or_one(&mut ctx, args);
        match result {
            Err(e) => assert_eq!(e.error_code(), Some("FORG0003")),
            Ok(_) => panic!("Expected FORG0003 error"),
        }
    }

    // ========== one-or-more tests ==========

    #[test]
    fn test_one_or_more_single() {
        let mut ctx = make_context();
        let seq = XPathValue::integer(42);
        let args = vec![seq];
        let result = one_or_more(&mut ctx, args).unwrap();
        assert_eq!(extract_integers(result), vec![42]);
    }

    #[test]
    fn test_one_or_more_multiple() {
        let mut ctx = make_context();
        let seq = integer_seq::<RoXmlNavigator>(&[1, 2, 3]);
        let args = vec![seq];
        let result = one_or_more(&mut ctx, args).unwrap();
        assert_eq!(extract_integers(result), vec![1, 2, 3]);
    }

    #[test]
    fn test_one_or_more_empty_fails() {
        let mut ctx = make_context();
        let seq = XPathValue::<RoXmlNavigator>::Empty;
        let args = vec![seq];
        let result = one_or_more(&mut ctx, args);
        match result {
            Err(e) => assert_eq!(e.error_code(), Some("FORG0004")),
            Ok(_) => panic!("Expected FORG0004 error"),
        }
    }

    // ========== exactly-one tests ==========

    #[test]
    fn test_exactly_one_single() {
        let mut ctx = make_context();
        let seq = XPathValue::integer(42);
        let args = vec![seq];
        let result = exactly_one(&mut ctx, args).unwrap();
        assert_eq!(extract_integers(result), vec![42]);
    }

    #[test]
    fn test_exactly_one_empty_fails() {
        let mut ctx = make_context();
        let seq = XPathValue::<RoXmlNavigator>::Empty;
        let args = vec![seq];
        let result = exactly_one(&mut ctx, args);
        match result {
            Err(e) => assert_eq!(e.error_code(), Some("FORG0005")),
            Ok(_) => panic!("Expected FORG0005 error"),
        }
    }

    #[test]
    fn test_exactly_one_multiple_fails() {
        let mut ctx = make_context();
        let seq = integer_seq::<RoXmlNavigator>(&[1, 2]);
        let args = vec![seq];
        let result = exactly_one(&mut ctx, args);
        match result {
            Err(e) => assert_eq!(e.error_code(), Some("FORG0005")),
            Ok(_) => panic!("Expected FORG0005 error"),
        }
    }

    // ========== distinct-values tests ==========

    #[test]
    fn test_distinct_values_integers() {
        let mut ctx = make_context();
        let seq = integer_seq::<RoXmlNavigator>(&[1, 2, 1, 3, 2, 1]);
        let args = vec![seq];
        let result = distinct_values(&mut ctx, args).unwrap();
        assert_eq!(extract_integers(result), vec![1, 2, 3]);
    }

    #[test]
    fn test_distinct_values_empty() {
        let mut ctx = make_context();
        let seq = XPathValue::<RoXmlNavigator>::Empty;
        let args = vec![seq];
        let result = distinct_values(&mut ctx, args).unwrap();
        assert!(result.is_empty());
    }

    #[test]
    fn test_distinct_values_mixed_numeric() {
        let mut ctx = make_context();
        // Mix of integers and doubles that are equal
        let items: Vec<XmlItem<RoXmlNavigator>> = vec![
            XmlItem::Atomic(XmlValue::integer(BigInt::from(1))),
            XmlItem::Atomic(XmlValue::double(2.0)),
            XmlItem::Atomic(XmlValue::integer(BigInt::from(1))), // duplicate of 1
            XmlItem::Atomic(XmlValue::double(2.0)),              // duplicate of 2.0
            XmlItem::Atomic(XmlValue::integer(BigInt::from(3))),
        ];
        let seq = XPathValue::from_sequence(items);
        let args = vec![seq];
        let result = distinct_values(&mut ctx, args).unwrap();
        // Should have 3 distinct values: 1, 2.0, 3
        assert_eq!(result.len(), 3);
    }

    #[test]
    fn test_distinct_values_strings() {
        let mut ctx = make_context();
        let items: Vec<XmlItem<RoXmlNavigator>> = vec!["a", "b", "a", "c", "b"]
            .into_iter()
            .map(|s| XmlItem::Atomic(XmlValue::string(s)))
            .collect();
        let seq = XPathValue::from_sequence(items);
        let args = vec![seq];
        let result = distinct_values(&mut ctx, args).unwrap();
        // Should have 3 distinct values: a, b, c
        assert_eq!(result.len(), 3);
    }

    // ---- fn:distinct-values: the result of the pairwise definition ----
    //
    // F&O §15.1.6: the values are compared with `eq`, `xs:untypedAtomic` as
    // `xs:string`, NaN equal to NaN, values `eq` is not defined for distinct;
    // "the order in which the sequence of values is returned is
    // implementation dependent", and this implementation returns the first
    // occurrence of each value, in the order of the argument. Whatever the
    // evaluation strategy, the result must be the one of comparing each value
    // with every value kept before it.

    use crate::xpath::collation::{resolve_collation_cached, Collation, CollationResolver};
    use std::cmp::Ordering;
    use std::rc::Rc;

    const CASELESS: &str = "http://example.com/collation/ascii-caseless";
    const ORDER_ONLY: &str = "http://example.com/collation/order-only";
    const UNKNOWN: &str = "http://example.com/collation/nobody-knows-this";

    fn lowered(s: &str) -> Vec<u8> {
        s.bytes().map(|b| b.to_ascii_lowercase()).collect()
    }

    /// ASCII case-insensitive, with a sort key.
    struct AsciiCaseless;

    impl Collation for AsciiCaseless {
        fn compare(&self, a: &str, b: &str) -> Ordering {
            lowered(a).cmp(&lowered(b))
        }
        fn sort_key(&self, s: &str) -> Option<Vec<u8>> {
            Some(lowered(s))
        }
    }

    /// The same order without a sort key.
    struct OrderOnly;

    impl Collation for OrderOnly {
        fn compare(&self, a: &str, b: &str) -> Ordering {
            lowered(a).cmp(&lowered(b))
        }
    }

    #[derive(Debug)]
    struct Collations;

    impl CollationResolver for Collations {
        fn resolve(&self, uri: &str) -> Option<Rc<dyn Collation>> {
            match uri {
                CASELESS => Some(Rc::new(AsciiCaseless) as Rc<dyn Collation>),
                ORDER_ONLY => Some(Rc::new(OrderOnly) as Rc<dyn Collation>),
                _ => None,
            }
        }
    }

    /// A static context with `xs` bound, the resolver above and, if given, a
    /// default collation. Leaked, as `make_context` does.
    fn static_context(default_collation: Option<&str>) -> &'static XPathContext<'static> {
        let names: &'static NameTable = Box::leak(Box::new(NameTable::new()));
        let mut namespaces = crate::namespace::context::NamespaceContextSnapshot::default();
        namespaces
            .bindings
            .push((names.add("xs"), names.add(crate::namespace::XS_NAMESPACE)));
        let mut ctx = XPathContext::new(names)
            .with_namespaces(namespaces)
            .with_collation_resolver(Box::leak(Box::new(Collations)));
        if let Some(uri) = default_collation {
            ctx = ctx.with_default_collation(uri);
        }
        Box::leak(Box::new(ctx))
    }

    /// The atomic values of an expression, in order.
    fn atoms(ctx: &XPathContext<'_>, src: &str) -> Result<Vec<XmlValue>, XPathError> {
        let value = crate::xpath::api::XPathExpr::compile(src, ctx)?
            .evaluator(ctx)
            .run::<RoXmlNavigator<'static>>()?;
        Ok(value
            .into_vec()
            .into_iter()
            .map(|item| match item {
                XmlItem::Atomic(v) => v,
                XmlItem::Node(_) => panic!("`{src}` gave a node"),
            })
            .collect())
    }

    /// `Type:value`, enough to tell which occurrence of a value was kept.
    fn describe(values: &[XmlValue]) -> Vec<String> {
        values
            .iter()
            .map(|v| format!("{:?}:{}", v.type_code, v.to_string_value()))
            .collect()
    }

    /// Sequences of values equal across types and of values `eq` does not
    /// compare (numeric types, NaN, zero, values beyond `rust_decimal`,
    /// `xs:untypedAtomic`, dates, times and durations, QNames), each through
    /// the evaluator alone and again with twenty distinct strings after it,
    /// which makes the sequence long enough to be indexed.
    #[test]
    fn distinct_values_keeps_the_first_of_each_eq_class() {
        let pads: Vec<String> = (1..=20).map(|i| format!("String:pad{i}")).collect();
        let check = |ctx: &XPathContext<'_>, case: &str, want: &[&str]| {
            let got = describe(
                &atoms(ctx, &format!("distinct-values({case})"))
                    .unwrap_or_else(|e| panic!("{case}: {e}")),
            );
            assert_eq!(got, want, "distinct-values({case})");
            let padded = format!("({case}, for $i in 1 to 20 return concat('pad', $i))");
            let got = describe(
                &atoms(ctx, &format!("distinct-values({padded})"))
                    .unwrap_or_else(|e| panic!("{padded}: {e}")),
            );
            let mut want_padded: Vec<String> = want.iter().map(|s| s.to_string()).collect();
            want_padded.extend(pads.iter().cloned());
            assert_eq!(got, want_padded, "distinct-values({padded})");
        };
        let codepoint = static_context(None);
        // Equal values of four numeric types: one, the first.
        check(codepoint, "(1, 1.0, 1e0, xs:float(1))", &["Integer:1"]);
        check(codepoint, "(xs:float(1), 1e0, 1.0, 1)", &["Float:1"]);
        // NaN equals NaN here, across float and double.
        check(
            codepoint,
            "(xs:double('NaN'), xs:float('NaN'), xs:double('NaN'), 1)",
            &["Double:NaN", "Integer:1"],
        );
        // Zero and negative zero.
        check(
            codepoint,
            "(0, -0.0e0, xs:float('-0'), 0.0)",
            &["Integer:0"],
        );
        // `eq` is not transitive across float and double: 0.1 as a float
        // equals the decimal 0.1 but not the double 0.1.
        check(
            codepoint,
            "(xs:float(0.1), 0.1, xs:double(0.1))",
            &["Float:0.1", "Double:0.1"],
        );
        check(
            codepoint,
            "(0.1, xs:float(0.1), xs:double(0.1))",
            &["Decimal:0.1"],
        );
        // Beyond `rust_decimal`: exact values, and their double.
        check(
            codepoint,
            "(100000000000000000000000000000, 1e29, \
             100000000000000000000000000001)",
            &[
                "Integer:100000000000000000000000000000",
                "Integer:100000000000000000000000000001",
            ],
        );
        // `xs:untypedAtomic` is compared as a string, never cast to a number.
        check(
            codepoint,
            "(xs:untypedAtomic('1'), 1, '1')",
            &["UntypedAtomic:1", "Integer:1"],
        );
        check(
            codepoint,
            "(1, '1', xs:untypedAtomic('1'), xs:anyURI('1'))",
            &["Integer:1", "String:1"],
        );
        // Dates and times in the implicit timezone (UTC here).
        check(
            codepoint,
            "(xs:dateTime('2000-01-01T12:00:00Z'), xs:dateTime('2000-01-01T13:00:00+01:00'), \
             xs:date('2000-01-01Z'), xs:date('2000-01-01'), xs:date('2000-01-01+01:00'), \
             xs:time('12:00:00+01:00'), xs:time('11:00:00'))",
            &[
                "DateTime:2000-01-01T12:00:00Z",
                "Date:2000-01-01Z",
                "Date:2000-01-01+01:00",
                "Time:12:00:00+01:00",
            ],
        );
        // Durations compare across their subtypes.
        check(
            codepoint,
            "(xs:yearMonthDuration('P12M'), xs:duration('P1Y'), xs:dayTimeDuration('PT0S'), \
             xs:yearMonthDuration('P0M'), xs:duration('P0D'), xs:dayTimeDuration('PT24H'), \
             xs:duration('P1D'))",
            &[
                "YearMonthDuration:P1Y",
                "DayTimeDuration:PT0S",
                "DayTimeDuration:P1D",
            ],
        );
        // Values `eq` is not defined for are distinct; QNames by expanded name.
        check(
            codepoint,
            "(1, 'a', true(), xs:date('2000-01-01Z'), QName('urn:x', 'p:l'), \
             QName('urn:x', 'q:l'), 1, 'a', true(), xs:gYear('2000'), xs:gYear('2000Z'))",
            &[
                "Integer:1",
                "String:a",
                "Boolean:true",
                "Date:2000-01-01Z",
                "QName:p:l",
                "GYear:2000",
            ],
        );
        // The order of first occurrences.
        check(
            codepoint,
            "(3, 1, 2, 1, 3, 4)",
            &["Integer:3", "Integer:1", "Integer:2", "Integer:4"],
        );
        check(codepoint, "('a', 'A', 'a')", &["String:a", "String:A"]);
        // A host collation, as the default or as the argument, with and
        // without a sort key.
        for ctx in [
            static_context(Some(CASELESS)),
            static_context(Some(ORDER_ONLY)),
        ] {
            check(
                ctx,
                "('a', 'A', 'b', 'B', 1)",
                &["String:a", "String:b", "Integer:1"],
            );
        }
        for uri in [CASELESS, ORDER_ONLY] {
            let got = describe(
                &atoms(
                    codepoint,
                    &format!("distinct-values((('a', 'A', 'b'), for $i in 1 to 20 return string($i)), '{uri}')"),
                )
                .unwrap(),
            );
            assert_eq!(got.len(), 22, "explicit {uri}: {got:?}");
            assert_eq!(&got[..2], ["String:a", "String:b"]);
        }
    }

    /// An unsupported collation is an error only where two strings meet.
    #[test]
    fn distinct_values_under_an_unsupported_default_collation() {
        let unknown = static_context(Some(UNKNOWN));
        for src in [
            "distinct-values(('a', 'b'))",
            "distinct-values(('a', (1 to 20), xs:untypedAtomic('b')))",
            "distinct-values(((1 to 20), 'a', 'b'))",
        ] {
            match atoms(unknown, src) {
                Err(err) if err.error_code() == Some("FOCH0002") => {}
                Err(err) => panic!("{src}: expected FOCH0002, got {err}"),
                Ok(values) => panic!("{src}: expected FOCH0002, got {:?}", describe(&values)),
            }
        }
        for (src, count) in [
            ("distinct-values((1, 1, 2))", 2),
            ("distinct-values(((1 to 20), (1 to 20), 'a'))", 21),
            ("distinct-values(('a', (1 to 20), 1e0))", 21),
            // One string meets no other string.
            ("distinct-values(('a', (1 to 20)))", 21),
        ] {
            let values = atoms(unknown, src).unwrap_or_else(|e| panic!("{src}: {e}"));
            assert_eq!(values.len(), count, "{src}");
        }
    }

    /// The values the differential below draws from: every comparison class,
    /// equal values of different types and representations, NaN, zeros,
    /// values beyond `rust_decimal`, strings equal only under the host
    /// collations.
    const POOL: &str = "(1, 1.0, 1.00, 0.1, xs:float(0.1), xs:double(0.1), 1e0, xs:float(1), \
        -0.0e0, 0, xs:float('-0'), xs:double('NaN'), xs:float('NaN'), xs:float('INF'), \
        1e308 * 10, 100000000000000000000000000000, 1e29, \
        2, xs:short(2), 2.0, xs:float(2), xs:unsignedByte(255), 255.000, \
        'a', 'A', '1', 'b', xs:untypedAtomic('1'), xs:untypedAtomic('a'), xs:anyURI('a'), \
        xs:token('b'), xs:NCName('B'), true(), false(), \
        xs:date('2000-01-01Z'), xs:date('2000-01-01'), xs:date('2000-01-01+01:00'), \
        xs:dateTime('2000-01-01T12:00:00Z'), xs:dateTime('2000-01-01T13:00:00+01:00'), \
        xs:time('12:00:00'), xs:time('13:00:00+01:00'), \
        xs:yearMonthDuration('P12M'), xs:duration('P1Y'), xs:dayTimeDuration('PT0S'), \
        xs:yearMonthDuration('P0M'), xs:duration('PT60S'), xs:dayTimeDuration('PT1M'), \
        QName('urn:x', 'p:l'), QName('urn:x', 'q:l'), QName('', 'l'), \
        xs:gYear('2000'), xs:gYear('2000Z'), xs:gMonth('--01'), \
        xs:hexBinary('0A'), xs:hexBinary('0a'), xs:base64Binary('Cg=='))";

    /// The pairwise loop: each value against every value kept before it.
    fn pairwise(
        values: &[XmlValue],
        collation: CollationRef<'_>,
        tz: TimezoneOffset,
    ) -> Result<Vec<XmlValue>, XPathError> {
        let mut kept: Vec<XmlValue> = Vec::new();
        for value in values {
            let mut duplicate = false;
            for existing in &kept {
                if distinct_values_equal(existing, value, collation, tz)? {
                    duplicate = true;
                    break;
                }
            }
            if !duplicate {
                kept.push(value.clone());
            }
        }
        Ok(kept)
    }

    /// Random sequences drawn from [`POOL`] (repeats, every length from 0 to
    /// 60, so below and above any indexing threshold), under the codepoint
    /// collation, a host collation with and one without a sort key, and an
    /// unsupported one: `fn:distinct-values` against the pairwise loop,
    /// errors included.
    #[test]
    fn distinct_values_equals_the_pairwise_loop_on_random_sequences() {
        let mut pool = atoms(static_context(None), POOL).unwrap();
        // `xs:decimal` values beyond `rust_decimal`, which a typed document
        // can give and the XPath cast refuses: carried in lexical form.
        for lexical in [
            "100000000000000000000000000000.0",
            "100000000000000000000000000000",
            "0.10000000000000000000000000000001",
            "0.1000000000000000000000000000000",
        ] {
            pool.push(crate::types::exact_decimal::decimal_typed_value(lexical));
        }
        assert!(pool.len() > 50);
        let mut state = 0x2545_f491_4f6c_dd1d_u64;
        let mut below = |n: usize| {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            (state % n as u64) as usize
        };
        for default_collation in [None, Some(CASELESS), Some(ORDER_ONLY), Some(UNKNOWN)] {
            let static_ctx = static_context(default_collation);
            for round in 0..300 {
                let len = below(61);
                let values: Vec<XmlValue> =
                    (0..len).map(|_| pool[below(pool.len())].clone()).collect();

                let mut ctx = DynamicContext::<RoXmlNavigator<'static>>::new(static_ctx, 0);
                let collation = resolve_collation_cached(&mut ctx, None);
                let tz = ctx.effective_implicit_timezone();
                let want = pairwise(&values, collation.as_ref(), tz);

                let what = format!(
                    "{default_collation:?}, round {round}, {:?}",
                    describe(&values)
                );

                // The index itself, at every length, also below the length
                // from which `fn:distinct-values` uses it. It models every
                // value of the pool under the codepoint collation and under a
                // host collation with a sort key.
                match distinct_by_index(&values, collation.as_ref(), tz) {
                    Some(keep) => {
                        let kept: Vec<XmlValue> = values
                            .iter()
                            .zip(&keep)
                            .filter(|(_, kept)| **kept)
                            .map(|(value, _)| value.clone())
                            .collect();
                        match &want {
                            Ok(want) => {
                                assert_eq!(describe(&kept), describe(want), "{what}: index")
                            }
                            Err(want) => panic!("{what}: indexed, the loop raises {want}"),
                        }
                    }
                    None => assert!(
                        !matches!(default_collation, None | Some(CASELESS)),
                        "{what}: not indexed"
                    ),
                }

                let items = values.iter().cloned().map(XmlItem::Atomic).collect();
                let got = distinct_values(&mut ctx, vec![XPathValue::from_sequence(items)]);
                match (got, want) {
                    (Ok(got), Ok(want)) => {
                        let got: Vec<XmlValue> = got
                            .into_vec()
                            .into_iter()
                            .map(|item| match item {
                                XmlItem::Atomic(v) => v,
                                XmlItem::Node(_) => unreachable!(),
                            })
                            .collect();
                        assert_eq!(describe(&got), describe(&want), "{what}");
                    }
                    (Err(got), Err(want)) => {
                        assert_eq!(got.error_code(), want.error_code(), "{what}");
                        assert_eq!(got.to_string(), want.to_string(), "{what}");
                    }
                    (Ok(_), Err(want)) => panic!("{what}: a result, the loop raises {want}"),
                    (Err(got), Ok(_)) => panic!("{what}: raises {got}, the loop does not"),
                }
            }
        }
    }

    /// Long sequences, which the pairwise loop takes minutes over in a debug
    /// build: integers, strings, and numbers of four types.
    #[test]
    fn distinct_values_over_100000_values() {
        let ctx = static_context(None);
        for (src, count) in [
            ("count(distinct-values((1 to 50000, 1 to 50000)))", 50000),
            (
                "count(distinct-values(for $i in 1 to 100000 return string($i mod 30000)))",
                30000,
            ),
            (
                "count(distinct-values(for $i in 1 to 25000 return \
                 ($i, xs:decimal($i), xs:float($i), xs:double($i))))",
                25000,
            ),
        ] {
            let values = atoms(ctx, src).unwrap_or_else(|e| panic!("{src}: {e}"));
            assert_eq!(describe(&values), [format!("Integer:{count}")], "{src}");
        }
    }

    // ========== deep-equal tests ==========

    #[test]
    fn test_deep_equal_same_integers() {
        let mut ctx = make_context();
        let seq1 = integer_seq::<RoXmlNavigator>(&[1, 2, 3]);
        let seq2 = integer_seq::<RoXmlNavigator>(&[1, 2, 3]);
        let args = vec![seq1, seq2];
        let result = deep_equal(&mut ctx, args).unwrap();
        assert!(extract_bool(result));
    }

    #[test]
    fn test_deep_equal_different_integers() {
        let mut ctx = make_context();
        let seq1 = integer_seq::<RoXmlNavigator>(&[1, 2, 3]);
        let seq2 = integer_seq::<RoXmlNavigator>(&[1, 2, 4]);
        let args = vec![seq1, seq2];
        let result = deep_equal(&mut ctx, args).unwrap();
        assert!(!extract_bool(result));
    }

    #[test]
    fn test_deep_equal_nan() {
        let mut ctx = make_context();
        let seq1: XPathValue<RoXmlNavigator> = XPathValue::double(f64::NAN);
        let seq2: XPathValue<RoXmlNavigator> = XPathValue::double(f64::NAN);
        let args = vec![seq1, seq2];
        let result = deep_equal(&mut ctx, args).unwrap();
        // XPath deep-equal treats NaN as equal to NaN
        assert!(extract_bool(result));
    }

    #[test]
    fn test_deep_equal_empty_sequences() {
        let mut ctx = make_context();
        let seq1 = XPathValue::<RoXmlNavigator>::Empty;
        let seq2 = XPathValue::<RoXmlNavigator>::Empty;
        let args = vec![seq1, seq2];
        let result = deep_equal(&mut ctx, args).unwrap();
        assert!(extract_bool(result));
    }

    #[test]
    fn test_deep_equal_different_lengths() {
        let mut ctx = make_context();
        let seq1 = integer_seq::<RoXmlNavigator>(&[1, 2]);
        let seq2 = integer_seq::<RoXmlNavigator>(&[1, 2, 3]);
        let args = vec![seq1, seq2];
        let result = deep_equal(&mut ctx, args).unwrap();
        assert!(!extract_bool(result));
    }

    /// The document element of `doc`, as a one-item argument sequence.
    fn document_element<'d>(doc: &'d roxmltree::Document<'d>) -> XPathValue<RoXmlNavigator<'d>> {
        let mut nav = RoXmlNavigator::new(doc);
        assert!(nav.move_to_first_child(), "a document element");
        XPathValue::from_sequence(vec![XmlItem::Node(nav)])
    }

    /// F&O §15.3.1 compares an element's `(*|text())`, so comment and
    /// processing-instruction children play no part. Checked through the
    /// function itself, not through the comparer.
    #[test]
    fn deep_equal_ignores_comment_and_pi_children() {
        let plain = roxmltree::Document::parse("<a>x</a>").expect("parse xml");

        for xml in ["<a>x<!--c--></a>", "<a><!--c-->x</a>", "<a>x<?p d?></a>"] {
            let with_noise = roxmltree::Document::parse(xml).expect("parse xml");
            let mut ctx = make_context();
            let args = vec![document_element(&with_noise), document_element(&plain)];
            assert!(
                extract_bool(deep_equal(&mut ctx, args).unwrap()),
                "{xml} should be deep-equal to <a>x</a>",
            );
        }
    }

    /// …but such a child still splits the text around it, and text nodes are
    /// never merged, so `<a>x<!--c-->y</a>` has two text children where
    /// `<a>xy</a>` has one.
    #[test]
    fn deep_equal_does_not_merge_text_split_by_a_comment() {
        let split = roxmltree::Document::parse("<a>x<!--c-->y</a>").expect("parse xml");
        let joined = roxmltree::Document::parse("<a>xy</a>").expect("parse xml");

        let mut ctx = make_context();
        let args = vec![document_element(&split), document_element(&joined)];
        assert!(!extract_bool(deep_equal(&mut ctx, args).unwrap()));
    }

    /// A comment or PI that is itself an item of the compared sequences is
    /// compared — by string value, and for a PI by target as well.
    #[test]
    fn deep_equal_compares_comment_and_pi_items() {
        let doc =
            roxmltree::Document::parse("<a><!--c--><!--d--><?p v?><?q v?></a>").expect("parse xml");

        let child = |index: usize| -> XPathValue<RoXmlNavigator<'_>> {
            let mut nav = RoXmlNavigator::new(&doc);
            assert!(nav.move_to_first_child(), "a document element");
            assert!(nav.move_to_first_child(), "a child node");
            for _ in 0..index {
                assert!(nav.move_to_next_sibling(), "a child node");
            }
            XPathValue::from_sequence(vec![XmlItem::Node(nav)])
        };

        let mut ctx = make_context();
        assert!(extract_bool(
            deep_equal(&mut ctx, vec![child(0), child(0)]).unwrap()
        ));
        assert!(!extract_bool(
            deep_equal(&mut ctx, vec![child(0), child(1)]).unwrap()
        ));
        assert!(extract_bool(
            deep_equal(&mut ctx, vec![child(2), child(2)]).unwrap()
        ));
        assert!(!extract_bool(
            deep_equal(&mut ctx, vec![child(2), child(3)]).unwrap()
        ));
    }
}
