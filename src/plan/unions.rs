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
/// own white space says, and the value matches the union's patterns as the
/// member the runtime validates it with normalizes it (Datatypes §4.3.6:
/// "the normalization behavior of ·union· types is controlled by the value
/// of whiteSpace on that one of the ·basic members· against which the
/// ·union· is successfully validated"). A member that is a list (taken only
/// with `lists`) collapses the value in `buf` too. A member the plan does
/// not check decides nothing: without one that takes the value, the answer
/// is `Value`.
///
/// The runtime's member is the first that takes the value: the first one
/// the plan takes, or one before it that the plan does not know to refuse
/// (a member check answers `Ok` only where the runtime's member accepts, not
/// `Err` only where it refuses). So with patterns, every member up to the one
/// the plan takes must have a known white space, and the patterns must
/// match the value normalized with each of them.
pub(crate) fn check_union(
    plan: &PlanRef<'_>,
    c: &CheckPlan,
    value: &str,
    clean: bool,
    lists: bool,
    buf: &mut String,
) -> Result<(), UnknownReason> {
    let members = plan
        .members
        .get(c.min_len as usize..c.max_len as usize)
        .ok_or(UnknownReason::Construct)?;
    // The white spaces of the members up to the one taken, as bits
    // (`ws_bit`); `ALL` once a member's is not known.
    const ALL: u8 = 0x80;
    let mut spaces = 0u8;
    let mut taken = false;
    for &m in members {
        let mc = plan
            .checks
            .get(m as usize)
            .ok_or(UnknownReason::Construct)?;
        let (takes, ws) = match mc.kind {
            CheckKind::Any => (true, Some(mc.ws)),
            CheckKind::Value => (
                check_value(plan, mc, value, clean, buf).is_ok(),
                Some(mc.ws),
            ),
            CheckKind::List => (
                lists && check_list(plan, mc, value, buf).is_ok(),
                Some(Ws::Collapse),
            ),
            _ => (false, None),
        };
        spaces |= ws.map_or(ALL, ws_bit);
        if takes {
            taken = true;
            break;
        }
    }
    if !taken {
        return Err(UnknownReason::Value);
    }
    if c.pat_start != c.pat_end {
        if spaces & ALL != 0 {
            return Err(UnknownReason::Value);
        }
        for ws in [Ws::Preserve, Ws::Replace, Ws::Collapse] {
            if spaces & ws_bit(ws) == 0 {
                continue;
            }
            let whole = CheckPlan {
                kind: CheckKind::Value,
                min_len: 0,
                max_len: NONE,
                ws,
                ..*c
            };
            check_value(plan, &whole, value, clean, buf)?;
        }
    }
    Ok(())
}

/// One bit per white space, for [`check_union`].
fn ws_bit(ws: Ws) -> u8 {
    match ws {
        Ws::Preserve => 1,
        Ws::Replace => 2,
        Ws::Collapse => 4,
    }
}
