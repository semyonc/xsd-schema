//! What compiling decides about a bound expression: the decisions themselves,
//! read from the arena of a compiled expression.

use super::*;
use crate::namespace::table::NameTable;
use crate::xpath::api::XPathExpr;
use crate::xpath::context::XPathContext;

fn compiled(source: &str) -> XPathExpr {
    let names = NameTable::new();
    let ctx = XPathContext::new(&names);
    XPathExpr::compile(source, &ctx).unwrap_or_else(|e| panic!("{source}: {e}"))
}

#[test]
fn an_expr_of_one_item_forwards_to_it() {
    let expr = compiled("(1)");
    let arena = expr.arena();
    let AstNode::Expr(outer) = arena.get(expr.root()) else {
        panic!("the root of an expression is an Expr");
    };
    assert_eq!(arena.form(expr.root()), Form::Forward(outer.items[0]));
}

#[test]
fn an_expr_of_two_items_or_none_is_plain() {
    for source in ["1, 2", "()", "(1, 2)[1]"] {
        let expr = compiled(source);
        let arena = expr.arena();
        for (id, node) in arena.iter() {
            if let AstNode::Expr(expr_node) = node {
                if expr_node.items.len() != 1 {
                    assert_eq!(arena.form(id), Form::Plain, "{source}: node {id}");
                }
            }
        }
    }
}

#[test]
fn a_long_flat_path_and_a_deep_expression_are_walked_without_recursion() {
    // 2,000 steps side by side, and the deepest nesting the parser accepts.
    let flat = vec!["a"; 2_000].join("/");
    let expr = compiled(&flat);
    assert!(matches!(expr.arena().form(expr.root()), Form::Forward(_)));

    // Binding and evaluation recurse, and an unoptimized build's frames are
    // large (`depth.rs`), so the deep case gets a thread with a large stack.
    std::thread::Builder::new()
        .stack_size(1 << 28)
        .spawn(|| {
            let depth = crate::xpath::depth::MAX_EXPRESSION_DEPTH / 2 - 2;
            let deep = format!("{}1{}", "(".repeat(depth), ")".repeat(depth));
            let expr = compiled(&deep);
            assert!(matches!(expr.arena().form(expr.root()), Form::Forward(_)));
        })
        .unwrap()
        .join()
        .unwrap();
}

#[test]
fn a_tree_built_by_hand_is_plain() {
    use crate::xpath::arena::SourceSpan;
    use crate::xpath::ast::{ExprNode, ValueNode};
    let mut arena = AstArena::new();
    let one = arena.add(AstNode::Value(ValueNode::Integer("1".to_string())));
    let root = arena.add(AstNode::Expr(ExprNode::single(one, SourceSpan::new(0, 1))));
    assert_eq!(arena.form(root), Form::Plain);
}
