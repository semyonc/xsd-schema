use bumpalo::Bump;

/// Arena-allocated string pool.
///
/// Index 0 is a sentinel representing the empty string (no entry is stored for it).
/// All stored strings receive 1-based indices.
pub struct StringStore<'a> {
    arena: &'a Bump,
    values: Vec<&'a str>,
}

impl<'a> StringStore<'a> {
    /// Creates a new empty string store backed by the given arena.
    pub fn new(arena: &'a Bump) -> Self {
        Self {
            arena,
            values: Vec::new(),
        }
    }

    /// Stores a string and returns its 1-based index.
    ///
    /// The string is copied into the arena, whatever its length.
    pub fn store(&mut self, s: &str) -> u32 {
        self.values.push(self.arena.alloc_str(s));
        self.values.len() as u32 // 1-based
    }

    /// Releases spare capacity in the index vector, which grows geometrically
    /// and so can hold up to ~2× the entries it needs. The arena (the string
    /// bytes) is untouched.
    pub fn shrink_to_fit(&mut self) {
        self.values.shrink_to_fit();
    }

    /// Returns the string at the given index.
    ///
    /// Index 0 returns `""` (empty-string sentinel).
    /// Other indices are 1-based into the internal storage.
    ///
    /// # Panics
    ///
    /// Panics if `idx` is out of range (greater than the number of stored strings).
    pub fn get(&self, idx: u32) -> &str {
        StringsView(&self.values).get(idx)
    }

    /// The strings of a finished document, their list in the arena too.
    pub(crate) fn finish(self) -> StringsView<'a> {
        StringsView(self.arena.alloc_slice_copy(&self.values))
    }
}

/// The strings of a document (see [`StringStore`]).
#[derive(Clone, Copy)]
pub(crate) struct StringsView<'a>(&'a [&'a str]);

impl<'a> StringsView<'a> {
    /// See [`StringStore::get`].
    #[inline]
    pub(crate) fn get(self, idx: u32) -> &'a str {
        if idx == 0 {
            return "";
        }
        self.0[(idx - 1) as usize]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn store_and_retrieve_short_string() {
        let arena = Bump::new();
        let mut store = StringStore::new(&arena);
        let idx = store.store("hello");
        assert_eq!(idx, 1);
        assert_eq!(store.get(idx), "hello");
    }

    #[test]
    fn store_and_retrieve_long_string() {
        let arena = Bump::new();
        let mut store = StringStore::new(&arena);
        let long = "x".repeat(100);
        let idx = store.store(&long);
        assert_eq!(idx, 1);
        assert_eq!(store.get(idx), long);
    }

    #[test]
    fn index_zero_returns_empty() {
        let arena = Bump::new();
        let store = StringStore::new(&arena);
        assert_eq!(store.get(0), "");
    }

    #[test]
    fn sequential_one_based_indices() {
        let arena = Bump::new();
        let mut store = StringStore::new(&arena);
        let i1 = store.store("a");
        let i2 = store.store("bb");
        let i3 = store.store("ccc");
        assert_eq!(i1, 1);
        assert_eq!(i2, 2);
        assert_eq!(i3, 3);
        assert_eq!(store.get(1), "a");
        assert_eq!(store.get(2), "bb");
        assert_eq!(store.get(3), "ccc");
    }

    #[test]
    fn store_empty_string() {
        let arena = Bump::new();
        let mut store = StringStore::new(&arena);
        let idx = store.store("");
        assert_eq!(idx, 1);
        assert_eq!(store.get(idx), "");
    }

    #[test]
    fn a_finished_list_reads_as_the_store() {
        let arena = Bump::new();
        let mut store = StringStore::new(&arena);
        let strings = ["a".to_string(), String::new(), "b".repeat(10_000)];
        let indices: Vec<u32> = strings.iter().map(|s| store.store(s)).collect();
        let view = store.finish();
        assert_eq!(view.get(0), "");
        for (idx, s) in indices.into_iter().zip(&strings) {
            assert_eq!(view.get(idx), s);
        }
    }
}
