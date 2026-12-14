//! XPath AST evaluation phase.
//!
//! This module provides the `eval_node()` function which evaluates a bound
//! XPath AST at runtime. The AST must be bound using `bind_node()` before
//! evaluation.
//!
//! ## Supported Node Types
//!
//! Currently implemented:
//! - `Value` - Literal values (string, integer, double, boolean, empty)
//! - `ContextItem` - Context item reference (`.`)
//! - `VarRef` - Variable references
//! - `Expr` - Sequence expressions
//! - `If` - Conditional expressions
//! - `FunctionCall` - Function calls (dispatched via `eval_function`)
//!
//! Other node types return `not_implemented` errors for now.

use crate::ids::NameId;
use crate::types::{
    ItemType, NameTest as RuntimeNameTest, SequenceType, XmlTypeCardinality, XmlTypeCode,
};
use crate::xpath::arena::{AstArena, AstNodeId, NumericLiteral};
use crate::xpath::ast::{
    AstNode, Axis, BinaryOpKind, FilterExprNode, ForBinding, ForNode, FunctionCallNode,
    ItemTypeNode, KindTest, NodeTest as AstNodeTest, OccurrenceIndicator, PathExprNode,
    PathStepNode, QuantifiedNode, QuantifierKind, TypeExprKind, TypeExprNode, ValueNode,
    VarRefNode,
};
use crate::xpath::axis_iterators::{
    AncestorAxis, AttributeAxis, ChildAxis, DescendantNodeIterator, FollowingNodeIterator,
    FollowingSiblingAxis, NamespaceAxis, ParentAxis, PrecedingNodeIterator, PrecedingSiblingAxis,
    SelfAxis, SequentialAxisNodeIterator,
};
use crate::xpath::cast::occurrence_allows_count;
use crate::xpath::context::{DynamicContext, XPathContext};
use crate::xpath::document_order::TreeOrder;
use crate::xpath::error::XPathError;
use crate::xpath::functions::{
    atomize_sequence, atomize_to_double, atomize_to_single_opt, count_value,
    effective_boolean_value, effective_boolean_value_10, empty_value, exists_value,
    string_of_single, FunctionHandle, FunctionId, XPathValue,
};
use crate::xpath::iterator::{
    DocumentOrderNodeIterator, VecNodeIterator, XmlItem, XmlItemRef, XmlNodeIterator,
};
use crate::xpath::node_ops::{following_node, get_root, preceding_node, same_node};
use crate::xpath::node_test::{
    matches_item_type_node, name_test_for_principal_kind, principal_node_kind, NodeTest,
    ResolvedNameTest,
};
use crate::xpath::operators::{
    eval_numeric_binary_10, eval_range, eval_unary, general_eq_iter_collated,
    general_ge_iter_collated, general_gt_iter_collated, general_le_iter_collated,
    general_lt_iter_collated, general_ne_iter_collated,
};
use crate::xpath::optimize::{Finish, Form, PathArg, StepForm};
use crate::xpath::schema_cast::{cast_value, resolve_cast_target, CastTarget};
use crate::xpath::sequence_ops::{
    except_with_tree_order, intersect_with_tree_order, union_with_tree_order,
};
use crate::xpath::DomNodeType;
use crate::xpath::{DomNavigator, XPathMode};

/// Evaluate an AST node and return the result.
///
/// This function recursively evaluates the AST, dispatching to appropriate
/// handlers based on node type. The AST must have been bound using `bind_node()`
/// before evaluation.
///
/// # Arguments
/// * `arena` - The AST arena containing all nodes
/// * `id` - The ID of the node to evaluate
/// * `ctx` - The dynamic context for evaluation
///
/// # Returns
/// * `Ok(XPathValue)` containing the evaluation result
/// * `Err(XPathError)` if evaluation fails
///
/// # Errors
/// * `XPDY0002` - Context item is undefined when required
/// * `XPST0008` - Variable is not bound
/// * Various function-specific errors
pub fn eval_node<N: DomNavigator>(
    arena: &AstArena,
    id: AstNodeId,
    ctx: &mut DynamicContext<'_, N>,
) -> Result<XPathValue<N>, XPathError> {
    let node = arena.get(id);

    match node {
        AstNode::Expr(expr) => {
            // Evaluate all items and concatenate results
            if expr.items.is_empty() {
                return Ok(XPathValue::empty());
            }

            if expr.items.len() == 1 {
                // Single item - no concatenation needed. Compiling may have
                // found the node it evaluates to below more wrappers.
                let target = match arena.form(id) {
                    Form::Forward(target) => target,
                    _ => expr.items[0],
                };
                return eval_node(arena, target, ctx);
            }

            // XPath 1.0: comma-separated sequences are not allowed
            // (the comma operator only appears in function args, which use a separate grammar production)
            if ctx.static_context.mode() == XPathMode::XPath10 {
                return Err(XPathError::XPST0003 {
                    message: "Sequence expressions (comma operator) are not available in XPath 1.0"
                        .to_string(),
                });
            }

            // Multiple items - collect all results
            let mut results: Vec<XmlItem<N>> = Vec::new();
            for item_id in &expr.items {
                let value = eval_node(arena, *item_id, ctx)?;
                results.extend(value.into_vec());
            }
            Ok(XPathValue::from_sequence(results))
        }

        AstNode::Value(value_node) => {
            // XPath 1.0: reject constructs that slipped past the lexer
            if ctx.static_context.mode() == XPathMode::XPath10 {
                if matches!(value_node, ValueNode::Empty) {
                    return Err(XPathError::XPST0003 {
                        message: "Empty sequence () is not available in XPath 1.0".to_string(),
                    });
                }
                if matches!(value_node, ValueNode::Double(_)) {
                    return Err(XPathError::XPST0003 {
                        message: "Double literals (e.g. 1e10) are not available in XPath 1.0"
                            .to_string(),
                    });
                }
            }
            // A numeric literal's value, converted when the expression was
            // bound. A decimal literal's depends on the mode (a double in
            // XPath 1.0): the value kept serves the mode it is of.
            let mode = ctx.static_context.mode();
            let kept = match value_node {
                ValueNode::Integer(_) | ValueNode::Double(_) => arena.literal(id),
                ValueNode::Decimal(_) => arena.literal(id).filter(|kept| {
                    matches!(kept, NumericLiteral::Double(_)) == (mode == XPathMode::XPath10)
                }),
                _ => None,
            };
            if let Some(kept) = kept {
                return Ok(literal_value(kept));
            }
            // Convert ValueNode to XPathValue
            eval_value(value_node, mode)
        }

        AstNode::ContextItem(_) => {
            // Return the context item, or error if undefined
            match &ctx.context_item {
                Some(item) => Ok(XPathValue::from_item(item.clone())),
                None => Err(XPathError::XPDY0002 {
                    message: "Context item is undefined".to_string(),
                }),
            }
        }

        AstNode::VarRef(var_ref) => variable_value(ctx, var_ref).cloned(),

        AstNode::If(if_node) => {
            // Evaluate condition and return appropriate branch
            let test_value = eval_node(arena, if_node.test, ctx)?;
            let condition = effective_boolean_value(&test_value)?;

            if condition {
                eval_node(arena, if_node.then_branch, ctx)
            } else {
                eval_node(arena, if_node.else_branch, ctx)
            }
        }

        AstNode::FunctionCall(func_call) => {
            // Compiling found a built-in whose one argument is a path that can
            // feed it directly. With the built-in evaluator and in plain XPath
            // 2.0 that is the same call; a host's evaluator, or XPath 1.0
            // compatibility and its conversions, get the call as any other.
            if let Form::Call(consumer) = arena.form(id) {
                if !ctx.has_custom_evaluator() && !ctx.static_context.xpath10_compatibility() {
                    if let Some(value) = eval_path_arg(arena, func_call, consumer, ctx)? {
                        return Ok(value);
                    }
                }
            }

            // Get the resolved function handle
            let handle = func_call
                .function_handle
                .ok_or_else(|| XPathError::Internal("Function call not bound".to_string()))?;

            // Evaluate all arguments
            let mut args: Vec<XPathValue<N>> = Vec::with_capacity(func_call.args.len());
            for arg_id in &func_call.args {
                args.push(eval_node(arena, *arg_id, ctx)?);
            }

            // XPath 2.0 §3.1.5: in XPath 1.0 compatibility mode the function
            // conversion rules start with three extra steps.
            if ctx.static_context.xpath10_compatibility() {
                apply_function_conversion_10(
                    arena,
                    ctx.static_context,
                    handle,
                    &func_call.args,
                    &mut args,
                )?;
            }

            // Dispatch via the context's eval_function method (supports custom functions)
            ctx.eval_function(handle, args)
        }

        AstNode::For(for_node) => eval_for_expression(arena, for_node, ctx),

        AstNode::Quantified(quant_node) => eval_quantified_expression(arena, quant_node, ctx),

        AstNode::PathExpr(path_expr) => match arena.form(id) {
            // A path of one primary whose value is already canonical.
            Form::Forward(target) => eval_node(arena, target, ctx),
            _ => eval_path_expr(arena, path_expr, ctx),
        },

        AstNode::FilterExpr(filter_expr) => eval_filter_expr(arena, id, filter_expr, ctx),

        AstNode::Range(range) => {
            let start_val = eval_node(arena, range.start, ctx)?;
            let end_val = eval_node(arena, range.end, ctx)?;

            // §3.3.1 gives `to` the operand type `xs:integer?`, so in XPath 1.0
            // compatibility mode the first §3.1.5 step applies and an operand of
            // more than one item is truncated to its first item instead of
            // raising a type error. The `fn:string` / `fn:number` steps do not
            // apply, because the expected type is neither `xs:string` nor
            // `xs:double`.
            let compat = ctx.static_context.xpath10_compatibility();
            let start_opt = if compat {
                first_atomized_item(start_val)?
            } else {
                atomize_operand(start_val, "xs:integer?")?
            };
            let end_opt = if compat {
                first_atomized_item(end_val)?
            } else {
                atomize_operand(end_val, "xs:integer?")?
            };

            match (start_opt, end_opt) {
                (None, _) | (_, None) => Ok(XPathValue::empty()),
                (Some(start), Some(end)) => {
                    // XPath 2.0 §3.3.1: the operands of `to` are `xs:integer?`,
                    // so the function conversion rules apply and an
                    // `xs:untypedAtomic` operand is cast to `xs:integer`.
                    let start = to_integer_operand(start)?;
                    let end = to_integer_operand(end)?;
                    let values = eval_range(&start, &end)?;
                    let items: Vec<XmlItem<N>> = values.into_iter().map(XmlItem::Atomic).collect();
                    Ok(XPathValue::from_sequence(items))
                }
            }
        }

        AstNode::UnaryOp(unary_op) => {
            let operand_val = eval_node(arena, unary_op.operand, ctx)?;

            if ctx.static_context.xpath10_compatibility() {
                // §3.4: in compatibility mode an empty operand makes the whole
                // arithmetic expression NaN, so there is no empty result.
                let xpath10_language = ebv_is_xpath10(ctx.static_context);
                let result = match arithmetic_operand_10(operand_val, xpath10_language)? {
                    Some(operand) => eval_unary(unary_op.kind, &operand)?,
                    None => crate::types::XmlValue::double(f64::NAN),
                };
                return Ok(XPathValue::from_atomic(result));
            }

            let opt = atomize_operand(operand_val, "a single numeric value")?;

            match opt {
                None => Ok(XPathValue::empty()),
                Some(operand) => {
                    let result = eval_unary(unary_op.kind, &operand)?;
                    Ok(XPathValue::from_atomic(result))
                }
            }
        }

        AstNode::BinaryOp(bin_op) => {
            match bin_op.kind {
                // Logical operators - short-circuit evaluation
                BinaryOpKind::And => {
                    let left_val = eval_node(arena, bin_op.left, ctx)?;
                    let left_bool = if ebv_is_xpath10(ctx.static_context) {
                        effective_boolean_value_10(&left_val)?
                    } else {
                        effective_boolean_value(&left_val)?
                    };
                    if !left_bool {
                        return Ok(XPathValue::boolean(false));
                    }
                    let right_val = eval_node(arena, bin_op.right, ctx)?;
                    let right_bool = if ebv_is_xpath10(ctx.static_context) {
                        effective_boolean_value_10(&right_val)?
                    } else {
                        effective_boolean_value(&right_val)?
                    };
                    Ok(XPathValue::boolean(right_bool))
                }
                BinaryOpKind::Or => {
                    let left_val = eval_node(arena, bin_op.left, ctx)?;
                    let left_bool = if ebv_is_xpath10(ctx.static_context) {
                        effective_boolean_value_10(&left_val)?
                    } else {
                        effective_boolean_value(&left_val)?
                    };
                    if left_bool {
                        return Ok(XPathValue::boolean(true));
                    }
                    let right_val = eval_node(arena, bin_op.right, ctx)?;
                    let right_bool = if ebv_is_xpath10(ctx.static_context) {
                        effective_boolean_value_10(&right_val)?
                    } else {
                        effective_boolean_value(&right_val)?
                    };
                    Ok(XPathValue::boolean(right_bool))
                }

                // Arithmetic and value comparison operators - atomize to single values
                BinaryOpKind::Add
                | BinaryOpKind::Sub
                | BinaryOpKind::Mul
                | BinaryOpKind::Div
                | BinaryOpKind::IDiv
                | BinaryOpKind::Mod
                | BinaryOpKind::ValueEq
                | BinaryOpKind::ValueNe
                | BinaryOpKind::ValueLt
                | BinaryOpKind::ValueLe
                | BinaryOpKind::ValueGt
                | BinaryOpKind::ValueGe => {
                    let left_val = eval_node(arena, bin_op.left, ctx)?;
                    let right_val = eval_node(arena, bin_op.right, ctx)?;

                    let is_arithmetic = matches!(
                        bin_op.kind,
                        BinaryOpKind::Add
                            | BinaryOpKind::Sub
                            | BinaryOpKind::Mul
                            | BinaryOpKind::Div
                            | BinaryOpKind::IDiv
                            | BinaryOpKind::Mod
                    );

                    // §3.4: in XPath 1.0 compatibility mode an arithmetic
                    // operand is truncated to its first item, an empty operand
                    // makes the expression NaN, and a boolean, string, decimal,
                    // float or untypedAtomic operand is converted with
                    // `fn:number`. The rule is specific to arithmetic; the value
                    // comparisons (which XPath 1.0 does not have) keep the 2.0
                    // rules.
                    if is_arithmetic && ctx.static_context.xpath10_compatibility() {
                        let xpath10_language = ebv_is_xpath10(ctx.static_context);
                        let left = arithmetic_operand_10(left_val, xpath10_language)?;
                        let right = arithmetic_operand_10(right_val, xpath10_language)?;
                        let (Some(left), Some(right)) = (left, right) else {
                            // "If the atomized operand is an empty sequence, the
                            // result of the arithmetic expression is the
                            // xs:double value NaN."
                            return Ok(XPathValue::from_atomic(crate::types::XmlValue::double(
                                f64::NAN,
                            )));
                        };
                        // After the conversion every numeric operand is an
                        // xs:double. §3.4's list deliberately leaves the date,
                        // time and duration types alone, so an operand of one of
                        // those keeps the XPath 2.0 operator mapping — as does
                        // `idiv`, which has no XPath 1.0 counterpart and must
                        // keep its integer result type.
                        let numeric_pair =
                            left.type_code.is_numeric() && right.type_code.is_numeric();
                        let result = if numeric_pair && !matches!(bin_op.kind, BinaryOpKind::IDiv) {
                            eval_numeric_binary_10(bin_op.kind, &left, &right)?
                        } else {
                            let mut truncated = false;
                            let result = crate::xpath::operators::eval_binary_noted(
                                bin_op.kind,
                                &left,
                                &right,
                                crate::xpath::collation::CollationRef::Codepoint,
                                ctx.effective_implicit_timezone(),
                                &mut truncated,
                            )?;
                            if truncated {
                                warn_truncated_seconds(ctx, arena, id, bin_op.kind, &result);
                            }
                            result
                        };
                        return Ok(XPathValue::from_atomic(result));
                    }

                    let left_opt = atomize_operand(left_val, "a single atomic value")?;
                    let right_opt = atomize_operand(right_val, "a single atomic value")?;

                    match (left_opt, right_opt) {
                        (None, _) | (_, None) => Ok(XPathValue::empty()),
                        (Some(left), Some(right)) => {
                            // XPath 2.0 §2.1.1 makes the static context's
                            // default collation "the collation to be used by
                            // functions and operators for comparing and
                            // ordering values of type xs:string and xs:anyURI
                            // (and types derived from them)", and §B.2 spells
                            // `A eq B` for two `xs:string` values as
                            // `op:numeric-equal(fn:compare(A, B), 0)`. Only the
                            // comparison operators read it; the arithmetic ones
                            // ignore it. It is resolved only if two strings
                            // are actually compared (and then through the
                            // per-run memo), and costs a discriminant test when
                            // it is the codepoint collation. A date/time
                            // operand without a timezone is read in the
                            // implicit timezone of this dynamic context (F&O
                            // §10.4), in comparisons and in subtraction.
                            let tz = ctx.effective_implicit_timezone();
                            let deferred = ctx.deferred_default_collation();
                            let mut truncated = false;
                            let result = crate::xpath::operators::eval_binary_noted(
                                bin_op.kind,
                                &left,
                                &right,
                                deferred.as_ref(),
                                tz,
                                &mut truncated,
                            )?;
                            drop(deferred);
                            if truncated {
                                warn_truncated_seconds(ctx, arena, id, bin_op.kind, &result);
                            }
                            Ok(XPathValue::from_atomic(result))
                        }
                    }
                }

                // General comparisons - use Cartesian product semantics
                BinaryOpKind::GeneralEq
                | BinaryOpKind::GeneralNe
                | BinaryOpKind::GeneralLt
                | BinaryOpKind::GeneralLe
                | BinaryOpKind::GeneralGt
                | BinaryOpKind::GeneralGe => {
                    if let Form::AttrLiteral { step, number } = arena.form(id) {
                        if let Some(result) = attr_literal(arena, bin_op, step, number, ctx)? {
                            return Ok(XPathValue::boolean(result));
                        }
                    }
                    // `=` and `!=` outside XPath 1.0 compatibility mode go
                    // through `compare_cache`, which may reuse the index of an
                    // operand that does not change during this run. With nothing
                    // to reuse it evaluates both operands in source order and
                    // calls the very same `general_eq_iter`/`general_ne_iter` code.
                    if !ctx.static_context.xpath10_compatibility()
                        && matches!(
                            bin_op.kind,
                            BinaryOpKind::GeneralEq | BinaryOpKind::GeneralNe
                        )
                    {
                        let result = crate::xpath::compare_cache::eval_general_eq_ne(
                            arena,
                            id,
                            bin_op.left,
                            bin_op.right,
                            matches!(bin_op.kind, BinaryOpKind::GeneralEq),
                            ctx,
                        )?;
                        return Ok(XPathValue::boolean(result));
                    }

                    let left_val = eval_node(arena, bin_op.left, ctx)?;
                    let right_val = eval_node(arena, bin_op.right, ctx)?;

                    if ctx.static_context.xpath10_compatibility() {
                        let left_is_bool = is_boolean_value(&left_val);
                        let right_is_bool = is_boolean_value(&right_val);
                        let mode10 = ebv_is_xpath10(ctx.static_context);
                        // XPath 1.0 (`XPathMode::XPath10`) §3.4 converts only a
                        // *node-set* compared with a boolean as a whole; other
                        // operands are converted pair by pair below, and `<` …
                        // `>=` convert both sides to numbers. XPath 2.0 §3.5.2,
                        // in compatibility mode: "If either operand is a single
                        // atomic value that is an instance of xs:boolean, then
                        // the other operand is converted to xs:boolean by taking
                        // its effective boolean value" — whatever it is, for all
                        // six operators, and with the 2.0 effective boolean
                        // value (§2.4.3), which is FORG0006 for a sequence of
                        // two or more atomic values.
                        let convert_other = if mode10 {
                            (left_is_bool && has_nodes_or_empty(&right_val))
                                || (right_is_bool && has_nodes_or_empty(&left_val))
                        } else {
                            left_is_bool || right_is_bool
                        };

                        if convert_other {
                            let (l, r) = if mode10 {
                                (
                                    effective_boolean_value_10(&left_val)?,
                                    effective_boolean_value_10(&right_val)?,
                                )
                            } else {
                                (
                                    effective_boolean_value(&left_val)?,
                                    effective_boolean_value(&right_val)?,
                                )
                            };
                            let result = match bin_op.kind {
                                BinaryOpKind::GeneralEq => l == r,
                                BinaryOpKind::GeneralNe => l != r,
                                BinaryOpKind::GeneralLt
                                | BinaryOpKind::GeneralLe
                                | BinaryOpKind::GeneralGt
                                | BinaryOpKind::GeneralGe => {
                                    let ln = if l { 1.0_f64 } else { 0.0 };
                                    let rn = if r { 1.0_f64 } else { 0.0 };
                                    match bin_op.kind {
                                        BinaryOpKind::GeneralLt => ln < rn,
                                        BinaryOpKind::GeneralLe => ln <= rn,
                                        BinaryOpKind::GeneralGt => ln > rn,
                                        BinaryOpKind::GeneralGe => ln >= rn,
                                        _ => unreachable!(),
                                    }
                                }
                                _ => unreachable!(),
                            };
                            return Ok(XPathValue::boolean(result));
                        }
                    }

                    // One item against one item: the one pair, without the
                    // loops' iterators.
                    if !ctx.static_context.xpath10_compatibility() {
                        return general_compare(bin_op.kind, left_val, right_val, ctx)
                            .map(XPathValue::boolean);
                    }

                    let left_iter = VecNodeIterator::new(left_val.into_vec());
                    let right_iter = VecNodeIterator::new(right_val.into_vec());
                    let static_context = ctx.static_context;
                    let compat = (!ebv_is_xpath10(static_context)).then_some(static_context);
                    let tz = ctx.effective_implicit_timezone();
                    let deferred = ctx.deferred_default_collation();
                    let result = crate::xpath::operators::general_compare_iter_10(
                        bin_op.kind,
                        &left_iter,
                        &right_iter,
                        deferred.as_ref(),
                        tz,
                        compat,
                    )?;
                    Ok(XPathValue::boolean(result))
                }

                // Node comparisons - use node identity/document order
                BinaryOpKind::Is | BinaryOpKind::Before | BinaryOpKind::After => {
                    let left_val = eval_node(arena, bin_op.left, ctx)?;
                    let right_val = eval_node(arena, bin_op.right, ctx)?;

                    let left_node = extract_single_node(left_val)?;
                    let right_node = extract_single_node(right_val)?;

                    // Per XPath 2.0 spec: if either operand is empty, result is empty sequence
                    match (left_node, right_node) {
                        (Some(left), Some(right)) => {
                            let result = match bin_op.kind {
                                BinaryOpKind::Is => same_node(&left, &right),
                                BinaryOpKind::Before => preceding_node(&left, &right),
                                BinaryOpKind::After => following_node(&left, &right),
                                _ => unreachable!(),
                            };
                            Ok(XPathValue::boolean(result))
                        }
                        _ => Ok(XPathValue::empty()),
                    }
                }

                // Sequence operators - node-only, return document order with duplicates removed
                BinaryOpKind::Union | BinaryOpKind::Intersect | BinaryOpKind::Except => {
                    let left_val = eval_node(arena, bin_op.left, ctx)?;
                    let right_val = eval_node(arena, bin_op.right, ctx)?;

                    let left_vec = left_val.into_vec();
                    let right_vec = right_val.into_vec();

                    let trees = &mut ctx.tree_order;
                    let result = match bin_op.kind {
                        BinaryOpKind::Union => union_with_tree_order(left_vec, right_vec, trees)?,
                        BinaryOpKind::Intersect => {
                            intersect_with_tree_order(left_vec, right_vec, trees)?
                        }
                        BinaryOpKind::Except => except_with_tree_order(left_vec, right_vec, trees)?,
                        _ => unreachable!(),
                    };
                    Ok(XPathValue::from_sequence(result))
                }
            }
        }

        AstNode::PathStep(_) => {
            // PathStep should not be evaluated directly - it's processed via eval_path_step
            Err(XPathError::Internal(
                "PathStep should not be evaluated directly".to_string(),
            ))
        }

        AstNode::TypeExpr(type_expr) => eval_type_expr(arena, type_expr, ctx),
    }
}

