//! Sequence operations for XPath evaluation.
//!
//! This module implements XPath 2.0 sequence operations:
//! - Union (|) - node-only, returns nodes in document order
//! - Intersect - node-only, returns nodes in document order
//! - Except - node-only, returns nodes in document order
//!
//! Note: Union, intersect, and except are NODE-ONLY operations in XPath 2.0.
//! Applying them to atomic values results in XPTY0004.

use std::cmp::Ordering;
use std::collections::HashSet;

use crate::ids::NameId;
use crate::types::value::{XmlAtomicValue, XmlValue, XmlValueKind};
use crate::types::XmlTypeCode;

use super::document_order::{sort_in_document_order, TreeOrder};
use super::error::XPathError;
use super::item_set::{ItemSet, XPathEqualityComparer};
use super::iterator::XmlItem;
use super::timsort::TimSort;
use super::{DomNavigator, XmlNodeOrder};

// ============================================================================
// Node-only sequence operations (union, intersect, except)
// ============================================================================

/// Compute the union of two node sequences.
///
/// Returns all nodes from both sequences, deduplicated by node identity,
/// sorted in document order.
///
/// # XPath Semantics
///
/// The union operator `|` is defined only for node sequences. The result
/// contains all nodes that are in either operand, in document order, with
/// duplicates removed.
///
/// The operands are concatenated and sorted once (`O(n log n)`); a duplicate
/// is then found next to the node it repeats.
///
/// Nodes of trees the navigator cannot order against each other
/// ([`XmlNodeOrder::Unknown`]) are ordered tree by tree, the trees in the
/// order of their first node in the operands (see
/// [`DomNavigator::compare_position`]).
///
/// # Errors
///
/// Returns XPTY0004 if either sequence contains non-node items.
pub fn union_nodes<N: DomNavigator + Clone>(
    left: Vec<XmlItem<N>>,
    right: Vec<XmlItem<N>>,
) -> Result<Vec<XmlItem<N>>, XPathError> {
    union_with_tree_order(left, right, &mut TreeOrder::default())
}

/// [`union_nodes`], with the trees the navigator cannot order taking their
/// places in `trees`, the order of an evaluation's trees.
pub(crate) fn union_with_tree_order<N: DomNavigator>(
    left: Vec<XmlItem<N>>,
    right: Vec<XmlItem<N>>,
    trees: &mut TreeOrder<N>,
) -> Result<Vec<XmlItem<N>>, XPathError> {
    require_nodes(&left)?;
    require_nodes(&right)?;
    let mut items = left;
    items.extend(right);
    let kept = if orderable(&[&items]) {
        document_order(&items).and_then(|order| distinct(&items, &order))
    } else {
        None
    };
    Ok(match kept {
        Some(kept) => take(items, &kept),
        None => pairwise_distinct_sorted(items, trees),
    })
}

/// Compute the intersection of two node sequences.
///
/// Returns nodes that appear in both sequences, sorted in document order.
///
/// # XPath Semantics
///
/// The intersect operator returns all nodes that are in both operands,
/// in document order.
///
/// Both operands are sorted once and compared in one merge pass
/// (`O(n log n + m log m)`). Nodes of trees the navigator cannot order are
/// ordered as by [`union_nodes`].
///
/// # Errors
///
/// Returns XPTY0004 if either sequence contains non-node items.
pub fn intersect_nodes<N: DomNavigator + Clone>(
    left: Vec<XmlItem<N>>,
    right: Vec<XmlItem<N>>,
) -> Result<Vec<XmlItem<N>>, XPathError> {
    intersect_with_tree_order(left, right, &mut TreeOrder::default())
}

/// [`intersect_nodes`], with the trees the navigator cannot order taking
/// their places in `trees`, the order of an evaluation's trees.
pub(crate) fn intersect_with_tree_order<N: DomNavigator>(
    left: Vec<XmlItem<N>>,
    right: Vec<XmlItem<N>>,
    trees: &mut TreeOrder<N>,
) -> Result<Vec<XmlItem<N>>, XPathError> {
    require_nodes(&left)?;
    require_nodes(&right)?;
    Ok(filter_by_membership(left, &right, true, trees))
}

/// Compute the difference of two node sequences (left except right).
///
/// Returns nodes that appear in left but not in right, sorted in document order.
///
/// # XPath Semantics
///
/// The except operator returns all nodes that are in the first operand
/// but not in the second operand, in document order.
///
/// Both operands are sorted once and compared in one merge pass
/// (`O(n log n + m log m)`). Nodes of trees the navigator cannot order are
/// ordered as by [`union_nodes`].
///
/// # Errors
///
/// Returns XPTY0004 if either sequence contains non-node items.
pub fn except_nodes<N: DomNavigator + Clone>(
    left: Vec<XmlItem<N>>,
    right: Vec<XmlItem<N>>,
) -> Result<Vec<XmlItem<N>>, XPathError> {
    except_with_tree_order(left, right, &mut TreeOrder::default())
}

/// [`except_nodes`], with the trees the navigator cannot order taking their
/// places in `trees`, the order of an evaluation's trees.
pub(crate) fn except_with_tree_order<N: DomNavigator>(
    left: Vec<XmlItem<N>>,
    right: Vec<XmlItem<N>>,
    trees: &mut TreeOrder<N>,
) -> Result<Vec<XmlItem<N>>, XPathError> {
    require_nodes(&left)?;
    require_nodes(&right)?;
    Ok(filter_by_membership(left, &right, false, trees))
}

/// XPath 2.0 §3.3.3: the operands of `|`, `intersect` and `except` are node
/// sequences; an atomic item in either one is XPTY0004. The left operand is
/// checked first.
fn require_nodes<N: DomNavigator>(items: &[XmlItem<N>]) -> Result<(), XPathError> {
    if items.iter().all(XmlItem::is_node) {
        Ok(())
    } else {
        Err(XPathError::type_mismatch(
            "node()*".to_string(),
            "atomic value".to_string(),
        ))
    }
}

/// The node of an item of an operand that [`require_nodes`] has accepted.
fn node_of<N: DomNavigator>(item: &XmlItem<N>) -> &N {
    match item {
        XmlItem::Node(node) => node,
        XmlItem::Atomic(_) => unreachable!("the operands hold nodes only"),
    }
}

/// Whether the navigator orders every node of `operands` against the first
/// one.
///
/// A navigator may answer `XmlNodeOrder::Unknown` for two nodes it cannot
/// order (neither navigator of this crate does; both order whole trees).
/// Its order is then not a total order. Such operands take the pairwise
/// path, before any sort here; its sort ([`sort_in_document_order`]) orders
/// those trees itself.
fn orderable<N: DomNavigator>(operands: &[&[XmlItem<N>]]) -> bool {
    let mut nodes = operands.iter().flat_map(|items| items.iter()).map(node_of);
    match nodes.next() {
        Some(first) => nodes.all(|node| first.compare_position(node) != XmlNodeOrder::Unknown),
        None => true,
    }
}

