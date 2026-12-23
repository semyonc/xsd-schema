//! Internal fast content-model execution backends for [`ValidationRuntime`](super::ValidationRuntime).
//!
//! Keeps all public types ([`CompiledContentModel`](super::CompiledContentModel),
//! [`ContentValidatorState`](super::ContentValidatorState),
//! [`ActiveStates`](crate::compiler::ActiveStates)) unchanged while accelerating
//! per-element content-model execution inside the runtime:
//!
//! 1. **Steps by name, then a [`ContentDfa`]**: a counter-free NFA without
//!    wildcards or open content steps from the child's name to the states
//!    whose term accepts it ([`TermNames`]), and not by asking every state of
//!    its frontier. Once a model has taken [`DFA_AFTER_STEPS`] such steps it
//!    is determinized (a `OnceLock` on `FastContentModel::SimpleNfa`), and
//!    its elements run on the DFA, the open ones from their next step. So
//!    `SchemaValidator::new` builds no DFA and a type a validator meets a
//!    few times never gets one. In a DFA each child transition is a single
//!    `u32` state update over dense parallel arrays (`edge_names`,
//!    `edge_ns`, `edge_targets`). Small substitution groups become names
//!    and edges; a model that references more than [`MAX_DFA_SUBST_NAMES`]
//!    group names stays on the reference NFA step, where a group is one
//!    hash lookup. A model too wide for the DFA budgets (a hundred optional
//!    elements in a row) goes on by name.
//! 2. **Inline counted NFA (`InlineConfig`) + bounded [`LazyDfa`]**: scalar
//!    counted NFAs with `1..=4` counters store counter values inline in a
//!    20-byte `Copy` [`InlineConfig`] instead of `Box<[u32]>`, share the
//!    counter-transition, dominance, and limit helpers from `compiler::nfa`,
//!    run a fused single-pass advance with `ahash` and a runtime-owned
//!    [`CountedScratch`], and memoize visited frontiers in a dense, state-
//!    and config-bounded [`LazyDfa`], which the validator keeps between its
//!    runs ([`LazyDfaPool`]).
//! 3. **Borrowed fallback (`FastContentModel::Nfa` / `AllGroup`)**: states hold
//!    a `u32` model index into `PreparedContentModels` instead of cloning and
//!    dropping `Arc<NfaTable>` / `Arc<AllGroupModel>` on every element, and
//!    share the open-content and `xs:all` stepping helpers from `content.rs`.
//!
//! Every backend must behave exactly as `ContentValidatorState` does; the
//! tests of this module step the two side by side, on hand-built models and
//! on randomly generated ones.

use std::collections::hash_map::Entry;
use std::collections::{HashMap, HashSet};
use std::hash::BuildHasherDefault;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex, OnceLock, PoisonError};

use ahash::AHasher;

use crate::compiler::{
    check_config_limit, check_work_limit, dominates, nfa_term_matches, step_counter_transition,
    ActiveStates, AllGroupModel, AllGroupState, ContentModelLimitExceeded, CounterId, MatchInfo,
    NfaTable, NfaTerm, StateId, StateSet, SubstitutionGroupMap, TransitionKind,
};
use crate::ids::{ElementKey, NameId, TypeKey};
use crate::schema::model::XsdVersion;

use super::content::{
    advance_all_group_state, all_group_expected_elements, all_group_is_complete,
    open_content_allows, try_open_content_fallback, CompiledContentModel, ElementMatchInfo,
    OpenContentInfo,
};

type FastHashMap<K, V> = HashMap<K, V, BuildHasherDefault<AHasher>>;
type FastHashSet<T> = HashSet<T, BuildHasherDefault<AHasher>>;
type ExpectedTerm = (NameId, Option<NameId>, Option<ElementKey>);

/// Maximum DFA states built for one counter-free content model.
/// A model over this budget, or one of the next two, has no DFA and goes on
/// stepping by name ([`TermNames::advance`]).
pub(crate) const MAX_DFA_STATES: usize = 512;

/// Maximum total DFA transitions built for one counter-free content model.
pub(crate) const MAX_DFA_EDGES: usize = 4096;

/// Maximum term visits of one DFA build. Expanding a DFA state visits every
/// name each of its NFA states accepts, so this bounds the work of a build
/// for a model that repeats one name in many places and therefore has few
/// edges.
pub(crate) const MAX_DFA_TERM_VISITS: usize = 2 * MAX_DFA_EDGES;

/// Maximum substitution-group names, over all element terms of one
/// counter-free content model, that the DFA expands into edges
/// ([`is_dfa_eligible`]).
pub(crate) const MAX_DFA_SUBST_NAMES: usize = 64;

/// How many child steps a counter-free model takes by name
/// ([`TermNames::advance`]) before it gets a [`ContentDfa`]. A step by name
/// costs a little more than a DFA step and a DFA costs a few hundred of
/// them to build, so a type a validator meets a few times never pays for
/// one.
pub(crate) const DFA_AFTER_STEPS: u32 = 128;

/// Maximum inline counter slots stored directly inside [`InlineConfig`].
pub(crate) const MAX_INLINE_COUNTERS: usize = 4;

/// Maximum cached states of a [`LazyDfa`] during one run. When a single
/// element visits more distinct frontiers (e.g. a 990-element bounded list),
/// it spills seamlessly into the zero-alloc `InlineCounted` path.
///
/// The three bounds of a run are twice what a [`LazyDfa`] may hold to be kept
/// for the next run ([`LazyDfa::fits_kept_bounds`]), so one that a run
/// inherits has at least the room of a new one with the kept bounds.
pub(crate) const MAX_LAZY_DFA_STATES: usize = 2 * MAX_KEPT_LAZY_DFA_STATES;

/// Maximum total [`InlineConfig`] entries cached in one [`LazyDfa`] during
/// one run (~160 KB), bounding per-model memory even when individual
/// frontiers are wide.
pub(crate) const MAX_LAZY_DFA_CONFIGS: usize = 2 * MAX_KEPT_LAZY_DFA_CONFIGS;

/// Maximum memoized edges of one [`LazyDfa`] state during one run. The edges
/// of a state are scanned linearly, and a counted model that references a
/// substitution group can see as many distinct child names as the group has
/// members; past this bound a step is computed again instead of being
/// remembered.
const MAX_LAZY_DFA_STATE_EDGES: usize = 2 * MAX_KEPT_LAZY_DFA_STATE_EDGES;

/// The most states, [`InlineConfig`] entries, and edges of one state a
/// [`LazyDfa`] may hold at the end of a run to be kept for the next one.
const MAX_KEPT_LAZY_DFA_STATES: usize = 256;
const MAX_KEPT_LAZY_DFA_CONFIGS: usize = 4096;
const MAX_KEPT_LAZY_DFA_STATE_EDGES: usize = 32;

/// How many [`LazyDfaCache`]s a validator keeps between runs: one serves
/// runs that follow each other, the others runs that overlap.
const MAX_POOLED_LAZY_CACHES: usize = 4;

/// The most memory, by [`LazyDfa::size_estimate`], of a [`LazyDfaCache`] a
/// validator keeps between runs.
const MAX_POOLED_LAZY_BYTES: usize = 1 << 20;

/// Linear-scan threshold for DFA outgoing edges before switching to binary search.
const LINEAR_EDGE_THRESHOLD: usize = 16;

// ============================================================================
// Bounded DFA for counter-free, wildcard-free NFAs, built for a busy model
// ============================================================================

#[derive(Debug, Clone, Copy)]
struct DfaState {
    edges_start: u32,
    edges_len: u16,
    accepting: bool,
}

#[derive(Debug, Clone, Copy)]
struct DfaTarget {
    next: u32,
    element_key: Option<ElementKey>,
    resolved_type: Option<TypeKey>,
}

/// Compact deterministic automaton compiled from an eligible counter-free
/// NFA ([`is_dfa_eligible`]: no wildcards, no open content, few
/// substitution-group names) once the model has taken [`DFA_AFTER_STEPS`]
/// steps by name ([`busy_model_dfa`]).
///
/// Parallel arrays keep the hot edge-name scan dense (`NameId` is 4 bytes, so
/// 16 names fit in one 64-byte cache line).
#[derive(Debug, Clone)]
pub(crate) struct ContentDfa {
    states: Box<[DfaState]>,
    edge_names: Box<[NameId]>,
    edge_ns: Box<[Option<NameId>]>,
    edge_targets: Box<[DfaTarget]>,
    /// Per state, the NFA states it stands for that carry a term (and the
    /// accept state): what `ValidationRuntime::get_expected_elements` lists.
    state_sets: Box<[StateSet]>,
    /// The NFA states `state_sets` are made of ([`DfaStates::significant`]).
    significant: StateSet,
}

#[inline]
fn name_sort_key(name: NameId, ns: Option<NameId>) -> (u32, Option<u32>) {
    (name.0, ns.map(|id| id.0))
}

/// Wrapper around [`StateSet`] implementing `Hash` consistently with
/// `StateSet`'s `PartialEq` (ignoring trailing zero words across `Inline`/`Heap`).
#[derive(Clone, PartialEq, Eq)]
struct StateSetKey(StateSet);

impl std::hash::Hash for StateSetKey {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        let words = state_set_words(&self.0);
        let mut end = words.len();
        while end > 0 && words[end - 1] == 0 {
            end -= 1;
        }
        end.hash(state);
        for &w in &words[..end] {
            w.hash(state);
        }
    }
}

/// Whether `nfa` may be determinized: counter-free, no wildcard, and at most
/// [`MAX_DFA_SUBST_NAMES`] substitution-group names over all its element
/// terms.
///
/// A term whose declaration heads a substitution group accepts every name of
/// the group, so its DFA states get one edge per name. Small groups are
/// expanded that way; a model that references a large one (an XBRL taxonomy
/// has thousands of members) stays on the NFA path, where the group is one
/// hash lookup.
fn is_dfa_eligible(
    nfa: &NfaTable,
    initial: &ActiveStates,
    subst_groups: Option<&SubstitutionGroupMap>,
) -> bool {
    if nfa.has_counters() || !matches!(initial, ActiveStates::Simple(_)) {
        return false;
    }
    let mut subst_names = 0usize;
    for st in &nfa.states {
        match &st.term {
            Some(NfaTerm::Wildcard { .. }) => return false,
            Some(NfaTerm::Element {
                element_key: Some(key),
                ..
            }) => {
                if let Some(names) = subst_groups.and_then(|sg| sg.get(key)) {
                    subst_names += names.len();
                    if subst_names > MAX_DFA_SUBST_NAMES {
                        return false;
                    }
                }
            }
            _ => {}
        }
    }
    true
}

/// The words of a [`StateSet`], whichever its representation.
#[inline]
fn state_set_words(set: &StateSet) -> &[u64] {
    match set {
        StateSet::Inline(words) => words,
        StateSet::Heap(words) => words,
    }
}

/// `set &= mask`.
fn retain_states(set: &mut StateSet, mask: &StateSet) {
    let mask = state_set_words(mask);
    let words: &mut [u64] = match set {
        StateSet::Inline(words) => words,
        StateSet::Heap(words) => words,
    };
    for (i, word) in words.iter_mut().enumerate() {
        *word &= mask.get(i).copied().unwrap_or(0);
    }
}

/// The DFA states found so far by [`ContentDfa::try_build`].
struct DfaStates {
    /// The NFA states that decide how a set behaves: those with a term, and
    /// the accept state.
    significant: StateSet,
    /// One set per DFA state, cut down to `significant`; the index is the
    /// state id.
    sets: Vec<StateSet>,
    ids: FastHashMap<StateSetKey, u32>,
}

/// What [`DfaStates::state_for`] found.
enum DfaStateFor {
    State(u32),
    /// The set is empty: the reference state rejects the child.
    Nothing,
    /// One state more than [`MAX_DFA_STATES`].
    OverBudget,
}

impl DfaStates {
    fn new(nfa: &NfaTable) -> Self {
        let mut significant = StateSet::with_capacity_for(nfa.state_count());
        significant.insert(nfa.accept_state);
        let mut terms = 0usize;
        for st in &nfa.states {
            if st.term.is_some() {
                significant.insert(st.id);
                terms += 1;
            }
        }
        // One state per term and the initial one, unless two terms of a
        // state accept one name.
        let likely = (terms + 1).min(MAX_DFA_STATES);
        DfaStates {
            significant,
            sets: Vec::with_capacity(likely),
            ids: FastHashMap::with_capacity_and_hasher(likely, Default::default()),
        }
    }

    /// The DFA state of the closure-closed NFA state set `set`.
    ///
    /// Two sets with the same term-bearing states and the same answer for
    /// the accept state are one DFA state. The other members of a closed set
    /// are epsilon states: they accept no child, list no expected element and
    /// do not decide completeness, and the next set is the union of the
    /// successor sets of the term-bearing states alone. In `(a | b | c)*`
    /// every branch leaves a different epsilon state behind, so without this
    /// each name would lead to a state of its own with all the edges again.
    fn state_for(&mut self, mut set: StateSet) -> DfaStateFor {
        if set.is_empty() {
            return DfaStateFor::Nothing;
        }
        retain_states(&mut set, &self.significant);
        match self.ids.entry(StateSetKey(set)) {
            Entry::Occupied(slot) => DfaStateFor::State(*slot.get()),
            Entry::Vacant(slot) => {
                if self.sets.len() >= MAX_DFA_STATES {
                    return DfaStateFor::OverBudget;
                }
                let id = self.sets.len() as u32;
                self.sets.push(slot.key().0.clone());
                slot.insert(id);
                DfaStateFor::State(id)
            }
        }
    }
}

/// One name an element term of an NFA accepts.
#[derive(Debug, Clone, Copy)]
struct TermName {
    name: NameId,
    namespace: Option<NameId>,
    /// The NFA state of the term.
    state: StateId,
    /// What a match reports: the term's declaration and type when `name` is
    /// the term's own name, nothing when the term accepts it as a member of
    /// the substitution group its declaration heads.
    element_key: Option<ElementKey>,
    resolved_type: Option<TypeKey>,
}

/// Every name the element terms of a counter-free, wildcard-free NFA accept:
/// a term's own name, or the names of the substitution group its declaration
/// heads (the rule of `compiler::nfa::term_matches`).
///
/// A model steps by it ([`Self::advance`]) until it has a DFA, and
/// [`ContentDfa::try_build`] reads it.
#[derive(Debug)]
pub(crate) struct TermNames {
    /// In `name_sort_key` order and, within one name, by state.
    entries: Vec<TermName>,
    /// The `entries` indices of NFA state `s`, ascending:
    /// `of_state[first[s]..first[s + 1]]`.
    first: Vec<u32>,
    of_state: Vec<u32>,
}