// ============================================================================
// Type Expression Evaluation
// ============================================================================

/// Evaluate a type expression (`instance of`, `treat as`, `cast as`, `castable as`).
fn eval_type_expr<N: DomNavigator>(
    arena: &AstArena,
    type_expr: &TypeExprNode,
    ctx: &mut DynamicContext<'_, N>,
) -> Result<XPathValue<N>, XPathError> {
    // Evaluate the operand
    let operand = eval_node(arena, type_expr.operand, ctx)?;
    // XPath 2.0 §3.10.2: a cast to `xs:QName` (or a type derived from it or
    // from `xs:NOTATION`) from a string needs a string literal.
    let string_literal = is_string_literal_expression(arena, type_expr.operand);

    match type_expr.kind {
        TypeExprKind::InstanceOf => eval_instance_of(operand, type_expr, ctx),
        TypeExprKind::TreatAs => eval_treat_as(operand, type_expr, ctx),
        TypeExprKind::CastAs => eval_cast_as(operand, type_expr, string_literal, ctx),
        TypeExprKind::CastableAs => eval_castable_as(operand, type_expr, string_literal, ctx),
    }
}

/// Evaluate `expr instance of type`.
///
/// Returns true if the value matches the sequence type (cardinality + item type).
fn eval_instance_of<N: DomNavigator>(
    operand: XPathValue<N>,
    type_expr: &TypeExprNode,
    ctx: &DynamicContext<'_, N>,
) -> Result<XPathValue<N>, XPathError> {
    let items = operand.into_vec();
    let count = items.len();

    // Handle empty-sequence() first (special case - only matches empty)
    if type_expr.target_type.item_type.is_none() {
        return Ok(XPathValue::boolean(count == 0));
    }

    // Check cardinality
    if !occurrence_allows_count(type_expr.target_type.occurrence, count) {
        return Ok(XPathValue::boolean(false));
    }

    // Get item type (we know it's Some from the check above)
    let item_type = type_expr.target_type.item_type.as_ref().unwrap();

    // Check each item matches the item type
    for item in &items {
        if !item_matches_type_expr(item, item_type, type_expr, ctx) {
            return Ok(XPathValue::boolean(false));
        }
    }

    Ok(XPathValue::boolean(true))
}

/// Whether `item` matches the item type of an `instance of` / `treat as`:
/// against the item type the binder resolved, or — for an expression tree that
/// was never bound — by resolving it now.
fn item_matches_type_expr<N: DomNavigator>(
    item: &XmlItem<N>,
    item_type: &ItemTypeNode,
    type_expr: &TypeExprNode,
    ctx: &DynamicContext<'_, N>,
) -> bool {
    match &type_expr.resolved_item_type {
        Some(resolved) => resolved.matches_item(item, ctx.static_context),
        None => matches_item_type_node(
            item,
            item_type,
            type_expr.resolved_atomic_type.as_ref(),
            ctx.static_context,
        ),
    }
}

/// Evaluate `expr treat as type`.
///
/// Returns the value unchanged if it matches the sequence type, otherwise
/// raises `XPDY0050`.
///
/// XPath 2.0 §3.10.5: "If `expr1` matches `type1`, using the rules for
/// SequenceType matching, the `treat` expression returns the value of `expr1`;
/// otherwise, it raises a dynamic error [err:XPDY0050]." That covers every way
/// the match can fail — the wrong cardinality just as much as the wrong item
/// type — so `treat as` never raises a type error of its own. The error says
/// which sequence type was expected and what the operand was.
fn eval_treat_as<N: DomNavigator>(
    operand: XPathValue<N>,
    type_expr: &TypeExprNode,
    ctx: &DynamicContext<'_, N>,
) -> Result<XPathValue<N>, XPathError> {
    let items = operand.into_vec();
    let count = items.len();
    let mismatch = |found: String| Err(XPathError::treat_mismatch(&type_expr.target_type, found));

    // Handle empty-sequence() first: §2.5.4 gives it no OccurrenceIndicator of
    // its own, so it must not be run through the cardinality check.
    let item_type = match &type_expr.target_type.item_type {
        None => {
            // empty-sequence() - only accepts empty
            if count == 0 {
                return Ok(XPathValue::empty());
            } else {
                return mismatch(describe_items(&items));
            }
        }
        Some(it) => it,
    };

    // Check cardinality
    if !occurrence_allows_count(type_expr.target_type.occurrence, count) {
        return mismatch(describe_items(&items));
    }

    // Check each item matches the item type
    for (index, item) in items.iter().enumerate() {
        if !item_matches_type_expr(item, item_type, type_expr, ctx) {
            return mismatch(if count == 1 {
                describe_item(item)
            } else {
                format!(
                    "a sequence of {count} items whose item {} is {}",
                    index + 1,
                    describe_item(item)
                )
            });
        }
    }

    // Return the original value
    Ok(XPathValue::from_sequence(items))
}

/// A short description of a value for an error message: "the empty sequence",
/// "a sequence of 3 items", or the one item.
fn describe_items<N: DomNavigator>(items: &[XmlItem<N>]) -> String {
    match items {
        [] => "the empty sequence".to_string(),
        [item] => describe_item(item),
        _ => format!("a sequence of {} items", items.len()),
    }
}

/// A short description of one item for an error message: "an xs:string
/// value", "an element node named 'a'", "a text node".
fn describe_item<N: DomNavigator>(item: &XmlItem<N>) -> String {
    match item {
        XmlItem::Atomic(value) => match value.type_code.local_name() {
            Some(name) => format!("an xs:{name} value"),
            None => "an atomic value".to_string(),
        },
        XmlItem::Node(nav) => {
            let kind = match nav.node_type() {
                DomNodeType::Root => "a document node",
                DomNodeType::Element => "an element node",
                DomNodeType::Attribute => "an attribute node",
                DomNodeType::Namespace => "a namespace node",
                DomNodeType::ProcessingInstruction => "a processing-instruction node",
                DomNodeType::Comment => "a comment node",
                _ => "a text node",
            };
            let name = nav.name();
            if name.is_empty() {
                kind.to_string()
            } else {
                format!("{kind} named '{name}'")
            }
        }
    }
}

/// Evaluate `expr cast as type`.
///
/// Atomizes the operand and casts to the target atomic type.
fn eval_cast_as<N: DomNavigator>(
    operand: XPathValue<N>,
    type_expr: &TypeExprNode,
    string_literal: bool,
    ctx: &DynamicContext<'_, N>,
) -> Result<XPathValue<N>, XPathError> {
    // Cast only works with atomic types
    let item_type =
        type_expr
            .target_type
            .item_type
            .as_ref()
            .ok_or_else(|| XPathError::XPTY0004 {
                expected: "atomic type".to_string(),
                found: "empty-sequence()".to_string(),
            })?;

    // The item type must be Atomic for cast
    if !matches!(item_type, ItemTypeNode::Atomic(_)) {
        return Err(XPathError::XPTY0004 {
            expected: "atomic type".to_string(),
            found: "non-atomic type".to_string(),
        });
    }

    // Atomize the operand to get at most one atomic value. XPath 2.0 §3.10.2:
    // "If the result of atomization is a sequence of more than one atomic value,
    // a type error is raised [err:XPTY0004]."
    let atomic_opt = atomize_operand(operand, "a single atomic value")?;

    // Check cardinality
    let allows_empty = matches!(
        type_expr.target_type.occurrence,
        OccurrenceIndicator::ZeroOrOne | OccurrenceIndicator::ZeroOrMore
    );

    match atomic_opt {
        None => {
            if allows_empty {
                Ok(XPathValue::empty())
            } else {
                Err(XPathError::XPTY0004 {
                    expected: type_expr.target_type.to_string(),
                    found: "empty-sequence()".to_string(),
                })
            }
        }
        Some(value) => {
            let target = cast_target(type_expr, ctx.static_context)?;
            let type_name = || match &type_expr.target_type.item_type {
                Some(ItemTypeNode::Atomic(name)) => name.to_string(),
                _ => type_expr.target_type.to_string(),
            };
            if !name_cast_source_allowed(&value, target, string_literal) {
                return Err(XPathError::XPTY0004 {
                    expected: format!(
                        "a string literal or a value of the base type of {}",
                        type_name()
                    ),
                    found: format!("a computed {}", describe_type_code(value.type_code)),
                });
            }
            let result = cast_value(ctx.static_context, &value, target, &type_name)?;
            Ok(XPathValue::from_atomic(result))
        }
    }
}

/// Whether `value` may be cast to `target` as far as the rule for the names
/// goes. XPath 2.0 §3.10.2: "If the target type of a cast expression is
/// xs:QName, or is a type that is derived from xs:QName or xs:NOTATION, and
/// if the base type of the input is not the same as the base type of the
/// target type, then the input expression must be a string literal
/// \[err:XPTY0004\]"; §3.10.4 applies it to the constructor functions, and
/// F&O 1.0 §17.1.1: "If the argument to such a cast is computed dynamically,
/// \[err:XPTY0004\] is raised if the value is of any type other than xs:QName
/// or xs:NOTATION respectively (including the case where it is an
/// xs:string)". So the value is an `xs:QName` for an `xs:QName` target, an
/// `xs:NOTATION` for a `xs:NOTATION` one (their type codes), or the operand
/// is a string literal; every other target is unaffected.
fn name_cast_source_allowed(
    value: &crate::types::XmlValue,
    target: CastTarget,
    string_literal: bool,
) -> bool {
    let builtin = match target {
        CastTarget::BuiltIn(code) => code,
        CastTarget::Schema { builtin, .. } => builtin,
    };
    match builtin {
        XmlTypeCode::QName | XmlTypeCode::Notation => {
            value.type_code == builtin || (string_literal && value.type_code == XmlTypeCode::String)
        }
        _ => true,
    }
}

/// `xs:<name>` of a type code, for an error message.
fn describe_type_code(code: XmlTypeCode) -> String {
    match code.local_name() {
        Some(name) => format!("xs:{name}"),
        None => "atomic value".to_string(),
    }
}

/// The target type of a bound `cast as` / `castable as`: the binder's
/// resolution, or — for a node bound before it cached one — the resolution of
/// its expanded name now.
fn cast_target(type_expr: &TypeExprNode, ctx: &XPathContext<'_>) -> Result<CastTarget, XPathError> {
    if let Some(target) = type_expr.resolved_cast_target {
        return Ok(target);
    }
    let qname = type_expr
        .resolved_atomic_type
        .as_ref()
        .ok_or_else(|| XPathError::Internal("Cast target type not resolved".to_string()))?;
    resolve_cast_target(qname, ctx)
}

/// Evaluate `expr castable as type`.
///
/// Returns true if the cast would succeed, false otherwise.
fn eval_castable_as<N: DomNavigator>(
    operand: XPathValue<N>,
    type_expr: &TypeExprNode,
    string_literal: bool,
    ctx: &DynamicContext<'_, N>,
) -> Result<XPathValue<N>, XPathError> {
    // Cast only works with atomic types
    let item_type = type_expr.target_type.item_type.as_ref();
    if !matches!(item_type, Some(ItemTypeNode::Atomic(_))) {
        return Ok(XPathValue::boolean(false));
    }

    // Atomize the operand
    let atomic_opt = match atomize_to_single_opt(operand) {
        Ok(opt) => opt,
        Err(_) => return Ok(XPathValue::boolean(false)), // More than one item
    };

    // Check cardinality
    let allows_empty = matches!(
        type_expr.target_type.occurrence,
        OccurrenceIndicator::ZeroOrOne | OccurrenceIndicator::ZeroOrMore
    );

    match atomic_opt {
        None => {
            // Empty sequence - allowed if occurrence allows it
            Ok(XPathValue::boolean(allows_empty))
        }
        Some(value) => {
            let Ok(target) = cast_target(type_expr, ctx.static_context) else {
                return Ok(XPathValue::boolean(false));
            };
            // §3.10.3: "If the target type of a castable expression is
            // xs:QName, or is a type that is derived from xs:QName or
            // xs:NOTATION, and the input argument of the expression is of type
            // xs:string but it is not a literal string, the result of the
            // castable expression is false."
            let is_castable = name_cast_source_allowed(&value, target, string_literal)
                && cast_value(ctx.static_context, &value, target, &String::new).is_ok();
            Ok(XPathValue::boolean(is_castable))
        }
    }
}

/// Atomize an operand of an operator that takes at most one atomic value.
///
/// XPath 2.0 states the same rule for arithmetic (§3.4), value comparisons
/// (§3.5.1), `to` (§3.3.1, via the function conversion rules) and `cast`
/// (§3.10.2): "If the atomized operand is a sequence of length greater than one,
/// a type error is raised [err:XPTY0004]." `expected` names the operand type in
/// that error.
fn atomize_operand<N: DomNavigator>(
    value: XPathValue<N>,
    expected: &str,
) -> Result<Option<crate::types::XmlValue>, XPathError> {
    crate::xpath::functions::atomize_at_most_one(value, expected)
}

/// The first item of an atomized value, discarding the rest.
///
/// This is the first step the function conversion rules take in XPath 1.0
/// compatibility mode (§3.1.5): "If the expected type calls for a single item or
/// optional single item …, then the value V is effectively replaced by V[1]."
fn first_atomized_item<N: DomNavigator>(
    value: XPathValue<N>,
) -> Result<Option<crate::types::XmlValue>, XPathError> {
    Ok(atomize_sequence(value)?.into_iter().next())
}

/// Apply the XPath 1.0 compatibility-mode operand rules to an arithmetic
/// operand (§3.4).
///
/// "Atomization is applied to the operand. … If the atomized operand is an empty
/// sequence, the result of the arithmetic expression is the `xs:double` value
/// `NaN` … If the atomized operand is a sequence of length greater than one, any
/// items after the first item in the sequence are discarded. If the atomized
/// operand is now an instance of type `xs:boolean`, `xs:string`, `xs:decimal`
/// (including `xs:integer`), `xs:float`, or `xs:untypedAtomic`, then it is
/// converted to the type `xs:double` by applying the `fn:number` function."
///
/// An operand of any other type — a date, a duration, an `xs:double` — is left
/// alone, so the XPath 2.0 operators over those types keep working in
/// compatibility mode.
///
/// `None` means the operand atomized to the empty sequence, which makes the
/// whole arithmetic expression `NaN`.
///
/// `xpath10_language` is the XPath 1.0 language (`XPathMode::XPath10`), whose
/// `number()` reads a string as XPath 1.0 §4.4 does; an XPath 2.0 expression in
/// compatibility mode uses the XPath 2.0 `fn:number`.
fn arithmetic_operand_10<N: DomNavigator>(
    value: XPathValue<N>,
    xpath10_language: bool,
) -> Result<Option<crate::types::XmlValue>, XPathError> {
    let Some(first) = first_atomized_item(value)? else {
        return Ok(None);
    };
    let code = first.type_code;
    let needs_number = code == XmlTypeCode::Boolean
        || code == XmlTypeCode::UntypedAtomic
        || code.is_string_derived()
        || (code.is_numeric() && code != XmlTypeCode::Double);
    if needs_number {
        let number = if xpath10_language {
            crate::xpath::atomize::to_number_xpath10(&first)
        } else {
            crate::xpath::atomize::to_number(&first)
        };
        return Ok(Some(crate::types::XmlValue::double(number)));
    }
    Ok(Some(first))
}