/// The document order of `items`, as indices into it.
///
/// The sort is the crate's stable TimSort with the comparison of
/// [`XPathComparer`](super::item_set::XPathComparer), so nodes that compare
/// `Same` keep their input order.
/// `None` when the navigator
/// still answers `XmlNodeOrder::Unknown` for some pair (after
/// [`orderable`], only a navigator that orders each node against the first
/// but not every two others): the caller then takes the pairwise path.
fn document_order<N: DomNavigator>(items: &[XmlItem<N>]) -> Option<Vec<usize>> {
    let mut unordered = false;
    let order = TimSort::sort(
        (0..items.len()).collect(),
        |&a: &usize, &b: &usize| match node_of(&items[a]).compare_position(node_of(&items[b])) {
            XmlNodeOrder::Before => Ordering::Less,
            XmlNodeOrder::After => Ordering::Greater,
            XmlNodeOrder::Same => Ordering::Equal,
            XmlNodeOrder::Unknown => {
                unordered = true;
                Ordering::Equal
            }
        },
    );
    (!unordered).then_some(order)
}

/// The indices of `order` (a document order of some of `items`, each index
/// at most once) without duplicates.
///
/// A node is dropped when a node already kept is the same node
/// (`is_same_position`). In a sorted order the nodes that compare `Same`
/// stand together, so only that run is searched, not everything kept; the
/// first occurrence stays, as in the pairwise definition. `None` when the
/// navigator cannot order a node against the one kept before it.
fn distinct<N: DomNavigator>(items: &[XmlItem<N>], order: &[usize]) -> Option<Vec<usize>> {
    let mut kept: Vec<usize> = Vec::with_capacity(order.len());
    // Where the run of nodes that compare `Same` with the last one kept starts.
    let mut run_start = 0;
    for &index in order {
        let node = node_of(&items[index]);
        if let Some(&last) = kept.last() {
            match node_of(&items[last]).compare_position(node) {
                XmlNodeOrder::Same => {
                    if kept[run_start..]
                        .iter()
                        .any(|&k| node_of(&items[k]).is_same_position(node))
                    {
                        continue;
                    }
                }
                XmlNodeOrder::Unknown => return None,
                XmlNodeOrder::Before | XmlNodeOrder::After => run_start = kept.len(),
            }
        }
        kept.push(index);
    }
    Some(kept)
}

/// The items of `items` at `indices`, in that order (each index at most
/// once), moved out without a clone.
fn take<N: DomNavigator>(items: Vec<XmlItem<N>>, indices: &[usize]) -> Vec<XmlItem<N>> {
    // Operands already in document order and without a duplicate, as a path
    // step gives them: nothing moves.
    if indices.len() == items.len() && indices.iter().enumerate().all(|(i, &index)| i == index) {
        return items;
    }
    let mut slots: Vec<Option<XmlItem<N>>> = items.into_iter().map(Some).collect();
    indices
        .iter()
        .map(|&index| slots[index].take().expect("each index occurs once"))
        .collect()
}

/// `intersect` (`keep_members`) or `except` (`!keep_members`): the distinct
/// nodes of `left` that are (or are not) nodes of `right`, in document order.
fn filter_by_membership<N: DomNavigator>(
    left: Vec<XmlItem<N>>,
    right: &[XmlItem<N>],
    keep_members: bool,
    trees: &mut TreeOrder<N>,
) -> Vec<XmlItem<N>> {
    let sorted = if orderable(&[&left, right]) {
        document_order(&left).zip(document_order(right))
    } else {
        None
    };
    let kept = sorted.and_then(|(left_order, right_order)| {
        merge_membership(&left, right, &left_order, &right_order, keep_members)
            .and_then(|members| distinct(&left, &members))
    });
    match kept {
        Some(kept) => take(left, &kept),
        None => {
            let eq = XPathEqualityComparer::new();
            pairwise_distinct_sorted(
                left.into_iter()
                    .filter(|item| right.iter().any(|r| eq.equals(item, r)) == keep_members),
                trees,
            )
        }
    }
}

/// One merge pass over two sorted operands: the indices of `left_order`
/// whose node is (`keep_members`) or is not a node of `right`, in that order.
/// `None` when the navigator cannot order a node of one operand against a
/// node of the other.
fn merge_membership<N: DomNavigator>(
    left: &[XmlItem<N>],
    right: &[XmlItem<N>],
    left_order: &[usize],
    right_order: &[usize],
    keep_members: bool,
) -> Option<Vec<usize>> {
    let mut kept = Vec::new();
    // The first node of `right_order` not known to come before the current
    // node of `left`: the nodes before it come before every later one too.
    let mut next = 0;
    for &index in left_order {
        let node = node_of(&left[index]);
        let mut member = false;
        while next < right_order.len() {
            match node_of(&right[right_order[next]]).compare_position(node) {
                XmlNodeOrder::Before => next += 1,
                XmlNodeOrder::After => break,
                XmlNodeOrder::Unknown => return None,
                XmlNodeOrder::Same => {
                    // Search the run of right nodes at this position without
                    // consuming it: the next left node may be the same node.
                    for &r in &right_order[next..] {
                        let other = node_of(&right[r]);
                        match other.compare_position(node) {
                            XmlNodeOrder::Same if node.is_same_position(other) => {
                                member = true;
                                break;
                            }
                            XmlNodeOrder::Same => {}
                            XmlNodeOrder::Unknown => return None,
                            XmlNodeOrder::Before | XmlNodeOrder::After => break,
                        }
                    }
                    break;
                }
            }
        }
        if member == keep_members {
            kept.push(index);
        }
    }
    Some(kept)
}

/// §3.3.3 taken literally: every node tested against every node already
/// kept (the first occurrence stays), then one stable document-order sort
/// ([`sort_in_document_order`]), which places the trees the navigator cannot
/// order in `trees`. This is how the three operators were computed up to
/// 0.4.0, in `O(n²)`; it is kept only for a navigator that cannot order
/// every pair of nodes, so kept out of the operators' code.
#[cold]
#[inline(never)]
fn pairwise_distinct_sorted<N: DomNavigator>(
    items: impl IntoIterator<Item = XmlItem<N>>,
    trees: &mut TreeOrder<N>,
) -> Vec<XmlItem<N>> {
    let eq = XPathEqualityComparer::new();
    let mut result: ItemSet<XmlItem<N>> = ItemSet::new();
    for item in items {
        if !result.iter().any(|kept| eq.equals(kept, &item)) {
            result.add(item);
        }
    }
    sort_in_document_order(result.as_mut_slice(), trees);
    result.into_iter().collect()
}

// ============================================================================
// Atomic value sequence operations (for fn:distinct-values, etc.)
// ============================================================================
//
// These helpers compare two atomic values by their string values, except that
// an `xs:QName` or `xs:NOTATION` compares by its expanded name (namespace URI
// and local name, ignoring the prefix) and never equals a value of another
// type. That is not the XPath `eq` (`1` and `1.0e0` share a string value;
// `xs:decimal("1.0")` and `"1"` do too): the evaluator's `fn:distinct-values`,
// `fn:index-of` and `fn:deep-equal` do not use them.