impl TermNames {
    /// `None` when a term is not an element term.
    fn new(nfa: &NfaTable, subst_groups: Option<&SubstitutionGroupMap>) -> Option<Self> {
        let mut entries: Vec<TermName> = Vec::with_capacity(nfa.state_count());
        for st in &nfa.states {
            match &st.term {
                None => {}
                Some(NfaTerm::Element {
                    name,
                    namespace,
                    element_key,
                    resolved_type,
                }) => {
                    let group = element_key
                        .as_ref()
                        .and_then(|key| subst_groups.and_then(|sg| sg.get(key)));
                    match group {
                        Some(names) => entries.extend(names.iter().map(|&(n, ns)| {
                            let own = n == *name && ns == *namespace;
                            TermName {
                                name: n,
                                namespace: ns,
                                state: st.id,
                                element_key: if own { *element_key } else { None },
                                resolved_type: if own { *resolved_type } else { None },
                            }
                        })),
                        None => entries.push(TermName {
                            name: *name,
                            namespace: *namespace,
                            state: st.id,
                            element_key: *element_key,
                            resolved_type: *resolved_type,
                        }),
                    }
                }
                Some(_) => return None,
            }
        }
        entries.sort_unstable_by_key(|e| (name_sort_key(e.name, e.namespace), e.state));

        // A counting sort of the indices by state. `first[s + 2]` counts the
        // entries of state `s`, then `first[s + 1]` is where they start, and
        // filling them in moves it to where they end, so that at last
        // `first[s]` is where they start.
        let mut first = vec![0u32; nfa.state_count() + 2];
        for e in &entries {
            first[e.state as usize + 2] += 1;
        }
        for s in 2..first.len() {
            first[s] += first[s - 1];
        }
        let mut of_state = vec![0u32; entries.len()];
        for (index, e) in entries.iter().enumerate() {
            let slot = &mut first[e.state as usize + 1];
            of_state[*slot as usize] = u32::try_from(index).ok()?;
            *slot += 1;
        }
        Some(TermNames {
            entries,
            first,
            of_state,
        })
    }

    /// The `entries` indices of NFA state `state`.
    #[inline]
    fn of(&self, state: StateId) -> &[u32] {
        let s = state as usize;
        &self.of_state[self.first[s] as usize..self.first[s + 1] as usize]
    }

    /// The step `ActiveStates::advance_element_with_info` takes from the
    /// closure-closed `states` on one child: what the match reports, and the
    /// next states (none when no term accepts the child).
    ///
    /// As there, the next states are the union of
    /// [`NfaTable::successor_closure`] over the states whose term accepts the
    /// name, and the lowest of those states says what the match reports. But
    /// that function asks every state of the frontier whether its term
    /// accepts the child, which is slow where the frontier is wide: after
    /// the fortieth of two hundred optional elements, a hundred and sixty
    /// states. This goes the other way, from the child's name to the few
    /// states whose term accepts it, and keeps those the frontier holds.
    fn advance(
        &self,
        nfa: &NfaTable,
        states: &StateSet,
        name: NameId,
        namespace: Option<NameId>,
    ) -> (MatchInfo, StateSet) {
        let key = name_sort_key(name, namespace);
        let start = self
            .entries
            .partition_point(|e| name_sort_key(e.name, e.namespace) < key);
        let mut info = MatchInfo::default();
        let mut next: Option<StateSet> = None;
        for e in &self.entries[start..] {
            if e.name != name || e.namespace != namespace {
                break;
            }
            if !states.contains(e.state) {
                continue;
            }
            let closure = nfa.successor_closure(e.state);
            match &mut next {
                None => {
                    info = MatchInfo {
                        element_key: e.element_key,
                        resolved_type: e.resolved_type,
                        process_contents: None,
                    };
                    next = Some(closure.clone());
                }
                Some(next) => next.union_with(closure),
            }
        }
        (info, next.unwrap_or_default())
    }
}

impl ContentDfa {
    /// Determinize an eligible counter-free NFA ([`is_dfa_eligible`]) by
    /// subset construction from its closure-closed initial states and the
    /// `names` its terms accept, within [`MAX_DFA_STATES`], [`MAX_DFA_EDGES`]
    /// and [`MAX_DFA_TERM_VISITS`]; `None` when the model outgrows one of
    /// them.
    ///
    /// A DFA state stands for a closure-closed set of NFA states
    /// ([`DfaStates::state_for`]). Its symbols are the names its element
    /// terms accept ([`TermNames`]).
    /// The target of a symbol is the union of [`NfaTable::successor_closure`]
    /// over the states whose term accepts it, which is the step
    /// `ActiveStates::advance_element_with_info` takes. The edge reports what
    /// that function reports: the declaration of the lowest-numbered
    /// accepting state when the symbol is that term's own name, and nothing
    /// when the term accepts it as a group member (the runtime then resolves
    /// the member).
    ///
    /// In a model that satisfies Unique Particle Attribution one state
    /// accepts a name, so the target is that state's own successor set, the
    /// same wherever the state is met: it is looked up once per NFA state.
    fn try_build(nfa: &NfaTable, init_set: &StateSet, names: &TermNames) -> Option<Self> {
        /// `target_of` entry of an NFA state not looked up yet.
        const UNKNOWN: u32 = u32::MAX;
        /// `target_of` entry of an NFA state with an empty successor set.
        const NO_TARGET: u32 = u32::MAX - 1;

        let mut found = DfaStates::new(nfa);
        match found.state_for(init_set.clone()) {
            DfaStateFor::State(_) => {}
            // No state at all: leave such a model to the NFA path.
            DfaStateFor::Nothing | DfaStateFor::OverBudget => return None,
        }
        // The DFA state of each NFA state's successor set.
        let mut target_of: Vec<u32> = vec![UNKNOWN; nfa.state_count()];

        let likely_states = found.sets.capacity();
        let mut dfa_states: Vec<DfaState> = Vec::with_capacity(likely_states);
        // Collected in one vector and split into the parallel arrays at the
        // end, at their final sizes.
        let mut edges: Vec<(NameId, Option<NameId>, DfaTarget)> =
            Vec::with_capacity((4 * likely_states).min(MAX_DFA_EDGES));

        // The `names.entries` indices of the DFA state being expanded: one
        // per (name, NFA state whose term accepts the name).
        let mut accepts: Vec<u32> = Vec::with_capacity(names.entries.len());
        let mut term_visits = 0usize;

        let mut cursor = 0usize;
        while cursor < found.sets.len() {
            let current = &found.sets[cursor];
            cursor += 1;
            let accepting = current.contains(nfa.accept_state);

            accepts.clear();
            for state_id in current.iter() {
                accepts.extend_from_slice(names.of(state_id));
            }
            term_visits += accepts.len();
            if term_visits > MAX_DFA_TERM_VISITS {
                return None;
            }
            // Edges leave in `name_sort_key` order (`advance` searches them),
            // and within one name the lowest NFA state comes first.
            accepts.sort_unstable();

            let edges_start = edges.len();
            let mut i = 0usize;
            while i < accepts.len() {
                // The first entry of a name is its lowest NFA state.
                let lowest = names.entries[accepts[i] as usize];
                let mut end = i + 1;
                while end < accepts.len() {
                    let other = &names.entries[accepts[end] as usize];
                    if other.name != lowest.name || other.namespace != lowest.namespace {
                        break;
                    }
                    end += 1;
                }
                let target = if end == i + 1 {
                    let known = target_of[lowest.state as usize];
                    if known == UNKNOWN {
                        let target =
                            match found.state_for(nfa.successor_closure(lowest.state).clone()) {
                                DfaStateFor::State(id) => id,
                                DfaStateFor::Nothing => NO_TARGET,
                                DfaStateFor::OverBudget => return None,
                            };
                        target_of[lowest.state as usize] = target;
                        target
                    } else {
                        known
                    }
                } else {
                    let mut next = StateSet::with_capacity_for(nfa.state_count());
                    for &index in &accepts[i..end] {
                        next.union_with(nfa.successor_closure(names.entries[index as usize].state));
                    }
                    match found.state_for(next) {
                        DfaStateFor::State(id) => id,
                        DfaStateFor::Nothing => NO_TARGET,
                        DfaStateFor::OverBudget => return None,
                    }
                };
                i = end;
                if target == NO_TARGET {
                    continue;
                }
                if edges.len() >= MAX_DFA_EDGES {
                    return None;
                }
                edges.push((
                    lowest.name,
                    lowest.namespace,
                    DfaTarget {
                        next: target,
                        element_key: lowest.element_key,
                        resolved_type: lowest.resolved_type,
                    },
                ));
            }

            dfa_states.push(DfaState {
                edges_start: u32::try_from(edges_start).ok()?,
                edges_len: u16::try_from(edges.len() - edges_start).ok()?,
                accepting,
            });
        }

        Some(ContentDfa {
            states: dfa_states.into_boxed_slice(),
            edge_names: edges.iter().map(|edge| edge.0).collect(),
            edge_ns: edges.iter().map(|edge| edge.1).collect(),
            edge_targets: edges.iter().map(|edge| edge.2).collect(),
            state_sets: found.sets.into_boxed_slice(),
            significant: found.significant,
        })
    }

    #[inline]
    pub(crate) fn is_accepting(&self, state: u32) -> bool {
        self.states[state as usize].accepting
    }

    #[inline]
    pub(crate) fn advance(
        &self,
        state: u32,
        name: NameId,
        namespace: Option<NameId>,
    ) -> Option<(u32, ElementMatchInfo)> {
        let st = self.states[state as usize];
        let start = st.edges_start as usize;
        let len = st.edges_len as usize;
        if len == 0 {
            return None;
        }
        let names = &self.edge_names[start..start + len];
        let idx = if len <= LINEAR_EDGE_THRESHOLD {
            let mut found = None;
            for (i, &n) in names.iter().enumerate() {
                if n == name && self.edge_ns[start + i] == namespace {
                    found = Some(start + i);
                    break;
                }
            }
            found?
        } else {
            let target_key = name_sort_key(name, namespace);
            let mut lo = 0usize;
            let mut hi = len;
            while lo < hi {
                let mid = lo + (hi - lo) / 2;
                let mid_key = name_sort_key(names[mid], self.edge_ns[start + mid]);
                match mid_key.cmp(&target_key) {
                    std::cmp::Ordering::Less => lo = mid + 1,
                    std::cmp::Ordering::Greater => hi = mid,
                    std::cmp::Ordering::Equal => {
                        lo = mid;
                        break;
                    }
                }
            }
            if lo < len && names[lo] == name && self.edge_ns[start + lo] == namespace {
                start + lo
            } else {
                return None;
            }
        };
        let target = self.edge_targets[idx];
        Some((
            target.next,
            ElementMatchInfo {
                element_key: target.element_key,
                resolved_type: target.resolved_type,
                process_contents: None,
            },
        ))
    }

    /// The state that stands for the closure-closed NFA state set `states`,
    /// for an element that began by name and goes on here. Every set the
    /// model can reach has one: the build followed the same steps.
    fn state_of(&self, states: &StateSet) -> Option<u32> {
        let mut key = states.clone();
        retain_states(&mut key, &self.significant);
        let state = self.state_sets.iter().position(|set| *set == key)?;
        u32::try_from(state).ok()
    }

    /// The element terms `state` expects, as the reference state lists them.
    pub(crate) fn expected_elements(&self, nfa: &NfaTable, state: u32) -> Vec<ExpectedTerm> {
        ActiveStates::Simple(self.state_sets[state as usize].clone()).expected_element_terms(nfa)
    }
}

// ============================================================================
// Inline counted NFA (`1..=4` counters) + bounded LazyDfa
// ============================================================================

/// Zero-allocation counted NFA configuration for models with at most
/// [`MAX_INLINE_COUNTERS`] counters. Unused counter slots are always `0`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) struct InlineConfig {
    pub(crate) state_id: StateId,
    pub(crate) counters: [u32; MAX_INLINE_COUNTERS],
}

impl InlineConfig {
    #[inline]
    fn with_state(self, new_state: StateId) -> Self {
        Self {
            state_id: new_state,
            counters: self.counters,
        }
    }

    #[inline]
    fn with_counter_set(mut self, new_state: StateId, counter_id: CounterId, value: u32) -> Self {
        self.state_id = new_state;
        self.counters[counter_id as usize] = value;
        self
    }

    #[inline]
    fn sort_key(&self) -> (StateId, [u32; MAX_INLINE_COUNTERS]) {
        (self.state_id, self.counters)
    }
}

/// Reusable scratch buffers owned by [`ValidationRuntime`](super::ValidationRuntime)
/// for advancing [`InlineConfig`] frontiers without per-step heap allocations.
#[derive(Default)]
pub(crate) struct CountedScratch {
    visited: FastHashSet<InlineConfig>,
    stack: Vec<InlineConfig>,
    wildcard_seeds: Vec<InlineConfig>,
    sorted: Vec<InlineConfig>,
    keep: Vec<InlineConfig>,
    next_frontier: Vec<InlineConfig>,
}

/// Fused single-pass advance + epsilon closure + dominance pruning over an
/// inline-counter frontier, reusing the transition/dominance/limit rules from
/// `compiler::nfa`.
///
/// Writes the canonically sorted surviving frontier into `out` and returns
/// `Ok(Some((match_info, accepting)))` when matched, `Ok(None)` when rejected
/// (leaving `out` untouched), or `Err(limit)` when an execution limit is hit.
#[allow(clippy::too_many_arguments)]
fn advance_inline_counted(
    nfa: &NfaTable,
    num_counters: usize,
    frontier: &[InlineConfig],
    name: NameId,
    namespace: Option<NameId>,
    target_ns: Option<NameId>,
    subst_groups: Option<&SubstitutionGroupMap>,
    xsd_version: XsdVersion,
    scratch: &mut CountedScratch,
    out: &mut Vec<InlineConfig>,
) -> Result<Option<(ElementMatchInfo, bool)>, ContentModelLimitExceeded> {
    scratch.stack.clear();
    scratch.wildcard_seeds.clear();

    let mut element_info: Option<MatchInfo> = None;
    let mut wildcard_info: Option<MatchInfo> = None;

    for &cfg in frontier {
        let Some(state) = nfa.get_state(cfg.state_id) else {
            continue;
        };
        let Some(term) = state.term.as_ref() else {
            continue;
        };
        if !nfa_term_matches(term, name, namespace, target_ns, subst_groups, xsd_version) {
            continue;
        }
        match term {
            NfaTerm::Element {
                name: term_name,
                namespace: term_ns,
                element_key,
                resolved_type,
            } => {
                if element_info.is_none() {
                    element_info = Some(if *term_name == name && *term_ns == namespace {
                        MatchInfo {
                            element_key: *element_key,
                            resolved_type: *resolved_type,
                            process_contents: None,
                        }
                    } else {
                        MatchInfo::default()
                    });
                }
                for trans in &state.transitions {
                    if trans.kind == TransitionKind::Consume {
                        scratch.stack.push(cfg.with_state(trans.target));
                    }
                }
            }
            NfaTerm::Wildcard {
                process_contents, ..
            } => {
                if wildcard_info.is_none() {
                    wildcard_info = Some(MatchInfo {
                        element_key: None,
                        resolved_type: None,
                        process_contents: Some(*process_contents),
                    });
                }
                for trans in &state.transitions {
                    if trans.kind == TransitionKind::Consume {
                        scratch.wildcard_seeds.push(cfg.with_state(trans.target));
                    }
                }
            }
        }
    }

    match xsd_version {
        XsdVersion::V1_0 => {
            scratch.stack.extend_from_slice(&scratch.wildcard_seeds);
        }
        XsdVersion::V1_1 => {
            if scratch.stack.is_empty() {
                std::mem::swap(&mut scratch.stack, &mut scratch.wildcard_seeds);
            }
        }
    }

    if scratch.stack.is_empty() {
        return Ok(None);
    }

    let mi = element_info.or(wildcard_info).unwrap_or_default();
    let match_info = ElementMatchInfo {
        element_key: mi.element_key,
        resolved_type: mi.resolved_type,
        process_contents: mi.process_contents,
    };

    // Epsilon + counter closure DFS using reused scratch buffers and shared
    // transition/limit helpers from `compiler::nfa`.
    scratch.visited.clear();
    let mut work: usize = 0;

    while let Some(config) = scratch.stack.pop() {
        work += 1;
        check_work_limit(work)?;
        if !scratch.visited.insert(config) {
            continue;
        }
        check_config_limit(scratch.visited.len())?;
        if let Some(state) = nfa.get_state(config.state_id) {
            for trans in &state.transitions {
                if let Some(update) = step_counter_transition(
                    trans.kind,
                    &config.counters[..num_counters],
                    &nfa.counter_defs,
                ) {
                    let next_cfg = match update {
                        None => config.with_state(trans.target),
                        Some((c, val)) => config.with_counter_set(trans.target, c, val),
                    };
                    if !scratch.visited.contains(&next_cfg) {
                        scratch.stack.push(next_cfg);
                    }
                }
            }
        }
    }

    // Prune dominated configurations in canonical `(state_id, counters)` order.
    out.clear();
    let defs = &nfa.counter_defs;
    if scratch.visited.len() < 2 {
        out.extend(scratch.visited.drain());
    } else {
        scratch.sorted.clear();
        scratch.sorted.extend(scratch.visited.drain());
        scratch.sorted.sort_unstable_by_key(InlineConfig::sort_key);

        let mut i = 0;
        let n = scratch.sorted.len();
        while i < n {
            let state = scratch.sorted[i].state_id;
            scratch.keep.clear();
            scratch.keep.push(scratch.sorted[i]);
            i += 1;
            while i < n && scratch.sorted[i].state_id == state {
                let cfg = scratch.sorted[i];
                i += 1;
                let mut dominated = false;
                for k in &scratch.keep {
                    if dominates(
                        &k.counters[..num_counters],
                        &cfg.counters[..num_counters],
                        defs,
                    ) {
                        dominated = true;
                        break;
                    }
                }
                if dominated {
                    continue;
                }
                scratch.keep.retain(|k| {
                    !dominates(
                        &cfg.counters[..num_counters],
                        &k.counters[..num_counters],
                        defs,
                    )
                });
                scratch.keep.push(cfg);
            }
            // Keep canonical order within each state group for deterministic
            // LazyDfa frontier keys.
            scratch.keep.sort_unstable_by_key(InlineConfig::sort_key);
            out.extend_from_slice(&scratch.keep);
        }
    }

    if out.is_empty() {
        return Ok(None);
    }
    let accepting = out.iter().any(|c| nfa.is_accept(c.state_id));
    Ok(Some((match_info, accepting)))
}