/// Apply the three XPath 1.0 compatibility-mode steps of the function conversion
/// rules to the arguments of a function call (§3.1.5).
///
/// "If XPath 1.0 compatibility mode is `true` **and an argument is not of the
/// expected type**, then the following conversions are applied sequentially to
/// the argument value V: If the expected type calls for a single item or optional
/// single item …, then the value V is effectively replaced by V[1]. If the
/// expected type is `xs:string` or `xs:string?`, then the value V is effectively
/// replaced by `fn:string(V)`. If the expected type is `xs:double` or
/// `xs:double?`, then the value V is effectively replaced by `fn:number(V)`."
///
/// The emphasised condition gates all three steps together, so an argument that
/// already matches its parameter's declared sequence type is passed through
/// untouched — `fn:compare((), '')` keeps its empty sequence, because `()` is a
/// value of type `xs:string?`, and returns the empty sequence rather than `0`.
///
/// The expected types come from the function's signature in the static context;
/// a function whose signature is unavailable, or an argument beyond the declared
/// parameters of a variadic function, is left untouched.
///
/// # What "of the expected type" means here
///
/// The condition is about the argument's **static type**, not about the value
/// the argument happened to produce: the three steps are part of the *static*
/// function conversion rules, applied to the operation tree before evaluation
/// (§2.2.3.1 step SQ6 assigns each expression a static type, and the conversion
/// rules convert "to the declared type of the function parameter").
///
/// §2.2.3.1: "If the Static Typing Feature is not supported, the static types
/// that are assigned are **implementation-dependent**." This engine does not
/// implement that feature, so the choice below is its own, and it is the
/// narrowest one that keeps every observable case right:
///
/// * an argument value that is **not** the empty sequence is judged by
///   [SequenceType matching](SequenceType::matches_sequence) on the value as
///   supplied — before the atomization and casting of the rules that follow, so
///   a node where `xs:string?` is expected is *not* of the expected type (and
///   becomes `fn:string(V)`), and neither is an `xs:untypedAtomic` nor an
///   `xs:integer`;
/// * an argument value that **is** the empty sequence counts as being of the
///   expected type only when the argument *expression* is the literal empty
///   sequence, whose static type is `empty-sequence()`. §2.3.4 singles that
///   expression out — "if the static type assigned to an expression other than
///   `()` or `data(())` is `empty-sequence()`, a static error is raised
///   \[err:XPST0005\]" — so no other expression may be given that static type.
///
/// So `fn:compare((), '')` keeps its empty sequence and returns the empty
/// sequence rather than `0`, while `fn:round(doc/none)` over a path that selects
/// no nodes still converts, and is `NaN`: the static type of a path expression
/// is a node sequence, which is not `xs:double?`, however few nodes it yields.
fn apply_function_conversion_10<N: DomNavigator>(
    arena: &AstArena,
    ctx: &XPathContext<'_>,
    handle: crate::xpath::functions::FunctionHandle,
    arg_exprs: &[AstNodeId],
    args: &mut [XPathValue<N>],
) -> Result<(), XPathError> {
    let Some(signature) = ctx.function_catalog().get_signature(handle) else {
        return Ok(());
    };

    for (idx, arg) in args.iter_mut().enumerate() {
        let Some(expected) = signature.param_types.get(idx) else {
            break;
        };
        let single = matches!(
            expected.cardinality,
            XmlTypeCardinality::One | XmlTypeCardinality::ZeroOrOne
        );
        // None of the three steps can fire for an expected type that is not a
        // single or optional single item: step 1 says so outright, and steps 2
        // and 3 name only `xs:string`/`xs:string?` and `xs:double`/`xs:double?`.
        if !single {
            continue;
        }
        // "… and an argument is not of the expected type".
        let statically_empty = arg_exprs
            .get(idx)
            .is_some_and(|id| is_empty_sequence_expression(arena, *id));
        if (statically_empty || !arg.is_empty()) && value_matches_sequence_type(arg, expected, ctx)
        {
            continue;
        }

        let taken = std::mem::replace(arg, XPathValue::empty());
        *arg = match expected.item_type {
            // `fn:string` of the empty sequence is the zero-length string, and
            // of a single item its string value — for a node, its string value
            // rather than its typed value.
            ItemType::AtomicType(XmlTypeCode::String) => {
                XPathValue::string(string_of_single(first_item(taken))?)
            }
            // `fn:number` of the empty sequence is NaN.
            ItemType::AtomicType(XmlTypeCode::Double) => {
                XPathValue::double(atomize_to_double(first_item(taken))?)
            }
            _ => first_item(taken),
        };
    }

    Ok(())
}

/// Report, once per evaluation of the operator node `site`, that the
/// date/time or duration `result` of `op` keeps its seconds truncated toward
/// zero (`xs-seconds-capacity`; see
/// [`eval_binary_noted`](crate::xpath::operators::eval_binary_noted)).
fn warn_truncated_seconds<N: DomNavigator>(
    ctx: &mut DynamicContext<'_, N>,
    arena: &AstArena,
    site: AstNodeId,
    op: BinaryOpKind,
    result: &crate::types::XmlValue,
) {
    let symbol = match op {
        BinaryOpKind::Add => "+",
        BinaryOpKind::Sub => "-",
        BinaryOpKind::Mul => "*",
        BinaryOpKind::Div => "div",
        _ => "an operator",
    };
    let site = crate::xpath::context::WarningSite::Node {
        expression: std::ptr::from_ref(arena) as usize,
        node: site,
    };
    ctx.warn_once(site, || {
        crate::xpath::operators::seconds_capacity_warning(
            &format!("the operator `{symbol}`"),
            result,
        )
    });
}

/// Whether an expression is a string literal (XPath 2.0 §3.1.1), seen through
/// the wrappers the grammar's step chain adds around a primary expression — a
/// single-step relative `PathExpr` over an unfiltered `FilterExpr`, a
/// parenthesized expression of one operand — exactly as
/// [`is_empty_sequence_expression`] sees through them.
fn is_string_literal_expression(arena: &AstArena, id: AstNodeId) -> bool {
    match arena.try_get(id) {
        Some(AstNode::Value(ValueNode::String(_))) => true,
        Some(AstNode::Expr(expr)) => match expr.items.as_slice() {
            [only] => is_string_literal_expression(arena, *only),
            _ => false,
        },
        Some(AstNode::PathExpr(path)) => match path.steps.as_slice() {
            [only] if !path.is_absolute => is_string_literal_expression(arena, *only),
            _ => false,
        },
        Some(AstNode::FilterExpr(filter)) if filter.predicates.is_empty() => {
            is_string_literal_expression(arena, filter.base)
        }
        _ => false,
    }
}

/// Whether an expression is the literal empty sequence — the one expression
/// XPath 2.0 §2.3.4 allows to have the static type `empty-sequence()`.
///
/// `()` parses to [`ValueNode::Empty`], and a sequence-construction expression
/// with no operands is the same expression. Either may be wrapped by the
/// grammar's step chain: a primary expression used as a function argument
/// arrives as a single-step relative `PathExpr` over an unfiltered
/// `FilterExpr`, and those wrappers add nothing to the expression's type, so the
/// scan looks through them. It does **not** look through anything that can
/// select nodes (an axis step, an absolute path, a predicate), because the
/// static type of such an expression is a node sequence whatever it yields.
fn is_empty_sequence_expression(arena: &AstArena, id: AstNodeId) -> bool {
    match arena.try_get(id) {
        Some(AstNode::Value(ValueNode::Empty)) => true,
        Some(AstNode::Expr(expr)) => match expr.items.as_slice() {
            [] => true,
            [only] => is_empty_sequence_expression(arena, *only),
            _ => false,
        },
        // `(…)` as a step: one relative step and no `/`, so the path contributes
        // nothing of its own.
        Some(AstNode::PathExpr(path)) => match path.steps.as_slice() {
            [only] if !path.is_absolute => is_empty_sequence_expression(arena, *only),
            _ => false,
        },
        // A primary expression with no predicates; a predicate makes it a
        // filtered node sequence.
        Some(AstNode::FilterExpr(filter)) if filter.predicates.is_empty() => {
            is_empty_sequence_expression(arena, filter.base)
        }
        _ => false,
    }
}

/// SequenceType matching for a whole [`XPathValue`], without materialising it:
/// [`XPathValue::as_slice`] borrows every shape, the single item included.
fn value_matches_sequence_type<N: DomNavigator>(
    value: &XPathValue<N>,
    expected: &SequenceType,
    ctx: &XPathContext<'_>,
) -> bool {
    expected.cardinality.matches_count(value.len())
        && value
            .as_slice()
            .iter()
            .all(|item| expected.item_type.matches_item(item, ctx))
}

/// `V[1]`: the first item of a value, or the empty sequence.
fn first_item<N: DomNavigator>(value: XPathValue<N>) -> XPathValue<N> {
    match value {
        XPathValue::Empty => XPathValue::empty(),
        item @ XPathValue::Item(_) => item,
        XPathValue::Sequence(items) => match items.into_iter().next() {
            Some(first) => XPathValue::from_item(first),
            None => XPathValue::empty(),
        },
    }
}

/// Applies the function conversion rules to an operand of the `to` operator.
fn to_integer_operand(value: crate::types::XmlValue) -> Result<crate::types::XmlValue, XPathError> {
    if value.type_code == XmlTypeCode::UntypedAtomic {
        return crate::xpath::cast::cast_to(&value, XmlTypeCode::Integer);
    }
    Ok(value)
}

// ============================================================================
// Path Expression Evaluation
// ============================================================================

/// The node a leading `/` or `//` starts from.
///
/// XPath 2.0 §3.2: "A "/" at the beginning of a path expression is an
/// abbreviation for the initial step (fn:root(self::node()) treat as
/// document-node())/ … At evaluation time, if the root node above the context
/// node is not a document node, a dynamic error is raised \[err:XPDY0050\]" —
/// and the same for "//". A navigator whose tree is rooted at a parentless
/// element (or any other node that is not a document node) therefore has no
/// `/`. An assertion navigator keeps answering it: its root is the document
/// node, whose children it hides, so `//x` there is the empty sequence.
fn document_root<N: DomNavigator>(context_node: &N) -> Result<N, XPathError> {
    let root = get_root(context_node);
    if root.node_type() != DomNodeType::Root {
        return Err(XPathError::root_not_a_document());
    }
    Ok(root)
}

/// Evaluate a path expression.
///
/// Implements XPath 2.0 path expression semantics:
/// - Root-only path (`/`): Returns the document root
/// - Absolute paths (`/a/b`): Start from document root
/// - Relative paths (`a/b`): Start from context node
/// - Paths are evaluated left-to-right, chaining steps
fn eval_path_expr<N: DomNavigator>(
    arena: &AstArena,
    path_expr: &PathExprNode,
    ctx: &mut DynamicContext<'_, N>,
) -> Result<XPathValue<N>, XPathError> {
    eval_path(arena, path_expr, ctx, ValueSink)
}

/// The call compiling marked [`Form::Call`]: its argument, a path, evaluated
/// into the consumer the function needs, and the call's value built as the
/// function's handler builds it. `None` when the argument is not such a path,
/// which a mark that is valid rules out: the call is then evaluated as any
/// other.
///
/// Inlined into [`eval_node`]: it only picks the end, so it takes no frame of
/// its own between the call and its path.
#[inline(always)]
fn eval_path_arg<N: DomNavigator>(
    arena: &AstArena,
    call: &FunctionCallNode,
    consumer: PathArg,
    ctx: &mut DynamicContext<'_, N>,
) -> Result<Option<XPathValue<N>>, XPathError> {
    let [arg] = call.args[..] else {
        return Ok(None);
    };
    let arg = match arena.form(arg) {
        Form::Forward(target) => target,
        _ => arg,
    };
    let AstNode::PathExpr(path) = arena.get(arg) else {
        return Ok(None);
    };
    Ok(Some(match consumer {
        PathArg::Count => count_value(eval_path(arena, path, ctx, CountSink)?),
        PathArg::Exists | PathArg::Boolean => exists_value(eval_path(arena, path, ctx, FirstSink)?),
        PathArg::Empty | PathArg::Not => empty_value(eval_path(arena, path, ctx, FirstSink)?),
    }))
}

/// Evaluate a path into `end`.
///
/// Every step runs as for a value, and so does the last one, unless it is an
/// axis step without predicates whose result needs no sort: that step drains
/// straight into `end`, which keeps of its items what it needs (all of them,
/// for a value). A value the path reaches any other way is handed to `end`
/// finished ([`PathEnd::of_value`]), so every end sees the same path: the
/// same steps evaluated in the same order, the same errors.
///
/// Never inlined: an expression nested in a step recurses through this
/// frame, so it holds the path's own state and nothing of its callers'.
#[inline(never)]
fn eval_path<N: DomNavigator, E: PathEnd<N>>(
    arena: &AstArena,
    path_expr: &PathExprNode,
    ctx: &mut DynamicContext<'_, N>,
    end: E,
) -> Result<E::Output, XPathError> {
    // Handle root-only path: "/"
    if path_expr.is_absolute && path_expr.steps.is_empty() {
        let root = document_root(ctx.require_context_node()?)?;
        return Ok(E::of_value(XPathValue::from_node(root)));
    }

    // Check if the first step is a "primary expression" that doesn't require context nodes.
    // This includes function calls, literals, parenthesized expressions, variable references,
    // type expressions (constructor functions like xs:int(...) that the binder
    // converts from FunctionCall to TypeExpr/CastAs in-place), and ContextItem.
    // ContextItem (`.`) accesses the dynamic context item directly (which may be atomic),
    // so it must not go through require_context_node() which demands a node.
    // Only PathStep (axis steps) truly require a node context.
    let first_is_primary = path_expr.steps.first().is_some_and(|&step_id| {
        matches!(
            arena.get(step_id),
            AstNode::FilterExpr(_)
                | AstNode::FunctionCall(_)
                | AstNode::Value(_)
                | AstNode::Expr(_)
                | AstNode::VarRef(_)
                | AstNode::TypeExpr(_)
                | AstNode::ContextItem(_)
        )
    });

    // A relative path whose one step is a primary expression is that
    // expression: its value as it is, with a sequence of no item or one item
    // given as `from_sequence` gives it, as the loop below would.
    if first_is_primary && !path_expr.is_absolute && path_expr.steps.len() == 1 {
        return Ok(E::of_value(
            match eval_node(arena, path_expr.steps[0], ctx)? {
                XPathValue::Sequence(items) => XPathValue::from_sequence(items),
                value => value,
            },
        ));
    }

    // The node the path starts from, held as it is: a first axis step runs
    // over it without a vector of one item.
    let mut start: Option<N> = if path_expr.is_absolute {
        // Absolute path: start from document root
        Some(document_root(ctx.require_context_node()?)?)
    } else if first_is_primary {
        // First step is a primary expression - no initial context nodes needed
        None
    } else {
        // Relative path: start from context node
        Some(ctx.require_context_node()?.clone())
    };

    // Process steps sequentially. Every `/` is the XPath 2.0 §3.2 operation
    // `E1/E2`, so each step is evaluated once per item of the sequence that
    // reaches it and the per-item results are combined.
    let mut current_nodes: Vec<XmlItem<N>> = Vec::new();
    let mut shape = SequenceShape::SINGLE_NODE;
    let step_count = path_expr.steps.len();

    let mut step_idx = 0;
    while step_idx < step_count {
        let mut step_id = path_expr.steps[step_idx];
        // The axis this step runs, when it is not the step's own: compiling
        // found `descendant-or-self::node()/child::T` at the start of the
        // path, which from the one node a path starts at is `descendant::T`.
        // It runs as one step with the second step's id and test.
        let mut axis_of_pair = None;
        if let Form::Step {
            how: StepForm::DescendantPair,
            finish: Finish::Pass,
        } = arena.form(step_id)
        {
            if let Some(&second) = path_expr.steps.get(step_idx + 1) {
                debug_assert_eq!(step_idx, 0, "a descendant pair starts its path");
                step_id = second;
                step_idx += 1;
                axis_of_pair = Some(Axis::Descendant);
            }
        }

        // §3.2: the combined result of every `E1/E2` is "returned in document
        // order" with "duplicate nodes ... eliminated". That normalization is
        // only *observable* at the end of the path or by a step that can see
        // the order, the size or the duplicates of its input. An axis step
        // cannot: it evaluates its axis and its predicates once per input node,
        // and its predicates take their focus from the step's own result, so
        // reordering or de-duplicating its input cannot change its result set.
        // Deferring the sort to the last step that *can* observe it keeps a
        // plain path such as `//a/b/c` at a single sort, as before.
        let normalize = step_idx + 1 == step_count
            || !matches!(
                arena.get(path_expr.steps[step_idx + 1]),
                AstNode::PathStep(_)
            );

        let step = arena.get(step_id);
        if !matches!(step, AstNode::PathStep(_)) {
            if let Some(node) = start.take() {
                current_nodes = vec![XmlItem::Node(node)];
            }
        }
        current_nodes = match step {
            AstNode::PathStep(path_step) => {
                let axis = axis_of_pair.unwrap_or(path_step.axis);
                // A forward axis over an input that is already in document
                // order without duplicates needs no sort at all.
                let already_ordered = axis_step_keeps_document_order(axis, shape);
                debug_assert!(axis_of_pair.is_none() || already_ordered);
                let input = match start.take() {
                    Some(node) => StepInput::One(node),
                    None => StepInput::Many(current_nodes),
                };
                // The last step, with one predicate evaluated in place and a
                // result that needs no sort, gives its survivors to the end.
                if E::SURVIVORS
                    && step_idx + 1 == step_count
                    && already_ordered
                    && last_step_in_place(arena, step_id, path_step, ctx)
                {
                    return filter_into_end(arena, step_id, path_step, axis, input, ctx, end);
                }
                // The last step, with no predicate and a result that needs no
                // sort, gives its items straight to the path's end.
                if step_idx + 1 == step_count && path_step.predicates.is_empty() && already_ordered
                {
                    return Ok(
                        match eval_axis_step(arena, step_id, path_step, axis, input, ctx, end)? {
                            StepOut::Nothing => E::of_value(XPathValue::empty()),
                            StepOut::Drained(output) => output,
                            StepOut::Filtered(items) => {
                                E::of_value(XPathValue::from_sequence(items))
                            }
                        },
                    );
                }
                let stepped =
                    eval_axis_step(arena, step_id, path_step, axis, input, ctx, CollectSink)?;
                shape = axis_step_result_shape(axis, shape, already_ordered || normalize);
                match stepped {
                    StepOut::Nothing | StepOut::Drained(Collected::None) => {
                        return Ok(E::of_value(XPathValue::empty()));
                    }
                    // One node goes on as the node itself, as the start of the
                    // path did: to the next step, or to the caller as the
                    // path's value. One item needs no sort.
                    StepOut::Drained(Collected::One(XmlItem::Node(node))) => {
                        start = Some(node);
                        Vec::new()
                    }
                    StepOut::Drained(Collected::One(item)) => vec![item],
                    StepOut::Drained(Collected::Many(items)) | StepOut::Filtered(items)
                        if normalize && !already_ordered =>
                    {
                        sort_document_order(items, &mut ctx.tree_order)?
                    }
                    StepOut::Drained(Collected::Many(items)) | StepOut::Filtered(items) => items,
                }
            }
            _ if step_idx == 0 && current_nodes.is_empty() => {
                // The path starts with a primary expression and there is no
                // `/` to its left, so it is evaluated once with the outer
                // focus.
                shape = SequenceShape::UNKNOWN;
                eval_node(arena, step_id, ctx)?.into_vec()
            }
            _ => {
                // `E1/E2` with an arbitrary E2: the inner focus is one item of
                // E1, at its position in E1, with E1's size (§2.1.2).
                let items = eval_expr_step(arena, step_id, current_nodes, ctx)?;
                shape = SequenceShape::UNKNOWN;
                combine_expr_step_results(items, normalize, &mut ctx.tree_order)?
            }
        };

        // Early exit if sequence becomes empty
        if start.is_none() && current_nodes.is_empty() {
            return Ok(E::of_value(XPathValue::empty()));
        }
        step_idx += 1;
    }

    // The node held is the path's value when a step gave it. A relative path
    // with no steps (only a tree built by hand has one) holds its start and
    // is the empty sequence, as it always was.
    Ok(E::of_value(match start {
        Some(node) if step_count > 0 => XPathValue::from_node(node),
        _ => XPathValue::from_sequence(current_nodes),
    }))
}