/// The key the atomic-value helpers below compare values by.
///
/// An `xs:QName` or `xs:NOTATION` is its expanded name — namespace URI and
/// local name, never the prefix (F&O §11.2.1 `op:QName-equal`: "The prefix
/// parts of $arg1 and $arg2, if any, are ignored"; `op:NOTATION-equal` is the
/// same) — kept apart from every other value, so a QName never equals the
/// string that spells it. Every other value is its string value, as before.
#[derive(Debug, PartialEq, Eq, Hash)]
enum AtomKey {
    Name {
        notation: bool,
        namespace_uri: Option<NameId>,
        local_name: NameId,
    },
    Text(String),
}

fn atom_key(value: &XmlValue) -> AtomKey {
    let mut inner = value;
    while let XmlValueKind::Union(member) = &inner.value {
        inner = member;
    }
    match &inner.value {
        XmlValueKind::Atomic(XmlAtomicValue::QName(name) | XmlAtomicValue::Notation(name)) => {
            AtomKey::Name {
                notation: inner.type_code == XmlTypeCode::Notation,
                namespace_uri: name.name().namespace_uri,
                local_name: name.name().local_name,
            }
        }
        _ => AtomKey::Text(value.to_string_value()),
    }
}

/// Compute the union of two atomic value sequences, without duplicates (by
/// string value; an `xs:QName` or `xs:NOTATION` by expanded name).
///
/// Note: This is NOT the XPath `|` operator (which is node-only).
/// This is for internal use with atomic value sequences.
pub fn union_atomic_values(left: Vec<XmlValue>, right: Vec<XmlValue>) -> Vec<XmlValue> {
    let mut seen = HashSet::new();
    let mut result = Vec::with_capacity(left.len() + right.len());

    for item in left.into_iter().chain(right) {
        let key = atom_key(&item);
        if !seen.contains(&key) {
            seen.insert(key);
            result.push(item);
        }
    }

    result
}

/// Compute the intersection of two atomic value sequences.
///
/// Note: This is NOT the XPath `intersect` operator (which is node-only).
pub fn intersect_atomic_values(left: Vec<XmlValue>, right: Vec<XmlValue>) -> Vec<XmlValue> {
    let right_set: HashSet<AtomKey> = right.iter().map(atom_key).collect();

    let mut seen = HashSet::new();
    let mut result = Vec::new();

    for item in left {
        let key = atom_key(&item);
        if right_set.contains(&key) && !seen.contains(&key) {
            seen.insert(key);
            result.push(item);
        }
    }

    result
}

/// Compute the difference of two atomic value sequences.
///
/// Note: This is NOT the XPath `except` operator (which is node-only).
pub fn except_atomic_values(left: Vec<XmlValue>, right: Vec<XmlValue>) -> Vec<XmlValue> {
    let right_set: HashSet<AtomKey> = right.iter().map(atom_key).collect();

    let mut seen = HashSet::new();
    let mut result = Vec::new();

    for item in left {
        let key = atom_key(&item);
        if !right_set.contains(&key) && !seen.contains(&key) {
            seen.insert(key);
            result.push(item);
        }
    }

    result
}

// ============================================================================
// General sequence utilities
// ============================================================================

/// Check if a sequence is empty.
pub fn is_empty(values: &[XmlValue]) -> bool {
    values.is_empty()
}

/// Check if a sequence contains exactly one item.
pub fn is_singleton(values: &[XmlValue]) -> bool {
    values.len() == 1
}

/// Get the first item from a sequence, if any.
pub fn head(values: &[XmlValue]) -> Option<&XmlValue> {
    values.first()
}

/// Get all items except the first from a sequence.
pub fn tail(values: &[XmlValue]) -> &[XmlValue] {
    if values.is_empty() {
        &[]
    } else {
        &values[1..]
    }
}

/// Reverse a sequence.
pub fn reverse(values: Vec<XmlValue>) -> Vec<XmlValue> {
    let mut result = values;
    result.reverse();
    result
}

/// Get the count of items in a sequence.
pub fn count(values: &[XmlValue]) -> usize {
    values.len()
}

/// Check if a sequence contains a specific value (by string value; an
/// `xs:QName` or `xs:NOTATION` by expanded name).
pub fn contains_value(values: &[XmlValue], target: &XmlValue) -> bool {
    let target = atom_key(target);
    values.iter().any(|v| atom_key(v) == target)
}

/// Insert an item at a specific position.
pub fn insert_before(values: Vec<XmlValue>, position: usize, item: XmlValue) -> Vec<XmlValue> {
    let mut result = values;
    let pos = position.min(result.len());
    result.insert(pos, item);
    result
}

/// Remove an item at a specific position.
pub fn remove_at(values: Vec<XmlValue>, position: usize) -> Vec<XmlValue> {
    let mut result = values;
    if position < result.len() {
        result.remove(position);
    }
    result
}

/// Subsequence (slice) of a sequence.
///
/// XPath uses 1-based indexing.
pub fn subsequence(values: &[XmlValue], start: usize, length: Option<usize>) -> Vec<XmlValue> {
    if start == 0 || start > values.len() {
        return Vec::new();
    }

    let start_idx = start - 1; // Convert to 0-based
    let end_idx = match length {
        Some(len) => (start_idx + len).min(values.len()),
        None => values.len(),
    };

    values[start_idx..end_idx].to_vec()
}

/// Get distinct values from a sequence (removes duplicates by string value; an
/// `xs:QName` or `xs:NOTATION` by expanded name).
///
/// A simplified `fn:distinct-values`: the comparison is the string-value rule
/// above, not `eq`.
pub fn distinct_values(values: Vec<XmlValue>) -> Vec<XmlValue> {
    let mut seen = HashSet::new();
    let mut result = Vec::with_capacity(values.len());

    for item in values {
        let key = atom_key(&item);
        if !seen.contains(&key) {
            seen.insert(key);
            result.push(item);
        }
    }

    result
}

/// Find the index of a value in a sequence (1-based, XPath style), by string
/// value; an `xs:QName` or `xs:NOTATION` by expanded name.
///
/// Returns 0 if not found.
pub fn index_of(values: &[XmlValue], target: &XmlValue) -> usize {
    let target = atom_key(target);
    for (i, v) in values.iter().enumerate() {
        if atom_key(v) == target {
            return i + 1; // 1-based
        }
    }
    0
}

/// Deep equality check between two atomic value sequences (item by item, by
/// string value; an `xs:QName` or `xs:NOTATION` by expanded name).
pub fn deep_equal(left: &[XmlValue], right: &[XmlValue]) -> bool {
    if left.len() != right.len() {
        return false;
    }

    for (l, r) in left.iter().zip(right.iter()) {
        if atom_key(l) != atom_key(r) {
            return false;
        }
    }

    true
}

// ============================================================================
// Backwards compatibility aliases (deprecated)
// ============================================================================

