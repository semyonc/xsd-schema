//! The plan's union check (Datatypes §2.4.1.3): some member type takes the
//! value, and the union's own patterns match it.
//!
//! Apart from the atomic checks in `values`: the values of most documents
//! are atomic, and the module the compiler builds them in keeps its shape.

use super::interp::UnknownReason;
use super::model::*;
use super::values::{check_list, check_value};

/// The union check `c` on `value` (`clean`: known to have no byte up to
/// #x20): some member check takes it, each normalizing it in `buf` as its
/// own white space says, and the collapsed value matches the union's
/// patterns. A member that is a list (taken only with `lists`) collapses
/// the value in `buf` too. A member the plan does not check decides
/// nothing: without one that takes the value, the answer is `Value`.
pub(crate) fn check_union(
    plan: &PlanRef<'_>,
    c: &CheckPlan,
    value: &str,
    clean: bool,
    lists: bool,
    buf: &mut String,
) -> Result<(), UnknownReason> {
    if c.pat_start != c.pat_end {
        let whole = CheckPlan {
            kind: CheckKind::Value,
            min_len: 0,
            max_len: NONE,
            ..*c
        };
        check_value(plan, &whole, value, clean, buf)?;
    }
    let members = plan
        .members
        .get(c.min_len as usize..c.max_len as usize)
        .ok_or(UnknownReason::Construct)?;
    for &m in members {
        let mc = plan
            .checks
            .get(m as usize)
            .ok_or(UnknownReason::Construct)?;
        let taken = match mc.kind {
            CheckKind::Any => true,
            CheckKind::Value => check_value(plan, mc, value, clean, buf).is_ok(),
            CheckKind::List => lists && check_list(plan, mc, value, buf).is_ok(),
            _ => false,
        };
        if taken {
            return Ok(());
        }
    }
    Err(UnknownReason::Value)
}
