//! The validation plan: static tables and pattern DFAs, run by a small
//! interpreter, that answer "definitely valid" or "don't know" for a document
//! without touching a `SchemaSet`.
//!
//! [`check`] answers [`Verdict::Valid`] only when the dynamic validator
//! (`drive_quick_xml` over the same bytes, with `ValidationFlags::default()`
//! and default parse limits, against the set the plan was built from)
//! returns `Ok`, reports no error and finds the root valid. Everything else
//! answers [`Verdict::Unknown`], which means "ask the dynamic validator", not
//! "invalid".
//!
//! Not a public API yet: hidden, and subject to change.

#![forbid(unsafe_code)]

pub mod abi;
pub mod fallback;
mod interp;
pub mod model;
mod values;

#[cfg(feature = "plan-build")]
pub mod alphabet;
#[cfg(feature = "plan-build")]
pub mod builder;
#[cfg(feature = "plan-build")]
pub mod delegate;
#[cfg(feature = "plan-build")]
pub mod emit;
#[cfg(feature = "plan-build")]
pub mod pattern;

#[cfg(all(test, feature = "plan-build", feature = "xsd11"))]
mod t8;
#[cfg(all(test, feature = "plan-build"))]
mod tests;

pub use interp::{
    check, check_with, in_alphabet, table_accepts, Scratch, Shipped, UnknownReason, ValueTier,
    Verdict,
};
pub use model::{PlanData, PlanRef};

pub use fallback::{Invalid, SchemaUnavailable, ValidateError};

#[cfg(feature = "plan-build")]
pub use builder::{build, build_roots, BuildReport};
#[cfg(feature = "plan-build")]
pub use delegate::{dynamic_valid, Delegating};