/// Deprecated: Use `union_atomic_values` for atomic sequences or `union_nodes` for nodes.
#[deprecated(note = "Use union_atomic_values for atomic sequences or union_nodes for nodes")]
pub fn union_values(left: Vec<XmlValue>, right: Vec<XmlValue>) -> Vec<XmlValue> {
    union_atomic_values(left, right)
}

/// Deprecated: Use `intersect_atomic_values` for atomic sequences or `intersect_nodes` for nodes.
#[deprecated(
    note = "Use intersect_atomic_values for atomic sequences or intersect_nodes for nodes"
)]
pub fn intersect_values(left: Vec<XmlValue>, right: Vec<XmlValue>) -> Vec<XmlValue> {
    intersect_atomic_values(left, right)
}

/// Deprecated: Use `except_atomic_values` for atomic sequences or `except_nodes` for nodes.
#[deprecated(note = "Use except_atomic_values for atomic sequences or except_nodes for nodes")]
pub fn except_values(left: Vec<XmlValue>, right: Vec<XmlValue>) -> Vec<XmlValue> {
    except_atomic_values(left, right)
}

#[cfg(test)]
mod tests {
    use super::*;
    use num_bigint::BigInt;

    fn int_values(nums: &[i32]) -> Vec<XmlValue> {
        nums.iter()
            .map(|&n| XmlValue::integer(BigInt::from(n)))
            .collect()
    }

    fn str_values(strs: &[&str]) -> Vec<XmlValue> {
        strs.iter().map(|&s| XmlValue::string(s)).collect()
    }

    #[test]
    fn test_union_atomic() {
        let left = int_values(&[1, 2, 3]);
        let right = int_values(&[2, 3, 4]);
        let result = union_atomic_values(left, right);
        assert_eq!(count(&result), 4);
    }

    #[test]
    fn test_intersect_atomic() {
        let left = int_values(&[1, 2, 3]);
        let right = int_values(&[2, 3, 4]);
        let result = intersect_atomic_values(left, right);
        assert_eq!(count(&result), 2);
    }

    #[test]
    fn test_except_atomic() {
        let left = int_values(&[1, 2, 3]);
        let right = int_values(&[2, 3, 4]);
        let result = except_atomic_values(left, right);
        assert_eq!(count(&result), 1);
    }

    #[test]
    fn test_is_empty() {
        assert!(is_empty(&[]));
        assert!(!is_empty(&int_values(&[1])));
    }

    #[test]
    fn test_is_singleton() {
        assert!(!is_singleton(&[]));
        assert!(is_singleton(&int_values(&[1])));
        assert!(!is_singleton(&int_values(&[1, 2])));
    }

    #[test]
    fn test_head_tail() {
        let values = int_values(&[1, 2, 3]);
        assert_eq!(head(&values).unwrap().to_string_value(), "1");
        assert_eq!(tail(&values).len(), 2);

        let empty: Vec<XmlValue> = Vec::new();
        assert!(head(&empty).is_none());
        assert!(tail(&empty).is_empty());
    }

    #[test]
    fn test_reverse() {
        let values = int_values(&[1, 2, 3]);
        let reversed = reverse(values);
        assert_eq!(reversed[0].to_string_value(), "3");
        assert_eq!(reversed[2].to_string_value(), "1");
    }

    #[test]
    fn test_subsequence() {
        let values = int_values(&[1, 2, 3, 4, 5]);

        // Start at 2, length 3 -> [2, 3, 4]
        let sub = subsequence(&values, 2, Some(3));
        assert_eq!(count(&sub), 3);

        // Start at 3, no length -> [3, 4, 5]
        let sub = subsequence(&values, 3, None);
        assert_eq!(count(&sub), 3);

        // Out of bounds
        let sub = subsequence(&values, 10, None);
        assert!(is_empty(&sub));
    }

    #[test]
    fn test_distinct_values() {
        let values = str_values(&["a", "b", "a", "c", "b"]);
        let distinct = distinct_values(values);
        assert_eq!(count(&distinct), 3);
    }

    #[test]
    fn test_index_of() {
        let values = str_values(&["a", "b", "c"]);
        assert_eq!(index_of(&values, &XmlValue::string("b")), 2);
        assert_eq!(index_of(&values, &XmlValue::string("z")), 0);
    }

    #[test]
    fn test_deep_equal() {
        let a = int_values(&[1, 2, 3]);
        let b = int_values(&[1, 2, 3]);
        let c = int_values(&[1, 2, 4]);
        let d = int_values(&[1, 2]);

        assert!(deep_equal(&a, &b));
        assert!(!deep_equal(&a, &c));
        assert!(!deep_equal(&a, &d));
    }

    #[test]
    fn test_insert_before() {
        let values = int_values(&[1, 3]);
        let result = insert_before(values, 1, XmlValue::integer(BigInt::from(2)));
        assert_eq!(count(&result), 3);
        assert_eq!(result[1].to_string_value(), "2");
    }

    #[test]
    fn test_remove_at() {
        let values = int_values(&[1, 2, 3]);
        let result = remove_at(values, 1);
        assert_eq!(count(&result), 2);
    }

    // ------------------------------------------------------------------------
    // Node-only operations (`|`, `intersect`, `except`)
    // ------------------------------------------------------------------------
    //
    // XPath 2.0 §3.3.3 *Combining Node Sequences*: "All these operators
    // eliminate duplicate nodes from their result sequences based on node
    // identity. The resulting sequence is returned in document order." The
    // reference below is that sentence taken literally — every item tested
    // against every item already kept, then one stable sort — which is how the
    // three functions computed it up to 0.4.0. The functions must give the
    // same sequence for any operands, including unsorted operands with
    // duplicates, attributes and namespace nodes, and nodes of two documents.

    use crate::document::BufferDocument;
    use crate::namespace::NameTable;
    use crate::navigator::RoXmlNavigator;
    use crate::xpath::api::XPathExpr;
    use crate::xpath::item_set::XPathComparer;
    use crate::xpath::timsort::timsort_slice_with_comparer;
    use crate::xpath::{XPathContext, XPathValue};
    use bumpalo::Bump;

    #[derive(Debug, Clone, Copy, PartialEq)]
    enum NodeOp {
        Union,
        Intersect,
        Except,
    }

    const NODE_OPS: [NodeOp; 3] = [NodeOp::Union, NodeOp::Intersect, NodeOp::Except];

    fn apply<N: DomNavigator>(
        op: NodeOp,
        left: Vec<XmlItem<N>>,
        right: Vec<XmlItem<N>>,
    ) -> Result<Vec<XmlItem<N>>, XPathError> {
        match op {
            NodeOp::Union => union_nodes(left, right),
            NodeOp::Intersect => intersect_nodes(left, right),
            NodeOp::Except => except_nodes(left, right),
        }
    }