/// What an axis step runs over: the one node a path starts from, held as it
/// is, or the items the previous step gave.
enum StepInput<N: DomNavigator> {
    One(N),
    Many(Vec<XmlItem<N>>),
}

/// The base iterator of an axis step: the nodes it runs over, borrowed.
#[derive(Clone)]
struct SliceNodeIterator<'s, N: DomNavigator> {
    items: &'s [XmlItem<N>],
    index: Option<usize>,
}

impl<N: DomNavigator> XmlNodeIterator for SliceNodeIterator<'_, N> {
    type Navigator = N;

    fn current(&self) -> Option<XmlItemRef<'_, N>> {
        self.index.and_then(|i| match self.items.get(i) {
            Some(XmlItem::Node(node)) => Some(XmlItemRef::Node(node)),
            Some(XmlItem::Atomic(value)) => Some(XmlItemRef::Atomic(value)),
            None => None,
        })
    }

    fn current_position(&self) -> Option<usize> {
        self.index
    }

    fn move_next(&mut self) -> Result<bool, XPathError> {
        let next = match self.index {
            None => 0,
            Some(i) => i + 1,
        };
        if next < self.items.len() {
            self.index = Some(next);
            Ok(true)
        } else {
            self.index = None;
            Ok(false)
        }
    }
}

/// A general comparison (XPath 2.0 §3.5.2) of two values already evaluated,
/// outside XPath 1.0 compatibility mode: one item against one item through
/// that pair, otherwise every pair of their atomized items.
#[inline(never)]
fn general_compare<N: DomNavigator>(
    kind: BinaryOpKind,
    left_val: XPathValue<N>,
    right_val: XPathValue<N>,
    ctx: &mut DynamicContext<'_, N>,
) -> Result<bool, XPathError> {
    if let (Some(l), Some(r)) = (
        crate::xpath::operators::single_item(&left_val),
        crate::xpath::operators::single_item(&right_val),
    ) {
        let static_context = ctx.static_context;
        let tz = ctx.effective_implicit_timezone();
        let deferred = ctx.deferred_default_collation();
        if let Some(result) = crate::xpath::operators::general_compare_single_items(
            kind,
            static_context,
            l,
            r,
            deferred.as_ref(),
            tz,
        )? {
            return Ok(result);
        }
    }

    let left_iter = VecNodeIterator::new(left_val.into_vec());
    let right_iter = VecNodeIterator::new(right_val.into_vec());
    let static_context = ctx.static_context;
    let tz = ctx.effective_implicit_timezone();
    let deferred = ctx.deferred_default_collation();
    let collation = deferred.as_ref();
    let (l, r) = (&left_iter, &right_iter);
    Ok(match kind {
        BinaryOpKind::GeneralEq => general_eq_iter_collated(static_context, l, r, collation, tz)?,
        BinaryOpKind::GeneralNe => general_ne_iter_collated(static_context, l, r, collation, tz)?,
        BinaryOpKind::GeneralLt => general_lt_iter_collated(static_context, l, r, collation, tz)?,
        BinaryOpKind::GeneralLe => general_le_iter_collated(static_context, l, r, collation, tz)?,
        BinaryOpKind::GeneralGt => general_gt_iter_collated(static_context, l, r, collation, tz)?,
        BinaryOpKind::GeneralGe => general_ge_iter_collated(static_context, l, r, collation, tz)?,
        _ => unreachable!(),
    })
}

/// The form of `@QName op literal` ([`Form::AttrLiteral`]): a general
/// comparison whose left operand
/// is a relative path of one exact attribute step (as [`exact_attribute_name`]
/// takes it, with no predicate) and whose right operand is a string or numeric
/// literal that cannot raise when it is evaluated ([`literal_cannot_raise`]),
/// as in `@sku = 'P0001'` or `@qty > 0`. The form says whether the literal is
/// exactly the `xs:double` the comparison promotes it to: a double literal, or
/// an integer literal of at most 2^53 in magnitude.
pub(crate) fn attr_literal_form(
    arena: &AstArena,
    op: &crate::xpath::ast::BinaryOpNode,
) -> Option<Form> {
    if !matches!(
        op.kind,
        BinaryOpKind::GeneralEq
            | BinaryOpKind::GeneralNe
            | BinaryOpKind::GeneralLt
            | BinaryOpKind::GeneralLe
            | BinaryOpKind::GeneralGt
            | BinaryOpKind::GeneralGe
    ) {
        return None;
    }
    let AstNode::PathExpr(path) = arena.get(op.left) else {
        return None;
    };
    let [step_id] = path.steps.as_slice() else {
        return None;
    };
    let AstNode::PathStep(step) = arena.get(*step_id) else {
        return None;
    };
    let exact = !path.is_absolute
        && step.axis == Axis::Attribute
        && step.predicates.is_empty()
        && step.resolved_test.as_ref().is_some_and(|resolved| {
            exact_attribute_name(&name_test_for_principal_kind(
                resolved.clone(),
                principal_node_kind(step.axis),
            ))
            .is_some()
        });
    if !exact {
        return None;
    }
    let (_, literal) =
        literal_operand(arena, op.right).filter(|(_, value)| literal_cannot_raise(value))?;
    let number = match literal {
        ValueNode::Double(_) => true,
        ValueNode::Integer(text) => text
            .parse::<i64>()
            .is_ok_and(|n| n.unsigned_abs() <= 1 << 53),
        _ => false,
    };
    Some(Form::AttrLiteral {
        step: *step_id,
        number,
    })
}

/// Whether evaluating the literal `value` in the XPath 2.0 modes cannot
/// raise. The comparison of an attribute with a literal may give its result
/// without evaluating the literal (no attribute: false), and atomizes the
/// attribute before it evaluates the literal, where the general comparison
/// evaluates the literal first: both are the general comparison's results only
/// for a literal that cannot raise. A string never raises; a double neither
/// (a text the grammar gives parses, out of range as an infinity); an integer
/// is arbitrary-precision, and a text the grammar gives always parses; a
/// decimal raises when the cast to `xs:decimal` refuses it (`FOAR0002` too
/// large, or too precise), so it is marked only when that cast succeeds.
fn literal_cannot_raise(value: &ValueNode) -> bool {
    match value {
        ValueNode::String(_) | ValueNode::Double(_) => true,
        ValueNode::Integer(text) => text.parse::<num_bigint::BigInt>().is_ok(),
        ValueNode::Decimal(text) => crate::xpath::cast::decimal_from_lexical(text).is_ok(),
        _ => false,
    }
}

/// The string or numeric literal `id` is, seen through the wrappers the
/// grammar puts around a primary expression, with its own id: the wrappers
/// evaluate to it.
fn literal_operand(arena: &AstArena, mut id: AstNodeId) -> Option<(AstNodeId, &ValueNode)> {
    for _ in 0..POSITIONAL_WRAPPERS + 2 {
        id = match arena.get(id) {
            AstNode::Value(
                value @ (ValueNode::String(_)
                | ValueNode::Integer(_)
                | ValueNode::Decimal(_)
                | ValueNode::Double(_)),
            ) => return Some((id, value)),
            AstNode::Expr(expr) if expr.items.len() == 1 => expr.items[0],
            AstNode::PathExpr(path) if !path.is_absolute && path.steps.len() == 1 => path.steps[0],
            AstNode::FilterExpr(filter) if filter.predicates.is_empty() => filter.base,
            _ => return None,
        };
    }
    None
}

/// `@QName op literal` from the context node ([`Form::AttrLiteral`]): the
/// attribute is found by the exact walk, and the comparison is made by the
/// helpers the general comparison uses, without asking the comparison cache
/// for a plan (an index of one literal costs more than it saves). `None`,
/// having evaluated nothing, so that the general comparison is made as it is
/// without the form: in XPath 1.0 compatibility mode; under a default
/// collation other than the codepoint collation (a host collation then gets
/// the calls, and the comparison cache the places, that the general
/// comparison gives them); when the focus is not a node; and when the node
/// has two attributes of the name (a tree that is not namespace-well-formed,
/// which the push API and a host navigator can give).
#[inline(never)]
fn attr_literal<N: DomNavigator>(
    arena: &AstArena,
    bin_op: &crate::xpath::ast::BinaryOpNode,
    step: AstNodeId,
    number: bool,
    ctx: &mut DynamicContext<'_, N>,
) -> Result<Option<bool>, XPathError> {
    if !attr_literal_applies(ctx.static_context) {
        return Ok(None);
    }
    let Some(XmlItem::Node(node)) = &ctx.context_item else {
        return Ok(None);
    };
    let Some(plan) = AttrLiteralPlan::of(arena, bin_op, step, number, ctx.static_context) else {
        return Ok(None);
    };
    let node = node.clone();
    attr_literal_at(arena, &plan, node, ctx)
}

/// What a [`Form::AttrLiteral`] comparison reads of the tree alone, read once
/// for an evaluation, or for all the candidates of a step whose predicate it
/// is: the attribute's name resolved, the literal under its wrappers, and the
/// double it is promoted to when it is exactly one.
struct AttrLiteralPlan<'a, 'n> {
    bin_op: &'a crate::xpath::ast::BinaryOpNode,
    test: ResolvedNameTest<'n>,
    literal: Option<(AstNodeId, &'a ValueNode)>,
    double: Option<f64>,
}

impl<'a, 'n> AttrLiteralPlan<'a, 'n> {
    /// The plan of the comparison `bin_op` whose attribute step is `step`, or
    /// `None` when the name does not resolve in `context`'s name table.
    fn of(
        arena: &'a AstArena,
        bin_op: &'a crate::xpath::ast::BinaryOpNode,
        step: AstNodeId,
        number: bool,
        context: &XPathContext<'n>,
    ) -> Option<Self> {
        let test = arena
            .kept_step(step)
            .filter(|kept| kept.exact_attribute)
            .and_then(|kept| kept.node_test.as_ref())
            .and_then(exact_attribute_name)
            .and_then(|name| ResolvedNameTest::resolve(name, context.names))?;
        let literal = literal_operand(arena, bin_op.right);
        // The literal as the double it is promoted to (NaN: `!=` holds,
        // nothing else does).
        let double = match literal.and_then(|(id, _)| arena.literal(id)) {
            Some(NumericLiteral::Double(d)) if number => Some(*d),
            Some(NumericLiteral::Integer(i)) if number => i64::try_from(i).ok().map(|n| n as f64),
            _ => None,
        };
        Some(AttrLiteralPlan {
            bin_op,
            test,
            literal,
            double,
        })
    }

    /// The plan of the predicate `predicate` when it is a [`Form::AttrLiteral`]
    /// comparison that applies in `context` ([`attr_literal_applies`]).
    fn of_predicate(
        arena: &'a AstArena,
        predicate: AstNodeId,
        context: &XPathContext<'n>,
    ) -> Option<Self> {
        let target = match arena.form(predicate) {
            Form::Forward(target) => target,
            _ => predicate,
        };
        match (arena.form(target), arena.try_get(target)) {
            (Form::AttrLiteral { step, number }, Some(AstNode::BinaryOp(bin_op)))
                if attr_literal_applies(context) =>
            {
                Self::of(arena, bin_op, step, number, context)
            }
            _ => None,
        }
    }
}

/// Whether [`attr_literal`] can apply in `context`: outside XPath 1.0
/// compatibility mode, under the codepoint default collation.
fn attr_literal_applies(context: &XPathContext<'_>) -> bool {
    !context.xpath10_compatibility() && context.default_collation_uri().is_none()
}

/// [`attr_literal`] from the node `node`, the context checked and the plan
/// read: the one comparison of an attribute of `node` with the literal, or
/// `None`, having evaluated nothing.
#[inline(never)]
fn attr_literal_at<N: DomNavigator>(
    arena: &AstArena,
    plan: &AttrLiteralPlan<'_, '_>,
    node: N,
    ctx: &mut DynamicContext<'_, N>,
) -> Result<Option<bool>, XPathError> {
    let bin_op = plan.bin_op;
    let mut walk = ExactAttributeIterator {
        nav: Some(node),
        test: plan.test,
        found: 0,
    };
    // No attribute: the empty sequence, which no general comparison holds for.
    if !walk.move_next()? {
        return Ok(Some(false));
    }
    let Some(attribute) = walk.nav.clone() else {
        unreachable!("the walk found an attribute")
    };
    // A second attribute of the name: the general comparison, over both.
    if walk.move_next()? {
        return Ok(None);
    }
    // The attribute's typed value, asked of the navigator once: the paths
    // below read it, and the general helpers get it already atomized.
    let typed = attribute.typed_value();
    let untyped = matches!(typed, crate::navigator::TypedValue::Untyped);
    // An attribute without a type annotation is xs:untypedAtomic, compared
    // with a string as a string (XPath 2.0 §3.5.2); under the codepoint
    // collation (the only default collation this form runs under) `=` is
    // equality of the text.
    if let (
        true,
        BinaryOpKind::GeneralEq | BinaryOpKind::GeneralNe,
        Some((_, ValueNode::String(text))),
    ) = (untyped, bin_op.kind, plan.literal)
    {
        let equal = attribute.value_ref() == text.as_str();
        return Ok(Some(equal == (bin_op.kind == BinaryOpKind::GeneralEq)));
    }
    // An untyped attribute against a number: its text cast to xs:double, as
    // the general comparison casts it, then compared.
    if let (
        true,
        Some((literal, ValueNode::Integer(_) | ValueNode::Decimal(_) | ValueNode::Double(_))),
    ) = (untyped, plan.literal)
    {
        let text = attribute.value_ref();
        if let Some(number) = plan.double {
            let Some(d) =
                digits_value(&text).or_else(|| crate::xpath::cast::parse_xsd_double(&text))
            else {
                return Err(XPathError::invalid_cast_value(text.as_ref(), "xs:double"));
            };
            return Ok(Some(match bin_op.kind {
                BinaryOpKind::GeneralEq => d == number,
                BinaryOpKind::GeneralNe => d != number,
                BinaryOpKind::GeneralLt => d < number,
                BinaryOpKind::GeneralLe => d <= number,
                BinaryOpKind::GeneralGt => d > number,
                BinaryOpKind::GeneralGe => d >= number,
                _ => unreachable!(),
            }));
        }
        let right = eval_node(arena, literal, ctx)?;
        let Some(XmlItemRef::Atomic(number)) = crate::xpath::operators::single_item(&right) else {
            unreachable!("a numeric literal is one number")
        };
        let static_context = ctx.static_context;
        let tz = ctx.effective_implicit_timezone();
        let deferred = ctx.deferred_default_collation();
        return crate::xpath::operators::general_compare_untyped_text_with_number(
            bin_op.kind,
            static_context,
            &text,
            number,
            deferred.as_ref(),
            tz,
        )
        .map(Some);
    }
    // Every other case: the typed value obtained above, atomized as the
    // general comparison atomizes the node, and compared by its helpers. No
    // atomic value (a typed value the navigator reports as nilled): false, as
    // for the empty sequence.
    let Some(value) = crate::xpath::atomize::atomize_typed_value(typed, &attribute)? else {
        return Ok(Some(false));
    };
    let left = XPathValue::from_item(XmlItem::Atomic(value));
    let right = eval_node(arena, bin_op.right, ctx)?;
    let result = match bin_op.kind {
        BinaryOpKind::GeneralEq | BinaryOpKind::GeneralNe => {
            crate::xpath::compare_cache::compare_values(
                ctx,
                left,
                right,
                bin_op.kind == BinaryOpKind::GeneralEq,
            )?
        }
        kind => general_compare(kind, left, right, ctx)?,
    };
    Ok(Some(result))
}

/// The value of `text` when it is one to fifteen decimal digits and nothing
/// else: the integer they write, which a double holds exactly, so it is the
/// value the cast to `xs:double` gives. `None` for any other text.
fn digits_value(text: &str) -> Option<f64> {
    let bytes = text.as_bytes();
    if bytes.is_empty() || bytes.len() > 15 || !bytes.iter().all(u8::is_ascii_digit) {
        return None;
    }
    let value = bytes
        .iter()
        .fold(0u64, |value, digit| value * 10 + u64::from(digit - b'0'));
    Some(value as f64)
}

/// The attributes of one node that an exact name test names, in the order the
/// attribute axis gives them. A namespace-well-formed tree has at most one; a
/// tree built through the push API, or a host navigator, can have more, and
/// the walk goes on to the last attribute for them.
#[derive(Clone)]
struct ExactAttributeIterator<'n, N: DomNavigator> {
    /// The node before the first `move_next`; then the attribute last found;
    /// `None` once the walk is past the last attribute.
    nav: Option<N>,
    test: ResolvedNameTest<'n>,
    /// How many attributes of the name the walk has found.
    found: usize,
}

impl<N: DomNavigator> XmlNodeIterator for ExactAttributeIterator<'_, N> {
    type Navigator = N;

    fn current(&self) -> Option<XmlItemRef<'_, N>> {
        match &self.nav {
            Some(nav) if self.found > 0 => Some(XmlItemRef::Node(nav)),
            _ => None,
        }
    }

    fn current_position(&self) -> Option<usize> {
        self.nav.as_ref().and(self.found.checked_sub(1))
    }

    fn move_next(&mut self) -> Result<bool, XPathError> {
        if let Some(nav) = self.nav.as_mut() {
            let mut more = if self.found == 0 {
                nav.move_to_first_attribute()
            } else {
                nav.move_to_next_attribute()
            };
            while more {
                if nav.node_type() == DomNodeType::Attribute && self.test.matches(nav) {
                    self.found += 1;
                    return Ok(true);
                }
                more = nav.move_to_next_attribute();
            }
        }
        self.nav = None;
        Ok(false)
    }
}

/// The attributes of `node` that `test` names ([`ExactAttributeIterator`]),
/// drained into `sink`. Never inlined: the general axis in [`run_axis`] keeps the code it
/// had without this form.
#[inline(never)]
fn exact_attribute<N: DomNavigator, S: AxisSink<N>>(
    node: &N,
    test: ResolvedNameTest<'_>,
    sink: S,
) -> Result<S::Output, XPathError> {
    sink.drain(&mut ExactAttributeIterator {
        nav: Some(node.clone()),
        test,
        found: 0,
    })
}

