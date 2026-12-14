//! Arena-based storage for XPath AST nodes.
//!
//! This module provides an arena allocator for AST nodes, allowing efficient
//! storage and reference by ID. This approach avoids recursive ownership issues
//! and enables efficient tree manipulation.

use std::sync::atomic::{AtomicU64, Ordering};

use num_bigint::BigInt;
use rust_decimal::Decimal;

use crate::xpath::ast::AstNode;
use crate::xpath::eval::KeptStep;
use crate::xpath::optimize::Form;

/// Unique identifier for an AST node within an arena.
///
/// This is a simple index into the arena's node vector. The value 0 is reserved
/// as a sentinel for "no node" in some contexts.
pub type AstNodeId = u32;

/// Sentinel value indicating no node (used for optional references).
pub const NO_NODE: AstNodeId = u32::MAX;

/// Source location span within the input string.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct SourceSpan {
    /// Start byte offset (inclusive).
    pub start: usize,
    /// End byte offset (exclusive).
    pub end: usize,
}

impl SourceSpan {
    /// Create a new source span.
    #[inline]
    pub fn new(start: usize, end: usize) -> Self {
        Self { start, end }
    }

    /// Create an empty span at a single position.
    #[inline]
    pub fn at(pos: usize) -> Self {
        Self {
            start: pos,
            end: pos,
        }
    }

    /// Merge two spans into one that covers both.
    #[inline]
    pub fn merge(self, other: Self) -> Self {
        Self {
            start: self.start.min(other.start),
            end: self.end.max(other.end),
        }
    }

    /// Check if this span is empty (zero length).
    #[inline]
    pub fn is_empty(&self) -> bool {
        self.start >= self.end
    }

    /// Get the length of this span in bytes.
    #[inline]
    pub fn len(&self) -> usize {
        self.end.saturating_sub(self.start)
    }
}

/// Arena for storing AST nodes.
///
/// Nodes are stored in a contiguous vector and referenced by `AstNodeId`.
/// This enables efficient allocation and avoids recursive Box structures.
pub struct AstArena {
    nodes: Vec<AstNode>,
    /// The values of numeric literals, converted when the expression is
    /// bound, by node id in ascending order: an evaluation copies the value
    /// instead of converting the literal's text. A node handed out mutably
    /// loses its value, and then is converted when it is evaluated.
    literals: Vec<(AstNodeId, NumericLiteral)>,
    /// What an evaluation of a path step or a filter expression would
    /// compute from the tree alone, by node id in ascending order; kept once
    /// the whole expression is bound. A step's kept data depends on the nodes
    /// below it, so it is valid only while the arena is unchanged: while
    /// `steps_serial` is [`serial`](Self::serial).
    steps: Vec<(AstNodeId, KeptStep)>,
    /// The serial `steps` was kept at.
    steps_serial: u64,
    /// What compiling decided about each node, by node id: work its handler
    /// can skip ([`Form`]). Empty when nothing was decided, and shorter than
    /// `nodes` when the last nodes are plain. Like `steps`, valid only while
    /// `forms_serial` is [`serial`](Self::serial): after any change of the
    /// arena every node reads as plain.
    forms: Vec<Form>,
    /// The serial `forms` was installed at.
    forms_serial: u64,
    /// What this arena's node ids mean, as a number no other arena — live or
    /// dropped — ever carries; see [`serial`](Self::serial).
    serial: u64,
}

/// The value of a numeric literal, kept by [`AstArena`] when the expression
/// is bound.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum NumericLiteral {
    Integer(BigInt),
    Decimal(Decimal),
    Double(f64),
}

/// Source of [`AstArena::serial`]. Starts at 1, so that 0 can stand for "no
/// arena" in a cache that has not seen one yet.
static NEXT_ARENA_SERIAL: AtomicU64 = AtomicU64::new(1);

#[inline]
fn next_arena_serial() -> u64 {
    NEXT_ARENA_SERIAL.fetch_add(1, Ordering::Relaxed)
}

impl std::fmt::Debug for AstArena {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AstArena")
            .field("nodes", &self.nodes)
            .finish()
    }
}

impl Default for AstArena {
    #[inline]
    fn default() -> Self {
        Self::new()
    }
}