    /// §3.3.3 by its letter: pairwise identity, first occurrence kept, one
    /// stable sort by `compare_position`.
    fn reference<N: DomNavigator>(
        op: NodeOp,
        left: Vec<XmlItem<N>>,
        right: Vec<XmlItem<N>>,
    ) -> Vec<XmlItem<N>> {
        let mut kept = kept_pairwise(op, left, right);
        timsort_slice_with_comparer(&mut kept, &XPathComparer::new());
        kept
    }

    /// The nodes of the result of `op` before its sort: pairwise identity,
    /// first occurrence kept, in the order of the operands.
    fn kept_pairwise<N: DomNavigator>(
        op: NodeOp,
        left: Vec<XmlItem<N>>,
        right: Vec<XmlItem<N>>,
    ) -> Vec<XmlItem<N>> {
        let same = |a: &XmlItem<N>, b: &XmlItem<N>| XPathEqualityComparer::new().equals(a, b);
        let mut kept: Vec<XmlItem<N>> = Vec::new();
        let candidates: Vec<XmlItem<N>> = match op {
            NodeOp::Union => left.into_iter().chain(right.iter().cloned()).collect(),
            NodeOp::Intersect | NodeOp::Except => left
                .into_iter()
                .filter(|item| right.iter().any(|r| same(item, r)) == (op == NodeOp::Intersect))
                .collect(),
        };
        for item in candidates {
            if !kept.iter().any(|k| same(k, &item)) {
                kept.push(item);
            }
        }
        kept
    }

    fn assert_same_nodes<N: DomNavigator>(got: &[XmlItem<N>], want: &[XmlItem<N>], what: &str) {
        assert_eq!(got.len(), want.len(), "{what}: length");
        for (i, (g, w)) in got.iter().zip(want).enumerate() {
            assert!(
                XPathEqualityComparer::new().equals(g, w),
                "{what}: item {i} is not the reference's node"
            );
        }
    }

    fn nodes_of<N: DomNavigator>(names: &NameTable, nav: N, expr: &str) -> Vec<XmlItem<N>> {
        let ctx = XPathContext::new(names);
        XPathExpr::compile(expr, &ctx)
            .unwrap_or_else(|e| panic!("compile `{expr}`: {e}"))
            .evaluator(&ctx)
            .run_with_node(nav)
            .unwrap_or_else(|e| panic!("evaluate `{expr}`: {e}"))
            .into_vec()
    }

    /// Mixed content, attributes, namespace nodes on more than one element,
    /// a comment and a processing instruction.
    const MIXED: &str = r#"<r xmlns:p="urn:p" a="1" b="2"><!--c--><?pi x?>text<e p:x="3" xmlns:q="urn:q"><f>deep<g h="4" i="5"/></f></e>tail<e/></r>"#;

    /// Every node of the document: the document node, every child-axis
    /// node, every attribute and every namespace node of every element.
    const EVERY_NODE: &str = "(/, //node(), //@*, //namespace::*)";

    /// A small deterministic generator (no new dependency for a test).
    struct Lcg(u64);

    impl Lcg {
        fn below(&mut self, n: usize) -> usize {
            self.0 = self
                .0
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1_442_695_040_888_963_407);
            ((self.0 >> 33) as usize) % n
        }