/// The expanded name of `attribute(QName)` with no type, the node test a step
/// `attribute::QName` (or `@QName`) gets: the one test the exact attribute walk
/// replaces. A wildcard, a type or any other test is `None` and keeps its full
/// test.
fn exact_attribute_name(test: &NodeTest) -> Option<&crate::types::sequence::NameTest> {
    match test {
        NodeTest::Type(sequence) => match &sequence.item_type {
            ItemType::Attribute {
                name: Some(name @ crate::types::sequence::NameTest::QName(_)),
                type_test: None,
            } => Some(name),
            _ => None,
        },
        NodeTest::Name(_) => None,
    }
}

/// What is statically known about the node sequence feeding a path step.
///
/// Used only to decide whether the §3.2 "document order, duplicates removed"
/// normalization of a step's result can be skipped; every field is a
/// conservative "known to be true", never a guess.
#[derive(Debug, Clone, Copy)]
pub(crate) struct SequenceShape {
    /// Known to be in document order with no duplicates.
    ordered: bool,
    /// Known to contain no node that is an ancestor of another node in it.
    peers: bool,
    /// Known to contain at most one node.
    single: bool,
}

impl SequenceShape {
    /// The start of an absolute or relative path: exactly one node.
    pub(crate) const SINGLE_NODE: Self = Self {
        ordered: true,
        peers: true,
        single: true,
    };

    /// Nothing is known (the result of an arbitrary expression).
    pub(crate) const UNKNOWN: Self = Self {
        ordered: false,
        peers: false,
        single: false,
    };
}

/// True when concatenating an axis step's per-node results is guaranteed to
/// yield document order without duplicates, so the §3.2 normalization of that
/// step's result would be a no-op.
pub(crate) fn axis_step_keeps_document_order(axis: Axis, input: SequenceShape) -> bool {
    match axis {
        // A reverse axis delivers reverse document order, which always has to
        // be turned around — except `parent`, which yields at most one node
        // per origin, so a single origin cannot be out of order.
        Axis::Parent => input.single,
        Axis::Ancestor | Axis::AncestorOrSelf | Axis::Preceding | Axis::PrecedingSibling => false,
        // `self` reproduces its input.
        Axis::SelfAxis => input.ordered,
        // These forward axes visit disjoint, document-ordered ranges when the
        // origins are document-ordered peers; a single origin trivially is one.
        Axis::Child
        | Axis::Attribute
        | Axis::Namespace
        | Axis::Descendant
        | Axis::DescendantOrSelf => input.single || (input.ordered && input.peers),
        // Two peers can share a following sibling (or a following node), so
        // only a single origin is duplicate-free here.
        Axis::FollowingSibling | Axis::Following => input.single,
    }
}

/// The shape of an axis step's result, given its input's shape.
///
/// `normalized` says whether the result is known to be in document order
/// without duplicates (either because the axis kept that property or because
/// the step's result was sorted).
pub(crate) fn axis_step_result_shape(
    axis: Axis,
    input: SequenceShape,
    normalized: bool,
) -> SequenceShape {
    // "peers" is a property of the node *set*, independent of its order.
    let peers = match axis {
        // Attributes and namespace nodes have no descendants.
        Axis::Attribute | Axis::Namespace => true,
        // A child of one node is never an ancestor of a child of a peer.
        Axis::SelfAxis | Axis::Child => input.peers,
        // Siblings of a single node are peers; so is its (single) parent.
        Axis::FollowingSibling | Axis::PrecedingSibling | Axis::Parent => input.single,
        _ => false,
    };
    let single = match axis {
        Axis::SelfAxis | Axis::Parent => input.single,
        _ => false,
    };
    SequenceShape {
        ordered: normalized,
        peers,
        single,
    }
}

/// Sort a node sequence into document order and drop duplicates (§3.2).
///
/// A sequence of fewer than two items is returned untouched.
fn sort_document_order<N: DomNavigator>(
    items: Vec<XmlItem<N>>,
    trees: &mut TreeOrder<N>,
) -> Result<Vec<XmlItem<N>>, XPathError> {
    if items.len() < 2 {
        return Ok(items);
    }
    let iter = VecNodeIterator::new(items);
    let mut doc_order_iter = DocumentOrderNodeIterator::in_tree_order(iter, trees)?;
    collect_iterator(&mut doc_order_iter)
}

/// Combine the per-item results of an `E1/E2` whose E2 is not an axis step.
///
/// XPath 2.0 §3.2: node results are combined in document order with duplicates
/// removed, atomic results are concatenated in order, and a result holding both
/// a node and an atomic value is a type error [err:XPTY0018].
fn combine_expr_step_results<N: DomNavigator>(
    items: Vec<XmlItem<N>>,
    normalize: bool,
    trees: &mut TreeOrder<N>,
) -> Result<Vec<XmlItem<N>>, XPathError> {
    let mut has_node = false;
    let mut has_atomic = false;
    for item in &items {
        match item {
            XmlItem::Node(_) => has_node = true,
            XmlItem::Atomic(_) => has_atomic = true,
        }
    }
    if has_node && has_atomic {
        return Err(XPathError::XPTY0018);
    }
    if has_node && normalize {
        return sort_document_order(items, trees);
    }
    Ok(items)
}

/// Evaluate an axis step against the sequence that reaches it.
///
/// XPath 2.0 §3.2.2: the step's predicates are applied to the sequence the
/// step produces **for one context node**, so their focus size is that
/// sequence's length and not the length of the concatenation over all context
/// nodes. The axis itself cannot observe a focus, so it is still evaluated in a
/// single pass; the pass records where each context node's own run starts.
///
/// `axis` is the axis the step runs: its own, or `descendant` for a pair of
/// steps that compiling found to be one (see [`StepForm::DescendantPair`]),
/// whose second step `step` is. Its test and predicates are the step's.
///
/// A step without predicates hands its axis to `sink`; a step with
/// predicates gathers its runs and gives the items they keep.
fn eval_axis_step<N: DomNavigator, S: AxisSink<N>>(
    arena: &AstArena,
    step_id: AstNodeId,
    step: &PathStepNode,
    axis: Axis,
    input: StepInput<N>,
    ctx: &mut DynamicContext<'_, N>,
    sink: S,
) -> Result<StepOut<S::Output, N>, XPathError> {
    // The step's test was resolved for the principal node kind of its own
    // axis; the axis it runs has the same one.
    debug_assert_eq!(principal_node_kind(axis), principal_node_kind(step.axis));
    if step.predicates.is_empty() {
        return Ok(
            match run_axis(
                arena,
                step_id,
                step,
                axis,
                input,
                ctx.static_context,
                |_| sink,
            )? {
                Some(output) => StepOut::Drained(output),
                None => StepOut::Nothing,
            },
        );
    }

    // A step compiling did not keep (a tree edited by hand).
    let Some(kept) = arena.kept_step(step_id) else {
        return filter_unkept_step(arena, step_id, step, axis, input, ctx).map(|filtered| {
            match filtered {
                Some(items) => StepOut::Filtered(items),
                None => StepOut::Nothing,
            }
        });
    };
    Ok(
        match step_runs(arena, step_id, step, axis, input, kept, ctx)? {
            Some(stepped) => StepOut::Filtered(filter_runs(
                arena,
                &step.predicates,
                &kept.shapes,
                stepped,
                ctx,
            )?),
            None => StepOut::Nothing,
        },
    )
}

/// The runs of a kept step with predicates over its input, for
/// [`filter_runs`]; `None` when the input is empty and the axis did not run.
///
/// A predicate evaluated in place ([`InPlace`]) gives its survivors, without
/// run starts: they are what the step keeps. Otherwise the axis's items are
/// collected with the starts of their runs. A first predicate that selects
/// by position keeps one item of each run. With one context node there is
/// one run, so `[n]` needs only the first `n` items the axis yields, in axis
/// order: the axis stops there. (It raises no error a later node could have
/// raised: the only one is XPTY0019, for an atomic input, refused before the
/// axis runs.)
///
/// Never inlined: it returns before any predicate but one evaluated in place
/// runs, so its frame is not on the recursion of an expression nested in a
/// predicate.
#[inline(never)]
fn step_runs<N: DomNavigator>(
    arena: &AstArena,
    step_id: AstNodeId,
    step: &PathStepNode,
    axis: Axis,
    input: StepInput<N>,
    kept: &KeptStep,
    ctx: &mut DynamicContext<'_, N>,
) -> Result<Option<AxisStepItems<N>>, XPathError> {
    if in_place_applies(kept, step, ctx) {
        let predicate = step.predicates[0];
        let static_context = ctx.static_context;
        let filter = FilterSink {
            arena,
            predicate,
            pick: kept.shapes.get(1),
            stop: stops_early(kept, ctx),
            single: false,
            ctx,
            survivors: KeepAll::default(),
        };
        let filter = move |inputs: usize| FilterSink {
            single: inputs == 1,
            ..filter
        };
        return Ok(
            run_axis(arena, step_id, step, axis, input, static_context, filter)?.map(|kept| {
                AxisStepItems {
                    items: kept.into_vec(),
                    run_starts: Vec::new(),
                }
            }),
        );
    }
    let first = kept.shapes.get(0);
    let runs = |inputs: usize| RunsSink {
        limit: match first {
            Some(Positional::At(n)) if inputs == 1 => Some(n),
            _ => None,
        },
    };
    run_axis(arena, step_id, step, axis, input, ctx.static_context, runs)
}

/// The items a step with predicates keeps when compiling did not keep the
/// step (a tree edited by hand): its runs collected, then filtered, its
/// positional predicates read from the tree here; `None` when the input is
/// empty and the axis did not run.
///
/// Never inlined: out of the frame of [`eval_axis_step`], which nested
/// evaluations of kept steps pass through.
#[inline(never)]
fn filter_unkept_step<N: DomNavigator>(
    arena: &AstArena,
    step_id: AstNodeId,
    step: &PathStepNode,
    axis: Axis,
    input: StepInput<N>,
    ctx: &mut DynamicContext<'_, N>,
) -> Result<Option<Vec<XmlItem<N>>>, XPathError> {
    let shapes = PredicateShapes::of(arena, &step.predicates);
    let first = shapes.get(0);
    let runs = |inputs: usize| RunsSink {
        limit: match first {
            Some(Positional::At(n)) if inputs == 1 => Some(n),
            _ => None,
        },
    };
    match run_axis(arena, step_id, step, axis, input, ctx.static_context, runs)? {
        Some(stepped) => filter_runs(arena, &step.predicates, &shapes, stepped, ctx).map(Some),
        None => Ok(None),
    }
}

/// The axis of a step over its input, drained into the sink `sink` makes from
/// the number of input nodes; `None` when the input is empty and the axis did
/// not run.
///
/// Never inlined: its frame holds the node test, the context of the axis
/// iterator and the iterator itself, and it returns before any predicate of
/// the step runs, so that frame is not on the recursion of an expression
/// nested in a predicate. (A predicate evaluated in place, [`InPlace`], runs
/// inside it: such a predicate holds no other predicate, so the frame is on
/// a path of nested evaluations at most once.)
#[inline(never)]
fn run_axis<N: DomNavigator, S: AxisSink<N>>(
    arena: &AstArena,
    step_id: AstNodeId,
    step: &PathStepNode,
    axis: Axis,
    input: StepInput<N>,
    static_context: &XPathContext<'_>,
    sink: impl FnOnce(usize) -> S,
) -> Result<Option<S::Output>, XPathError> {
    // The nodes the axis runs over, borrowed: the one node a path starts
    // from as an array of one, or the items the previous step gave, which
    // must all be nodes (XPTY0019).
    let one;
    let many;
    let nodes: &[XmlItem<N>] = match input {
        StepInput::One(node) => {
            one = [XmlItem::Node(node)];
            &one
        }
        StepInput::Many(items) => {
            if items.iter().any(|item| matches!(item, XmlItem::Atomic(_))) {
                return Err(XPathError::XPTY0019);
            }
            if items.is_empty() {
                return Ok(None);
            }
            many = items;
            &many
        }
    };

    // Convert the step's node test to runtime NodeTest
    let kept = arena.kept_step(step_id);
    // `attribute::QName` from one node: its attributes of the name, found by
    // walking its attributes, without the axis machinery (and without a copy
    // of the kept node test, which the walk only reads).
    if let (Some(kept), [XmlItem::Node(node)]) = (kept, nodes) {
        if kept.exact_attribute && axis == Axis::Attribute {
            if let Some(test) = kept
                .node_test
                .as_ref()
                .and_then(exact_attribute_name)
                .and_then(|name| ResolvedNameTest::resolve(name, static_context.names))
            {
                return exact_attribute(node, test, sink(1)).map(Some);
            }
        }
    }
    let node_test = match kept.and_then(|kept| kept.node_test.as_ref()) {
        Some(test) => Some(test.clone()),
        None => step_to_node_test(step, static_context)?,
    };

    // Apply axis iterator. It reads the static context only to test a node:
    // a test that reads nothing of it but the name table gets a context of the
    // name table alone, which allocates nothing, and one that reads the schema
    // set a copy of the whole.
    let xpath_ctx = if node_test.as_ref().is_none_or(NodeTest::reads_only_names) {
        XPathContext::new(static_context.names)
    } else {
        static_context.clone()
    };
    // The runtime node test carries the whole kind test — for `element(N, T)`
    // and `attribute(N, T)` the TypeName and the nilled clause too (XPath 2.0
    // §2.5.4.3, §2.5.4.5) — so the predicates see only the nodes the whole
    // test selects.
    let sink = sink(nodes.len());
    let base_iter = SliceNodeIterator {
        items: nodes,
        index: None,
    };
    apply_axis_iterator(axis, node_test, xpath_ctx, base_iter, sink).map(Some)
}

/// A path's last step whose one predicate is evaluated in place
/// ([`InPlace`]), its survivors given straight to the path's end `end`, none
/// collected for a count or a test.
///
/// Never inlined: the predicate is evaluated from inside the frames of the
/// axis, and this frame is the only one between them and the path.
#[inline(never)]
fn filter_into_end<N: DomNavigator, E: PathEnd<N>>(
    arena: &AstArena,
    step_id: AstNodeId,
    step: &PathStepNode,
    axis: Axis,
    input: StepInput<N>,
    ctx: &mut DynamicContext<'_, N>,
    end: E,
) -> Result<E::Output, XPathError> {
    let predicate = step.predicates[0];
    let kept = arena.kept_step(step_id);
    let pick = kept.and_then(|kept| kept.shapes.get(1));
    let stop = kept.is_some_and(|kept| stops_early(kept, ctx));
    let static_context = ctx.static_context;
    let sink = FilterSink {
        arena,
        predicate,
        pick,
        stop,
        single: false,
        ctx,
        survivors: end.survivors(),
    };
    let sink = move |inputs: usize| FilterSink {
        single: inputs == 1,
        ..sink
    };
    Ok(
        match run_axis(arena, step_id, step, axis, input, static_context, sink)? {
            Some(output) => output,
            None => E::of_value(XPathValue::empty()),
        },
    )
}

/// Whether the candidate `node`, at `position` in its run, passes the
/// predicate `predicate`, evaluated in place ([`InPlace`]): a comparison of an
/// attribute with a literal ([`Form::AttrLiteral`], its `plan` read once for
/// the step) on the candidate itself, any other predicate with the candidate
/// as the focus. The caller saved the focus, and puts it back.
fn test_in_place<N: DomNavigator>(
    arena: &AstArena,
    predicate: AstNodeId,
    plan: Option<&AttrLiteralPlan<'_, '_>>,
    node: &N,
    position: usize,
    ctx: &mut DynamicContext<'_, N>,
) -> Result<bool, XPathError> {
    if let Some(plan) = plan {
        if let Some(holds) = attr_literal_at(arena, plan, node.clone(), ctx)? {
            return Ok(holds);
        }
    }
    ctx.context_item = Some(XmlItem::Node(node.clone()));
    ctx.context_position = position;
    // The size of the run is not known yet: compiling proved that the
    // predicate does not read it ([`InPlace`]).
    ctx.context_size = 0;
    let value = eval_node(arena, predicate, ctx)?;
    predicate_holds(&value, position, ctx.static_context)
}

/// The predicates of a step over the runs its axis gave: each run is filtered
/// apart, its items moved out of the step's items, not copied; with a
/// positional first predicate only its one item is.
///
/// Items without run starts are the survivors of a step whose first
/// predicate is evaluated in place, and of the predicate that selects from
/// them by position if there is one ([`step_runs`]), or no items at all: what
/// the step keeps.
#[inline(always)]
fn filter_runs<N: DomNavigator>(
    arena: &AstArena,
    predicates: &[AstNodeId],
    shapes: &PredicateShapes,
    stepped: AxisStepItems<N>,
    ctx: &mut DynamicContext<'_, N>,
) -> Result<Vec<XmlItem<N>>, XPathError> {
    let first = shapes.get(0);
    let AxisStepItems { items, run_starts } = stepped;
    if run_starts.is_empty() {
        return Ok(items);
    }
    let total = items.len();
    let mut result = Vec::with_capacity(match first {
        Some(_) => run_starts.len(),
        None => total,
    });
    let mut items = items.into_iter();
    for (run, &start) in run_starts.iter().enumerate() {
        let end = run_starts.get(run + 1).copied().unwrap_or(total);
        let mut run_items = items.by_ref().take(end - start);
        let Some(shape) = first else {
            result.extend(eval_predicates(
                arena,
                predicates,
                shapes,
                0,
                ctx,
                run_items.collect(),
            )?);
            continue;
        };
        let picked = shape.index(end - start).and_then(|i| run_items.nth(i));
        // The rest of the run, so that the next run starts at its own start.
        run_items.for_each(drop);
        let Some(item) = picked else {
            continue;
        };
        if predicates.len() == 1 {
            result.push(item);
        } else {
            result.extend(eval_predicates(
                arena,
                predicates,
                shapes,
                1,
                ctx,
                vec![item],
            )?);
        }
    }
    Ok(result)
}

/// What an axis step gave.
enum StepOut<T, N: DomNavigator> {
    /// Its input was empty: the axis did not run.
    Nothing,
    /// It had no predicate: what the sink made of the axis's items.
    Drained(T),
    /// The items its predicates kept, in axis order.
    Filtered(Vec<XmlItem<N>>),
}

/// Evaluate `E1/E2` where E2 is not an axis step, giving every item of E1 an
/// inner focus (§2.1.2: context item, its position in E1, and E1's size).
fn eval_expr_step<N: DomNavigator>(
    arena: &AstArena,
    step_id: AstNodeId,
    input_nodes: Vec<XmlItem<N>>,
    ctx: &mut DynamicContext<'_, N>,
) -> Result<Vec<XmlItem<N>>, XPathError> {
    // §3.2: "Expression E1 is evaluated, and if the result is not a (possibly
    // empty) sequence of nodes, a type error is raised [err:XPTY0019]."
    if input_nodes
        .iter()
        .any(|item| matches!(item, XmlItem::Atomic(_)))
    {
        return Err(XPathError::XPTY0019);
    }

    let size = input_nodes.len();
    let saved_item = ctx.context_item.take();
    let saved_pos = ctx.context_position;
    let saved_size = ctx.context_size;

    let mut results: Vec<XmlItem<N>> = Vec::new();
    let mut outcome = Ok(());
    for (idx, item) in input_nodes.into_iter().enumerate() {
        ctx.context_item = Some(item);
        ctx.context_position = idx + 1;
        ctx.context_size = size;

        match eval_node(arena, step_id, ctx) {
            Ok(value) => results.extend(value.into_vec()),
            Err(e) => {
                outcome = Err(e);
                break;
            }
        }
    }

    ctx.context_item = saved_item;
    ctx.context_position = saved_pos;
    ctx.context_size = saved_size;

    outcome.map(|()| results)
}

