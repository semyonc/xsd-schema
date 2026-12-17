//! A finished index from strings to lists, held by an arena.

use std::collections::HashMap;
use std::mem;

use ahash::RandomState;
use bumpalo::Bump;

/// No entry: an empty bucket, the end of a chain. No entry has this place,
/// because no slice is that long. The places are not `u32`s as node numbers
/// are: one attribute may hold any number of IDREF tokens, so there may be
/// more keys than nodes.
const NONE: usize = usize::MAX;

/// What a `HashMap<Box<str>, _>` of lists becomes when a document is finished:
/// a chained hash table whose keys, lists and buckets are all in the arena, so
/// that it has no destructor (see
/// [`DraftDocument::finish`](super::draft::DraftDocument::finish)).
///
/// A hash table and not a sorted slice: sorting the ids of a large document
/// costs more than filling the table, and a lookup would read a key per
/// halving. The hasher is keyed, because the keys come from the document.
pub(crate) struct ArenaIndex<'a, T> {
    hasher: RandomState,
    /// The first entry of each bucket: a power of two of them, or none at all
    /// for an index without entries.
    buckets: &'a [usize],
    entries: &'a [Entry<'a, T>],
}

struct Entry<'a, T> {
    key: &'a str,
    values: &'a [T],
    /// The next entry of the bucket.
    next: usize,
}

impl<'a, T: Copy> ArenaIndex<'a, T> {
    /// Moves `map` into `arena`; `list` gives the list of one of its values.
    pub(crate) fn new<V>(
        arena: &'a Bump,
        map: HashMap<Box<str>, V>,
        list: impl Fn(&V) -> &[T],
    ) -> Self {
        if map.is_empty() {
            // Most documents have no ids: no seeding, no allocation.
            return Self {
                hasher: RandomState::with_seeds(0, 0, 0, 0),
                buckets: &[],
                entries: &[],
            };
        }
        let hasher = RandomState::new();
        let buckets = arena.alloc_slice_fill_copy(map.len().next_power_of_two(), NONE);
        let mask = buckets.len() - 1;
        let mut items = map.iter();
        let entries = arena.alloc_slice_fill_with(map.len(), |at| {
            let (key, value) = items.next().expect("one item per entry");
            let bucket = &mut buckets[hasher.hash_one(&**key) as usize & mask];
            Entry {
                key: arena.alloc_str(key),
                values: arena.alloc_slice_copy(list(value)),
                next: mem::replace(bucket, at),
            }
        });
        Self {
            hasher,
            buckets,
            entries,
        }
    }

    /// The list filed under `key`.
    pub(crate) fn get(&self, key: &str) -> Option<&'a [T]> {
        if self.buckets.is_empty() {
            return None;
        }
        let mask = self.buckets.len() - 1;
        let mut at = self.buckets[self.hasher.hash_one(key) as usize & mask];
        while at != NONE {
            let entry = &self.entries[at];
            if entry.key == key {
                return Some(entry.values);
            }
            at = entry.next;
        }
        None
    }

    /// The number of keys.
    #[cfg(test)]
    pub(crate) fn len(&self) -> usize {
        self.entries.len()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn index(arena: &Bump, map: HashMap<Box<str>, Vec<u32>>) -> ArenaIndex<'_, u32> {
        ArenaIndex::new(arena, map, |list| list)
    }

    #[test]
    fn an_empty_index_takes_nothing_and_finds_nothing() {
        let arena = Bump::new();
        let index = index(&arena, HashMap::new());
        assert_eq!(index.get("a"), None);
        assert_eq!(index.get(""), None);
        assert_eq!(index.len(), 0);
        assert_eq!(arena.allocated_bytes(), 0);
    }

    #[test]
    fn every_key_is_found_with_its_list() {
        // One key, a power of two, and counts next to one.
        for count in [1u32, 2, 3, 64, 65, 1_000] {
            let arena = Bump::new();
            let map: HashMap<Box<str>, Vec<u32>> = (0..count)
                .map(|i| (format!("k{i}").into(), (0..=i % 3).map(|n| i + n).collect()))
                .collect();
            let index = index(&arena, map.clone());
            assert_eq!(index.len(), map.len());
            for (key, list) in &map {
                assert_eq!(index.get(key), Some(list.as_slice()), "{key} of {count}");
            }
            assert_eq!(index.get("k"), None);
            assert_eq!(index.get(&format!("k{count}")), None);
        }
    }

    #[test]
    fn the_index_has_no_destructor() {
        assert!(!mem::needs_drop::<ArenaIndex<'static, u32>>());
    }
}