fn expected_from_inline(nfa: &NfaTable, frontier: &[InlineConfig]) -> Vec<ExpectedTerm> {
    let mut result = Vec::new();
    let mut last_state: Option<StateId> = None;
    // Frontier is sorted by `state_id`, so consecutive duplicates skip in O(1).
    for cfg in frontier {
        if last_state == Some(cfg.state_id) {
            continue;
        }
        last_state = Some(cfg.state_id);
        if let Some(state) = nfa.get_state(cfg.state_id) {
            if let Some(NfaTerm::Element {
                name,
                namespace,
                element_key,
                ..
            }) = &state.term
            {
                result.push((*name, *namespace, *element_key));
            }
        }
    }
    result
}

// ============================================================================
// Bounded LazyDfa cache for `InlineCounted` models, kept between runs
// ============================================================================

#[derive(Debug, Clone, Copy)]
struct LazyEdge {
    namespace: Option<NameId>,
    name: NameId,
    next: u32,
    info: ElementMatchInfo,
}

struct LazyState {
    accepting: bool,
    edges: Vec<LazyEdge>,
    /// Shared with `frontier_to_id` so each frontier slice is allocated once.
    frontier: Arc<[InlineConfig]>,
}

/// Memoized state-transition table for one `InlineCounted` model, filled as
/// the documents of a validator visit it. Bounded during a run by
/// [`MAX_LAZY_DFA_STATES`], [`MAX_LAZY_DFA_CONFIGS`] and
/// [`MAX_LAZY_DFA_STATE_EDGES`].
///
/// A state is a frontier of the model and an edge is the step
/// [`advance_inline_counted`] takes from it on one child name. Both follow
/// from the model, the substitution groups and the XSD version alone, which
/// one validator never changes, so a table one run filled is as true for the
/// next ([`LazyDfaPool`]).
pub(crate) struct LazyDfa {
    states: Vec<LazyState>,
    frontier_to_id: FastHashMap<Arc<[InlineConfig]>, u32>,
    total_configs: usize,
    total_edges: usize,
    /// The most edges of one state.
    widest_state: usize,
    /// A frontier was not interned: one bound of a run was reached.
    capped: bool,
}

impl LazyDfa {
    fn new(initial: &Arc<[InlineConfig]>, initial_accepting: bool) -> Self {
        let mut frontier_to_id = FastHashMap::default();
        frontier_to_id.insert(Arc::clone(initial), 0);
        let mut states = Vec::with_capacity(16);
        states.push(LazyState {
            accepting: initial_accepting,
            edges: Vec::new(),
            frontier: Arc::clone(initial),
        });
        let total_configs = initial.len();
        Self {
            states,
            frontier_to_id,
            total_configs,
            total_edges: 0,
            widest_state: 0,
            capped: total_configs >= MAX_LAZY_DFA_CONFIGS,
        }
    }

    #[inline]
    fn find_edge(&self, state: u32, name: NameId, namespace: Option<NameId>) -> Option<LazyEdge> {
        self.states[state as usize]
            .edges
            .iter()
            .find(|&&e| e.name == name && e.namespace == namespace)
            .copied()
    }

    /// Remember `edge` for `state`, unless the state already has
    /// [`MAX_LAZY_DFA_STATE_EDGES`].
    #[inline]
    fn add_edge(&mut self, state: u32, edge: LazyEdge) {
        let edges = &mut self.states[state as usize].edges;
        if edges.len() < MAX_LAZY_DFA_STATE_EDGES {
            edges.push(edge);
            self.total_edges += 1;
            self.widest_state = self.widest_state.max(edges.len());
        }
    }

    /// Intern `frontier` as a new state, if the bounds of a run allow one
    /// more.
    fn add_state(&mut self, frontier: &[InlineConfig], accepting: bool) -> Option<u32> {
        if self.capped
            || self.states.len() >= MAX_LAZY_DFA_STATES
            || self.total_configs + frontier.len() > MAX_LAZY_DFA_CONFIGS
        {
            self.capped = true;
            return None;
        }
        let id = self.states.len() as u32;
        let frontier: Arc<[InlineConfig]> = Arc::from(frontier);
        self.total_configs += frontier.len();
        self.frontier_to_id.insert(Arc::clone(&frontier), id);
        self.states.push(LazyState {
            accepting,
            edges: Vec::new(),
            frontier,
        });
        Some(id)
    }

    #[inline]
    fn is_accepting(&self, state: u32) -> bool {
        self.states[state as usize].accepting
    }

    #[inline]
    fn frontier(&self, state: u32) -> &[InlineConfig] {
        &self.states[state as usize].frontier
    }

    /// Whether the next run may inherit this table: it refused nothing, and
    /// holds at most half of what a run may hold, so the next run has the
    /// room of a new table before it refuses anything.
    fn fits_kept_bounds(&self) -> bool {
        !self.capped
            && self.states.len() <= MAX_KEPT_LAZY_DFA_STATES
            && self.total_configs <= MAX_KEPT_LAZY_DFA_CONFIGS
            && self.widest_state <= MAX_KEPT_LAZY_DFA_STATE_EDGES
    }

    /// About how many bytes the table holds.
    fn size_estimate(&self) -> usize {
        use std::mem::size_of;
        self.states.len() * (size_of::<LazyState>() + size_of::<(Arc<[InlineConfig]>, u32)>())
            + self.total_configs * size_of::<InlineConfig>()
            + self.total_edges * size_of::<LazyEdge>()
    }
}

/// The lazy DFAs of one run, indexed by dense `lazy_idx` (assigned only to
/// lazy-eligible counted models, never sized by the total complex-type
/// count). A run takes it from the [`LazyDfaPool`] of its validator and
/// gives it back ([`RunLazyDfas`]).
#[derive(Default)]
pub(crate) struct LazyDfaCache {
    slots: Vec<Option<LazyDfa>>,
    /// The indices of the `slots` that hold a table.
    occupied: Vec<u32>,
}

impl LazyDfaCache {
    #[inline]
    fn get(&self, lazy_idx: u32) -> Option<&LazyDfa> {
        self.slots.get(lazy_idx as usize)?.as_ref()
    }

    #[inline]
    fn get_or_init(
        &mut self,
        lazy_idx: u32,
        initial: &Arc<[InlineConfig]>,
        initial_accepting: bool,
    ) -> &mut LazyDfa {
        let idx = lazy_idx as usize;
        if self.slots.len() <= idx {
            self.slots.resize_with(idx + 1, || None);
        }
        let occupied = &mut self.occupied;
        self.slots[idx].get_or_insert_with(|| {
            occupied.push(lazy_idx);
            LazyDfa::new(initial, initial_accepting)
        })
    }

    /// Drop every table the next run may not inherit
    /// ([`LazyDfa::fits_kept_bounds`]); the size of what is left.
    fn keep_for_next_run(&mut self) -> usize {
        let slots = &mut self.slots;
        let mut bytes = 0usize;
        self.occupied.retain(|&lazy_idx| {
            let slot = &mut slots[lazy_idx as usize];
            match slot {
                Some(dfa) if dfa.fits_kept_bounds() => {
                    bytes += dfa.size_estimate();
                    true
                }
                _ => {
                    *slot = None;
                    false
                }
            }
        });
        bytes
    }
}

/// The [`LazyDfaCache`]s a validator keeps between its runs.
///
/// A run on a small document spends a good part of its time filling the
/// tables of the counted models it meets, and the next document of the same
/// kind fills them again with the same states. So a run borrows a cache
/// ([`RunLazyDfas`]) and gives it back at its end. Runs that overlap each get
/// their own: one of the idle caches, or an empty one.
///
/// What is kept is bounded: a table by [`LazyDfa::fits_kept_bounds`], a
/// cache by [`MAX_POOLED_LAZY_BYTES`], the pool by
/// [`MAX_POOLED_LAZY_CACHES`]. A table that grew past its bound in a run (a
/// long counted list has one state per count) starts empty in the next, as
/// every table did before caches were kept.
///
/// A `SchemaValidator` is not `Sync` today, because the `SchemaSet` it
/// borrows is not, so the lock is never contended. It is a `Mutex`, and the
/// models use `OnceLock` and an atomic, so that what a validator keeps
/// between runs is not what stands in the way of sharing one.
pub(crate) struct LazyDfaPool {
    idle: Mutex<Vec<LazyDfaCache>>,
    /// Whether a model of the validator has a `lazy_idx`. Without one a run
    /// has nothing to keep, and does not take the lock.
    has_lazy_models: bool,
}

impl LazyDfaPool {
    /// `lazy_models`: how many models of the validator have a `lazy_idx`.
    pub(crate) fn new(lazy_models: u32) -> Self {
        LazyDfaPool {
            idle: Mutex::new(Vec::new()),
            has_lazy_models: lazy_models > 0,
        }
    }

    fn idle(&self) -> std::sync::MutexGuard<'_, Vec<LazyDfaCache>> {
        // The guarded code only moves caches in and out.
        self.idle.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// A cache for one run: one an earlier run gave back, or an empty one.
    fn lend(&self) -> LazyDfaCache {
        if !self.has_lazy_models {
            return LazyDfaCache::default();
        }
        self.idle().pop().unwrap_or_default()
    }

    /// Take back the cache of a run that ended.
    fn give_back(&self, mut cache: LazyDfaCache) {
        if cache.occupied.is_empty() {
            return;
        }
        let bytes = cache.keep_for_next_run();
        if cache.occupied.is_empty() || bytes > MAX_POOLED_LAZY_BYTES {
            return;
        }
        let mut idle = self.idle();
        if idle.len() < MAX_POOLED_LAZY_CACHES {
            idle.push(cache);
        }
    }
}

/// The [`LazyDfaCache`] of one run, on loan from the [`LazyDfaPool`] of its
/// validator; given back when the run is dropped.
pub(crate) struct RunLazyDfas<'a> {
    cache: LazyDfaCache,
    pool: &'a LazyDfaPool,
}

impl<'a> RunLazyDfas<'a> {
    pub(crate) fn new(pool: &'a LazyDfaPool) -> Self {
        RunLazyDfas {
            cache: pool.lend(),
            pool,
        }
    }
}

impl std::ops::Deref for RunLazyDfas<'_> {
    type Target = LazyDfaCache;

    #[inline]
    fn deref(&self) -> &LazyDfaCache {
        &self.cache
    }
}

impl std::ops::DerefMut for RunLazyDfas<'_> {
    #[inline]
    fn deref_mut(&mut self) -> &mut LazyDfaCache {
        &mut self.cache
    }
}

impl Drop for RunLazyDfas<'_> {
    fn drop(&mut self) {
        self.pool.give_back(std::mem::take(&mut self.cache));
    }
}

// ============================================================================
// FastContentModel (stored in PreparedContentModels) & FastContentState
// ============================================================================

/// Immutable compiled representation stored once per complex type in
/// `PreparedContentModels` and borrowed by `model_idx` during validation runs.
#[derive(Debug)]
pub(crate) enum FastContentModel {
    /// Counter-free, open-content-free NFA. A model that is
    /// `eligible_for_dfa` steps by `names` at first, and gets its `dfa` after
    /// [`DFA_AFTER_STEPS`] such steps: for the elements opened from then on,
    /// and at its next step for one that is open. A model that outgrew the
    /// DFA budgets (`Some(None)`) goes on by name.
    SimpleNfa {
        nfa: Arc<NfaTable>,
        initial: ActiveStates,
        eligible_for_dfa: bool,
        /// Built at the first child step of the model, if it is
        /// `eligible_for_dfa`.
        names: OnceLock<Option<TermNames>>,
        /// The child steps taken by `names` so far.
        steps_by_name: AtomicU32,
        dfa: OnceLock<Option<ContentDfa>>,
    },
    /// Scalar counted NFA with `1..=4` counters.
    InlineCounted {
        nfa: Arc<NfaTable>,
        initial: Arc<[InlineConfig]>,
        initial_accepting: bool,
        num_counters: u8,
        open_content: Option<OpenContentInfo>,
        /// Dense index into `LazyDfaCache::slots` when eligible for lazy DFA
        /// caching (no wildcards, no open content).
        lazy_idx: Option<u32>,
    },
    /// General NFA fallback (open content, `RangedSingle`, `Hybrid`, or `> 4`
    /// counters). Borrowed by `model_idx` — zero per-element `Arc` churn.
    Nfa {
        nfa: Arc<NfaTable>,
        initial: ActiveStates,
        open_content: Option<OpenContentInfo>,
    },
    /// Unordered `xs:all` content model.
    AllGroup(Arc<AllGroupModel>),
}