/// Convert a PathStepNode to a runtime NodeTest.
///
/// Fails only for a kind test whose names a bound expression cannot fail to
/// resolve (see `node_test::item_type_of_kind_test`).
fn step_to_node_test(
    step: &PathStepNode,
    ctx: &XPathContext<'_>,
) -> Result<Option<NodeTest>, XPathError> {
    // XPath 2.0 §3.2.1.2: a name test only ever selects nodes of the axis's
    // principal node kind, and an unprefixed QName picks up the default
    // element/type namespace only on an axis whose principal node kind is
    // element.
    let principal = principal_node_kind(step.axis);

    // If we have a resolved_test from binding, use it
    if let Some(ref resolved) = step.resolved_test {
        return Ok(Some(name_test_for_principal_kind(
            resolved.clone(),
            principal,
        )));
    }

    // Otherwise, convert from AST node test
    match &step.test {
        AstNodeTest::Name(name_test) => {
            // Convert AST NameTest to runtime NameTest
            let resolved = match (&name_test.prefix, &name_test.local_name) {
                (None, None) => {
                    // * - wildcard
                    RuntimeNameTest::Wildcard
                }
                (None, Some(local)) => {
                    // *:local - namespace wildcard
                    RuntimeNameTest::NamespaceWildcard(ctx.names.add(local))
                }
                (Some(prefix), None) => {
                    // prefix:* - local wildcard
                    let Some(ns_uri) = ctx.resolve_prefix(prefix) else {
                        // Unknown prefix
                        return Ok(None);
                    };
                    RuntimeNameTest::LocalWildcard(ctx.names.add(&ns_uri))
                }
                (Some(prefix), Some(local)) => {
                    // prefix:local - specific QName
                    let local_id = ctx.names.add(local);
                    let ns_uri = resolve_step_name_ns(prefix, ctx, principal);
                    let qname = crate::namespace::qname::QualifiedName::new(ns_uri, local_id, None);
                    RuntimeNameTest::QName(qname)
                }
            };
            Ok(Some(name_test_for_principal_kind(resolved, principal)))
        }
        // `node()` matches every node, so the step keeps every node its axis
        // gives, as with no test at all; a test would be asked of each node
        // only to say yes.
        AstNodeTest::Kind(KindTest::AnyKind) => Ok(None),
        AstNodeTest::Kind(kind_test) => Ok(Some(NodeTest::Type(SequenceType::one(
            crate::xpath::node_test::item_type_of_kind_test(kind_test, ctx)?,
        )))),
    }
}

/// Namespace URI of a QName written in a path step, given the principal node
/// kind of the step's axis.
///
/// XPath 2.0 §3.2.1.2: "An unprefixed QName, when used as a name test on an
/// axis whose principal node kind is element, has the namespace URI of the
/// default element/type namespace in the expression context; otherwise, it
/// has no namespace URI."
fn resolve_step_name_ns(
    prefix: &str,
    ctx: &XPathContext<'_>,
    principal: DomNodeType,
) -> Option<NameId> {
    if prefix.is_empty() {
        if principal == DomNodeType::Element {
            ctx.default_element_ns
        } else {
            None
        }
    } else {
        ctx.resolve_prefix(prefix).map(|s| ctx.names.add(&s))
    }
}

/// The raw items an axis step with predicates produced, with the boundaries of
/// the runs the individual input nodes contributed (see [`RunsSink`]).
struct AxisStepItems<N: DomNavigator> {
    /// Every item the axis yielded, in input-node order then axis order.
    items: Vec<XmlItem<N>>,
    /// Offsets in `items` at which each input node's own run starts; empty when
    /// the caller did not ask for the runs. An input node that yielded nothing
    /// contributes no run.
    run_starts: Vec<usize>,
}

/// Build the iterator of `axis` over a base iterator and hand it to `sink`,
/// which moves it and decides what to keep of each item (see [`AxisSink`]).
fn apply_axis_iterator<N: DomNavigator, S: AxisSink<N>>(
    axis: Axis,
    node_test: Option<NodeTest>,
    ctx: XPathContext<'_>,
    base_iter: SliceNodeIterator<'_, N>,
    sink: S,
) -> Result<S::Output, XPathError> {
    match axis {
        Axis::Child => {
            let mut iter =
                SequentialAxisNodeIterator::new(ctx, node_test, false, base_iter, ChildAxis);
            sink.drain(&mut iter)
        }
        Axis::Descendant => {
            let mut iter = DescendantNodeIterator::new(ctx, node_test, false, base_iter);
            sink.drain(&mut iter)
        }
        Axis::DescendantOrSelf => {
            let mut iter = DescendantNodeIterator::new(ctx, node_test, true, base_iter);
            sink.drain(&mut iter)
        }
        Axis::Attribute => {
            let mut iter =
                SequentialAxisNodeIterator::new(ctx, node_test, false, base_iter, AttributeAxis);
            sink.drain(&mut iter)
        }
        Axis::SelfAxis => {
            // SelfAxis returns current node via move_to_first, so match_self=false
            let mut iter =
                SequentialAxisNodeIterator::new(ctx, node_test, false, base_iter, SelfAxis);
            sink.drain(&mut iter)
        }
        Axis::Parent => {
            let mut iter =
                SequentialAxisNodeIterator::new(ctx, node_test, false, base_iter, ParentAxis);
            sink.drain(&mut iter)
        }
        Axis::Ancestor => {
            let mut iter =
                SequentialAxisNodeIterator::new(ctx, node_test, false, base_iter, AncestorAxis);
            sink.drain(&mut iter)
        }
        Axis::AncestorOrSelf => {
            let mut iter =
                SequentialAxisNodeIterator::new(ctx, node_test, true, base_iter, AncestorAxis);
            sink.drain(&mut iter)
        }
        Axis::FollowingSibling => {
            let mut iter = SequentialAxisNodeIterator::new(
                ctx,
                node_test,
                false,
                base_iter,
                FollowingSiblingAxis,
            );
            sink.drain(&mut iter)
        }
        Axis::PrecedingSibling => {
            let mut iter = SequentialAxisNodeIterator::new(
                ctx,
                node_test,
                false,
                base_iter,
                PrecedingSiblingAxis,
            );
            sink.drain(&mut iter)
        }
        Axis::Following => {
            let mut iter = FollowingNodeIterator::new(ctx, node_test, base_iter);
            sink.drain(&mut iter)
        }
        Axis::Preceding => {
            let mut iter = PrecedingNodeIterator::new(ctx, node_test, base_iter);
            sink.drain(&mut iter)
        }
        Axis::Namespace => {
            let mut iter = SequentialAxisNodeIterator::new(
                ctx,
                node_test,
                false,
                base_iter,
                NamespaceAxis::default(),
            );
            sink.drain(&mut iter)
        }
    }
}

/// The one loop that moves an iterator to its end: each item it reaches goes,
/// borrowed, to `emit`, with the position the iterator reports for it in the
/// run of its input node (see [`XmlNodeIterator::sequential_position`]), and
/// `emit` says whether to go on. The borrow ends before the next move, so an
/// item `emit` keeps, it clones; the loop holds nothing of the dynamic context.
fn drain_axis<I: XmlNodeIterator>(
    iter: &mut I,
    mut emit: impl FnMut(
        XmlItemRef<'_, I::Navigator>,
        Option<usize>,
    ) -> Result<ControlFlow<()>, XPathError>,
) -> Result<ControlFlow<()>, XPathError> {
    while iter.move_next()? {
        let position = iter.sequential_position();
        if let Some(item) = iter.current() {
            if emit(item, position)?.is_break() {
                return Ok(ControlFlow::Break(()));
            }
        }
    }
    Ok(ControlFlow::Continue(()))
}

/// An item the loop lent, owned: a node or an atomic value cloned.
fn owned<N: DomNavigator>(item: XmlItemRef<'_, N>) -> XmlItem<N> {
    match item {
        XmlItemRef::Node(node) => XmlItem::Node(node.clone()),
        XmlItemRef::Atomic(value) => XmlItem::Atomic(value.clone()),
    }
}

/// What an axis step does with the items of its axis: the caller picks it,
/// [`apply_axis_iterator`] builds the iterator, and the sink moves it through
/// [`drain_axis`] and keeps what it needs. Generic over the iterator, so each
/// axis gets its own loop and nothing is boxed.
trait AxisSink<N: DomNavigator> {
    type Output;
    fn drain<I: XmlNodeIterator<Navigator = N>>(
        self,
        iter: &mut I,
    ) -> Result<Self::Output, XPathError>;
}

/// The items of a step without predicates, gathered as the caller will hold
/// them: no item, one owned item, or a vector built when the second item
/// comes (and, after predicates, a vector of any length).
enum Collected<N: DomNavigator> {
    None,
    One(XmlItem<N>),
    Many(Vec<XmlItem<N>>),
}

/// The ordinary collector: every item, in the order the axis gives them.
struct CollectSink;

impl<N: DomNavigator> AxisSink<N> for CollectSink {
    type Output = Collected<N>;

    fn drain<I: XmlNodeIterator<Navigator = N>>(
        self,
        iter: &mut I,
    ) -> Result<Collected<N>, XPathError> {
        // The first item waits on its own; the second starts the vector, with
        // the capacity a vector's first push gives, and every later item is
        // pushed straight into it.
        let mut first: Option<XmlItem<N>> = None;
        let mut items: Vec<XmlItem<N>> = Vec::new();
        let _to_the_end = drain_axis(iter, |item, _| {
            if !items.is_empty() {
                items.push(owned(item));
            } else if let Some(one) = first.take() {
                items.reserve(4);
                items.push(one);
                items.push(owned(item));
            } else {
                first = Some(owned(item));
            }
            Ok(ControlFlow::Continue(()))
        })?;
        Ok(match first {
            Some(one) => Collected::One(one),
            None if items.is_empty() => Collected::None,
            None => Collected::Many(items),
        })
    }
}

/// The items of a step with predicates, with the boundaries of the runs the
/// individual input nodes contributed (§3.2.2: a predicate's input is one
/// node's run). Every axis iterator in [`crate::xpath::axis_iterators`]
/// restarts `sequential_position()` at 1 when it moves on to the next input
/// node, which is what delimits the runs.
///
/// With a `limit` the axis stops once it gave that many items: it is for one
/// input node, whose one run it cuts short. No item past the limit is asked
/// for, and with a limit of 0 the axis does not move at all.
struct RunsSink {
    limit: Option<usize>,
}

impl<N: DomNavigator> AxisSink<N> for RunsSink {
    type Output = AxisStepItems<N>;

    fn drain<I: XmlNodeIterator<Navigator = N>>(
        self,
        iter: &mut I,
    ) -> Result<AxisStepItems<N>, XPathError> {
        let mut items = Vec::new();
        let mut run_starts = Vec::new();
        if self.limit == Some(0) {
            return Ok(AxisStepItems { items, run_starts });
        }
        let mut prev_pos = 0usize;
        // It ends at the end of the axis or at the limit: the same items.
        let _at_end_or_limit = drain_axis(iter, |item, pos| {
            debug_assert!(
                pos.is_some(),
                "an axis iterator must report its per-input-node position"
            );
            // An iterator that does not report a position keeps extending the
            // current run, which is the pre-§3.2.2 behaviour rather than a
            // wrong split.
            let pos = pos.unwrap_or(prev_pos + 1);
            if run_starts.is_empty() || pos <= prev_pos {
                run_starts.push(items.len());
            }
            prev_pos = pos;
            items.push(owned(item));
            Ok(if self.limit.is_some_and(|limit| items.len() >= limit) {
                ControlFlow::Break(())
            } else {
                ControlFlow::Continue(())
            })
        })?;
        Ok(AxisStepItems { items, run_starts })
    }
}

/// The candidates of an axis tested against a step's first predicate as the
/// axis gives them ([`InPlace`], [`test_in_place`]), the survivors handed to
/// `survivors`; with a second predicate that selects by position (`pick`),
/// only the survivor it selects from each run. The focus the step was
/// evaluated with is saved, and put back before anything is returned: the
/// survivors, an error, or a stop.
///
/// With `stop` ([`stops_early`]) the candidates after the one that decides
/// are not tested: after the first survivor for survivors that one decides
/// ([`Survivors::DECIDED_BY_ONE`]), after the `n`th survivor of a run for
/// `[n]` (the axis stops when it runs from one node, `single`).
struct FilterSink<'s, 'c, N: DomNavigator, T> {
    arena: &'s AstArena,
    predicate: AstNodeId,
    pick: Option<Positional>,
    stop: bool,
    single: bool,
    ctx: &'s mut DynamicContext<'c, N>,
    survivors: T,
}

impl<N: DomNavigator, T: Survivors<N>> AxisSink<N> for FilterSink<'_, '_, N, T> {
    type Output = T::Output;

    fn drain<I: XmlNodeIterator<Navigator = N>>(
        self,
        iter: &mut I,
    ) -> Result<T::Output, XPathError> {
        let FilterSink {
            arena,
            predicate,
            pick,
            stop,
            single,
            ctx,
            mut survivors,
        } = self;
        let saved = (
            ctx.context_item.take(),
            ctx.context_position,
            ctx.context_size,
        );
        let static_context = ctx.static_context;
        let plan = AttrLiteralPlan::of_predicate(arena, predicate, static_context);
        let mut previous = 0usize;
        // The last survivor of the run being filtered, for `[last()]`.
        let mut held: Option<N> = None;
        let drained = match pick {
            // Every survivor is kept.
            None => drain_axis(iter, |item, position| {
                debug_assert!(
                    position.is_some(),
                    "an axis iterator must report its per-input-node position"
                );
                let position = position.unwrap_or(previous + 1);
                previous = position;
                let XmlItemRef::Node(node) = item else {
                    unreachable!("an axis gives nodes")
                };
                Ok(
                    if test_in_place(arena, predicate, plan.as_ref(), node, position, ctx)? {
                        take_survivor(&mut survivors, node, stop)
                    } else {
                        ControlFlow::Continue(())
                    },
                )
            }),
            // The survivor of each run that `pick` selects. A run starts where
            // the position the axis reports does not go up (it counts the
            // candidates of each input node from 1).
            Some(pick) => {
                let mut run_survivors = 0usize;
                // With `stop`, the run's `[n]` is chosen: its other
                // candidates are not tested.
                let mut run_decided = false;
                drain_axis(iter, |item, position| {
                    debug_assert!(
                        position.is_some(),
                        "an axis iterator must report its per-input-node position"
                    );
                    let position = position.unwrap_or(previous + 1);
                    if position <= previous {
                        run_survivors = 0;
                        run_decided = false;
                        if let Some(last) = held.take() {
                            if take_survivor(&mut survivors, &last, stop).is_break() {
                                return Ok(ControlFlow::Break(()));
                            }
                        }
                    }
                    previous = position;
                    if run_decided {
                        return Ok(ControlFlow::Continue(()));
                    }
                    let XmlItemRef::Node(node) = item else {
                        unreachable!("an axis gives nodes")
                    };
                    if !test_in_place(arena, predicate, plan.as_ref(), node, position, ctx)? {
                        return Ok(ControlFlow::Continue(()));
                    }
                    run_survivors += 1;
                    Ok(match pick {
                        Positional::At(n) if run_survivors == n => {
                            run_decided = stop;
                            match take_survivor(&mut survivors, node, stop) {
                                ControlFlow::Continue(()) if stop && single => {
                                    ControlFlow::Break(())
                                }
                                flow => flow,
                            }
                        }
                        Positional::At(_) => ControlFlow::Continue(()),
                        Positional::Last => {
                            held = Some(node.clone());
                            ControlFlow::Continue(())
                        }
                    })
                })
            }
        };
        (ctx.context_item, ctx.context_position, ctx.context_size) = saved;
        if drained?.is_continue() {
            if let Some(last) = held {
                let _taken_or_stopped = survivors.take(&last);
            }
        }
        Ok(survivors.finish())
    }
}

/// Give `node` to `survivors`; with `stop`, `Break` when that one survivor
/// decides what they give.
fn take_survivor<N: DomNavigator, T: Survivors<N>>(
    survivors: &mut T,
    node: &N,
    stop: bool,
) -> ControlFlow<()> {
    let flow = survivors.take(node);
    if stop && T::DECIDED_BY_ONE {
        ControlFlow::Break(())
    } else {
        flow
    }
}

/// What a [`FilterSink`] does with the candidates that pass.
trait Survivors<N: DomNavigator> {
    type Output;
    /// One survivor decides the output: with the early-exit switch, the
    /// candidates after it are not tested ([`stops_early`]).
    const DECIDED_BY_ONE: bool = false;
    /// Take a survivor; `Break` when no later one can change the output.
    fn take(&mut self, node: &N) -> ControlFlow<()>;
    fn finish(self) -> Self::Output;
}

/// Every survivor, gathered as [`CollectSink`] gathers items.
struct KeepAll<N: DomNavigator> {
    first: Option<XmlItem<N>>,
    items: Vec<XmlItem<N>>,
}

impl<N: DomNavigator> Default for KeepAll<N> {
    fn default() -> Self {
        KeepAll {
            first: None,
            items: Vec::new(),
        }
    }
}

impl<N: DomNavigator> Survivors<N> for KeepAll<N> {
    type Output = Collected<N>;

    fn take(&mut self, node: &N) -> ControlFlow<()> {
        let item = XmlItem::Node(node.clone());
        if !self.items.is_empty() {
            self.items.push(item);
        } else if let Some(one) = self.first.take() {
            self.items.reserve(4);
            self.items.push(one);
            self.items.push(item);
        } else {
            self.first = Some(item);
        }
        ControlFlow::Continue(())
    }

    fn finish(self) -> Collected<N> {
        match self.first {
            Some(one) => Collected::One(one),
            None if self.items.is_empty() => Collected::None,
            None => Collected::Many(self.items),
        }
    }
}

/// Every survivor, as a path's value (not used: see [`PathEnd::SURVIVORS`]).
struct KeepValue<N: DomNavigator>(KeepAll<N>);

impl<N: DomNavigator> Survivors<N> for KeepValue<N> {
    type Output = XPathValue<N>;

    fn take(&mut self, node: &N) -> ControlFlow<()> {
        self.0.take(node)
    }

    fn finish(self) -> XPathValue<N> {
        match self.0.finish() {
            Collected::None => XPathValue::empty(),
            Collected::One(item) => XPathValue::Item(item),
            Collected::Many(items) => XPathValue::from_sequence(items),
        }
    }
}

/// How many survivors, none kept.
struct CountAll(usize);

impl<N: DomNavigator> Survivors<N> for CountAll {
    type Output = usize;

    fn take(&mut self, _: &N) -> ControlFlow<()> {
        self.0 += 1;
        ControlFlow::Continue(())
    }

    fn finish(self) -> usize {
        self.0
    }
}

/// Whether there is a survivor. Every candidate is still tested, unless the
/// early-exit switch lets the first survivor decide ([`stops_early`]): a later
/// one's predicate raises what it raises.
struct AnyOf(bool);

impl<N: DomNavigator> Survivors<N> for AnyOf {
    type Output = bool;
    const DECIDED_BY_ONE: bool = true;

    fn take(&mut self, _: &N) -> ControlFlow<()> {
        self.0 = true;
        ControlFlow::Continue(())
    }

    fn finish(self) -> bool {
        self.0
    }
}

impl<N: DomNavigator> Collected<N> {
    /// The items as a vector.
    fn into_vec(self) -> Vec<XmlItem<N>> {
        match self {
            Collected::None => Vec::new(),
            Collected::One(item) => vec![item],
            Collected::Many(items) => items,
        }
    }
}