impl Clone for AstArena {
    /// A clone can be changed independently of the original, so it is a
    /// different arena and gets its own serial.
    fn clone(&self) -> Self {
        let serial = next_arena_serial();
        let kept = self.steps_serial == self.serial;
        let decided = self.forms_serial == self.serial;
        Self {
            nodes: self.nodes.clone(),
            literals: self.literals.clone(),
            steps: if kept { self.steps.clone() } else { Vec::new() },
            steps_serial: if kept { serial } else { 0 },
            forms: if decided {
                self.forms.clone()
            } else {
                Vec::new()
            },
            forms_serial: if decided { serial } else { 0 },
            serial,
        }
    }
}

impl AstArena {
    /// Create a new empty arena.
    #[inline]
    pub fn new() -> Self {
        Self {
            nodes: Vec::new(),
            literals: Vec::new(),
            steps: Vec::new(),
            steps_serial: 0,
            forms: Vec::new(),
            forms_serial: 0,
            serial: next_arena_serial(),
        }
    }

    /// Create an arena with pre-allocated capacity.
    #[inline]
    pub fn with_capacity(capacity: usize) -> Self {
        Self {
            nodes: Vec::with_capacity(capacity),
            literals: Vec::new(),
            steps: Vec::new(),
            steps_serial: 0,
            forms: Vec::new(),
            forms_serial: 0,
            serial: next_arena_serial(),
        }
    }

    /// An identity of this arena's contents that no other arena shares.
    ///
    /// A run keys what it caches about an AST node by this serial and the node
    /// id. An address would not do: once an arena is dropped, a new one can be
    /// allocated at the same address and would then be answered from the old
    /// one's entries. Every arena gets a fresh serial when it is created or
    /// cloned, and again whenever it is changed through `&mut self` (so node ids
    /// that may now mean something else are never matched with old entries).
    #[inline]
    pub(crate) fn serial(&self) -> u64 {
        self.serial
    }

    /// Add a node to the arena and return its ID.
    #[inline]
    pub fn add(&mut self, node: AstNode) -> AstNodeId {
        let id = self.nodes.len() as AstNodeId;
        self.nodes.push(node);
        self.serial = next_arena_serial();
        id
    }

    /// Get a reference to a node by ID.
    ///
    /// # Panics
    /// Panics if the ID is out of bounds.
    #[inline]
    pub fn get(&self, id: AstNodeId) -> &AstNode {
        &self.nodes[id as usize]
    }

    /// Get a mutable reference to a node by ID.
    ///
    /// # Panics
    /// Panics if the ID is out of bounds.
    #[inline]
    pub fn get_mut(&mut self, id: AstNodeId) -> &mut AstNode {
        self.serial = next_arena_serial();
        self.forget_literal(id);
        &mut self.nodes[id as usize]
    }

    /// Try to get a reference to a node by ID.
    #[inline]
    pub fn try_get(&self, id: AstNodeId) -> Option<&AstNode> {
        self.nodes.get(id as usize)
    }

    /// Try to get a mutable reference to a node by ID.
    #[inline]
    pub fn try_get_mut(&mut self, id: AstNodeId) -> Option<&mut AstNode> {
        self.serial = next_arena_serial();
        self.forget_literal(id);
        self.nodes.get_mut(id as usize)
    }

    /// Keep `value` as the value of the numeric literal `id`, for its
    /// evaluations to copy. The node keeps its text, and its meaning does not
    /// change, so the serial stays.
    pub(crate) fn set_literal(&mut self, id: AstNodeId, value: NumericLiteral) {
        match self.literals.binary_search_by_key(&id, |(at, _)| *at) {
            Ok(index) => self.literals[index].1 = value,
            Err(index) => self.literals.insert(index, (id, value)),
        }
    }

    /// The value kept for the numeric literal `id`, if any.
    #[inline]
    pub(crate) fn literal(&self, id: AstNodeId) -> Option<&NumericLiteral> {
        self.literals
            .binary_search_by_key(&id, |(at, _)| *at)
            .ok()
            .map(|index| &self.literals[index].1)
    }