impl FastContentModel {
    /// Classify an already-prepared [`CompiledContentModel`] in one pass over
    /// its NFA states, without running DFA subset construction. Shares the
    /// underlying `Arc`s with `compiled`.
    ///
    /// `subst_groups` must be the map the runtime later passes to
    /// [`initial_state`](Self::initial_state) and to every advance.
    pub(crate) fn from_compiled(
        compiled: &CompiledContentModel,
        subst_groups: Option<&SubstitutionGroupMap>,
        next_lazy_idx: &mut u32,
    ) -> Self {
        match compiled {
            CompiledContentModel::Nfa { nfa, initial } => {
                if !nfa.has_counters() {
                    let eligible_for_dfa = is_dfa_eligible(nfa, initial, subst_groups);
                    return FastContentModel::SimpleNfa {
                        nfa: Arc::clone(nfa),
                        initial: initial.clone(),
                        eligible_for_dfa,
                        names: OnceLock::new(),
                        steps_by_name: AtomicU32::new(0),
                        dfa: OnceLock::new(),
                    };
                }
                if let Some((init_inline, init_acc, nc)) = try_inline_counted(nfa, initial) {
                    let has_wildcards = nfa
                        .states
                        .iter()
                        .any(|s| matches!(s.term, Some(NfaTerm::Wildcard { .. })));
                    let lazy_idx = if !has_wildcards {
                        let idx = *next_lazy_idx;
                        *next_lazy_idx += 1;
                        Some(idx)
                    } else {
                        None
                    };
                    return FastContentModel::InlineCounted {
                        nfa: Arc::clone(nfa),
                        initial: init_inline,
                        initial_accepting: init_acc,
                        num_counters: nc,
                        open_content: None,
                        lazy_idx,
                    };
                }
                FastContentModel::Nfa {
                    nfa: Arc::clone(nfa),
                    initial: initial.clone(),
                    open_content: None,
                }
            }
            CompiledContentModel::NfaWithOpenContent {
                nfa,
                initial,
                open_content,
            } => {
                if let Some((init_inline, init_acc, nc)) = try_inline_counted(nfa, initial) {
                    return FastContentModel::InlineCounted {
                        nfa: Arc::clone(nfa),
                        initial: init_inline,
                        initial_accepting: init_acc,
                        num_counters: nc,
                        open_content: open_content.clone(),
                        lazy_idx: None,
                    };
                }
                FastContentModel::Nfa {
                    nfa: Arc::clone(nfa),
                    initial: initial.clone(),
                    open_content: open_content.clone(),
                }
            }
            CompiledContentModel::AllGroup(model) => FastContentModel::AllGroup(Arc::clone(model)),
        }
    }

    /// Create the initial per-element [`FastContentState`] for `model_idx`.
    /// Builds the [`ContentDfa`] of an eligible `SimpleNfa` that has taken
    /// [`DFA_AFTER_STEPS`] steps by name ([`busy_model_dfa`]). Performs zero
    /// `Arc` clones; for `Dfa` and `LazyDfa` performs zero heap allocations
    /// as well.
    #[inline]
    pub(crate) fn initial_state(
        &self,
        model_idx: u32,
        subst_groups: Option<&SubstitutionGroupMap>,
    ) -> FastContentState {
        match self {
            FastContentModel::SimpleNfa {
                nfa,
                initial,
                eligible_for_dfa,
                names,
                steps_by_name,
                dfa,
            } => {
                let has_dfa = *eligible_for_dfa
                    && busy_model_dfa(nfa, initial, names, steps_by_name, dfa, subst_groups)
                        .is_some();
                if has_dfa {
                    FastContentState::Dfa {
                        model_idx,
                        state: 0,
                    }
                } else {
                    FastContentState::Nfa {
                        model_idx,
                        active_states: initial.clone(),
                    }
                }
            }
            FastContentModel::InlineCounted {
                initial,
                initial_accepting,
                lazy_idx,
                ..
            } => {
                if let Some(lazy_idx) = *lazy_idx {
                    FastContentState::LazyDfa {
                        model_idx,
                        lazy_idx,
                        state: 0,
                    }
                } else {
                    FastContentState::InlineCounted {
                        model_idx,
                        frontier: initial.to_vec(),
                        accepting: *initial_accepting,
                    }
                }
            }
            FastContentModel::Nfa { initial, .. } => FastContentState::Nfa {
                model_idx,
                active_states: initial.clone(),
            },
            FastContentModel::AllGroup(model) => FastContentState::AllGroup {
                model_idx,
                state: AllGroupState::new(model),
                suffix_locked: false,
            },
        }
    }
}

/// The DFA of an eligible counter-free model that has taken
/// [`DFA_AFTER_STEPS`] steps by name, built at the first call. `None` while
/// the model has taken fewer, and for one over a DFA budget.
fn busy_model_dfa<'m>(
    nfa: &NfaTable,
    initial: &ActiveStates,
    names: &OnceLock<Option<TermNames>>,
    steps_by_name: &AtomicU32,
    dfa: &'m OnceLock<Option<ContentDfa>>,
    subst_groups: Option<&SubstitutionGroupMap>,
) -> Option<&'m ContentDfa> {
    if let Some(built) = dfa.get() {
        return built.as_ref();
    }
    if steps_by_name.load(Ordering::Relaxed) < DFA_AFTER_STEPS {
        return None;
    }
    dfa.get_or_init(|| {
        let ActiveStates::Simple(init_set) = initial else {
            return None;
        };
        let names = names
            .get_or_init(|| TermNames::new(nfa, subst_groups))
            .as_ref()?;
        ContentDfa::try_build(nfa, init_set, names)
    })
    .as_ref()
}

/// The DFA and the NFA a `FastContentState::Dfa` of `model` runs on.
#[inline]
fn dfa_of(model: &FastContentModel) -> (&ContentDfa, &NfaTable) {
    let FastContentModel::SimpleNfa { nfa, dfa, .. } = model else {
        unreachable!("Dfa state must reference FastContentModel::SimpleNfa");
    };
    let dfa = dfa
        .get()
        .and_then(|dfa| dfa.as_ref())
        .expect("Dfa state implies a built ContentDfa");
    (dfa, nfa)
}

fn try_inline_counted(
    nfa: &NfaTable,
    initial: &ActiveStates,
) -> Option<(Arc<[InlineConfig]>, bool, u8)> {
    let ActiveStates::Counted {
        configs,
        num_counters,
    } = initial
    else {
        return None;
    };
    if *num_counters == 0 || *num_counters > MAX_INLINE_COUNTERS {
        return None;
    }
    let mut init: Vec<InlineConfig> = Vec::with_capacity(configs.len());
    for cfg in configs {
        let mut counters = [0u32; MAX_INLINE_COUNTERS];
        counters[..*num_counters].copy_from_slice(&cfg.counters[..*num_counters]);
        init.push(InlineConfig {
            state_id: cfg.state_id,
            counters,
        });
    }
    init.sort_unstable_by_key(InlineConfig::sort_key);
    let accepting = init.iter().any(|c| nfa.is_accept(c.state_id));
    Some((Arc::from(init), accepting, *num_counters as u8))
}

/// Per-element content-model execution state kept on `ValidationRuntime::content_stack`.
#[derive(Debug, Clone)]
pub(crate) enum FastContentState {
    Simple,
    Empty,
    Dfa {
        model_idx: u32,
        state: u32,
    },
    LazyDfa {
        model_idx: u32,
        lazy_idx: u32,
        state: u32,
    },
    InlineCounted {
        model_idx: u32,
        frontier: Vec<InlineConfig>,
        accepting: bool,
    },
    SuffixLocked {
        model_idx: u32,
    },
    Nfa {
        model_idx: u32,
        active_states: ActiveStates,
    },
    AllGroup {
        model_idx: u32,
        state: AllGroupState,
        suffix_locked: bool,
    },
}