/// Where a path's value goes (see [`eval_path`]): the sink the path's last
/// step drains into when it can, what the end makes of a value the path
/// finished another way, and what it keeps of the survivors of a last step
/// whose predicate is evaluated in place ([`filter_into_end`]).
trait PathEnd<N: DomNavigator>: AxisSink<N> {
    /// Whether a last step whose predicate is evaluated in place gives this
    /// end its survivors as the axis gives them; when not, it gives its
    /// items, collected as any step's. The value of a path does not: the
    /// frame of [`eval_path`] for it is on every path of nested evaluations
    /// through a predicate, and the branch that would give it survivors
    /// makes that frame larger.
    const SURVIVORS: bool;
    type Survivors: Survivors<N, Output = Self::Output>;
    fn of_value(value: XPathValue<N>) -> Self::Output;
    fn survivors(&self) -> Self::Survivors;
}

/// The path's value: the collector's items as the canonical `XPathValue`.
struct ValueSink;

impl<N: DomNavigator> AxisSink<N> for ValueSink {
    type Output = XPathValue<N>;

    fn drain<I: XmlNodeIterator<Navigator = N>>(
        self,
        iter: &mut I,
    ) -> Result<XPathValue<N>, XPathError> {
        Ok(match CollectSink.drain(iter)? {
            Collected::None => XPathValue::empty(),
            Collected::One(item) => XPathValue::Item(item),
            Collected::Many(items) => XPathValue::from_sequence(items),
        })
    }
}

impl<N: DomNavigator> PathEnd<N> for ValueSink {
    const SURVIVORS: bool = false;
    type Survivors = KeepValue<N>;

    fn of_value(value: XPathValue<N>) -> XPathValue<N> {
        value
    }

    fn survivors(&self) -> KeepValue<N> {
        KeepValue(KeepAll::default())
    }
}

/// How many items: `fn:count` of a path, none of them kept.
struct CountSink;

impl<N: DomNavigator> AxisSink<N> for CountSink {
    type Output = usize;

    fn drain<I: XmlNodeIterator<Navigator = N>>(self, iter: &mut I) -> Result<usize, XPathError> {
        let mut count = 0;
        let _to_the_end = drain_axis(iter, |_, _| {
            count += 1;
            Ok(ControlFlow::Continue(()))
        })?;
        Ok(count)
    }
}

impl<N: DomNavigator> PathEnd<N> for CountSink {
    const SURVIVORS: bool = true;
    type Survivors = CountAll;

    fn of_value(value: XPathValue<N>) -> usize {
        value.len()
    }

    fn survivors(&self) -> CountAll {
        CountAll(0)
    }
}

/// Whether there is an item: `fn:exists` or `fn:empty` of a path. The axis
/// stops at its first item.
///
/// Every step before the last has run in full, so whatever it could raise
/// has been raised. What is left is the last step's own axis with no
/// predicate, whose later moves cannot raise and call no host: its input is
/// nodes only (an atomic item was refused before the axis started), the
/// iterator over that input cannot fail, and a [`DomNavigator`] moves and
/// answers a node test without a `Result`. A later item can only be another
/// node, which neither function looks at.
struct FirstSink;

impl<N: DomNavigator> AxisSink<N> for FirstSink {
    type Output = bool;

    fn drain<I: XmlNodeIterator<Navigator = N>>(self, iter: &mut I) -> Result<bool, XPathError> {
        Ok(drain_axis(iter, |_, _| Ok(ControlFlow::Break(())))?.is_break())
    }
}

impl<N: DomNavigator> PathEnd<N> for FirstSink {
    const SURVIVORS: bool = true;
    type Survivors = AnyOf;

    fn of_value(value: XPathValue<N>) -> bool {
        !value.is_empty()
    }

    fn survivors(&self) -> AnyOf {
        AnyOf(false)
    }
}

/// Collect iterator results into a Vec.
fn collect_iterator<I: XmlNodeIterator>(
    iter: &mut I,
) -> Result<Vec<XmlItem<I::Navigator>>, XPathError> {
    let mut results = Vec::new();
    let _to_the_end = drain_axis(iter, |item, _| {
        results.push(owned(item));
        Ok(ControlFlow::Continue(()))
    })?;
    Ok(results)
}

// ============================================================================
// Filter Expression Evaluation
// ============================================================================

/// Evaluate a filter expression (`expr[predicate][predicate]...`).
fn eval_filter_expr<N: DomNavigator>(
    arena: &AstArena,
    id: AstNodeId,
    filter_expr: &FilterExprNode,
    ctx: &mut DynamicContext<'_, N>,
) -> Result<XPathValue<N>, XPathError> {
    // If no predicates, return base value directly
    if filter_expr.predicates.is_empty() {
        return eval_node(arena, filter_expr.base, ctx);
    }

    let computed;
    let shapes = match arena.kept_step(id) {
        Some(kept) => &kept.shapes,
        None => {
            computed = PredicateShapes::of(arena, &filter_expr.predicates);
            &computed
        }
    };

    // `$v[n]`, `$v[last()]`: the variable's value is read where it is bound,
    // and only the item the first predicate keeps is copied, not the whole
    // sequence.
    if let (Some(first), AstNode::VarRef(var_ref)) = (
        shapes.get(0),
        arena.get(unwrap_operand(arena, filter_expr.base)),
    ) {
        let picked = {
            let items = variable_value(ctx, var_ref)?.as_slice();
            first.index(items.len()).map(|i| items[i].clone())
        };
        let Some(item) = picked else {
            return Ok(XPathValue::empty());
        };
        if filter_expr.predicates.len() == 1 {
            return Ok(XPathValue::from_item(item));
        }
        let filtered = eval_predicates(arena, &filter_expr.predicates, shapes, 1, ctx, vec![item])?;
        return Ok(XPathValue::from_sequence(filtered));
    }

    // Evaluate the base expression, then apply predicates
    let items = eval_node(arena, filter_expr.base, ctx)?.into_vec();
    let filtered = eval_predicates(arena, &filter_expr.predicates, shapes, 0, ctx, items)?;
    Ok(XPathValue::from_sequence(filtered))
}

/// The value bound to the variable `var_ref` refers to.
///
/// # Errors
///
/// `Internal` when the reference was never bound to a slot, and XPDY0002 when
/// its slot holds no value (an external variable that was not set).
fn variable_value<'c, N: DomNavigator>(
    ctx: &'c DynamicContext<'_, N>,
    var_ref: &VarRefNode,
) -> Result<&'c XPathValue<N>, XPathError> {
    let slot = var_ref
        .slot
        .ok_or_else(|| XPathError::Internal("Variable reference not bound".to_string()))?;
    ctx.get_variable(slot).ok_or_else(|| XPathError::XPDY0002 {
        message: format!("Variable ${} is not set", var_ref.local_name),
    })
}

/// Evaluate predicates on a sequence of items.
///
/// Each predicate is evaluated in order. For each predicate:
/// - If the predicate evaluates to a number, select the item at that position
/// - Otherwise, use effective boolean value to filter
///
/// A predicate whose [`Positional`] shape is in `shapes` (read from
/// `predicates`) is not evaluated: the item at its position is taken. The
/// predicates before `from` are not applied: the caller already has.
fn eval_predicates<N: DomNavigator>(
    arena: &AstArena,
    predicates: &[AstNodeId],
    shapes: &PredicateShapes,
    from: usize,
    ctx: &mut DynamicContext<'_, N>,
    mut items: Vec<XmlItem<N>>,
) -> Result<Vec<XmlItem<N>>, XPathError> {
    for (index, &pred_id) in predicates.iter().enumerate().skip(from) {
        if items.is_empty() {
            break;
        }

        if let Some(shape) = shapes.get(index) {
            shape.keep(&mut items);
            continue;
        }

        let size = items.len();
        let mut filtered = Vec::new();

        for (idx, item) in items.into_iter().enumerate() {
            let position = idx + 1; // 1-based position

            // Save current context
            let saved_item = ctx.context_item.take();
            let saved_pos = ctx.context_position;
            let saved_size = ctx.context_size;

            // Set predicate context
            ctx.context_item = Some(item.clone());
            ctx.context_position = position;
            ctx.context_size = size;

            // Evaluate predicate; on an error, the context goes back to its
            // caller as it came.
            let pred_result = match eval_node(arena, pred_id, ctx) {
                Ok(value) => value,
                Err(error) => {
                    ctx.context_item = saved_item;
                    ctx.context_position = saved_pos;
                    ctx.context_size = saved_size;
                    return Err(error);
                }
            };

            // Restore context
            ctx.context_item = saved_item;
            ctx.context_position = saved_pos;
            ctx.context_size = saved_size;

            // Check if item should be included
            let is_10 = ebv_is_xpath10(ctx.static_context);
            let include = match &pred_result {
                XPathValue::Item(XmlItem::Atomic(value)) if value.type_code.is_numeric() => {
                    // XPath 1.0 §2.4 and 2.0: exact comparison, no rounding
                    let num = crate::xpath::atomize::to_number(value);
                    if num.is_nan() {
                        false
                    } else {
                        (position as f64) == num
                    }
                }
                _ => {
                    if is_10 {
                        effective_boolean_value_10(&pred_result)?
                    } else {
                        effective_boolean_value(&pred_result)?
                    }
                }
            };

            if include {
                filtered.push(item);
            }
        }

        items = filtered;
    }

    Ok(items)
}

/// Whether an item at `position` passes a predicate whose value is `value`
/// (XPath 2.0 §3.2.2): a number is compared with the position, any other value
/// gives its effective boolean value (the XPath 1.0 rules in that language),
/// as [`eval_predicates`] decides it.
fn predicate_holds<N: DomNavigator>(
    value: &XPathValue<N>,
    position: usize,
    context: &XPathContext<'_>,
) -> Result<bool, XPathError> {
    match value {
        XPathValue::Item(XmlItem::Atomic(atomic)) if atomic.type_code.is_numeric() => {
            // XPath 1.0 §2.4 and 2.0: exact comparison, no rounding
            let num = crate::xpath::atomize::to_number(atomic);
            Ok(!num.is_nan() && (position as f64) == num)
        }
        _ if ebv_is_xpath10(context) => effective_boolean_value_10(value),
        _ => effective_boolean_value(value),
    }
}

/// A predicate that selects by position alone, recognized in the tree so that
/// the predicate is not evaluated once per item.
///
/// XPath 2.0 §3.2.2: a predicate whose value is a number keeps the item whose
/// context position equals it. The shapes are the ones whose value is known
/// without a focus, or is the focus itself: an integer literal (`[3]`),
/// `fn:last()` (`[last()]`), and `fn:position()` compared with an integer
/// literal by `=` or `eq`, either side (`[position() = 3]`, `[3 eq
/// position()]`). None of them raises an error or a warning, and they give
/// the same answer in XPath 1.0 mode, where the literal is an `xs:integer` too
/// and the two focus functions return the same values as doubles. Anything
/// else — `[1.0]`, `[1e0]`, `[-1]` (a unary minus), `[1 + 0]` — is evaluated
/// for every item.
///
/// `fn:last()` and `fn:position()` are recognized by their built-in handles,
/// as [`crate::xpath::deps`] reads them: they are answered here, with their F&O
/// meaning, without a call to the context's function evaluator.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Positional {
    /// The item at this 1-based position, if the sequence has one. `0`
    /// selects nothing, and so does an all-digit literal too large for
    /// `usize`, which is read as `0`: no position equals it.
    At(usize),
    /// The last item.
    Last,
}

/// How many wrappers [`Positional::of`] looks through around one operand: a
/// parenthesized literal, `[(1)]`, is an `Expr` in a `PathExpr` in an `Expr`
/// in a `PathExpr`.
const POSITIONAL_WRAPPERS: usize = 4;

impl Positional {
    /// The shape of the predicate `pred`, or `None` for the general path.
    ///
    /// An id that names no node, which only a tree built by hand can hold,
    /// has no shape: the step then checks its input and builds its node test
    /// before anything reads the id, and raises their errors as it would with
    /// the shapes read after them.
    fn of(arena: &AstArena, pred: AstNodeId) -> Option<Self> {
        let operand = |id| arena.try_get(unwrap_operand(arena, id));
        let at = |literal: &AstNode| match literal {
            AstNode::Value(ValueNode::Integer(text)) => position_literal(text).map(Positional::At),
            _ => None,
        };
        match operand(pred)? {
            node @ AstNode::Value(_) => at(node),
            node if is_focus_call(node, FunctionId::Last) => Some(Positional::Last),
            AstNode::BinaryOp(op)
                if matches!(op.kind, BinaryOpKind::GeneralEq | BinaryOpKind::ValueEq) =>
            {
                let (left, right) = (operand(op.left)?, operand(op.right)?);
                if is_focus_call(left, FunctionId::Position) {
                    at(right)
                } else if is_focus_call(right, FunctionId::Position) {
                    at(left)
                } else {
                    None
                }
            }
            _ => None,
        }
    }

    /// The 0-based index of the item this shape selects from a sequence of
    /// `size` items, if there is one: the position, counted in the sequence
    /// as the predicate sees it, less one.
    fn index(self, size: usize) -> Option<usize> {
        match self {
            Positional::At(n) => n.checked_sub(1).filter(|&i| i < size),
            Positional::Last => size.checked_sub(1),
        }
    }

    /// Keep the one item of a non-empty `items` this shape selects, or none.
    fn keep<T>(self, items: &mut Vec<T>) {
        match self.index(items.len()) {
            Some(i) => {
                items.swap(0, i);
                items.truncate(1);
            }
            None => items.clear(),
        }
    }
}

/// The value of an integer literal as a position: its text read as `usize`
/// when it is all ASCII digits (`0` when it overflows), else `None`. The
/// parser gives only such text; a tree built through [`AstArena::add`] may
/// hold any other, which takes the general path.
fn position_literal(text: &str) -> Option<usize> {
    if text.is_empty() || !text.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    Some(text.parse::<usize>().unwrap_or(0))
}

/// Whether `node` is a call of `fn:last()` or `fn:position()` (`which`) bound
/// to the built-in function.
fn is_focus_call(node: &AstNode, which: FunctionId) -> bool {
    matches!(
        node,
        AstNode::FunctionCall(call)
            if call.args.is_empty()
                && call.function_handle == Some(FunctionHandle::from(which))
    )
}

/// Look through the wrappers that evaluate to their one operand: an `Expr` of
/// one item, and a relative `PathExpr` whose one step is a literal, a function
/// call, a variable reference or an `Expr` (a primary, which
/// [`eval_path_expr`] evaluates once with the outer focus). At most
/// [`POSITIONAL_WRAPPERS`] of them.
fn unwrap_operand(arena: &AstArena, mut id: AstNodeId) -> AstNodeId {
    for _ in 0..POSITIONAL_WRAPPERS {
        id = match arena.try_get(id) {
            Some(AstNode::Expr(expr)) if expr.items.len() == 1 => expr.items[0],
            Some(AstNode::PathExpr(path))
                if !path.is_absolute
                    && path.steps.len() == 1
                    && matches!(
                        arena.try_get(path.steps[0]),
                        Some(
                            AstNode::Value(_)
                                | AstNode::FunctionCall(_)
                                | AstNode::VarRef(_)
                                | AstNode::Expr(_)
                        )
                    ) =>
            {
                path.steps[0]
            }
            _ => return id,
        };
    }
    id
}

/// The [`Positional`] shapes of the predicates of one step or filter
/// expression, read once for an evaluation of it, not once per context node.
#[derive(Debug, Clone)]
struct PredicateShapes {
    /// The shapes of the first predicates.
    first: [Option<Positional>; PredicateShapes::INLINE],
    /// The shapes of the predicates after them; empty for most expressions.
    rest: Vec<Option<Positional>>,
}

impl PredicateShapes {
    /// How many shapes are kept without an allocation.
    const INLINE: usize = 4;

    fn of(arena: &AstArena, predicates: &[AstNodeId]) -> Self {
        let mut first = [None; Self::INLINE];
        for (shape, &pred) in first.iter_mut().zip(predicates) {
            *shape = Positional::of(arena, pred);
        }
        let rest = predicates
            .iter()
            .skip(Self::INLINE)
            .map(|&pred| Positional::of(arena, pred))
            .collect();
        PredicateShapes { first, rest }
    }

    /// The shape of predicate `index`, if it has one.
    fn get(&self, index: usize) -> Option<Positional> {
        match self.first.get(index) {
            Some(shape) => *shape,
            None => self.rest.get(index - Self::INLINE).copied().flatten(),
        }
    }
}

/// What an evaluation of a path step or a filter expression would compute
/// from the tree alone: kept by the arena once the whole expression is bound
/// ([`keep_steps`]).
#[derive(Debug, Clone)]
pub(crate) struct KeptStep {
    shapes: PredicateShapes,
    /// A path step's runtime node test, when binding resolved its name test.
    node_test: Option<NodeTest>,
    /// The step is `attribute::QName` with an exact expanded name and no
    /// predicate: from one node it selects that node's attributes of the name
    /// by walking them ([`ExactAttributeIterator`]).
    exact_attribute: bool,
    /// The step's first predicate can be evaluated on each candidate as the
    /// axis gives it ([`InPlace`]); `None` in a tree evaluated as written.
    in_place: Option<InPlace>,
}

/// What compiling proved of a path step's first predicate that lets it be
/// evaluated on each candidate while the axis stands on it, the candidate
/// kept only if it passes ([`FilterSink`]), instead of over the run of
/// candidates the axis gave each input node, collected first:
///
/// - it is not one of the [`Positional`] shapes, which select from the run;
/// - in its own focus it calls neither `fn:position()` nor `fn:last()`, nor a
///   function that is not a built-in (which can read every field of the
///   focus): the size of the run is not known while the axis runs, and its
///   position is (a number the predicate gives is compared with it);
/// - it holds no path step and no filter expression with predicates of their
///   own: the predicate is evaluated from inside the frames of the axis, and
///   so those frames are on a path of nested evaluations at most once.
///
/// Only a step with one predicate, or one followed by a predicate that selects
/// by position (`[n]`, `[last()]`), is evaluated in place: its survivors, or
/// the one of each run the second predicate selects, are what the step keeps,
/// and the predicate is evaluated on every candidate in the order it was over
/// the runs collected.
#[derive(Debug, Clone, Copy)]
pub(crate) struct InPlace {
    /// The predicate holds a function call. A host's function evaluator can
    /// intercept even a built-in and read the context size, which is not known
    /// in place: with one, the step's runs are collected as before.
    calls: bool,
    /// Compiled with the early-exit switch on, outside XPath 1.0
    /// compatibility mode, and evaluating the predicate on a candidate can do
    /// nothing but give a value or raise an error: it holds no arithmetic
    /// (which can warn) and calls no function but the built-ins of
    /// [`quiet_function`]. The candidates after the one that decides need
    /// not be tested ([`stops_early`]).
    stops: bool,
}