    /// Keep `steps` for the arena as it is now (see `steps`).
    pub(crate) fn set_kept_steps(&mut self, steps: Vec<(AstNodeId, KeptStep)>) {
        self.steps = steps;
        self.steps_serial = self.serial;
    }

    /// What was kept for the path step or filter expression `id`, if the
    /// arena has not changed since.
    #[inline]
    pub(crate) fn kept_step(&self, id: AstNodeId) -> Option<&KeptStep> {
        if self.steps_serial != self.serial {
            return None;
        }
        self.steps
            .binary_search_by_key(&id, |(at, _)| *at)
            .ok()
            .map(|index| &self.steps[index].1)
    }

    /// Install `forms`, by node id, as what compiling decided about the arena
    /// as it is now, in place of every earlier decision (a node past the end
    /// of `forms` is plain; nothing is kept when every node is). Unlike
    /// [`get_mut`](Self::get_mut) this changes no node, so the serial stays,
    /// and with it the kept literals and steps; the next change of the arena
    /// makes every node plain again.
    pub(crate) fn set_forms(&mut self, forms: Vec<Form>) {
        self.forms = if forms.iter().all(|form| *form == Form::Plain) {
            Vec::new()
        } else {
            forms
        };
        self.forms_serial = self.serial;
    }

    /// What compiling decided about the node `id`: [`Form::Plain`] when
    /// nothing was decided, and for every node once the arena has changed
    /// since.
    #[inline]
    pub(crate) fn form(&self, id: AstNodeId) -> Form {
        if self.forms_serial != self.serial {
            return Form::Plain;
        }
        self.forms.get(id as usize).copied().unwrap_or(Form::Plain)
    }

    /// Drop the value kept for `id`: its node is being handed out mutably.
    #[inline]
    fn forget_literal(&mut self, id: AstNodeId) {
        if let Ok(index) = self.literals.binary_search_by_key(&id, |(at, _)| *at) {
            self.literals.remove(index);
        }
    }

    /// Get the number of nodes in the arena.
    #[inline]
    pub fn len(&self) -> usize {
        self.nodes.len()
    }

    /// Check if the arena is empty.
    #[inline]
    pub fn is_empty(&self) -> bool {
        self.nodes.is_empty()
    }

    /// Clear all nodes from the arena.
    #[inline]
    pub fn clear(&mut self) {
        self.nodes.clear();
        self.literals.clear();
        self.steps.clear();
        self.forms.clear();
        self.serial = next_arena_serial();
    }