        /// `len` items drawn from `pool` with repetition, in random order.
        fn draw<T: Clone>(&mut self, pool: &[T], len: usize) -> Vec<T> {
            (0..len)
                .map(|_| pool[self.below(pool.len())].clone())
                .collect()
        }
    }

    /// Random operands drawn from `pool` (with duplicates, unsorted, of
    /// every size from empty to twice the pool) against the reference.
    fn differential<N: DomNavigator>(pool: &[XmlItem<N>], seed: u64, rounds: usize) {
        let mut rng = Lcg(seed);
        for round in 0..rounds {
            let left_len = rng.below(2 * pool.len() + 1);
            let right_len = rng.below(2 * pool.len() + 1);
            let left = rng.draw(pool, left_len);
            let right = rng.draw(pool, right_len);
            for op in NODE_OPS {
                let got = apply(op, left.clone(), right.clone())
                    .unwrap_or_else(|e| panic!("{op:?}, round {round}: {e}"));
                let want = reference(op, left.clone(), right.clone());
                assert_same_nodes(&got, &want, &format!("{op:?}, round {round}"));
            }
        }
    }

    #[test]
    fn node_set_operations_equal_the_pairwise_definition_on_one_document() {
        let arena = Bump::new();
        let names = NameTable::new();
        let doc = BufferDocument::from_reader_default(MIXED.as_bytes(), &arena, &names).unwrap();
        let pool = nodes_of(&names, doc.create_navigator(), EVERY_NODE);
        assert!(pool.len() > 20, "the pool covers the document");
        differential(&pool, 1, 300);

        // The operands as XPath gives them, too: each a sorted, duplicate-free
        // step result, overlapping.
        let all = nodes_of(&names, doc.create_navigator(), "//node()");
        let attributes = nodes_of(&names, doc.create_navigator(), "//@*");
        let namespaces = nodes_of(&names, doc.create_navigator(), "//e/namespace::*");
        for (left, right) in [
            (&all, &attributes),
            (&attributes, &all),
            (&namespaces, &attributes),
            (&all, &all),
            (&namespaces, &namespaces),
        ] {
            for op in NODE_OPS {
                let got = apply(op, left.clone(), right.clone()).unwrap();
                assert_same_nodes(
                    &got,
                    &reference(op, left.clone(), right.clone()),
                    &format!("{op:?} of step results"),
                );
            }
        }
    }

    /// §2.4.1: nodes of two trees are ordered as whole blocks; the operators
    /// keep that block order and never merge two documents' nodes that have
    /// the same index in their own document.
    #[test]
    fn node_set_operations_equal_the_pairwise_definition_across_documents() {
        let arena = Bump::new();
        let names = NameTable::new();
        let doc_a = BufferDocument::from_reader_default(MIXED.as_bytes(), &arena, &names).unwrap();
        let doc_b = BufferDocument::from_reader_default(MIXED.as_bytes(), &arena, &names).unwrap();
        let mut pool = nodes_of(&names, doc_b.create_navigator(), EVERY_NODE);
        pool.extend(nodes_of(&names, doc_a.create_navigator(), EVERY_NODE));
        differential(&pool, 2, 200);

        // The same through the other navigator, whose documents are ordered
        // by address.
        let ro_a = roxmltree::Document::parse(MIXED).unwrap();
        let ro_b = roxmltree::Document::parse(MIXED).unwrap();
        let mut pool = nodes_of(&names, RoXmlNavigator::new(&ro_a), EVERY_NODE);
        pool.extend(nodes_of(&names, RoXmlNavigator::new(&ro_b), EVERY_NODE));
        differential(&pool, 3, 200);
    }

    /// A host navigator that cannot order nodes of two different trees: it
    /// answers `XmlNodeOrder::Unknown` for them (neither navigator of this
    /// crate does), except that it puts tree 2 before tree 3. `tree` names
    /// the document.
    #[derive(Clone)]
    struct Unordered<'a> {
        nav: crate::document::BufferDocNavigator<'a>,
        tree: u8,
    }

    impl DomNavigator for Unordered<'_> {
        fn is_same_position(&self, other: &Self) -> bool {
            self.tree == other.tree && self.nav.is_same_position(&other.nav)
        }
        fn compare_position(&self, other: &Self) -> XmlNodeOrder {
            match (self.tree, other.tree) {
                (this, that) if this == that => self.nav.compare_position(&other.nav),
                (2, 3) => XmlNodeOrder::Before,
                (3, 2) => XmlNodeOrder::After,
                _ => XmlNodeOrder::Unknown,
            }
        }
        fn move_to(&mut self, other: &Self) -> bool {
            self.tree = other.tree;
            self.nav.move_to(&other.nav)
        }
        fn move_to_root(&mut self) {
            self.nav.move_to_root()
        }
        fn move_to_parent(&mut self) -> bool {
            self.nav.move_to_parent()
        }
        fn move_to_first_child(&mut self) -> bool {
            self.nav.move_to_first_child()
        }
        fn move_to_next_sibling(&mut self) -> bool {
            self.nav.move_to_next_sibling()
        }
        fn move_to_prev_sibling(&mut self) -> bool {
            self.nav.move_to_prev_sibling()
        }
        fn move_to_first_attribute(&mut self) -> bool {
            self.nav.move_to_first_attribute()
        }
        fn move_to_next_attribute(&mut self) -> bool {
            self.nav.move_to_next_attribute()
        }
        fn move_to_first_namespace(&mut self, scope: crate::navigator::NamespaceAxisScope) -> bool {
            self.nav.move_to_first_namespace(scope)
        }
        fn move_to_next_namespace(&mut self, scope: crate::navigator::NamespaceAxisScope) -> bool {
            self.nav.move_to_next_namespace(scope)
        }
        fn move_to_following(
            &mut self,
            kind: crate::navigator::DomNodeType,
            end: Option<&Self>,
        ) -> bool {
            self.nav.move_to_following(kind, end.map(|e| &e.nav))
        }
        fn node_type(&self) -> crate::navigator::DomNodeType {
            self.nav.node_type()
        }
        fn local_name(&self) -> &str {
            self.nav.local_name()
        }
        fn name(&self) -> &str {
            self.nav.name()
        }
        fn namespace_uri(&self) -> &str {
            self.nav.namespace_uri()
        }
        fn prefix(&self) -> &str {
            self.nav.prefix()
        }
        fn value(&self) -> String {
            self.nav.value()
        }
        fn base_uri(&self) -> &str {
            self.nav.base_uri()
        }
        fn schema_type(&self) -> Option<crate::ids::SimpleTypeKey> {
            self.nav.schema_type()
        }
        fn typed_value(&self) -> crate::navigator::TypedValue {
            self.nav.typed_value()
        }
    }

    /// The `Unordered` navigator of an item.
    fn unordered<'i, 'd>(item: &'i XmlItem<Unordered<'d>>) -> &'i Unordered<'d> {
        match item {
            XmlItem::Node(node) => node,
            XmlItem::Atomic(_) => unreachable!("nodes only"),
        }
    }

    /// `items` in the order expected for nodes of trees the navigator cannot
    /// order: the trees in `trees` order (each tree not in it after them, in
    /// the order of its first node in `items`), each tree's nodes in document
    /// order. Nodes at the same position keep their order.
    fn by_tree<'d>(
        mut items: Vec<XmlItem<Unordered<'d>>>,
        trees: &[u8],
    ) -> Vec<XmlItem<Unordered<'d>>> {
        let mut trees = trees.to_vec();
        for item in &items {
            if !trees.contains(&unordered(item).tree) {
                trees.push(unordered(item).tree);
            }
        }
        let rank = |tree: u8| trees.iter().position(|&t| t == tree).expect("listed above");
        items.sort_by(|x, y| {
            let (x, y) = (unordered(x), unordered(y));
            rank(x.tree)
                .cmp(&rank(y.tree))
                .then_with(|| match x.nav.compare_position(&y.nav) {
                    XmlNodeOrder::Before => Ordering::Less,
                    XmlNodeOrder::After => Ordering::Greater,
                    XmlNodeOrder::Same | XmlNodeOrder::Unknown => Ordering::Equal,
                })
        });
        items
    }

    /// The nodes of each of two documents through `Unordered` (trees 0 and
    /// 1), every node of each.
    fn unordered_documents<'d>(
        names: &NameTable,
        doc_a: &'d BufferDocument<'_>,
        doc_b: &'d BufferDocument<'_>,
    ) -> (Vec<XmlItem<Unordered<'d>>>, Vec<XmlItem<Unordered<'d>>>) {
        let every_node = |doc: &'d BufferDocument<'_>, tree: u8| {
            let nav = Unordered {
                nav: doc.create_navigator(),
                tree,
            };
            nodes_of(names, nav, EVERY_NODE)
        };
        (every_node(doc_a, 0), every_node(doc_b, 1))
    }

    /// XPath 2.0 §2.4.1: "The relative order of nodes in distinct trees is
    /// stable but implementation-dependent". For a navigator that cannot
    /// order two trees, each operator orders them by the first node of each
    /// among the nodes it keeps, and each tree's nodes in document order. The
    /// operands are large enough for the sort to merge runs, where a sort that
    /// took such a pair as equal could stop with a panic.
    #[test]
    fn node_set_operations_order_the_trees_a_navigator_cannot_order() {
        let arena = Bump::new();
        let names = NameTable::new();
        let doc_a = BufferDocument::from_reader_default(MIXED.as_bytes(), &arena, &names).unwrap();
        let doc_b = BufferDocument::from_reader_default(MIXED.as_bytes(), &arena, &names).unwrap();
        let (a, b) = unordered_documents(&names, &doc_a, &doc_b);

        // One tree: every pair can be ordered, the merge path is taken.
        differential(&a, 4, 100);
        // Two trees, mixed in the operands.
        let mut both = a.clone();
        both.extend(b.iter().cloned());
        let mut rng = Lcg(5);
        for round in 0..200 {
            let left_len = rng.below(2 * both.len() + 1);
            let right_len = rng.below(2 * both.len() + 1);
            let left = rng.draw(&both, left_len);
            let right = rng.draw(&both, right_len);
            for op in NODE_OPS {
                let got = apply(op, left.clone(), right.clone()).expect("nodes only");
                let want = by_tree(kept_pairwise(op, left.clone(), right.clone()), &[]);
                assert_same_nodes(&got, &want, &format!("{op:?}, round {round}"));
            }
        }
        // One tree per operand: each sort is total, the merge meets `Unknown`.
        for op in NODE_OPS {
            for (left, right) in [(&a, &b), (&b, &a)] {
                let mut rng = Lcg(6);
                let left = rng.draw(left, 40);
                let right = rng.draw(right, 40);
                let got = apply(op, left.clone(), right.clone()).unwrap();
                assert_same_nodes(
                    &got,
                    &by_tree(kept_pairwise(op, left, right), &[]),
                    &format!("{op:?}, one tree per operand"),
                );
            }
        }
    }

    /// Evaluate `expr` with `$a` and `$b` bound to `a` and `b`.
    fn evaluate_with<'d>(
        names: &NameTable,
        expr: &str,
        a: &[XmlItem<Unordered<'d>>],
        b: &[XmlItem<Unordered<'d>>],
    ) -> Vec<XmlItem<Unordered<'d>>> {
        let ctx = XPathContext::new(names);
        let compiled = XPathExpr::compile_with_vars(expr, &ctx, &["a", "b"])
            .unwrap_or_else(|e| panic!("compile `{expr}`: {e}"));
        compiled
            .evaluator(&ctx)
            .run_with_node_and_setup(None, |ev| {
                ev.set_variable_by_name("a", XPathValue::from_sequence(a.to_vec()))
                    .unwrap();
                ev.set_variable_by_name("b", XPathValue::from_sequence(b.to_vec()))
                    .unwrap();
            })
            .unwrap_or_else(|e| panic!("evaluate `{expr}`: {e}"))
            .into_vec()
    }

    /// The path-step sort, for a navigator that cannot order two trees, orders
    /// them as the operators do: by the first node of each in the step's
    /// result, each tree's nodes in document order, duplicates removed.
    #[test]
    fn a_path_orders_the_trees_a_navigator_cannot_order() {
        let arena = Bump::new();
        let names = NameTable::new();
        let doc_a = BufferDocument::from_reader_default(MIXED.as_bytes(), &arena, &names).unwrap();
        let doc_b = BufferDocument::from_reader_default(MIXED.as_bytes(), &arena, &names).unwrap();
        let (a, b) = unordered_documents(&names, &doc_a, &doc_b);
        let mut both = a.clone();
        both.extend(b.iter().cloned());
        let mut rng = Lcg(7);
        for round in 0..50 {
            let len = rng.below(2 * both.len() + 1);
            let nodes = rng.draw(&both, len);
            let distinct = kept_pairwise(NodeOp::Union, nodes.clone(), Vec::new());
            let want = by_tree(distinct, &[]);
            // An axis step, and a step that is not one.
            for expr in ["$a/self::node()", "$a/(.)"] {
                let got = evaluate_with(&names, expr, &nodes, &[]);
                assert_same_nodes(&got, &want, &format!("`{expr}`, round {round}"));
            }
        }
    }

    /// §2.4.1: document order "is stable, which means that the relative order
    /// of two nodes will not change during the processing of a given
    /// expression". The order of two trees the navigator cannot order is the
    /// one the evaluation's first sort that meets them gives, in every later
    /// sort of that evaluation, whatever order their nodes come in there.
    #[test]
    fn the_order_of_trees_a_navigator_cannot_order_holds_for_an_evaluation() {
        let arena = Bump::new();
        let names = NameTable::new();
        let doc_a = BufferDocument::from_reader_default(MIXED.as_bytes(), &arena, &names).unwrap();
        let doc_b = BufferDocument::from_reader_default(MIXED.as_bytes(), &arena, &names).unwrap();
        let (a, b) = unordered_documents(&names, &doc_a, &doc_b);
        let a_sorted = by_tree(a.clone(), &[]);
        let b_sorted = by_tree(b.clone(), &[]);
        let b_then_a: Vec<_> = b_sorted.iter().chain(&a_sorted).cloned().collect();
        let a_then_b: Vec<_> = a_sorted.iter().chain(&b_sorted).cloned().collect();
        for (expr, first) in [
            ("($b | $a), ($a | $b)", &b_then_a),
            ("($a | $b), ($b | $a)", &a_then_b),
            ("($b, $a)/self::node(), ($a | $b)", &b_then_a),
            ("($a, $b)/self::node(), ($b, $a)/self::node()", &a_then_b),
            (
                "($b | $a) intersect ($a, $b), ($a | $b) except ()",
                &b_then_a,
            ),
        ] {
            let got = evaluate_with(&names, expr, &a, &b);
            let twice: Vec<_> = first.iter().chain(first).cloned().collect();
            assert_same_nodes(&got, &twice, &format!("`{expr}`"));
        }
    }

    /// The engine places a tree the navigator cannot order before a tree the
    /// navigator puts after it: here the navigator puts tree 2 before tree 3
    /// and orders neither against tree 0. Met in the order 3, 0, 2, the trees
    /// take the order 2, 3, 0, so that every sort of the evaluation agrees
    /// with the navigator where it answers, including one that meets trees 2
    /// and 3 only.
    #[test]
    fn a_tree_order_keeps_the_order_the_navigator_gives_two_trees() {
        let arena = Bump::new();
        let names = NameTable::new();
        let docs: Vec<_> = (0..3)
            .map(|_| BufferDocument::from_reader_default(MIXED.as_bytes(), &arena, &names).unwrap())
            .collect();
        fn nodes_of_tree<'d>(
            names: &NameTable,
            doc: &'d BufferDocument<'_>,
            tree: u8,
        ) -> Vec<XmlItem<Unordered<'d>>> {
            let nav = Unordered {
                nav: doc.create_navigator(),
                tree,
            };
            nodes_of(names, nav, EVERY_NODE)
        }
        let (zero, two, three) = (
            nodes_of_tree(&names, &docs[0], 0),
            nodes_of_tree(&names, &docs[1], 2),
            nodes_of_tree(&names, &docs[2], 3),
        );
        let mut met: Vec<_> = three.clone();
        met.extend(zero.iter().cloned());
        met.extend(two.iter().cloned());
        let want = by_tree(met.clone(), &[2, 3, 0]);
        for expr in ["$a/self::node()", "$a | ()", "$a/self::node(), ($b | $a)"] {
            let got = evaluate_with(&names, expr, &met, &three);
            let want: Vec<_> = if expr.contains(',') {
                want.iter().chain(&want).cloned().collect()
            } else {
                want.clone()
            };
            assert_same_nodes(&got, &want, &format!("`{expr}`"));
        }
    }

    /// XPath 2.0 §3.3.3: the operands of `|`, `intersect` and `except` must be
    /// node sequences (XPTY0004 otherwise), whatever the other operand holds,
    /// and whether or not any node is a duplicate.
    #[test]
    fn node_set_operations_refuse_an_atomic_item_in_either_operand() {
        let arena = Bump::new();
        let names = NameTable::new();
        let doc = BufferDocument::from_reader_default(MIXED.as_bytes(), &arena, &names).unwrap();
        let nodes = nodes_of(&names, doc.create_navigator(), "//node()");
        let atom = || XmlItem::Atomic(XmlValue::integer(BigInt::from(1)));
        let with_atom = |at: usize| {
            let mut items = nodes.clone();
            items.insert(at.min(items.len()), atom());
            items
        };
        let cases: Vec<(&str, Vec<XmlItem<_>>, Vec<XmlItem<_>>)> = vec![
            ("atomic first on the left", with_atom(0), nodes.clone()),
            (
                "atomic last on the left",
                with_atom(usize::MAX),
                nodes.clone(),
            ),
            ("atomic on the right", nodes.clone(), with_atom(3)),
            ("atomic on the right, left empty", Vec::new(), vec![atom()]),
            ("atomic on both sides", with_atom(2), with_atom(0)),
            ("atomic alone on the left", vec![atom()], Vec::new()),
        ];
        for (what, left, right) in cases {
            for op in NODE_OPS {
                match apply(op, left.clone(), right.clone()) {
                    Err(XPathError::XPTY0004 { expected, found }) => {
                        assert_eq!(
                            (expected.as_str(), found.as_str()),
                            ("node()*", "atomic value"),
                            "{op:?}, {what}"
                        );
                    }
                    Err(other) => panic!("{op:?}, {what}: expected XPTY0004, got {other}"),
                    Ok(items) => panic!(
                        "{op:?}, {what}: expected XPTY0004, got {} items",
                        items.len()
                    ),
                }
            }
        }
    }

    #[test]
    fn node_set_operations_through_the_evaluator() {
        let arena = Bump::new();
        let names = NameTable::new();
        let doc = BufferDocument::from_reader_default(MIXED.as_bytes(), &arena, &names).unwrap();
        let eval = |expr: &str| -> String {
            let ctx = XPathContext::new(&names);
            let value = XPathExpr::compile(expr, &ctx)
                .unwrap_or_else(|e| panic!("compile `{expr}`: {e}"))
                .evaluator(&ctx)
                .run_with_node(doc.create_navigator())
                .unwrap_or_else(|e| panic!("evaluate `{expr}`: {e}"));
            value
                .into_vec()
                .iter()
                .map(|item| match item {
                    XmlItem::Node(n) => format!("{:?}:{}", n.node_type(), n.local_name()),
                    XmlItem::Atomic(v) => v.to_string_value(),
                })
                .collect::<Vec<_>>()
                .join(" ")
        };
        // Attributes of one element, given out of order and twice.
        assert_eq!(eval("r/@b | r/@a | r/@b"), "Attribute:a Attribute:b");
        // A union per context node over its attributes and children.
        assert_eq!(
            eval("r/(@* | node())"),
            "Attribute:a Attribute:b Comment: ProcessingInstruction:pi Text: Element:e Text: Element:e"
        );
        assert_eq!(eval("count(r/(node() | @*) | r/@a)"), "8");
        assert_eq!(
            eval("r/e[1]/(namespace::q | @*) except r/e[1]/@*"),
            "Namespace:q"
        );
        assert_eq!(
            eval("r/(e | text()) intersect //node()[not(self::text())]"),
            "Element:e Element:e"
        );
        assert_eq!(eval("count(//g/@* except //@h)"), "1");
        assert_eq!(eval("count(() | ())"), "0");
        assert_eq!(eval("count(//e intersect ())"), "0");
        assert_eq!(eval("count(//e except ())"), "2");
    }

    /// A union, intersection and difference over 100,000 siblings, as a plain
    /// correctness test: operands out of document order and with duplicates.
    #[test]
    fn node_set_operations_over_100000_siblings() {
        let arena = Bump::new();
        let names = NameTable::new();
        let mut xml = String::from("<r>");
        for _ in 0..100_000 {
            xml.push_str("<e/>");
        }
        xml.push_str("</r>");
        let doc = BufferDocument::from_reader_default(xml.as_bytes(), &arena, &names).unwrap();
        let siblings = nodes_of(&names, doc.create_navigator(), "/r/e");
        assert_eq!(siblings.len(), 100_000);

        let reversed: Vec<_> = siblings.iter().rev().cloned().collect();
        let every_third: Vec<_> = siblings.iter().step_by(3).cloned().collect();

        let union = union_nodes(reversed.clone(), every_third.clone()).unwrap();
        assert_same_nodes(&union, &siblings, "union");

        let intersection = intersect_nodes(reversed.clone(), every_third.clone()).unwrap();
        assert_same_nodes(&intersection, &every_third, "intersect");

        let difference = except_nodes(reversed, every_third).unwrap();
        let rest: Vec<_> = siblings
            .iter()
            .enumerate()
            .filter(|(i, _)| i % 3 != 0)
            .map(|(_, n)| n.clone())
            .collect();
        assert_same_nodes(&difference, &rest, "except");
    }

    /// The atomic-value helpers compare `xs:QName` and `xs:NOTATION` values by
    /// expanded name (F&O §11.2.1 `op:QName-equal`: "The prefix parts of $arg1
    /// and $arg2, if any, are ignored"), never by the lexical form — and never
    /// as equal to a string that spells the same lexical form.
    #[test]
    fn qnames_and_notations_compare_by_expanded_name() {
        use crate::namespace::qname::QualifiedName;
        use crate::namespace::table::NameTable;
        use crate::types::value::{QNameValue, XmlAtomicValue, XmlValueKind};
        use crate::types::XmlTypeCode;

        let names = NameTable::new();
        let ns = names.add("urn:x");
        let local = names.add("l");
        let name = |code: XmlTypeCode, prefix: &str| {
            let value = QNameValue::new(
                QualifiedName::new(Some(ns), local, Some(names.add(prefix))),
                &names,
            );
            let atom = if code == XmlTypeCode::Notation {
                XmlAtomicValue::Notation(value)
            } else {
                XmlAtomicValue::QName(value)
            };
            XmlValue::new(code, XmlValueKind::Atomic(atom))
        };
        let (p, q) = (name(XmlTypeCode::QName, "p"), name(XmlTypeCode::QName, "q"));
        let (np, nq) = (
            name(XmlTypeCode::Notation, "p"),
            name(XmlTypeCode::Notation, "q"),
        );
        let text = XmlValue::string("p:l");

        assert_eq!(distinct_values(vec![p.clone(), q.clone()]).len(), 1);
        assert_eq!(distinct_values(vec![np.clone(), nq.clone()]).len(), 1);
        assert_eq!(distinct_values(vec![p.clone(), np.clone()]).len(), 2);
        assert_eq!(distinct_values(vec![p.clone(), text.clone()]).len(), 2);
        assert_eq!(index_of(&[text.clone(), q.clone()], &p), 2);
        assert_eq!(index_of(std::slice::from_ref(&np), &p), 0);
        assert!(contains_value(std::slice::from_ref(&nq), &np));
        assert!(!contains_value(std::slice::from_ref(&text), &p));
        assert!(deep_equal(
            &[p.clone(), np.clone()],
            &[q.clone(), nq.clone()]
        ));
        assert!(!deep_equal(
            std::slice::from_ref(&p),
            std::slice::from_ref(&text)
        ));
        assert_eq!(
            union_atomic_values(vec![p.clone()], vec![q.clone()]).len(),
            1
        );
        assert_eq!(
            intersect_atomic_values(vec![p.clone()], vec![q.clone()]).len(),
            1
        );
        assert!(except_atomic_values(vec![p.clone()], vec![q.clone()]).is_empty());
        assert_eq!(except_atomic_values(vec![p], vec![text]).len(), 1);
    }
}