/// The [`InPlace`] facts of the first of `predicates`, or `None` when it
/// cannot be evaluated in place. The walk keeps an explicit stack; a tree that
/// reaches a node twice (only one built by hand can) gives `None`.
fn in_place_facts(arena: &AstArena, predicates: &[AstNodeId], early_exit: bool) -> Option<InPlace> {
    let &first = predicates.first()?;
    if Positional::of(arena, first).is_some() {
        return None;
    }
    let position = FunctionHandle::from(FunctionId::Position);
    let last = FunctionHandle::from(FunctionId::Last);
    let mut calls = false;
    let mut effects = false;
    let mut visits = 0;
    // Each node with whether it is evaluated in the predicate's own focus.
    let mut stack = vec![(first, true)];
    while let Some((id, own)) = stack.pop() {
        visits += 1;
        if visits > arena.len() {
            return None;
        }
        match arena.try_get(id)? {
            AstNode::Value(_) | AstNode::ContextItem(_) | AstNode::VarRef(_) => {}
            AstNode::Expr(expr) => stack.extend(expr.items.iter().map(|&item| (item, own))),
            AstNode::If(node) => stack.extend([
                (node.test, own),
                (node.then_branch, own),
                (node.else_branch, own),
            ]),
            AstNode::For(node) => {
                stack.extend(node.bindings.iter().map(|binding| (binding.in_expr, own)));
                stack.push((node.return_expr, own));
            }
            AstNode::Quantified(node) => {
                stack.extend(node.bindings.iter().map(|binding| (binding.in_expr, own)));
                stack.push((node.satisfies, own));
            }
            AstNode::FunctionCall(call) => {
                let handle = call.function_handle?;
                let focus = call.args.is_empty() && (handle == position || handle == last);
                if own && (!handle.is_builtin() || focus) {
                    return None;
                }
                calls = true;
                effects |= !quiet_function(handle);
                stack.extend(call.args.iter().map(|&arg| (arg, own)));
            }
            // §3.2: only the first step of a relative path is evaluated in
            // the focus the path is.
            AstNode::PathExpr(path) => stack.extend(
                path.steps
                    .iter()
                    .enumerate()
                    .map(|(index, &step)| (step, own && !path.is_absolute && index == 0)),
            ),
            AstNode::PathStep(step) if step.predicates.is_empty() => {}
            AstNode::FilterExpr(filter) if filter.predicates.is_empty() => {
                stack.push((filter.base, own));
            }
            AstNode::PathStep(_) | AstNode::FilterExpr(_) => return None,
            AstNode::Range(range) => stack.extend([(range.start, own), (range.end, own)]),
            AstNode::UnaryOp(op) => {
                effects = true;
                stack.push((op.operand, own));
            }
            AstNode::BinaryOp(op) => {
                effects |= matches!(
                    op.kind,
                    BinaryOpKind::Add
                        | BinaryOpKind::Sub
                        | BinaryOpKind::Mul
                        | BinaryOpKind::Div
                        | BinaryOpKind::IDiv
                        | BinaryOpKind::Mod
                );
                stack.extend([(op.left, own), (op.right, own)]);
            }
            AstNode::TypeExpr(expr) => stack.push((expr.operand, own)),
        }
    }
    Some(InPlace {
        calls,
        stops: early_exit && !effects,
    })
}

/// Whether the built-in `handle` can do nothing but give a value or raise an
/// error: it warns of nothing, takes no collation and calls no host.
fn quiet_function(handle: FunctionHandle) -> bool {
    [
        FunctionId::Not,
        FunctionId::True,
        FunctionId::False,
        FunctionId::Boolean,
        FunctionId::Exists,
        FunctionId::Empty,
        FunctionId::Count,
        FunctionId::String,
        FunctionId::Number,
        FunctionId::StringLength,
        FunctionId::NormalizeSpace,
        FunctionId::Name,
        FunctionId::LocalName,
        FunctionId::NamespaceUri,
        FunctionId::Data,
    ]
    .into_iter()
    .any(|id| handle == FunctionHandle::from(id))
}

/// Whether the in-place predicate of the step kept as `kept` may stop being
/// tested once the result is decided: compiling proved it can ([`InPlace`]'s
/// `stops`), and this evaluation has the early-exit switch on, the built-in
/// function evaluator, plain XPath 2.0 and the codepoint default collation.
fn stops_early<N: DomNavigator>(kept: &KeptStep, ctx: &DynamicContext<'_, N>) -> bool {
    let context = ctx.static_context;
    kept.in_place.is_some_and(|facts| facts.stops)
        && context.early_exit()
        && !ctx.has_custom_evaluator()
        && !context.xpath10_compatibility()
        && context.default_collation_uri().is_none()
}

/// Whether the path step `id` has exactly one predicate, which compiling found
/// can be evaluated in place ([`InPlace`]): a consumer can then take the
/// step's survivors as the axis gives them.
pub(crate) fn filters_in_place(arena: &AstArena, id: AstNodeId) -> bool {
    match (arena.try_get(id), arena.kept_step(id)) {
        (Some(AstNode::PathStep(step)), Some(kept)) => {
            kept.in_place.is_some() && filtered_in_place(kept, step)
        }
        _ => false,
    }
}

/// Whether the predicates of the step `step`, kept as `kept`, are what a
/// predicate evaluated in place can be followed by: nothing, or one that
/// selects by position (`[n]`, `[last()]`), which picks from the survivors
/// of each run as the axis gives them.
fn filtered_in_place(kept: &KeptStep, step: &PathStepNode) -> bool {
    match step.predicates.len() {
        1 => true,
        2 => kept.shapes.get(1).is_some(),
        _ => false,
    }
}

/// Whether the path's last step `step_id` evaluates its first predicate in
/// place in this evaluation ([`in_place_applies`]), its survivors (or the
/// ones a second predicate selects by position) then given to the path's
/// end. Never inlined: a test, out of the frame of
/// [`eval_path`], which nested evaluations pass through.
#[inline(never)]
fn last_step_in_place<N: DomNavigator>(
    arena: &AstArena,
    step_id: AstNodeId,
    step: &PathStepNode,
    ctx: &DynamicContext<'_, N>,
) -> bool {
    arena
        .kept_step(step_id)
        .is_some_and(|kept| in_place_applies(kept, step, ctx))
}

/// Whether the step `step`, kept as `kept`, evaluates its first predicate in
/// place in this evaluation: compiling proved it can, it is the only one or
/// is followed by one that selects by position ([`filtered_in_place`]), and
/// a predicate with a call meets no host's function evaluator.
fn in_place_applies<N: DomNavigator>(
    kept: &KeptStep,
    step: &PathStepNode,
    ctx: &DynamicContext<'_, N>,
) -> bool {
    filtered_in_place(kept, step)
        && kept
            .in_place
            .is_some_and(|facts| !facts.calls || !ctx.has_custom_evaluator())
}

/// Keep, for every path step and filter expression of `arena`, what an
/// evaluation would compute from the tree alone. Call once the whole
/// expression is bound: the arena drops it at its next change. With
/// `optimized`, also mark the steps an optimized tree evaluates in a form of
/// their own (an exact attribute); a tree evaluated as written gets none, so
/// it runs every step through the general axis.
pub(crate) fn keep_steps(arena: &mut AstArena, optimized: bool, early_exit: bool) {
    let mut kept = Vec::new();
    for id in 0..arena.len() as AstNodeId {
        let (predicates, node_test) = match arena.get(id) {
            AstNode::PathStep(step) => (
                &step.predicates,
                step.resolved_test.as_ref().map(|resolved| {
                    name_test_for_principal_kind(resolved.clone(), principal_node_kind(step.axis))
                }),
            ),
            AstNode::FilterExpr(filter) if !filter.predicates.is_empty() => {
                (&filter.predicates, None)
            }
            _ => continue,
        };
        if predicates.is_empty() && node_test.is_none() {
            continue;
        }
        let exact_attribute = optimized
            && predicates.is_empty()
            && matches!(arena.get(id), AstNode::PathStep(step) if step.axis == Axis::Attribute)
            && node_test.as_ref().and_then(exact_attribute_name).is_some();
        let shapes = PredicateShapes::of(arena, predicates);
        let in_place = if optimized && matches!(arena.get(id), AstNode::PathStep(_)) {
            in_place_facts(arena, predicates, early_exit)
        } else {
            None
        };
        kept.push((
            id,
            KeptStep {
                shapes,
                node_test,
                exact_attribute,
                in_place,
            },
        ));
    }
    arena.set_kept_steps(kept);
}

use std::ops::ControlFlow;

// ============================================================================
// For Expression Evaluation
// ============================================================================

/// Evaluate a for expression (`for $x in X, $y in Y return expr`).
///
/// Semantics per XPath 2.0 spec:
/// - Evaluate each binding's `in_expr` to produce a sequence
/// - Iterate through all combinations (Cartesian product for multiple bindings)
/// - For each combination, bind variables and evaluate `return_expr`
/// - Concatenate all results into a single sequence
fn eval_for_expression<N: DomNavigator>(
    arena: &AstArena,
    for_node: &ForNode,
    ctx: &mut DynamicContext<'_, N>,
) -> Result<XPathValue<N>, XPathError> {
    // Collect results from iterating over Cartesian product
    let mut results: Vec<XmlItem<N>> = Vec::new();

    // For the for expression, we use XPathError as the break type since we only
    // break on errors (never short-circuit for other reasons)
    match eval_for_bindings(
        arena,
        &for_node.bindings,
        0,
        for_node.return_expr,
        ctx,
        &mut |result| match result {
            Ok(value) => {
                results.extend(value.into_vec());
                ControlFlow::Continue(())
            }
            Err(e) => ControlFlow::Break(e),
        },
    ) {
        ControlFlow::Continue(()) => {}
        ControlFlow::Break(e) => return Err(e),
    }

    Ok(XPathValue::from_sequence(results))
}

/// Recursively iterate over Cartesian product of bindings with lazy evaluation.
///
/// This helper handles the recursive iteration for for/quantified expressions.
/// For each binding, it evaluates the `in_expr` (allowing dependent bindings),
/// iterates over its sequence, and recursively processes remaining bindings.
/// When all bindings are processed, it evaluates the body.
///
/// IMPORTANT: Each binding's `in_expr` is evaluated lazily, AFTER all previous
/// binding variables have been bound. This allows dependent bindings like:
/// `for $x in 1 to 3, $y in $x+1 return $y`
///
/// The function is generic over the break type `B`, allowing callers to use
/// different types for different control flow needs:
/// - For expressions use `B = XPathError` (only break on errors)
/// - Quantified expressions use `B = QuantifiedExit` (break on short-circuit or error)
fn eval_for_bindings<N: DomNavigator, B>(
    arena: &AstArena,
    bindings: &[ForBinding],
    binding_index: usize,
    body_id: AstNodeId,
    ctx: &mut DynamicContext<'_, N>,
    collector: &mut impl FnMut(Result<XPathValue<N>, XPathError>) -> ControlFlow<B>,
) -> ControlFlow<B> {
    if binding_index >= bindings.len() {
        // All bindings processed, evaluate the body
        let result = eval_node(arena, body_id, ctx);
        return collector(result);
    }

    let binding = &bindings[binding_index];
    let slot = match binding.slot {
        Some(s) => s,
        None => {
            return collector(Err(XPathError::Internal(
                "For binding slot not assigned".to_string(),
            )))
        }
    };

    // LAZY EVALUATION: Evaluate in_expr NOW (previous variables are already bound)
    let seq_value = match eval_node(arena, binding.in_expr, ctx) {
        Ok(v) => v,
        Err(e) => return collector(Err(e)),
    };
    let items = seq_value.into_vec();

    // If binding sequence is empty, we simply don't iterate (produces empty result)
    if items.is_empty() {
        return ControlFlow::Continue(());
    }

    // Iterate over each item in the current binding's sequence
    for item in items {
        // Set the variable for this binding
        ctx.set_variable(slot, XPathValue::from_item(item));

        // Recursively process remaining bindings
        if let cf @ ControlFlow::Break(_) =
            eval_for_bindings(arena, bindings, binding_index + 1, body_id, ctx, collector)
        {
            return cf;
        }
    }

    ControlFlow::Continue(())
}

// ============================================================================
// Quantified Expression Evaluation
// ============================================================================

/// Exit type for quantified expression short-circuit evaluation.
///
/// This enum cleanly distinguishes between a legitimate short-circuit exit
/// (when the quantified expression's answer is determined) and an actual error.
enum QuantifiedExit {
    /// Short-circuit: the quantified expression's answer is determined.
    ShortCircuit,
    /// A real error occurred during evaluation.
    Error(XPathError),
}

/// Evaluate a quantified expression (`some/every $x in X satisfies expr`).
///
/// Semantics per XPath 2.0 spec:
/// - `some`: Returns true if at least one combination satisfies the expression
/// - `every`: Returns true if all combinations satisfy (including empty - vacuous truth)
/// - Short-circuit evaluation when result is determined
///
/// NOTE: Bindings are evaluated lazily, allowing dependent bindings like:
/// `some $x in (1,2), $y in ($x*2) satisfies $y > 3`
fn eval_quantified_expression<N: DomNavigator>(
    arena: &AstArena,
    quant_node: &QuantifiedNode,
    ctx: &mut DynamicContext<'_, N>,
) -> Result<XPathValue<N>, XPathError> {
    // Track whether we had any iterations (for vacuous truth handling)
    let mut had_any_iteration = false;
    let mut found_some = false;
    let mut all_satisfied = true;

    // Use QuantifiedExit as the break type to cleanly distinguish between
    // short-circuit (answer found) and real errors
    match eval_for_bindings(
        arena,
        &quant_node.bindings,
        0,
        quant_node.satisfies,
        ctx,
        &mut |result| {
            had_any_iteration = true;
            match result {
                Ok(value) => match effective_boolean_value(&value) {
                    Ok(satisfied) => {
                        match quant_node.kind {
                            QuantifierKind::Some => {
                                if satisfied {
                                    found_some = true;
                                    return ControlFlow::Break(QuantifiedExit::ShortCircuit);
                                }
                            }
                            QuantifierKind::Every => {
                                if !satisfied {
                                    all_satisfied = false;
                                    return ControlFlow::Break(QuantifiedExit::ShortCircuit);
                                }
                            }
                        }
                        ControlFlow::Continue(())
                    }
                    Err(e) => ControlFlow::Break(QuantifiedExit::Error(e)),
                },
                Err(e) => ControlFlow::Break(QuantifiedExit::Error(e)),
            }
        },
    ) {
        ControlFlow::Continue(()) => {} // Completed all iterations
        ControlFlow::Break(QuantifiedExit::ShortCircuit) => {} // Found answer early
        ControlFlow::Break(QuantifiedExit::Error(e)) => return Err(e),
    }

    // Handle vacuous truth: if no iterations occurred (empty binding),
    // "every" is vacuously true, "some" is false
    if !had_any_iteration {
        return match quant_node.kind {
            QuantifierKind::Some => Ok(XPathValue::boolean(false)),
            QuantifierKind::Every => Ok(XPathValue::boolean(true)),
        };
    }

    match quant_node.kind {
        QuantifierKind::Some => Ok(XPathValue::boolean(found_some)),
        QuantifierKind::Every => Ok(XPathValue::boolean(all_satisfied)),
    }
}

/// Evaluate a ValueNode to an XPathValue.
fn eval_value<N: DomNavigator>(
    value: &ValueNode,
    mode: XPathMode,
) -> Result<XPathValue<N>, XPathError> {
    match value {
        ValueNode::Empty => Ok(XPathValue::empty()),

        ValueNode::String(s) => Ok(XPathValue::string(s.clone())),

        ValueNode::Boolean(b) => Ok(XPathValue::boolean(*b)),

        ValueNode::Integer(s) => {
            // Parse integer string to BigInt
            let i: num_bigint::BigInt = s.parse().map_err(|_| XPathError::FORG0001 {
                value: s.clone(),
                target_type: "xs:integer".to_string(),
            })?;
            Ok(XPathValue::integer(i))
        }

        ValueNode::Decimal(s) => decimal_literal(s, mode).map(|value| literal_value(&value)),

        ValueNode::Double(s) => Ok(literal_value(&double_literal(s))),

        ValueNode::Typed(xml_value) => Ok(XPathValue::from_atomic(xml_value.clone())),
    }
}

/// The value of the decimal literal `s` in `mode`.
pub(crate) fn decimal_literal(s: &str, mode: XPathMode) -> Result<NumericLiteral, XPathError> {
    if mode == XPathMode::XPath10 {
        // XPath 1.0: all numbers are doubles
        Ok(NumericLiteral::Double(s.parse().unwrap_or(f64::NAN)))
    } else {
        // XPath 2.0 §3.1.1: the value of a decimal literal is the
        // literal cast to xs:decimal — never a rounded neighbour.
        crate::xpath::cast::decimal_from_lexical(s).map(NumericLiteral::Decimal)
    }
}

/// The value of the double literal `s`.
pub(crate) fn double_literal(s: &str) -> NumericLiteral {
    NumericLiteral::Double(s.parse().unwrap_or(f64::NAN))
}

/// A numeric literal's value as an XPath value.
#[inline]
fn literal_value<N: DomNavigator>(literal: &NumericLiteral) -> XPathValue<N> {
    match literal {
        NumericLiteral::Integer(i) => XPathValue::integer(i.clone()),
        NumericLiteral::Decimal(d) => XPathValue::decimal(*d),
        NumericLiteral::Double(d) => XPathValue::double(*d),
    }
}

/// Extract a single node from an XPathValue for node comparison operators.
/// Returns Ok(None) for empty sequence, Ok(Some(node)) for single node,
/// or Err for type errors (non-node or multiple items).
fn extract_single_node<N: DomNavigator>(value: XPathValue<N>) -> Result<Option<N>, XPathError> {
    match value {
        XPathValue::Empty => Ok(None),
        XPathValue::Item(XmlItem::Node(node)) => Ok(Some(node)),
        XPathValue::Item(XmlItem::Atomic(_)) => Err(XPathError::XPTY0004 {
            expected: "node()".to_string(),
            found: "atomic value".to_string(),
        }),
        XPathValue::Sequence(items) => {
            if items.len() == 1 {
                match items.into_iter().next().unwrap() {
                    XmlItem::Node(node) => Ok(Some(node)),
                    XmlItem::Atomic(_) => Err(XPathError::XPTY0004 {
                        expected: "node()".to_string(),
                        found: "atomic value".to_string(),
                    }),
                }
            } else if items.is_empty() {
                Ok(None)
            } else {
                // XPath 2.0 §3.5.3: "Each operand must be either a single node
                // or an empty sequence; otherwise a type error is raised
                // [err:XPTY0004]."
                Err(crate::xpath::functions::too_many_items("node()?"))
            }
        }
    }
}

/// Check if an XPathValue is a single boolean value (XPath 1.0 §3.4 helper).
fn is_boolean_value<N: DomNavigator>(val: &XPathValue<N>) -> bool {
    matches!(
        val.as_slice(),
        [XmlItem::Atomic(v)] if v.type_code == crate::types::XmlTypeCode::Boolean
    )
}

/// Whether the effective boolean value is XPath 1.0's — only in the XPath 1.0
/// *language* mode, [`XPathMode::XPath10`], whose grammar cannot build a
/// sequence of two or more atomic values, so its `boolean()` and XPath 2.0's
/// agree on everything it can express.
///
/// XPath 1.0 *compatibility mode* in an XPath 2.0 expression does not change
/// the effective boolean value: XPath 2.0 §2.4.3 defines it as "the result of
/// applying the fn:boolean function to the value", with no compatibility-mode
/// exception — "In all other cases, fn:boolean raises a type error
/// \[err:FORG0006\]" — and lists "General comparisons, in XPath 1.0
/// compatibility mode" among the places that use that same value. What the mode
/// does change is the function conversion rules (§3.1.5), arithmetic (§3.4),
/// general comparisons (§3.5.2) and the evaluation order of `and`/`or` (§3.6).
#[inline]
fn ebv_is_xpath10(context: &XPathContext<'_>) -> bool {
    context.mode() == XPathMode::XPath10
}

/// Check if an XPathValue contains nodes or is empty (i.e., is a node-set in XPath 1.0 terms).
///
/// In XPath 1.0, the empty result of a path expression is an empty node-set,
/// so `XPathValue::Empty` is treated as a node-set (boolean false).
fn has_nodes_or_empty<N: DomNavigator>(val: &XPathValue<N>) -> bool {
    match val {
        XPathValue::Empty => true,
        XPathValue::Item(XmlItem::Node(_)) => true,
        XPathValue::Sequence(items) => items.iter().any(|i| matches!(i, XmlItem::Node(_))),
        _ => false,
    }
}

#[cfg(test)]
#[path = "eval_tests.rs"]
mod eval_tests;
