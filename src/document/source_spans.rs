//! Per-node source span tracking for the document buffer.
//!
//! [`NodeSourceSpans`] maps node references to byte ranges in the original
//! XML source, enabling error messages that point to the exact location.

use std::collections::BTreeMap;

use bumpalo::Bump;

use crate::parser::location::SourceSpan;

/// The spans of 64 consecutive nodes; `known` has the bit of each recorded one.
#[derive(Debug)]
struct SpanPage {
    known: u64,
    spans: [SourceSpan; SpanPage::NODES as usize],
}

impl SpanPage {
    const NODES: u32 = u64::BITS;

    const EMPTY: Self = Self {
        known: 0,
        spans: [SourceSpan { start: 0, end: 0 }; Self::NODES as usize],
    };

    /// The number of the page `node_ref` is on.
    #[inline]
    fn number(node_ref: u32) -> u32 {
        node_ref / Self::NODES
    }

    /// The place of `node_ref` on its page, and its bit.
    #[inline]
    fn place(node_ref: u32) -> (usize, u64) {
        let slot = node_ref % Self::NODES;
        (slot as usize, 1 << slot)
    }

    #[inline]
    fn get(&self, node_ref: u32) -> Option<SourceSpan> {
        let (slot, bit) = Self::place(node_ref);
        (self.known & bit != 0).then(|| self.spans[slot])
    }
}

/// Mapping from node ref → [`SourceSpan`] (byte range in the source document).
///
/// Only populated when [`BufferDocumentOptions::track_source_locations`](super::BufferDocumentOptions::track_source_locations)
/// is enabled.
#[derive(Debug, Default)]
pub struct NodeSourceSpans {
    /// The page recorded on last, and its number. Elements are recorded as they
    /// end, an inner one before its parent, so the next one is nearly always on
    /// this page and costs no search.
    current: Option<(u32, Box<SpanPage>)>,
    /// The other pages, by number.
    pages: BTreeMap<u32, Box<SpanPage>>,
    len: usize,
}

impl NodeSourceSpans {
    /// Creates a new empty span table.
    pub fn new() -> Self {
        Self::default()
    }

    /// Records (or overwrites) the source span for `node_ref`.
    pub fn set(&mut self, node_ref: u32, span: SourceSpan) {
        let number = SpanPage::number(node_ref);
        let page = match &mut self.current {
            Some((at, page)) if *at == number => page,
            _ => self.turn_to(number),
        };
        let (slot, bit) = SpanPage::place(node_ref);
        let added = page.known & bit == 0;
        page.known |= bit;
        page.spans[slot] = span;
        self.len += usize::from(added);
    }

    /// Makes the page `number` the current one, an empty one if it is new.
    fn turn_to(&mut self, number: u32) -> &mut SpanPage {
        if let Some((at, page)) = self.current.take() {
            self.pages.insert(at, page);
        }
        let page = self.pages.remove(&number);
        let page = page.unwrap_or_else(|| Box::new(SpanPage::EMPTY));
        &mut self.current.insert((number, page)).1
    }

    /// Returns the source span for `node_ref`, if recorded.
    pub fn get(&self, node_ref: u32) -> Option<SourceSpan> {
        let number = SpanPage::number(node_ref);
        match &self.current {
            Some((at, page)) if *at == number => page.get(node_ref),
            _ => self.pages.get(&number)?.get(node_ref),
        }
    }

    /// Returns the number of nodes with recorded spans.
    pub fn len(&self) -> usize {
        self.len
    }

    /// Returns `true` if no spans have been recorded.
    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    /// The spans of a finished document. Each page is freed once it is copied,
    /// so there are never two whole tables in memory.
    pub(crate) fn finish(mut self, arena: &Bump) -> SpansView<'_> {
        self.pages.extend(self.current);
        let mut pages = self.pages.into_iter();
        SpansView(arena.alloc_slice_fill_with(pages.len(), |_| {
            let (number, page) = pages.next().expect("one item per page");
            let mut left = page.known;
            let spans = arena.alloc_slice_fill_with(page.known.count_ones() as usize, |_| {
                let slot = left.trailing_zeros();
                left &= left - 1;
                page.spans[slot as usize]
            });
            FinishedPage {
                number,
                known: page.known,
                spans,
            }
        }))
    }
}

/// A [`SpanPage`] with the recorded spans only: most nodes of a document with
/// many attributes have none.
struct FinishedPage<'a> {
    number: u32,
    known: u64,
    /// One for each bit of `known`, from the lowest.
    spans: &'a [SourceSpan],
}

