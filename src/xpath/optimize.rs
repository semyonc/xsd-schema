//! What compiling decides about a bound expression, kept beside its nodes.
//!
//! [`optimize`] runs once, in [`XPathExpr::compile_with_vars`], after the
//! expression is bound and its dependencies and steps are read. It walks the
//! tree and decides, for some nodes, work that their handler in
//! [`eval_node`](super::eval::eval_node) can skip without any change to what
//! an evaluation returns or raises, in any evaluation context. The decisions
//! are installed in the arena ([`AstArena::set_forms`]) and read with
//! [`AstArena::form`]. The tree itself is not changed: every node keeps its
//! kind, children, names and spans, and [`XPathExpr::arena`] shows it as it
//! was bound.
//!
//! A decision is valid only for the arena it was made for: any change of the
//! arena makes every node plain again, and a tree a host builds or edits is
//! evaluated as it is.
//!
//! [`XPathExpr::compile_with_vars`]: super::api::XPathExpr::compile_with_vars
//! [`XPathExpr::arena`]: super::api::XPathExpr::arena

use crate::xpath::arena::{AstArena, AstNodeId, NO_NODE};
use crate::xpath::ast::AstNode;
use crate::xpath::depth::children;

/// What compiling decided about one node: the work its handler can skip.
///
/// Holds no name, value, cursor or callback, only node ids of the same arena,
/// so an arena keeps no more than its nodes do and stays `Send + Sync`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) enum Form {
    /// Nothing decided: the handler does all its work.
    #[default]
    Plain,
    /// The node evaluates to exactly what the node with this id evaluates to,
    /// in every evaluation context: the same value, the same error. The target
    /// is never itself forwarded, so one look reaches it.
    Forward(AstNodeId),
}

/// A walk's stack entry with this bit is a node whose children are done; one
/// without it, a node to enter. A node id never has it: an arena of 2^31 nodes
/// would not fit in memory.
const CHILDREN_DONE: u32 = 1 << 31;

/// Decide what the handlers of the tree under `root` can skip, install it in
/// `arena`, and return the node an evaluation of the whole expression can
/// start at: `root`, or the target of its forward.
///
/// The walk keeps an explicit stack and visits children before their parent,
/// so neither a deeply nested expression nor a long path recurses here. A node
/// reached a second time is not walked again; a tree the parser built has no
/// such node.
pub(crate) fn optimize(arena: &mut AstArena, root: AstNodeId) -> AstNodeId {
    let len = arena.len();
    let mut forms = vec![Form::Plain; len];
    let mut entered = vec![false; len];
    let mut stack: Vec<u32> = Vec::with_capacity(16);
    stack.push(root);
    while let Some(entry) = stack.pop() {
        if entry & CHILDREN_DONE != 0 && entry != NO_NODE {
            let id = entry & !CHILDREN_DONE;
            if entered.get(id as usize) == Some(&true) {
                forms[id as usize] = decide(arena, id, &forms);
            }
            continue;
        }
        // A child id past the end of the arena (a sentinel) is no node.
        let Some(was_entered) = entered.get_mut(entry as usize) else {
            continue;
        };
        if std::mem::replace(was_entered, true) {
            continue;
        }
        stack.push(entry | CHILDREN_DONE);
        children(arena.get(entry), &mut stack);
    }
    let entry = effective(&forms, root);
    arena.set_forms(forms);
    entry
}

/// The node `id` evaluates to: the target of its forward, or itself.
fn effective(forms: &[Form], id: AstNodeId) -> AstNodeId {
    match forms.get(id as usize) {
        Some(Form::Forward(target)) => *target,
        _ => id,
    }
}

/// What the handler of `id` can skip, its children decided in `forms`.
fn decide(arena: &AstArena, id: AstNodeId, forms: &[Form]) -> Form {
    match arena.get(id) {
        // `eval_node` evaluates an `Expr` of one item as that item, in every
        // mode (only two or more items are refused in XPath 1.0).
        AstNode::Expr(expr) if expr.items.len() == 1 => {
            Form::Forward(effective(forms, expr.items[0]))
        }
        // `eval_path_expr` evaluates a relative path of one primary as that
        // primary, its value made canonical by `XPathValue::from_sequence`.
        // The context item and a literal are never a `Sequence`, so for them
        // that is no change, in every mode and context: an atomic context item
        // is the value of `.`, a missing one raises XPDY0002 in `.` itself. A
        // variable, a call or a cast can give a vector of one item or none, and
        // keep the path; so does a bare step, which needs the path's origin.
        AstNode::PathExpr(path) if !path.is_absolute && path.steps.len() == 1 => {
            let target = effective(forms, path.steps[0]);
            match arena.get(target) {
                AstNode::ContextItem(_) | AstNode::Value(_) => Form::Forward(target),
                _ => Form::Plain,
            }
        }
        _ => Form::Plain,
    }
}

#[cfg(test)]
#[path = "optimize_tests.rs"]
mod tests;