    /// Iterate over all nodes in the arena.
    #[inline]
    pub fn iter(&self) -> impl Iterator<Item = (AstNodeId, &AstNode)> {
        self.nodes
            .iter()
            .enumerate()
            .map(|(i, n)| (i as AstNodeId, n))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::xpath::ast::{AstNode, ValueNode};

    #[test]
    fn test_source_span() {
        let span = SourceSpan::new(10, 20);
        assert_eq!(span.start, 10);
        assert_eq!(span.end, 20);
        assert_eq!(span.len(), 10);
        assert!(!span.is_empty());

        let empty = SourceSpan::at(5);
        assert!(empty.is_empty());
        assert_eq!(empty.len(), 0);
    }

    #[test]
    fn test_span_merge() {
        let a = SourceSpan::new(10, 20);
        let b = SourceSpan::new(15, 30);
        let merged = a.merge(b);
        assert_eq!(merged.start, 10);
        assert_eq!(merged.end, 30);
    }

    #[test]
    fn test_arena_basic() {
        let mut arena = AstArena::new();
        assert!(arena.is_empty());

        let id1 = arena.add(AstNode::Value(ValueNode::Empty));
        let id2 = arena.add(AstNode::Value(ValueNode::Boolean(true)));

        assert_eq!(arena.len(), 2);
        assert_eq!(id1, 0);
        assert_eq!(id2, 1);
    }

    #[test]
    fn test_arena_get() {
        let mut arena = AstArena::new();
        let id = arena.add(AstNode::Value(ValueNode::String("test".to_string())));

        match arena.get(id) {
            AstNode::Value(ValueNode::String(s)) => assert_eq!(s, "test"),
            _ => panic!("Unexpected node type"),
        }
    }

    #[test]
    fn test_arena_try_get() {
        let arena = AstArena::new();
        assert!(arena.try_get(0).is_none());
        assert!(arena.try_get(100).is_none());
    }

    /// An arena of three nodes with the forms the compiler could decide for
    /// `(1)`: the `Expr` forwards to the literal.
    fn decided() -> AstArena {
        let mut arena = AstArena::new();
        let one = arena.add(AstNode::Value(ValueNode::Integer("1".to_string())));
        let expr = arena.add(AstNode::Expr(crate::xpath::ast::ExprNode::single(
            one,
            SourceSpan::new(0, 3),
        )));
        arena.add(AstNode::Value(ValueNode::Empty));
        arena.set_forms(vec![Form::Plain, Form::Forward(one), Form::Plain]);
        assert_eq!(arena.form(expr), Form::Forward(one));
        arena
    }

    #[test]
    fn forms_read_as_installed_and_plain_past_the_end() {
        let arena = decided();
        assert_eq!(arena.form(0), Form::Plain);
        assert_eq!(arena.form(1), Form::Forward(0));
        assert_eq!(arena.form(2), Form::Plain);
        assert_eq!(arena.form(3), Form::Plain);
        assert_eq!(arena.form(NO_NODE), Form::Plain);
    }

    #[test]
    fn every_change_of_the_arena_makes_every_node_plain() {
        let mut arena = decided();
        arena.add(AstNode::Value(ValueNode::Empty));
        assert_eq!(arena.form(1), Form::Plain);

        let mut arena = decided();
        let _ = arena.get_mut(2);
        assert_eq!(arena.form(1), Form::Plain, "get_mut of another node");

        let mut arena = decided();
        let _ = arena.try_get_mut(0);
        assert_eq!(arena.form(1), Form::Plain);

        let mut arena = decided();
        let _ = arena.try_get_mut(99);
        assert_eq!(arena.form(1), Form::Plain, "even a miss");

        let mut arena = decided();
        arena.clear();
        arena.add(AstNode::Value(ValueNode::Empty));
        arena.add(AstNode::Value(ValueNode::Empty));
        assert_eq!(arena.form(1), Form::Plain, "cleared and filled again");
    }

    #[test]
    fn kept_values_do_not_touch_the_forms() {
        let mut arena = decided();
        arena.set_literal(0, NumericLiteral::Integer(1.into()));
        arena.set_kept_steps(Vec::new());
        assert_eq!(arena.form(1), Form::Forward(0));
    }

    #[test]
    fn a_new_decision_replaces_every_earlier_one() {
        let mut arena = decided();
        arena.set_forms(vec![Form::Plain, Form::Plain, Form::Forward(0)]);
        assert_eq!(arena.form(1), Form::Plain);
        assert_eq!(arena.form(2), Form::Forward(0));
        arena.set_forms(Vec::new());
        assert_eq!(arena.form(2), Form::Plain);
    }

    #[test]
    fn a_clone_carries_only_valid_forms() {
        let arena = decided();
        let clone = arena.clone();
        assert_ne!(clone.serial(), arena.serial());
        assert_eq!(clone.form(1), Form::Forward(0));

        // Changing the clone leaves the original's decisions alone.
        let mut changed = clone.clone();
        changed.add(AstNode::Value(ValueNode::Empty));
        assert_eq!(changed.form(1), Form::Plain);
        assert_eq!(arena.form(1), Form::Forward(0));

        // A clone of a changed arena has none, not even after its serial
        // moves on.
        let stale = changed.clone();
        assert_eq!(stale.form(1), Form::Plain);
    }

    #[test]
    fn the_arena_stays_send_and_sync() {
        fn send_sync<T: Send + Sync>() {}
        send_sync::<AstArena>();
        send_sync::<Form>();
    }

    #[test]
    fn test_arena_iter() {
        let mut arena = AstArena::new();
        arena.add(AstNode::Value(ValueNode::Empty));
        arena.add(AstNode::Value(ValueNode::Boolean(true)));

        let ids: Vec<_> = arena.iter().map(|(id, _)| id).collect();
        assert_eq!(ids, vec![0, 1]);
    }
}