/// The pages of a finished document's spans, in the order of their numbers
/// (see [`NodeSourceSpans`]).
#[derive(Clone, Copy)]
pub(crate) struct SpansView<'a>(&'a [FinishedPage<'a>]);

impl SpansView<'_> {
    /// See [`NodeSourceSpans::get`].
    pub(crate) fn get(self, node_ref: u32) -> Option<SourceSpan> {
        let number = SpanPage::number(node_ref);
        let at = self.0.binary_search_by_key(&number, |page| page.number);
        let page = &self.0[at.ok()?];
        let (_, bit) = SpanPage::place(node_ref);
        (page.known & bit != 0).then(|| page.spans[(page.known & (bit - 1)).count_ones() as usize])
    }

    /// See [`NodeSourceSpans::is_empty`].
    pub(crate) fn is_empty(self) -> bool {
        self.0.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn new_table_is_empty() {
        let spans = NodeSourceSpans::new();
        assert!(spans.is_empty());
        assert_eq!(spans.len(), 0);
    }

    #[test]
    fn set_get_round_trip() {
        let mut spans = NodeSourceSpans::new();
        let span = SourceSpan::new(10, 25);
        spans.set(3, span);
        assert_eq!(spans.get(3), Some(span));
    }

    #[test]
    fn unrecorded_node_returns_none() {
        let spans = NodeSourceSpans::new();
        assert_eq!(spans.get(42), None);
    }

    #[test]
    fn set_overwrites_previous() {
        let mut spans = NodeSourceSpans::new();
        spans.set(1, SourceSpan::new(0, 10));
        spans.set(1, SourceSpan::new(5, 20));
        assert_eq!(spans.get(1), Some(SourceSpan::new(5, 20)));
    }

    #[test]
    fn a_finished_list_reads_as_the_table() {
        let mut spans = NodeSourceSpans::new();
        // Recorded as elements end: an inner one before its parent.
        for node in [7, 3, 900, 1, 40] {
            spans.set(node, SourceSpan::new(node as usize, 1_000));
        }
        let arena = Bump::new();
        let recorded: Vec<_> = (0..1_000).map(|node| spans.get(node)).collect();
        let view = spans.finish(&arena);
        assert!(!view.is_empty());
        for (node, span) in recorded.into_iter().enumerate() {
            assert_eq!(view.get(node as u32), span, "{node}");
        }
        assert!(NodeSourceSpans::new().finish(&arena).is_empty());
    }

    /// Whatever the order, numbers far apart included, the table and the
    /// finished list answer as a map does.
    #[test]
    fn any_order_of_recording_reads_back() {
        let parents_last = (0..1_000).rev();
        let records_of_100 = (0..10).flat_map(|r| (1..100).chain([0]).map(move |n| r * 100 + n));
        let far_apart = [5, u32::MAX, 64, 63, 5, 1 << 20, u32::MAX, 64];
        let orders: [Vec<u32>; 3] = [
            parents_last.collect(),
            records_of_100.collect(),
            far_apart.into(),
        ];
        for order in orders {
            let mut spans = NodeSourceSpans::new();
            let mut expected = std::collections::HashMap::new();
            for (at, &node) in order.iter().enumerate() {
                let span = SourceSpan::new(at, at + 7);
                spans.set(node, span);
                expected.insert(node, span);
                assert_eq!(spans.get(node), Some(span));
                assert_eq!(spans.len(), expected.len());
            }
            let asked = || order.iter().flat_map(|&n| [n, n ^ 1, n ^ 64]);
            for node in asked() {
                assert_eq!(spans.get(node), expected.get(&node).copied(), "{node}");
            }
            let arena = Bump::new();
            let view = spans.finish(&arena);
            for node in asked() {
                assert_eq!(view.get(node), expected.get(&node).copied(), "{node}");
            }
        }
    }

    #[test]
    fn multiple_nodes_independent() {
        let mut spans = NodeSourceSpans::new();
        spans.set(0, SourceSpan::new(0, 10));
        spans.set(1, SourceSpan::new(10, 20));
        spans.set(2, SourceSpan::new(20, 30));

        assert_eq!(spans.get(0), Some(SourceSpan::new(0, 10)));
        assert_eq!(spans.get(1), Some(SourceSpan::new(10, 20)));
        assert_eq!(spans.get(2), Some(SourceSpan::new(20, 30)));
        assert_eq!(spans.len(), 3);
    }
}