impl FastContentState {
    /// Advance this element's content model with a child element.
    ///
    /// Exact semantic equivalent of
    /// [`ContentValidatorState::try_advance_element`](super::ContentValidatorState::try_advance_element):
    /// `Ok(Some((info, via_open_content)))` on accept, `Ok(None)` on reject
    /// (leaving `self` unchanged), or `Err(limit)` on execution-limit abort.
    #[allow(clippy::too_many_arguments)]
    #[inline]
    pub(crate) fn try_advance_element_attributed(
        &mut self,
        models: &[FastContentModel],
        lazy_dfas: &mut LazyDfaCache,
        scratch: &mut CountedScratch,
        name: NameId,
        namespace: Option<NameId>,
        target_ns: Option<NameId>,
        xsd_version: XsdVersion,
        subst_groups: Option<&SubstitutionGroupMap>,
    ) -> Result<Option<(ElementMatchInfo, bool)>, ContentModelLimitExceeded> {
        match self {
            FastContentState::Dfa { model_idx, state } => {
                let (dfa, _) = dfa_of(&models[*model_idx as usize]);
                if let Some((next, info)) = dfa.advance(*state, name, namespace) {
                    *state = next;
                    Ok(Some((info, false)))
                } else {
                    Ok(None)
                }
            }
            FastContentState::LazyDfa { .. } => self.advance_lazy_dfa(
                models,
                lazy_dfas,
                scratch,
                name,
                namespace,
                target_ns,
                xsd_version,
                subst_groups,
            ),
            FastContentState::InlineCounted { .. } => self.advance_inline(
                models,
                scratch,
                name,
                namespace,
                target_ns,
                xsd_version,
                subst_groups,
            ),
            FastContentState::SuffixLocked { model_idx } => {
                let oc = match &models[*model_idx as usize] {
                    FastContentModel::InlineCounted { open_content, .. }
                    | FastContentModel::Nfa { open_content, .. } => open_content.as_ref(),
                    _ => None,
                };
                if let Some(oc) = oc {
                    if open_content_allows(
                        &oc.namespace_constraint,
                        &oc.not_qnames,
                        name,
                        namespace,
                        target_ns,
                    ) {
                        return Ok(Some((
                            ElementMatchInfo {
                                element_key: None,
                                resolved_type: None,
                                process_contents: Some(oc.process_contents),
                            },
                            true,
                        )));
                    }
                }
                Ok(None)
            }
            FastContentState::Nfa { .. } => self.advance_general_nfa(
                models,
                name,
                namespace,
                target_ns,
                xsd_version,
                subst_groups,
            ),
            FastContentState::AllGroup {
                model_idx,
                state,
                suffix_locked,
            } => {
                let FastContentModel::AllGroup(model) = &models[*model_idx as usize] else {
                    unreachable!("AllGroup state must reference FastContentModel::AllGroup");
                };
                let mut via_open = false;
                let matched = advance_all_group_state(
                    model,
                    state,
                    suffix_locked,
                    name,
                    namespace,
                    target_ns,
                    xsd_version,
                    subst_groups,
                    &mut via_open,
                );
                Ok(matched.map(|info| (info, via_open)))
            }
            FastContentState::Simple | FastContentState::Empty => Ok(None),
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn advance_lazy_dfa(
        &mut self,
        models: &[FastContentModel],
        lazy_dfas: &mut LazyDfaCache,
        scratch: &mut CountedScratch,
        name: NameId,
        namespace: Option<NameId>,
        target_ns: Option<NameId>,
        xsd_version: XsdVersion,
        subst_groups: Option<&SubstitutionGroupMap>,
    ) -> Result<Option<(ElementMatchInfo, bool)>, ContentModelLimitExceeded> {
        let FastContentState::LazyDfa {
            model_idx,
            lazy_idx,
            state,
        } = *self
        else {
            unreachable!();
        };
        let FastContentModel::InlineCounted {
            nfa,
            initial,
            initial_accepting,
            num_counters,
            ..
        } = &models[model_idx as usize]
        else {
            unreachable!("LazyDfa state must reference FastContentModel::InlineCounted");
        };

        let lazy = lazy_dfas.get_or_init(lazy_idx, initial, *initial_accepting);
        if let Some(edge) = lazy.find_edge(state, name, namespace) {
            if let FastContentState::LazyDfa { state: s, .. } = self {
                *s = edge.next;
            }
            return Ok(Some((edge.info, false)));
        }

        // Cache miss: compute transition via the zero-alloc inline counted engine.
        let mut next_frontier = std::mem::take(&mut scratch.next_frontier);
        let outcome = advance_inline_counted(
            nfa,
            *num_counters as usize,
            lazy.frontier(state),
            name,
            namespace,
            target_ns,
            subst_groups,
            xsd_version,
            scratch,
            &mut next_frontier,
        );
        let step = match outcome {
            Ok(step) => step,
            Err(limit) => {
                scratch.next_frontier = next_frontier;
                return Err(limit);
            }
        };

        let Some((info, accepting)) = step else {
            scratch.next_frontier = next_frontier;
            return Ok(None);
        };

        // Check if the destination frontier is already interned in the LazyDfa.
        if let Some(&next_id) = lazy.frontier_to_id.get(next_frontier.as_slice()) {
            lazy.add_edge(
                state,
                LazyEdge {
                    namespace,
                    name,
                    next: next_id,
                    info,
                },
            );
            scratch.next_frontier = next_frontier;
            if let FastContentState::LazyDfa { state: s, .. } = self {
                *s = next_id;
            }
            return Ok(Some((info, false)));
        }

        // Intern the destination as a new state if the bounds allow;
        // otherwise spill this element to `InlineCounted` so remaining
        // transitions run allocation-free.
        if let Some(next_id) = lazy.add_state(&next_frontier, accepting) {
            lazy.add_edge(
                state,
                LazyEdge {
                    namespace,
                    name,
                    next: next_id,
                    info,
                },
            );
            scratch.next_frontier = next_frontier;
            if let FastContentState::LazyDfa { state: s, .. } = self {
                *s = next_id;
            }
        } else {
            *self = FastContentState::InlineCounted {
                model_idx,
                frontier: next_frontier,
                accepting,
            };
        }
        Ok(Some((info, false)))
    }

    #[allow(clippy::too_many_arguments)]
    fn advance_inline(
        &mut self,
        models: &[FastContentModel],
        scratch: &mut CountedScratch,
        name: NameId,
        namespace: Option<NameId>,
        target_ns: Option<NameId>,
        xsd_version: XsdVersion,
        subst_groups: Option<&SubstitutionGroupMap>,
    ) -> Result<Option<(ElementMatchInfo, bool)>, ContentModelLimitExceeded> {
        let FastContentState::InlineCounted {
            model_idx,
            frontier,
            accepting,
        } = self
        else {
            unreachable!();
        };
        let m_idx = *model_idx;
        let FastContentModel::InlineCounted {
            nfa,
            num_counters,
            open_content,
            ..
        } = &models[m_idx as usize]
        else {
            unreachable!("InlineCounted state must reference FastContentModel::InlineCounted");
        };

        let mut next_frontier = std::mem::take(&mut scratch.next_frontier);
        let outcome = advance_inline_counted(
            nfa,
            *num_counters as usize,
            frontier,
            name,
            namespace,
            target_ns,
            subst_groups,
            xsd_version,
            scratch,
            &mut next_frontier,
        );
        match outcome {
            Ok(Some((info, next_acc))) => {
                // Swap vectors so both keep their heap capacity across steps.
                std::mem::swap(frontier, &mut next_frontier);
                scratch.next_frontier = next_frontier;
                *accepting = next_acc;
                Ok(Some((info, false)))
            }
            Ok(None) => {
                scratch.next_frontier = next_frontier;
                if let Some(oc) = open_content {
                    if let Some((info, should_lock)) =
                        try_open_content_fallback(oc, *accepting, name, namespace, target_ns)
                    {
                        if should_lock {
                            *self = FastContentState::SuffixLocked { model_idx: m_idx };
                        }
                        return Ok(Some((info, true)));
                    }
                }
                Ok(None)
            }
            Err(limit) => {
                scratch.next_frontier = next_frontier;
                Err(limit)
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn advance_general_nfa(
        &mut self,
        models: &[FastContentModel],
        name: NameId,
        namespace: Option<NameId>,
        target_ns: Option<NameId>,
        xsd_version: XsdVersion,
        subst_groups: Option<&SubstitutionGroupMap>,
    ) -> Result<Option<(ElementMatchInfo, bool)>, ContentModelLimitExceeded> {
        let FastContentState::Nfa {
            model_idx,
            active_states,
        } = self
        else {
            unreachable!();
        };
        let m_idx = *model_idx;
        let (nfa, open_content) = match &models[m_idx as usize] {
            FastContentModel::SimpleNfa {
                nfa,
                initial,
                eligible_for_dfa: true,
                names,
                steps_by_name,
                dfa,
            } => {
                let term_names = names
                    .get_or_init(|| TermNames::new(nfa, subst_groups))
                    .as_ref();
                if let (Some(term_names), ActiveStates::Simple(states)) =
                    (term_names, &*active_states)
                {
                    // The same step, found by name. The steps are counted
                    // until the model has a DFA or is known to be over a
                    // budget; after that a model that goes on by name
                    // writes nothing shared.
                    let (mi, next) = term_names.advance(nfa, states, name, namespace);
                    let decided = dfa.get();
                    if decided.is_none() {
                        steps_by_name.fetch_add(1, Ordering::Relaxed);
                    }
                    if next.is_empty() {
                        return Ok(None);
                    }
                    let match_info = ElementMatchInfo {
                        element_key: mi.element_key,
                        resolved_type: mi.resolved_type,
                        process_contents: mi.process_contents,
                    };
                    // A busy model has a DFA, and the element goes on there.
                    let busy = match decided {
                        Some(built) => built.as_ref(),
                        None => {
                            busy_model_dfa(nfa, initial, names, steps_by_name, dfa, subst_groups)
                        }
                    };
                    match busy.and_then(|dfa| dfa.state_of(&next)) {
                        Some(state) => {
                            *self = FastContentState::Dfa {
                                model_idx: m_idx,
                                state,
                            };
                        }
                        None => *active_states = ActiveStates::Simple(next),
                    }
                    return Ok(Some((match_info, false)));
                }
                (nfa, None)
            }
            FastContentModel::SimpleNfa { nfa, .. } => (nfa, None),
            FastContentModel::Nfa {
                nfa, open_content, ..
            } => (nfa, open_content.as_ref()),
            _ => unreachable!("Nfa state must reference FastContentModel::SimpleNfa or Nfa"),
        };

        let (mi, next) = active_states.advance_element_with_info(
            nfa,
            name,
            namespace,
            target_ns,
            subst_groups,
            xsd_version,
        )?;
        let match_info = ElementMatchInfo {
            element_key: mi.element_key,
            resolved_type: mi.resolved_type,
            process_contents: mi.process_contents,
        };

        if next.is_empty() {
            if let Some(oc) = open_content {
                let accepting = active_states.contains_accept(nfa);
                if let Some((info, should_lock)) =
                    try_open_content_fallback(oc, accepting, name, namespace, target_ns)
                {
                    if should_lock {
                        *self = FastContentState::SuffixLocked { model_idx: m_idx };
                    }
                    return Ok(Some((info, true)));
                }
            }
            return Ok(None);
        }

        *active_states = next;
        Ok(Some((match_info, false)))
    }

    #[inline]
    pub(crate) fn is_complete(
        &self,
        models: &[FastContentModel],
        lazy_dfas: &LazyDfaCache,
    ) -> bool {
        match self {
            FastContentState::Dfa { model_idx, state } => {
                dfa_of(&models[*model_idx as usize]).0.is_accepting(*state)
            }
            FastContentState::LazyDfa {
                model_idx,
                lazy_idx,
                state,
            } => {
                if *state == 0 {
                    let FastContentModel::InlineCounted {
                        initial_accepting, ..
                    } = &models[*model_idx as usize]
                    else {
                        unreachable!();
                    };
                    *initial_accepting
                } else {
                    lazy_dfas
                        .get(*lazy_idx)
                        .expect("non-zero LazyDfa state implies cache entry exists")
                        .is_accepting(*state)
                }
            }
            FastContentState::InlineCounted { accepting, .. } => *accepting,
            FastContentState::SuffixLocked { .. } => true,
            FastContentState::Nfa {
                model_idx,
                active_states,
            } => {
                let nfa = match &models[*model_idx as usize] {
                    FastContentModel::SimpleNfa { nfa, .. } | FastContentModel::Nfa { nfa, .. } => {
                        nfa
                    }
                    _ => unreachable!(),
                };
                active_states.contains_accept(nfa)
            }
            FastContentState::AllGroup {
                model_idx, state, ..
            } => {
                let FastContentModel::AllGroup(model) = &models[*model_idx as usize] else {
                    unreachable!();
                };
                all_group_is_complete(model, state)
            }
            FastContentState::Simple | FastContentState::Empty => true,
        }
    }

    pub(crate) fn expected_element_terms(
        &self,
        models: &[FastContentModel],
        lazy_dfas: &LazyDfaCache,
    ) -> Vec<ExpectedTerm> {
        match self {
            FastContentState::Dfa { model_idx, state } => {
                let (dfa, nfa) = dfa_of(&models[*model_idx as usize]);
                dfa.expected_elements(nfa, *state)
            }
            FastContentState::LazyDfa {
                model_idx,
                lazy_idx,
                state,
            } => {
                let FastContentModel::InlineCounted { nfa, initial, .. } =
                    &models[*model_idx as usize]
                else {
                    unreachable!();
                };
                let frontier = if *state == 0 {
                    initial.as_ref()
                } else {
                    lazy_dfas
                        .get(*lazy_idx)
                        .expect("non-zero LazyDfa state implies cache entry exists")
                        .frontier(*state)
                };
                expected_from_inline(nfa, frontier)
            }
            FastContentState::InlineCounted {
                model_idx,
                frontier,
                ..
            } => {
                let FastContentModel::InlineCounted { nfa, .. } = &models[*model_idx as usize]
                else {
                    unreachable!();
                };
                expected_from_inline(nfa, frontier)
            }
            FastContentState::SuffixLocked { .. } => Vec::new(),
            FastContentState::Nfa {
                model_idx,
                active_states,
            } => {
                let nfa = match &models[*model_idx as usize] {
                    FastContentModel::SimpleNfa { nfa, .. } | FastContentModel::Nfa { nfa, .. } => {
                        nfa
                    }
                    _ => unreachable!(),
                };
                active_states.expected_element_terms(nfa)
            }
            FastContentState::AllGroup {
                model_idx, state, ..
            } => {
                let FastContentModel::AllGroup(model) = &models[*model_idx as usize] else {
                    unreachable!();
                };
                all_group_expected_elements(model, state)
            }
            FastContentState::Simple | FastContentState::Empty => Vec::new(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::compiler::{
        apply_occurs, fragment_to_table, AllParticle, ContentModelMatcher, FragmentBuilder,
        MaxOccurs, OpenContentWildcard,
    };
    use crate::types::complex::{
        NamespaceConstraint, OpenContentMode as TypesOpenContentMode, ProcessContents,
    };
    use crate::validation::content::ContentValidatorState;

    /// Reference expected-element set from `ContentValidatorState` (sorted for
    /// order-independent comparison against `HashSet`-backed counted frontiers).
    fn ref_expected_set(state: &ContentValidatorState) -> Vec<ExpectedTerm> {
        let mut v = match state {
            ContentValidatorState::Nfa {
                nfa, active_states, ..
            } => active_states.expected_element_terms(nfa),
            ContentValidatorState::AllGroup { model, state, .. } => {
                all_group_expected_elements(model, state)
            }
            ContentValidatorState::Simple | ContentValidatorState::Empty => Vec::new(),
        };
        v.sort_unstable_by_key(|&(n, ns, ek)| (n.0, ns.map(|id| id.0), ek));
        v
    }

    fn fast_expected_set(
        state: &FastContentState,
        models: &[FastContentModel],
        lazy: &LazyDfaCache,
    ) -> Vec<ExpectedTerm> {
        let mut v = state.expected_element_terms(models, lazy);
        v.sort_unstable_by_key(|&(n, ns, ek)| (n.0, ns.map(|id| id.0), ek));
        v
    }

    /// A `FastContentState` and the reference `ContentValidatorState` of one
    /// element, stepped together. Every call asserts that the two agree.
    struct Pair<'m> {
        models: &'m [FastContentModel],
        target_ns: Option<NameId>,
        xsd_version: XsdVersion,
        subst_groups: Option<&'m SubstitutionGroupMap>,
        ref_state: ContentValidatorState,
        fast_state: FastContentState,
    }

    impl<'m> Pair<'m> {
        fn open(
            compiled: &CompiledContentModel,
            models: &'m [FastContentModel],
            lazy: &LazyDfaCache,
            target_ns: Option<NameId>,
            xsd_version: XsdVersion,
            subst_groups: Option<&'m SubstitutionGroupMap>,
        ) -> Self {
            let pair = Pair {
                models,
                target_ns,
                xsd_version,
                subst_groups,
                ref_state: ContentValidatorState::from_compiled(compiled),
                fast_state: models[0].initial_state(0, subst_groups),
            };
            pair.assert_same_state(lazy, "initially");
            pair
        }

        /// `is_complete` and the expected element terms agree.
        fn assert_same_state(&self, lazy: &LazyDfaCache, at: &str) {
            assert_eq!(
                self.fast_state.is_complete(self.models, lazy),
                self.ref_state.is_complete(),
                "is_complete mismatch {at}"
            );
            assert_eq!(
                fast_expected_set(&self.fast_state, self.models, lazy),
                ref_expected_set(&self.ref_state),
                "expected_element_terms mismatch {at}"
            );
        }

        /// Offer one child to both states. `Some(accepted)` when they agree
        /// on the outcome, `None` when both hit the same execution limit.
        fn step(
            &mut self,
            lazy: &mut LazyDfaCache,
            scratch: &mut CountedScratch,
            name: NameId,
            ns: Option<NameId>,
        ) -> Option<bool> {
            let r = self.ref_state.try_advance_element_attributed(
                name,
                ns,
                self.target_ns,
                self.xsd_version,
                self.subst_groups,
            );
            let f = self.fast_state.try_advance_element_attributed(
                self.models,
                lazy,
                scratch,
                name,
                ns,
                self.target_ns,
                self.xsd_version,
                self.subst_groups,
            );
            let _context = OnPanic(format!(
                "fast state {:.200}",
                format!("{:?}", self.fast_state)
            ));
            let accepted = match (f, r) {
                (Ok(Some((fi, fo))), Ok(Some((ri, ro)))) => {
                    assert_eq!(fi.element_key, ri.element_key, "on ({name:?}, {ns:?})");
                    assert_eq!(fi.resolved_type, ri.resolved_type, "on ({name:?}, {ns:?})");
                    assert_eq!(
                        fi.process_contents, ri.process_contents,
                        "on ({name:?}, {ns:?})"
                    );
                    assert_eq!(fo, ro, "via_open_content on ({name:?}, {ns:?})");
                    true
                }
                (Ok(None), Ok(None)) => false,
                (Err(fe), Err(re)) => {
                    assert_eq!(fe.limit, re.limit, "limit on ({name:?}, {ns:?})");
                    return None;
                }
                (f, r) => panic!(
                    "advance mismatch on ({name:?}, {ns:?}): fast={:?}, ref={:?}",
                    f.map_err(|e| e.limit),
                    r.map_err(|e| e.limit)
                ),
            };
            self.assert_same_state(lazy, &format!("after ({name:?}, {ns:?})"));
            Some(accepted)
        }
    }

    /// Step `FastContentState` beside `ContentValidatorState` across every input
    /// in `inputs`, asserting identical match result, `ElementMatchInfo`,
    /// `via_open_content`, `is_complete`, and expected-element sets at every step.
    #[allow(clippy::too_many_arguments)]
    fn assert_differential(
        compiled: &CompiledContentModel,
        models: &[FastContentModel],
        lazy: &mut LazyDfaCache,
        scratch: &mut CountedScratch,
        inputs: &[(NameId, Option<NameId>)],
        target_ns: Option<NameId>,
        xsd_version: XsdVersion,
        subst_groups: Option<&SubstitutionGroupMap>,
    ) -> FastContentState {
        let mut pair = Pair::open(compiled, models, lazy, target_ns, xsd_version, subst_groups);
        for &(name, ns) in inputs {
            pair.step(lazy, scratch, name, ns)
                .expect("no execution limit in a hand-built model");
        }
        pair.fast_state
    }

    /// Build a counted NFA: sequence(a, b{0..max_b}, c{1..max_c}, d)
    fn build_counted_sequence(max_b: u32, max_c: u32) -> CompiledContentModel {
        let fb = FragmentBuilder::new();
        let fa = fb.single_term(NfaTerm::element(NameId(1), None, None), None);
        let fb_elem = fb.single_term(NfaTerm::element(NameId(2), None, None), None);
        let fb_rep = apply_occurs(fb_elem, 0, MaxOccurs::Bounded(max_b));
        let fc_elem = fb.single_term(NfaTerm::element(NameId(3), None, None), None);
        let fc_rep = apply_occurs(fc_elem, 1, MaxOccurs::Bounded(max_c));
        let fd = fb.single_term(NfaTerm::element(NameId(4), None, None), None);

        let seq = fa.concat(fb_rep).concat(fc_rep).concat(fd);
        let table = fragment_to_table(seq);
        CompiledContentModel::from_matcher(ContentModelMatcher::Nfa(table))
    }

    fn build_simple_sequence() -> CompiledContentModel {
        let fb = FragmentBuilder::new();
        let f1 = fb.single_term(NfaTerm::element(NameId(10), None, None), None);
        let f2 = fb.single_term(NfaTerm::element(NameId(20), Some(NameId(99)), None), None);
        let f3 = fb.single_term(NfaTerm::element(NameId(30), None, None), None);
        let opt = apply_occurs(f2, 0, MaxOccurs::Bounded(1));
        let rep = apply_occurs(f3, 1, MaxOccurs::Unbounded);
        let seq = f1.concat(opt).concat(rep);
        CompiledContentModel::from_matcher(ContentModelMatcher::Nfa(fragment_to_table(seq)))
    }

    /// Let a counter-free `model` have its DFA at the next open, as after
    /// `DFA_AFTER_STEPS` steps by name.
    fn make_busy(model: &FastContentModel) {
        let FastContentModel::SimpleNfa { steps_by_name, .. } = model else {
            panic!("expected SimpleNfa, got {model:?}");
        };
        steps_by_name.store(DFA_AFTER_STEPS, Ordering::Relaxed);
    }

    #[test]
    fn a_model_steps_by_name_until_it_is_busy_and_then_has_a_dfa() {
        let compiled = build_simple_sequence();
        let mut next_lazy = 0;
        let fast = FastContentModel::from_compiled(&compiled, None, &mut next_lazy);
        assert_eq!(next_lazy, 0);
        let models = vec![fast];
        let FastContentModel::SimpleNfa {
            eligible_for_dfa,
            names,
            steps_by_name,
            dfa,
            ..
        } = &models[0]
        else {
            panic!("expected SimpleNfa, got {:?}", models[0]);
        };
        assert!(*eligible_for_dfa);
        // Nothing is built for a model no element has used.
        assert!(names.get().is_none() && dfa.get().is_none());

        let mut lazy = LazyDfaCache::default();
        let mut scratch = CountedScratch::default();

        let sequences: &[&[(NameId, Option<NameId>)]] = &[
            &[(NameId(10), None), (NameId(30), None)],
            &[
                (NameId(10), None),
                (NameId(20), Some(NameId(99))),
                (NameId(30), None),
                (NameId(30), None),
            ],
            // Rejected elements in the middle should leave state unchanged.
            &[
                (NameId(999), None),
                (NameId(10), None),
                (NameId(20), None), // wrong namespace -> rejected
                (NameId(20), Some(NameId(99))),
                (NameId(10), None), // unexpected -> rejected
                (NameId(30), None),
            ],
            &[(NameId(10), None)], // incomplete
        ];

        let (mut by_name, mut crossing, mut by_dfa) = (0u32, 0u32, 0u32);
        for seq in sequences.iter().cycle().take(64) {
            let before = steps_by_name.load(Ordering::Relaxed);
            let st = assert_differential(
                &compiled,
                &models,
                &mut lazy,
                &mut scratch,
                seq,
                None,
                XsdVersion::V1_0,
                None,
            );
            let after = steps_by_name.load(Ordering::Relaxed);
            if before >= DFA_AFTER_STEPS {
                // An element opened after enough steps runs on the DFA,
                // and takes no step by name.
                assert!(matches!(st, FastContentState::Dfa { .. }));
                assert_eq!(after, before);
                by_dfa += 1;
            } else if after < DFA_AFTER_STEPS {
                assert!(matches!(st, FastContentState::Nfa { .. }));
                assert!(matches!(names.get(), Some(Some(_))));
                assert!(dfa.get().is_none());
                by_name += 1;
            } else {
                // The element open when the model got busy: on the DFA once
                // a child was accepted after that.
                assert_eq!(
                    matches!(st, FastContentState::Dfa { .. }),
                    matches!(dfa.get(), Some(Some(_)))
                );
                crossing += 1;
            }
        }
        assert!(
            by_name > 20 && by_dfa > 20,
            "{by_name} by name, {by_dfa} by DFA"
        );
        assert_eq!(crossing, 1);
        assert!(matches!(dfa.get(), Some(Some(_))));
        let steps = steps_by_name.load(Ordering::Relaxed);
        assert!((DFA_AFTER_STEPS..DFA_AFTER_STEPS + 6).contains(&steps));
    }

    #[test]
    fn an_open_element_moves_to_the_dfa_when_its_model_gets_busy() {
        // (a, (b | c)*, d?)*: one element with more children than
        // DFA_AFTER_STEPS, as the root of a large document has.
        let fb = FragmentBuilder::new();
        let term = |n: u32| fb.single_term(NfaTerm::element(NameId(n), None, None), None);
        let inner = apply_occurs(term(2).alternate(term(3)), 0, MaxOccurs::Unbounded);
        let group = term(1)
            .concat(inner)
            .concat(apply_occurs(term(4), 0, MaxOccurs::Bounded(1)));
        let compiled = CompiledContentModel::from_matcher(ContentModelMatcher::Nfa(
            fragment_to_table(apply_occurs(group, 0, MaxOccurs::Unbounded)),
        ));
        let mut next_lazy = 0;
        let models = vec![FastContentModel::from_compiled(
            &compiled,
            None,
            &mut next_lazy,
        )];
        let lazy = &mut LazyDfaCache::default();
        let scratch = &mut CountedScratch::default();

        let mut pair = Pair::open(&compiled, &models, lazy, None, XsdVersion::V1_1, None);
        assert!(matches!(pair.fast_state, FastContentState::Nfa { .. }));
        let children = [1, 2, 3, 3, 4, 4, 1, 4, 1, 2, 9, 1, 3];
        let mut moved_at = None;
        for (step, &child) in children.iter().cycle().take(400).enumerate() {
            let was_by_name = matches!(pair.fast_state, FastContentState::Nfa { .. });
            pair.step(lazy, scratch, NameId(child), None)
                .expect("no execution limit in a hand-built model");
            if was_by_name && matches!(pair.fast_state, FastContentState::Dfa { .. }) {
                assert_eq!(moved_at.replace(step as u32 + 1), None);
            }
        }
        // It moved at the first child accepted from the DFA_AFTER_STEPS-th
        // on, and stayed.
        let moved_at = moved_at.expect("the element moved to the DFA");
        assert!((DFA_AFTER_STEPS..DFA_AFTER_STEPS + 3).contains(&moved_at));
        assert!(matches!(pair.fast_state, FastContentState::Dfa { .. }));
    }

    /// `(abstract-head | head | other)*`, with the given member names for the
    /// two heads. The abstract head's own name is not in its set.
    fn substitution_choice(
        abstract_members: &[u32],
        head_members: &[u32],
    ) -> (CompiledContentModel, SubstitutionGroupMap) {
        use slotmap::SlotMap;

        let mut keys: SlotMap<ElementKey, ()> = SlotMap::with_key();
        let abstract_key = keys.insert(());
        let head_key = keys.insert(());

        let fb = FragmentBuilder::new();
        let f_abstract =
            fb.single_term(NfaTerm::element(NameId(1), None, Some(abstract_key)), None);
        let f_head = fb.single_term(NfaTerm::element(NameId(2), None, Some(head_key)), None);
        let f_other = fb.single_term(NfaTerm::element(NameId(3), None, None), None);
        let choice = apply_occurs(
            f_abstract.alternate(f_head).alternate(f_other),
            0,
            MaxOccurs::Unbounded,
        );
        let compiled =
            CompiledContentModel::from_matcher(ContentModelMatcher::Nfa(fragment_to_table(choice)));

        let mut subst = SubstitutionGroupMap::default();
        subst.insert(
            abstract_key,
            abstract_members
                .iter()
                .map(|&n| (NameId(n), None))
                .collect(),
        );
        let mut names: HashSet<(NameId, Option<NameId>), ahash::RandomState> =
            head_members.iter().map(|&n| (NameId(n), None)).collect();
        names.insert((NameId(2), None));
        subst.insert(head_key, names);
        (compiled, subst)
    }

    #[test]
    fn small_substitution_group_becomes_dfa_edges() {
        let (compiled, subst) = substitution_choice(&[100, 101], &[102]);
        let mut next_lazy = 0;
        let fast = FastContentModel::from_compiled(&compiled, Some(&subst), &mut next_lazy);
        assert!(matches!(
            fast,
            FastContentModel::SimpleNfa {
                eligible_for_dfa: true,
                ..
            }
        ));

        let models = vec![fast];
        let mut lazy = LazyDfaCache::default();
        let mut scratch = CountedScratch::default();
        let walk = [
            (NameId(100), None), // member of the abstract head: no declaration reported
            (NameId(1), None),   // the abstract head itself -> rejected
            (NameId(2), None),   // the other head by its own name: its declaration
            (NameId(102), None), // its member
            (NameId(3), None),
            (NameId(101), None),
            (NameId(102), Some(NameId(9))), // member name in another namespace -> rejected
        ];
        // By name first, then on the DFA.
        let st = assert_differential(
            &compiled,
            &models,
            &mut lazy,
            &mut scratch,
            &walk,
            None,
            XsdVersion::V1_0,
            Some(&subst),
        );
        assert!(matches!(st, FastContentState::Nfa { .. }));
        make_busy(&models[0]);
        let st = assert_differential(
            &compiled,
            &models,
            &mut lazy,
            &mut scratch,
            &[
                (NameId(100), None), // member of the abstract head: no declaration reported
                (NameId(1), None),   // the abstract head itself -> rejected
                (NameId(2), None),   // the other head by its own name: its declaration
                (NameId(102), None), // its member
                (NameId(3), None),
                (NameId(101), None),
                (NameId(102), Some(NameId(9))), // member name in another namespace -> rejected
            ],
            None,
            XsdVersion::V1_0,
            Some(&subst),
        );
        assert!(matches!(st, FastContentState::Dfa { .. }));
    }

    #[test]
    fn large_substitution_group_stays_on_the_nfa_path() {
        // One name too many for the DFA: the group stays one hash lookup.
        let members: Vec<u32> = (100..100 + MAX_DFA_SUBST_NAMES as u32).collect();
        let (compiled, subst) = substitution_choice(&members, &[]);
        let mut next_lazy = 0;
        let fast = FastContentModel::from_compiled(&compiled, Some(&subst), &mut next_lazy);
        assert!(matches!(
            fast,
            FastContentModel::SimpleNfa {
                eligible_for_dfa: false,
                ..
            }
        ));

        let models = vec![fast];
        let mut lazy = LazyDfaCache::default();
        let mut scratch = CountedScratch::default();
        let st = assert_differential(
            &compiled,
            &models,
            &mut lazy,
            &mut scratch,
            &[
                (NameId(100), None),
                (NameId(1), None), // the abstract head itself -> rejected
                (NameId(3), None),
                (NameId(2), None),
                (NameId(100 + MAX_DFA_SUBST_NAMES as u32 - 1), None),
            ],
            None,
            XsdVersion::V1_0,
            Some(&subst),
        );
        assert!(matches!(st, FastContentState::Nfa { .. }));
    }

    #[test]
    fn inline_counted_and_lazy_dfa_match_reference_including_spill() {
        // More `b`s than MAX_LAZY_DFA_STATES: the LazyDfa reaches the bound
        // and spills cleanly into InlineCounted mid-element.
        let max_b = MAX_LAZY_DFA_STATES as u32 + 44;
        let compiled = build_counted_sequence(max_b, 100);
        let mut next_lazy = 0;
        let fast = FastContentModel::from_compiled(&compiled, None, &mut next_lazy);
        assert_eq!(next_lazy, 1);
        assert!(matches!(
            fast,
            FastContentModel::InlineCounted {
                lazy_idx: Some(0),
                ..
            }
        ));

        let models = vec![fast];
        let mut lazy = LazyDfaCache::default();
        let mut scratch = CountedScratch::default();

        // Pass 1: warm lazy DFA with short sequences (simulating repeated <prod>).
        for _ in 0..3 {
            let st = assert_differential(
                &compiled,
                &models,
                &mut lazy,
                &mut scratch,
                &[
                    (NameId(1), None),
                    (NameId(3), None),
                    (NameId(3), None),
                    (NameId(4), None),
                ],
                None,
                XsdVersion::V1_0,
                None,
            );
            assert!(matches!(st, FastContentState::LazyDfa { .. }));
        }

        // Pass 2: exceed MAX_LAZY_DFA_STATES with `max_b` `b`s and one more,
        // which is rejected.
        let mut long_seq = vec![(NameId(1), None)];
        long_seq.extend(std::iter::repeat_n((NameId(2), None), max_b as usize + 1));
        long_seq.push((NameId(3), None));
        long_seq.push((NameId(4), None));

        let st = assert_differential(
            &compiled,
            &models,
            &mut lazy,
            &mut scratch,
            &long_seq,
            None,
            XsdVersion::V1_0,
            None,
        );
        assert!(
            matches!(st, FastContentState::InlineCounted { .. }),
            "expected LazyDfa to spill to InlineCounted past MAX_LAZY_DFA_STATES"
        );
        assert!(st.is_complete(&models, &lazy));
        assert_eq!(lazy.slots.len(), 1, "LazyDfaCache must use dense lazy_idx");
    }

    #[test]
    fn dfa_binary_search_branch_on_wide_choice() {
        // 24-way choice exceeds LINEAR_EDGE_THRESHOLD (16) and exercises binary search.
        let fb = FragmentBuilder::new();
        let mut choice = fb.single_term(NfaTerm::element(NameId(1), None, None), None);
        for id in 2..=24 {
            let ns = if id % 2 == 0 { Some(NameId(50)) } else { None };
            choice = choice.alternate(fb.single_term(NfaTerm::element(NameId(id), ns, None), None));
        }
        let compiled =
            CompiledContentModel::from_matcher(ContentModelMatcher::Nfa(fragment_to_table(choice)));
        let mut next_lazy = 0;
        let fast = FastContentModel::from_compiled(&compiled, None, &mut next_lazy);
        make_busy(&fast);

        let models = vec![fast];
        let mut lazy = LazyDfaCache::default();
        let mut scratch = CountedScratch::default();

        for id in 1..=24 {
            let ns = if id % 2 == 0 { Some(NameId(50)) } else { None };
            let st = assert_differential(
                &compiled,
                &models,
                &mut lazy,
                &mut scratch,
                &[(NameId(id), ns)],
                None,
                XsdVersion::V1_0,
                None,
            );
            assert!(matches!(st, FastContentState::Dfa { .. }));
            assert!(st.is_complete(&models, &lazy));

            // Wrong namespace must be rejected identically.
            let wrong_ns = if ns.is_some() { None } else { Some(NameId(50)) };
            let st_bad = assert_differential(
                &compiled,
                &models,
                &mut lazy,
                &mut scratch,
                &[(NameId(id), wrong_ns)],
                None,
                XsdVersion::V1_0,
                None,
            );
            assert!(!st_bad.is_complete(&models, &lazy));
        }
    }

    #[test]
    fn differential_counted_wildcards_priority_open_content_and_all_group() {
        // 1. InlineCounted with wildcard + element priority (XSD 1.0 vs XSD 1.1).
        let fb = FragmentBuilder::new();
        let elem_a = fb.single_term(NfaTerm::element(NameId(1), None, None), None);
        let wild = fb.single_term(
            NfaTerm::wildcard(NamespaceConstraint::Any, ProcessContents::Lax),
            None,
        );
        let rep = apply_occurs(elem_a.alternate(wild), 1, MaxOccurs::Bounded(25));
        let counted_wild =
            CompiledContentModel::from_matcher(ContentModelMatcher::Nfa(fragment_to_table(rep)));

        for version in [XsdVersion::V1_0, XsdVersion::V1_1] {
            let mut next_lazy = 0;
            let fast = FastContentModel::from_compiled(&counted_wild, None, &mut next_lazy);
            assert!(matches!(
                fast,
                FastContentModel::InlineCounted { lazy_idx: None, .. }
            ));
            let models = vec![fast];
            let mut lazy = LazyDfaCache::default();
            let mut scratch = CountedScratch::default();
            assert_differential(
                &counted_wild,
                &models,
                &mut lazy,
                &mut scratch,
                &[
                    (NameId(1), None),
                    (NameId(2), Some(NameId(9))),
                    (NameId(1), None),
                    (NameId(3), None),
                ],
                None,
                version,
                None,
            );
        }

        // 2. InlineCounted with suffix open content.
        let fb = FragmentBuilder::new();
        let fa = apply_occurs(
            fb.single_term(NfaTerm::element(NameId(1), None, None), None),
            1,
            MaxOccurs::Bounded(20),
        );
        let nfa = fragment_to_table(fa);
        let initial = ActiveStates::from_nfa(&nfa);
        let oc = OpenContentInfo {
            mode: TypesOpenContentMode::Suffix,
            namespace_constraint: NamespaceConstraint::Any,
            process_contents: ProcessContents::Lax,
            not_qnames: Vec::new(),
        };
        let compiled_oc = CompiledContentModel::NfaWithOpenContent {
            nfa: Arc::new(nfa),
            initial,
            open_content: Some(oc),
        };
        let mut next_lazy = 0;
        let fast_oc = FastContentModel::from_compiled(&compiled_oc, None, &mut next_lazy);
        assert!(matches!(
            fast_oc,
            FastContentModel::InlineCounted { lazy_idx: None, .. }
        ));
        let models_oc = vec![fast_oc];
        let mut lazy = LazyDfaCache::default();
        let mut scratch = CountedScratch::default();
        let st_oc = assert_differential(
            &compiled_oc,
            &models_oc,
            &mut lazy,
            &mut scratch,
            &[
                (NameId(99), None), // rejected (not accepting yet)
                (NameId(1), None),  // accepted declared element
                (NameId(99), None), // accepted via suffix open content -> locks!
                (NameId(1), None),  // now taken by suffix open content
            ],
            None,
            XsdVersion::V1_1,
            None,
        );
        assert!(matches!(st_oc, FastContentState::SuffixLocked { .. }));

        // 3. AllGroup with element-over-wildcard priority + suffix open content.
        let mut all_model = AllGroupModel::new(vec![
            AllParticle::new(
                NfaTerm::wildcard(NamespaceConstraint::Any, ProcessContents::Lax),
                0,
                MaxOccurs::Unbounded,
                None,
            ),
            AllParticle::new(
                NfaTerm::element(NameId(1), None, None),
                1,
                MaxOccurs::Bounded(1),
                None,
            ),
        ]);
        all_model.open_content = Some(OpenContentWildcard {
            mode: crate::compiler::OpenContentMode::Suffix,
            namespace_constraint: NamespaceConstraint::Any,
            process_contents: ProcessContents::Skip,
            not_qnames: Vec::new(),
        });
        let compiled_all = CompiledContentModel::AllGroup(Arc::new(all_model));
        let mut next_lazy = 0;
        let fast_all = FastContentModel::from_compiled(&compiled_all, None, &mut next_lazy);
        let models_all = vec![fast_all];
        assert_differential(
            &compiled_all,
            &models_all,
            &mut lazy,
            &mut scratch,
            &[
                (NameId(1), None), // element particle wins over wildcard
                (NameId(1), None), // element exhausted -> wildcard particle takes it
                (NameId(2), None), // wildcard particle
            ],
            None,
            XsdVersion::V1_1,
            None,
        );
    }

    /// `a`, then `count` `b`s, then `c`, `d`: accepted by
    /// `build_counted_sequence(max_b, _)` when `count <= max_b`.
    fn counted_walk(count: usize) -> Vec<(NameId, Option<NameId>)> {
        let mut walk = vec![(NameId(1), None)];
        walk.extend(std::iter::repeat_n((NameId(2), None), count));
        walk.push((NameId(3), None));
        walk.push((NameId(4), None));
        walk
    }

    #[test]
    fn lazy_dfas_of_a_run_serve_the_next_run() {
        let compiled = build_counted_sequence(100, 100);
        let mut next_lazy = 0;
        let models = vec![FastContentModel::from_compiled(
            &compiled,
            None,
            &mut next_lazy,
        )];
        let pool = LazyDfaPool::new(next_lazy);
        let mut scratch = CountedScratch::default();
        let mut walk = |lazy: &mut LazyDfaCache, count: usize| {
            let st = assert_differential(
                &compiled,
                &models,
                lazy,
                &mut scratch,
                &counted_walk(count),
                None,
                XsdVersion::V1_0,
                None,
            );
            assert!(matches!(st, FastContentState::LazyDfa { .. }));
            assert!(st.is_complete(&models, lazy));
        };
        let states = |lazy: &LazyDfaCache| lazy.get(0).map(|dfa| dfa.states.len());

        // The first run starts with nothing and learns the walk.
        let mut first = RunLazyDfas::new(&pool);
        assert_eq!(states(&first), None);
        walk(&mut first, 20);
        let learned = states(&first).expect("the run filled the table");
        assert!(learned > 20);
        drop(first);

        // The second run inherits the table: the same walk adds no state,
        // a longer one adds some.
        let mut second = RunLazyDfas::new(&pool);
        assert_eq!(states(&second), Some(learned));
        walk(&mut second, 20);
        assert_eq!(states(&second), Some(learned));
        walk(&mut second, 30);
        let grown = states(&second).expect("the table is still there");
        assert!(grown > learned);

        // A run that overlaps it starts empty, and both are kept.
        let mut overlapping = RunLazyDfas::new(&pool);
        assert_eq!(states(&overlapping), None);
        walk(&mut overlapping, 5);
        drop(second);
        drop(overlapping);
        assert_eq!(pool.idle().len(), 2);
        let third = RunLazyDfas::new(&pool);
        assert!(states(&third).is_some());
    }

    #[test]
    fn a_lazy_dfa_past_its_kept_bound_starts_empty_in_the_next_run() {
        // One state per count of `b`: a walk of more `b`s than
        // MAX_KEPT_LAZY_DFA_STATES leaves a table the next run does not get.
        let long = MAX_KEPT_LAZY_DFA_STATES + 20;
        assert!(long < MAX_LAZY_DFA_STATES, "the walk must not spill");
        let compiled = build_counted_sequence(long as u32, 100);
        let mut next_lazy = 0;
        let models = vec![FastContentModel::from_compiled(
            &compiled,
            None,
            &mut next_lazy,
        )];
        let pool = LazyDfaPool::new(next_lazy);
        let mut scratch = CountedScratch::default();

        let mut run = RunLazyDfas::new(&pool);
        let st = assert_differential(
            &compiled,
            &models,
            &mut run,
            &mut scratch,
            &counted_walk(long),
            None,
            XsdVersion::V1_0,
            None,
        );
        assert!(matches!(st, FastContentState::LazyDfa { .. }));
        let dfa = run.get(0).expect("the run filled the table");
        assert!(dfa.states.len() > MAX_KEPT_LAZY_DFA_STATES);
        assert!(!dfa.capped && !dfa.fits_kept_bounds());
        drop(run);
        assert!(pool.idle().is_empty(), "a cache with no table is not kept");

        // A short walk leaves a table that is kept, and the long walk of a
        // later run grows it past the bound without spilling.
        let mut run = RunLazyDfas::new(&pool);
        assert!(run.get(0).is_none());
        assert_differential(
            &compiled,
            &models,
            &mut run,
            &mut scratch,
            &counted_walk(10),
            None,
            XsdVersion::V1_0,
            None,
        );
        drop(run);
        let mut run = RunLazyDfas::new(&pool);
        assert!(run.get(0).is_some());
        let st = assert_differential(
            &compiled,
            &models,
            &mut run,
            &mut scratch,
            &counted_walk(long),
            None,
            XsdVersion::V1_0,
            None,
        );
        assert!(matches!(st, FastContentState::LazyDfa { .. }));
        drop(run);
        assert!(pool.idle().is_empty());
    }

    /// A frontier no model has: one configuration at NFA state `n`.
    fn made_up_frontier(n: u32, len: usize) -> Vec<InlineConfig> {
        (0..len as u32)
            .map(|i| InlineConfig {
                state_id: n,
                counters: [i, 0, 0, 0],
            })
            .collect()
    }

    #[test]
    fn a_cache_keeps_the_tables_within_bounds_and_the_pool_a_bounded_size() {
        let initial: Arc<[InlineConfig]> = Arc::from(made_up_frontier(0, 1));

        // Of three tables, the one past the kept bound goes.
        let mut cache = LazyDfaCache::default();
        for lazy_idx in [0u32, 5, 9] {
            let dfa = cache.get_or_init(lazy_idx, &initial, false);
            let states = if lazy_idx == 5 {
                MAX_KEPT_LAZY_DFA_STATES + 1
            } else {
                8
            };
            for n in 1..states as u32 {
                dfa.add_state(&made_up_frontier(n, 1), false)
                    .expect("within the bounds of a run");
            }
        }
        assert_eq!(cache.occupied, [0, 5, 9]);
        let bytes = cache.keep_for_next_run();
        assert_eq!(cache.occupied, [0, 9]);
        assert!(cache.get(0).is_some() && cache.get(5).is_none() && cache.get(9).is_some());
        assert_eq!(
            bytes,
            cache.get(0).unwrap().size_estimate() + cache.get(9).unwrap().size_estimate()
        );

        // A state with more edges than the kept bound: the table goes too.
        let mut cache = LazyDfaCache::default();
        let dfa = cache.get_or_init(0, &initial, false);
        for n in 0..MAX_KEPT_LAZY_DFA_STATE_EDGES as u32 + 1 {
            dfa.add_edge(
                0,
                LazyEdge {
                    namespace: None,
                    name: NameId(n),
                    next: 0,
                    info: ElementMatchInfo {
                        element_key: None,
                        resolved_type: None,
                        process_contents: None,
                    },
                },
            );
        }
        assert!(!dfa.fits_kept_bounds());

        // The pool keeps MAX_POOLED_LAZY_CACHES caches of overlapping runs.
        let pool = LazyDfaPool::new(1);
        let mut runs: Vec<RunLazyDfas<'_>> = (0..MAX_POOLED_LAZY_CACHES + 2)
            .map(|_| RunLazyDfas::new(&pool))
            .collect();
        for run in &mut runs {
            run.get_or_init(0, &initial, false);
        }
        drop(runs);
        assert_eq!(pool.idle().len(), MAX_POOLED_LAZY_CACHES);

        // A cache of more than MAX_POOLED_LAZY_BYTES is not kept, though
        // each of its tables is within the kept bounds.
        let pool = LazyDfaPool::new(64);
        let mut run = RunLazyDfas::new(&pool);
        let wide = MAX_KEPT_LAZY_DFA_CONFIGS / MAX_KEPT_LAZY_DFA_STATES;
        for lazy_idx in 0..64u32 {
            let dfa = run.get_or_init(lazy_idx, &initial, false);
            for n in 1..MAX_KEPT_LAZY_DFA_STATES as u32 {
                dfa.add_state(&made_up_frontier(n, wide), false)
                    .expect("within the bounds of a run");
            }
            assert!(dfa.fits_kept_bounds());
        }
        drop(run);
        assert!(pool.idle().is_empty());

        // Without a lazy model a run has nothing to give back.
        let pool = LazyDfaPool::new(0);
        drop(RunLazyDfas::new(&pool));
        assert!(pool.idle().is_empty());
    }

    #[test]
    fn model_over_a_dfa_budget_runs_as_an_nfa() {
        // ((a?){16}){16}: 256 places for one name. The DFA would have one
        // edge per state, and expanding a state visits up to 256 terms, which
        // is over `MAX_DFA_TERM_VISITS` after a few dozen states.
        let fb = FragmentBuilder::new();
        let inner = apply_occurs(
            fb.single_term(NfaTerm::element(NameId(1), None, None), None),
            0,
            MaxOccurs::Bounded(16),
        );
        let outer = apply_occurs(inner, 0, MaxOccurs::Bounded(16));
        let compiled =
            CompiledContentModel::from_matcher(ContentModelMatcher::Nfa(fragment_to_table(outer)));
        let mut next_lazy = 0;
        let fast = FastContentModel::from_compiled(&compiled, None, &mut next_lazy);
        assert!(matches!(
            fast,
            FastContentModel::SimpleNfa {
                eligible_for_dfa: true,
                ..
            }
        ));
        make_busy(&fast);

        let models = vec![fast];
        let mut lazy = LazyDfaCache::default();
        let mut scratch = CountedScratch::default();
        let mut inputs = vec![(NameId(1), None); 256];
        inputs.push((NameId(1), None)); // the 257th -> rejected
        inputs.push((NameId(2), None)); // not in the model -> rejected
        let st = assert_differential(
            &compiled,
            &models,
            &mut lazy,
            &mut scratch,
            &inputs,
            None,
            XsdVersion::V1_0,
            None,
        );
        assert!(matches!(st, FastContentState::Nfa { .. }));
        let FastContentModel::SimpleNfa { names, dfa, .. } = &models[0] else {
            unreachable!();
        };
        assert!(
            matches!(dfa.get(), Some(None)),
            "the build was tried once and gave up"
        );
        assert!(matches!(names.get(), Some(Some(_))));
    }

    #[test]
    fn wide_record_over_the_edge_budget_steps_by_name() {
        // 120 optional elements in a row: the DFA state after the n-th has
        // an edge for each later one, 7,260 in all, over `MAX_DFA_EDGES`.
        const FIELDS: u32 = 120;
        let fb = FragmentBuilder::new();
        let field = |n: u32| {
            apply_occurs(
                fb.single_term(NfaTerm::element(NameId(n), None, None), None),
                0,
                MaxOccurs::Bounded(1),
            )
        };
        let record = (2..=FIELDS).fold(field(1), |seq, n| seq.concat(field(n)));
        let compiled =
            CompiledContentModel::from_matcher(ContentModelMatcher::Nfa(fragment_to_table(record)));
        let mut next_lazy = 0;
        let models = vec![FastContentModel::from_compiled(
            &compiled,
            None,
            &mut next_lazy,
        )];
        make_busy(&models[0]);
        let mut lazy = LazyDfaCache::default();
        let mut scratch = CountedScratch::default();

        let every = |step: u32| -> Vec<(NameId, Option<NameId>)> {
            (1..=FIELDS)
                .filter(|n| n % step == 0)
                .map(|n| (NameId(n), None))
                .collect()
        };
        let mut walks = vec![every(1), every(3), every(50), Vec::new()];
        // An element out of order, an unknown one, a wrong namespace: all
        // rejected, and the walk goes on.
        let mut broken = every(7);
        broken.insert(5, (NameId(7), None));
        broken.insert(9, (NameId(FIELDS + 1), None));
        broken.insert(12, (NameId(100), Some(NameId(9))));
        walks.push(broken);
        for walk in &walks {
            let st = assert_differential(
                &compiled,
                &models,
                &mut lazy,
                &mut scratch,
                walk,
                None,
                XsdVersion::V1_1,
                None,
            );
            assert!(matches!(st, FastContentState::Nfa { .. }));
            assert!(st.is_complete(&models, &lazy));
        }
        let FastContentModel::SimpleNfa { dfa, .. } = &models[0] else {
            unreachable!();
        };
        assert!(
            matches!(dfa.get(), Some(None)),
            "the model is over a DFA budget and goes on by name"
        );
    }

    #[test]
    fn lazy_dfa_stops_remembering_edges_of_a_crowded_state() {
        // (head{0,40}, end): each member of the head's group is a distinct
        // child name, and every one of them leaves the initial state.
        use slotmap::SlotMap;

        let mut keys: SlotMap<ElementKey, ()> = SlotMap::with_key();
        let head_key = keys.insert(());
        let fb = FragmentBuilder::new();
        let head = apply_occurs(
            fb.single_term(NfaTerm::element(NameId(1), None, Some(head_key)), None),
            0,
            MaxOccurs::Bounded(40),
        );
        let end = fb.single_term(NfaTerm::element(NameId(2), None, None), None);
        let compiled = CompiledContentModel::from_matcher(ContentModelMatcher::Nfa(
            fragment_to_table(head.concat(end)),
        ));
        let member_count = 3 * MAX_LAZY_DFA_STATE_EDGES as u32;
        let mut subst = SubstitutionGroupMap::default();
        subst.insert(
            head_key,
            (0..member_count).map(|i| (NameId(100 + i), None)).collect(),
        );

        let mut next_lazy = 0;
        let fast = FastContentModel::from_compiled(&compiled, Some(&subst), &mut next_lazy);
        let models = vec![fast];
        let mut lazy = LazyDfaCache::default();
        let mut scratch = CountedScratch::default();
        // Two rounds: the second one finds the remembered edges, and computes
        // the steps that were not remembered again.
        for _ in 0..2 {
            for i in 0..member_count {
                let st = assert_differential(
                    &compiled,
                    &models,
                    &mut lazy,
                    &mut scratch,
                    &[(NameId(100 + i), None), (NameId(2), None)],
                    None,
                    XsdVersion::V1_0,
                    Some(&subst),
                );
                assert!(st.is_complete(&models, &lazy));
            }
        }
        let dfa = lazy.get(0).expect("the model has a lazy DFA");
        assert_eq!(dfa.states[0].edges.len(), MAX_LAZY_DFA_STATE_EDGES);
    }

    // ------------------------------------------------------------------
    // Randomized differential test
    // ------------------------------------------------------------------

    /// Says where a failing assertion was reached.
    struct OnPanic(String);

    impl Drop for OnPanic {
        fn drop(&mut self) {
            if std::thread::panicking() {
                eprintln!("{}", self.0);
            }
        }
    }

    /// xorshift64*: a fixed sequence, so a failure reproduces from its seed.
    struct Rng(u64);

    impl Rng {
        fn next(&mut self) -> u64 {
            self.0 ^= self.0 >> 12;
            self.0 ^= self.0 << 25;
            self.0 ^= self.0 >> 27;
            self.0.wrapping_mul(0x2545_F491_4F6C_DD1D)
        }

        /// A value in `0..n`.
        fn below(&mut self, n: u32) -> u32 {
            ((self.next() >> 33) % u64::from(n)) as u32
        }

        fn chance(&mut self, percent: u32) -> bool {
            self.below(100) < percent
        }
    }

    /// The namespace some of the generated names are in, and the target
    /// namespace the wildcards are resolved against.
    const TNS: NameId = NameId(50);
    /// Own names of the three substitution-group heads.
    const HEAD_NAMES: [u32; 3] = [60, 61, 62];

    /// The substitution groups of the generated models: an abstract head with
    /// two members, a head with its own name and two members, and a head
    /// with more names than the DFA expands. With `overlap`, the second
    /// group also has the plain name `1`, so that a child named `1` can be a
    /// plain element and a group member at once.
    fn random_test_groups(
        overlap: bool,
    ) -> (Vec<ElementKey>, Vec<ElementKey>, SubstitutionGroupMap) {
        use slotmap::SlotMap;

        let mut keys: SlotMap<ElementKey, ()> = SlotMap::with_key();
        let heads: Vec<ElementKey> = (0..3).map(|_| keys.insert(())).collect();
        // Declarations of plain elements: two terms of one name with
        // different declarations must report the one the reference reports.
        let plain: Vec<ElementKey> = (0..4).map(|_| keys.insert(())).collect();

        let mut subst = SubstitutionGroupMap::default();
        subst.insert(
            heads[0],
            [(NameId(100), None), (NameId(101), None)]
                .into_iter()
                .collect(),
        );
        let mut second: HashSet<(NameId, Option<NameId>), ahash::RandomState> = [
            (NameId(HEAD_NAMES[1]), None),
            (NameId(101), None),
            (NameId(102), None),
        ]
        .into_iter()
        .collect();
        if overlap {
            second.insert((NameId(1), None));
        }
        subst.insert(heads[1], second);
        subst.insert(
            heads[2],
            (0..=MAX_DFA_SUBST_NAMES as u32)
                .map(|i| (NameId(200 + i), None))
                .collect(),
        );
        (heads, plain, subst)
    }

    struct ModelGen<'a> {
        rng: &'a mut Rng,
        fb: FragmentBuilder,
        heads: &'a [ElementKey],
        plain: &'a [ElementKey],
        wildcards: bool,
        large_group: bool,
        /// Counted loops still allowed: nested ones multiply the frontier.
        counted_left: u32,
        /// Whether two terms that accept one child may report different
        /// things for it (two declarations of one name, two wildcards with
        /// different `processContents`). Such a model violates Unique
        /// Particle Attribution. The reference state reports the term of the
        /// lowest NFA state when the model is counter-free, which the DFA
        /// must reproduce; for a counted model it reports the first one in
        /// the iteration order of a hash set, which nothing can reproduce.
        ambiguous: bool,
    }

    impl ModelGen<'_> {
        fn leaf(&mut self) -> crate::compiler::NfaFragment {
            let term = match self.rng.below(14) {
                0 if self.wildcards => {
                    let constraint = match self.rng.below(4) {
                        0 => NamespaceConstraint::Other,
                        1 => NamespaceConstraint::Local,
                        2 => NamespaceConstraint::TargetNamespace,
                        _ => NamespaceConstraint::Any,
                    };
                    let process = if self.ambiguous && self.rng.chance(50) {
                        ProcessContents::Skip
                    } else {
                        ProcessContents::Lax
                    };
                    NfaTerm::wildcard(constraint, process)
                }
                1 | 2 => {
                    let i = if self.large_group {
                        self.rng.below(3)
                    } else {
                        self.rng.below(2)
                    } as usize;
                    NfaTerm::element(NameId(HEAD_NAMES[i]), None, Some(self.heads[i]))
                }
                _ => {
                    let n = 1 + self.rng.below(4);
                    let ns = self.rng.chance(15).then_some(TNS);
                    let key = if self.ambiguous {
                        self.rng
                            .chance(40)
                            .then(|| self.plain[self.rng.below(4) as usize])
                    } else {
                        // One declaration per name; names 2 and 4 have one.
                        matches!(n, 2 | 4).then(|| self.plain[n as usize - 1])
                    };
                    NfaTerm::element(NameId(n), ns, key)
                }
            };
            self.fb.single_term(term, None)
        }

        fn particle(&mut self, depth: u32) -> crate::compiler::NfaFragment {
            let shape = if depth == 0 { 0 } else { self.rng.below(10) };
            let frag = match shape {
                0..=3 => self.leaf(),
                4..=6 => {
                    let mut frag = self.particle(depth - 1);
                    for _ in 0..1 + self.rng.below(2) {
                        frag = frag.concat(self.particle(depth - 1));
                    }
                    frag
                }
                _ => {
                    let mut frag = self.particle(depth - 1);
                    for _ in 0..1 + self.rng.below(2) {
                        frag = frag.alternate(self.particle(depth - 1));
                    }
                    frag
                }
            };
            let (min, max) = match self.rng.below(14) {
                0..=5 => return frag,
                6 => (0, MaxOccurs::Bounded(1)),
                7 => (0, MaxOccurs::Unbounded),
                8 => (1, MaxOccurs::Unbounded),
                9 => (2, MaxOccurs::Bounded(3)),
                10 => (0, MaxOccurs::Bounded(2)),
                // Above the unroll threshold: a counted loop.
                11 | 12 if self.counted_left > 0 => {
                    self.counted_left -= 1;
                    let max = 17 + self.rng.below(10);
                    (self.rng.below(3), MaxOccurs::Bounded(max))
                }
                _ => (1, MaxOccurs::Bounded(2)),
            };
            apply_occurs(frag, min, max)
        }
    }

    /// A child name for the next step: mostly one the reference state
    /// expects (so that walks get deep into the model), sometimes any name.
    fn random_child(
        rng: &mut Rng,
        expected: &[ExpectedTerm],
        heads: &[ElementKey],
        subst: &SubstitutionGroupMap,
    ) -> (NameId, Option<NameId>) {
        if !expected.is_empty() && rng.chance(80) {
            let (name, ns, key) = expected[rng.below(expected.len() as u32) as usize];
            if let Some(names) = key
                .filter(|k| heads.contains(k))
                .and_then(|k| subst.get(&k))
            {
                // A member of the head's group, in the set's own order.
                let mut names: Vec<_> = names.iter().copied().collect();
                names.sort_unstable_by_key(|&(n, ns)| name_sort_key(n, ns));
                return names[rng.below(names.len() as u32) as usize];
            }
            return (name, ns);
        }
        let name = match rng.below(10) {
            0 => 100 + rng.below(3),
            1 => HEAD_NAMES[rng.below(3) as usize],
            2 => 9, // in no model
            _ => 1 + rng.below(4),
        };
        (NameId(name), rng.chance(20).then_some(TNS))
    }

    /// Random content models, each walked by random children under both XSD
    /// versions, the fast state beside the reference state at every step.
    #[test]
    fn random_models_match_the_reference_state() {
        const SEEDS: u64 = 300;
        const WALKS: u32 = 6;
        const STEPS: u32 = 16;

        let (heads, plain, subst_overlap) = random_test_groups(true);
        let (heads_plain, _, subst_plain) = random_test_groups(false);
        assert_eq!(heads, heads_plain, "both maps are keyed by the same heads");
        // How often each kind of fast state was the one stepped, and how many
        // steps were accepted: the generator must keep reaching all of them.
        let mut kinds = [0u32; 6];
        let mut accepted_steps = 0u32;
        let mut dfa_models = 0u32;
        // How many runs started with a lazy DFA an earlier run had filled.
        let mut inherited_tables = 0u32;
        // How many steps an eligible model took by name.
        let mut by_name_steps = 0u32;

        for seed in 1..=SEEDS {
            let mut rng = Rng(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15));
            let open_content = rng.chance(15);
            let counted_left = match rng.below(10) {
                0..=3 => 0,
                4..=6 => 1,
                7 | 8 => 2,
                _ => 6, // more counters than an `InlineConfig` holds
            };
            let ambiguous = counted_left == 0;
            let subst = if ambiguous {
                &subst_overlap
            } else {
                &subst_plain
            };
            let mut gen = ModelGen {
                fb: FragmentBuilder::new(),
                heads: &heads,
                plain: &plain,
                wildcards: rng.chance(35),
                large_group: rng.chance(10),
                counted_left,
                ambiguous,
                rng: &mut rng,
            };
            let table = fragment_to_table(gen.particle(3));
            let Ok(mut compiled) =
                CompiledContentModel::try_from_matcher(ContentModelMatcher::Nfa(table))
            else {
                continue; // the initial closure is over an execution limit
            };
            if open_content {
                let CompiledContentModel::Nfa { nfa, initial } = compiled else {
                    unreachable!("an NFA matcher compiles to an NFA model");
                };
                compiled = CompiledContentModel::NfaWithOpenContent {
                    nfa,
                    initial,
                    open_content: Some(OpenContentInfo {
                        mode: if rng.chance(50) {
                            TypesOpenContentMode::Suffix
                        } else {
                            TypesOpenContentMode::Interleave
                        },
                        namespace_constraint: if rng.chance(50) {
                            NamespaceConstraint::Any
                        } else {
                            NamespaceConstraint::Other
                        },
                        process_contents: ProcessContents::Lax,
                        not_qnames: vec![(None, NameId(4))],
                    }),
                };
            }

            for xsd_version in [XsdVersion::V1_0, XsdVersion::V1_1] {
                let mut next_lazy = 0;
                let models = vec![FastContentModel::from_compiled(
                    &compiled,
                    Some(subst),
                    &mut next_lazy,
                )];
                let _context = OnPanic(format!(
                    "seed {seed}, {xsd_version:?}, model {:.60}",
                    format!("{:?}", models[0])
                ));
                // An eligible model is busy from the start, or gets busy
                // during the walks, or steps by name to the end.
                let eligible = if let FastContentModel::SimpleNfa {
                    eligible_for_dfa: true,
                    steps_by_name,
                    ..
                } = &models[0]
                {
                    let steps_before = match seed % 4 {
                        0 => 0,
                        1 => DFA_AFTER_STEPS,
                        _ => DFA_AFTER_STEPS - 8 * (1 + rng.below(4)),
                    };
                    steps_by_name.store(steps_before, Ordering::Relaxed);
                    true
                } else {
                    false
                };
                // Two walks to a run, and each run with the cache the pool
                // of the model lends it, as the runs of one validator have.
                let pool = LazyDfaPool::new(next_lazy);
                let mut lazy = RunLazyDfas::new(&pool);
                let mut scratch = CountedScratch::default();
                for walk in 0..WALKS {
                    if walk > 0 && walk % 2 == 0 {
                        drop(lazy);
                        lazy = RunLazyDfas::new(&pool);
                        inherited_tables += u32::from(lazy.get(0).is_some());
                    }
                    let mut pair = Pair::open(
                        &compiled,
                        &models,
                        &lazy,
                        Some(TNS),
                        xsd_version,
                        Some(subst),
                    );
                    for _ in 0..STEPS {
                        kinds[match pair.fast_state {
                            FastContentState::Dfa { .. } => 0,
                            FastContentState::LazyDfa { .. } => 1,
                            FastContentState::InlineCounted { .. } => 2,
                            FastContentState::Nfa { .. } => {
                                by_name_steps += u32::from(eligible);
                                3
                            }
                            FastContentState::SuffixLocked { .. } => 4,
                            _ => 5,
                        }] += 1;
                        let expected = ref_expected_set(&pair.ref_state);
                        let (name, ns) = random_child(&mut rng, &expected, &heads, subst);
                        match pair.step(&mut lazy, &mut scratch, name, ns) {
                            Some(true) => accepted_steps += 1,
                            Some(false) => {}
                            None => break,
                        }
                    }
                }
                if let FastContentModel::SimpleNfa { dfa, .. } = &models[0] {
                    dfa_models += u32::from(matches!(dfa.get(), Some(Some(_))));
                }
            }
        }

        let [dfa, lazy_dfa, inline, nfa, suffix_locked, other] = kinds;
        assert_eq!(other, 0);
        for (kind, steps, at_least) in [
            ("Dfa", dfa, 10_000),
            ("LazyDfa", lazy_dfa, 4_000),
            ("InlineCounted", inline, 2_000),
            ("Nfa", nfa, 5_000),
            ("SuffixLocked", suffix_locked, 500),
        ] {
            assert!(
                steps > at_least,
                "only {steps} steps from a {kind} state: {kinds:?}"
            );
        }
        assert!(
            dfa_models > 150,
            "only {dfa_models} models were determinized"
        );
        assert!(
            accepted_steps > 15_000,
            "only {accepted_steps} accepted steps"
        );
        assert!(
            inherited_tables > 200,
            "only {inherited_tables} runs inherited a lazy DFA"
        );
        assert!(by_name_steps > 5_000, "only {by_name_steps} steps by name");
    }
}
