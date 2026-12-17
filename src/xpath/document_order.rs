//! Sorting nodes in document order, also for trees the navigator cannot
//! order.
//!
//! XPath 2.0 §2.4.1 *Document Order*: "Document order is stable, which means
//! that the relative order of two nodes will not change during the
//! processing of a given expression", and "The relative order of nodes in
//! distinct trees is stable but implementation-dependent, subject to the
//! following constraint: If any node in a given tree T1 is before any node
//! in a different tree T2, then all nodes in tree T1 are before all nodes in
//! tree T2."
//!
//! A navigator orders two nodes by [`DomNavigator::compare_position`], and
//! may answer [`XmlNodeOrder::Unknown`] for nodes of two trees it cannot
//! order (neither navigator of this crate does). The engine then orders such
//! trees itself, in a [`TreeOrder`] kept for the whole evaluation.

use std::cmp::Ordering;

use super::iterator::XmlItem;
use super::timsort::TimSort;
use super::{DomNavigator, XmlNodeOrder};

/// The order of the trees of one evaluation whose nodes the navigator does
/// not order against each other.
///
/// A tree takes its place the first time a sort meets one of its nodes
/// together with a pair the navigator cannot order: before the first tree
/// already placed whose root the navigator puts after its root, else after
/// every tree placed. A tree placed keeps its place for the evaluation, so
/// the order of two trees never changes during it (§2.4.1).
pub(crate) struct TreeOrder<N> {
    /// The root of each tree placed, in tree order; `None` until a tree is
    /// placed, so that a context that never places one holds a null pointer.
    // The box keeps this field of every dynamic context one pointer wide,
    // where a `Vec` takes three words to set up and drop in every evaluation.
    #[allow(clippy::box_collection)]
    roots: Option<Box<Vec<N>>>,
}

impl<N> Default for TreeOrder<N> {
    fn default() -> Self {
        Self { roots: None }
    }
}

impl<N: DomNavigator> TreeOrder<N> {
    /// The rank of the tree of each node of `items`, after placing the trees
    /// not placed yet in the order of their first node in `items`.
    fn ranks(&mut self, items: &[XmlItem<N>]) -> Vec<usize> {
        let roots: Vec<N> = items
            .iter()
            .map(|item| {
                let mut root = node(item).clone();
                root.move_to_root();
                root
            })
            .collect();
        let placed = self.roots.get_or_insert_with(Box::default);
        for root in &roots {
            if !placed.iter().any(|tree| tree.is_same_position(root)) {
                let at = placed
                    .iter()
                    .position(|tree| root.compare_position(tree) == XmlNodeOrder::Before)
                    .unwrap_or(placed.len());
                placed.insert(at, root.clone());
            }
        }
        roots
            .iter()
            .map(|root| {
                placed
                    .iter()
                    .position(|tree| tree.is_same_position(root))
                    .expect("every tree is placed above")
            })
            .collect()
    }
}

/// Sort `items`, all nodes, in document order. The sort is stable: nodes at
/// the same position keep their input order.
///
/// When the navigator orders every pair the sort compares, its order is the
/// result, at no extra cost. When it answers [`XmlNodeOrder::Unknown`] for a
/// pair, `items` are sorted again from their input order: by the rank of
/// their tree in `trees` (placing the trees not placed yet), and within a
/// tree by the navigator.
///
/// # Panics
///
/// Panics if an item is an atomic value (the callers sort nodes only).
pub(crate) fn sort_in_document_order<N: DomNavigator>(
    items: &mut [XmlItem<N>],
    trees: &mut TreeOrder<N>,
) {
    let mut unordered = false;
    let sorted = TimSort::sort(items.to_vec(), |x, y| {
        match node(x).compare_position(node(y)) {
            XmlNodeOrder::Before => Ordering::Less,
            XmlNodeOrder::After => Ordering::Greater,
            XmlNodeOrder::Same => Ordering::Equal,
            XmlNodeOrder::Unknown => {
                unordered = true;
                Ordering::Equal
            }
        }
    });
    let sorted = if unordered {
        by_tree(items, trees)
    } else {
        sorted
    };
    for (slot, item) in items.iter_mut().zip(sorted) {
        *slot = item;
    }
}

/// `items` sorted by the rank of their tree, then within a tree by the
/// navigator's order (stable). Only for a navigator that answers
/// [`XmlNodeOrder::Unknown`], so kept out of the sort's code.
#[cold]
#[inline(never)]
fn by_tree<N: DomNavigator>(items: &[XmlItem<N>], trees: &mut TreeOrder<N>) -> Vec<XmlItem<N>> {
    let ranks = trees.ranks(items);
    let order = TimSort::sort((0..items.len()).collect::<Vec<usize>>(), |&x, &y| {
        ranks[x].cmp(&ranks[y]).then_with(|| {
            match node(&items[x]).compare_position(node(&items[y])) {
                XmlNodeOrder::Before => Ordering::Less,
                XmlNodeOrder::After => Ordering::Greater,
                XmlNodeOrder::Same | XmlNodeOrder::Unknown => Ordering::Equal,
            }
        })
    });
    order
        .into_iter()
        .map(|index| items[index].clone())
        .collect()
}

/// The node of an item that is a node.
fn node<N: DomNavigator>(item: &XmlItem<N>) -> &N {
    match item {
        XmlItem::Node(node) => node,
        XmlItem::Atomic(_) => panic!("Cannot compare non-node items in document order (XPTY0004)"),
    }
}
