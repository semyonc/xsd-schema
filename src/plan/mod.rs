//! Validation tables: modules generated at build time and plans built at
//! start-up, what they answer, and the interpreter they run on (feature
//! `plan`).
//!
//! A usual business application works with a fixed set of schemas that is
//! known when the project is created. The invoices, orders, tax messages or
//! bank files it accepts are defined by schemas that are part of the
//! project; they change with a release of the application, not while it
//! runs. Such schemas can be compiled when the project is built: a build
//! script (`codegen::Configuration`, feature `codegen` of the build
//! dependency) compiles them and writes a validation module, which the crate
//! declares with [`include_validator!`](crate::include_validator). The
//! schema is checked when the project is built, its tables ship inside the
//! binary, there is no schema file to deploy and no schema to compile at
//! start-up, and a valid document is answered without a
//! [`SchemaSet`](crate::SchemaSet).
//!
//! A program that reads its schema when it starts, not when it is built, can
//! build the same tables then, from the set it compiled: `Plan` (feature
//! `plan-build`, [below](#a-plan-built-at-start-up)). A program that meets
//! a new schema every few documents (an editor, a validation service for any
//! schema) compiles it with [`SchemaSetBuilder`](crate::SchemaSetBuilder)
//! and validates with [`SchemaValidator`](crate::validation::SchemaValidator),
//! the dynamic validator, which stays the complete one: tables pay for their
//! building only over many documents of one schema. A generated module, and
//! a program with a `Plan`, use that same validator for every document the
//! tables do not decide.
//!
//! # A generated module
//!
//! `include_validator!(pub invoice)` declares a module with three functions:
//!
//! | Function | What it does |
//! | --- | --- |
//! | `invoice::check(&[u8], &mut Scratch) -> Verdict` | The tables alone. [`Verdict::Valid`]: the dynamic validator accepts the document. [`Verdict::Unknown`]: ask it; this does not mean the document is invalid. Touches no `SchemaSet` |
//! | `invoice::validate(&[u8]) -> Result<(), ValidateError>` | `check`, then, for a document it does not answer `Valid`, the dynamic validator: `Ok` exactly when it accepts the document, otherwise its errors ([`ValidateError`]). The verdict is validity as the module's XSD version defines it: the validator's default flags, and for XSD 1.1 also the evaluation of assertions; other flags: a validator built over `with_schema_set` |
//! | `invoice::with_schema_set(\|set\| …) -> Result<R, SchemaUnavailable>` | This thread's [`SchemaSet`](crate::SchemaSet), the one `validate` falls back to, for typed values, other validation flags or other parse limits |
//!
//! A [`Scratch`] holds the buffers of `check` between calls: one per thread
//! or task; any module's or plan's calls may share it. A module's tables are
//! plain `static` data, read by every thread at once (the module asserts
//! that they are `Sync`).
//!
//! # A plan built at start-up
//!
//! With the feature `plan-build`, `Plan::build(&set)` (every global element)
//! or `Plan::build_for_roots(&set, &[(namespace, local)])` builds the tables
//! in the running program, from a [`SchemaSet`](crate::SchemaSet) it has
//! compiled, and returns them with a `PlanReport` (what they leave to the
//! dynamic validator). `plan.check(&[u8], &mut Scratch) -> Verdict` answers
//! as a module's `check` does. A plan has no `validate`: the program has the
//! set, and on [`Verdict::Unknown`] runs its own
//! [`SchemaValidator`](crate::validation::SchemaValidator) over it. The plan
//! does not borrow the set (a plan is `Send` and `Sync`; a `SchemaSet` is
//! `Send` but not `Sync`), so nothing stops a program from pairing it with
//! another set: its `Valid` holds for the set it was built from. A plan for
//! an XSD 1.1 set needs the `xsd11` feature, as a generated module does;
//! without it, building one is an error (`PlanError::NeedsXsd11`).
//!
//! # What `Valid` means
//!
//! `check`, a module's or a `Plan`'s, answers [`Verdict::Valid`] only for a
//! document that the dynamic validator of the program's own build accepts:
//! `drive_quick_xml_bytes` over the same bytes, against the set compiled
//! from the schema documents the module embeds (for a `Plan`, the set it was
//! built from), with the flags of a module's `validate`
//! ([`ValidationFlags::default`], and for XSD 1.1 also `PROCESS_ASSERTIONS`)
//! and the default [`ParseLimits`](crate::xml::ParseLimits) (which bound
//! nothing), returns `Ok`, reports no error, and finds the root valid,
//! provided this build compiles the module's schema (a `Plan`'s set is
//! compiled by this build). A build with `xsd11` does (the generator is
//! that build, and it compiled the same documents the same way before it
//! wrote the module); a build without it compiles them with its own regular
//! expression engine, and when that refuses one (a pattern beyond its size
//! limit), `validate` and `with_schema_set` say so ([`SchemaUnavailable`])
//! and `Valid` stands for the generator's build only. Everything else answers
//! [`Verdict::Unknown`], with an [`UnknownReason`] that says where the tables
//! stopped (a construct they do not cover, a value they do not accept, the
//! structure), not why a document would be invalid. So:
//!
//! - `Unknown` is not "invalid": every error message comes from the dynamic
//!   validator, through a module's `validate` or the program's own run of it;
//! - `check` reports no warnings;
//! - a caller that validates with other flags (`STRICT_MODE`,
//!   `ALLOW_XML_ATTRIBUTES`) or other parse limits does not take `check`'s
//!   `Valid` as its verdict.
//!
//! [`ValidationFlags::default`]: crate::validation::ValidationFlags
//!
//! # The fallback
//!
//! The set behind `validate` and `with_schema_set` is compiled from the
//! embedded documents, through a loader that reads them and nothing else, on
//! its first use in each thread (`SchemaSet` is not `Sync`), and kept for
//! the thread's life. A thread whose documents `check` answers never compiles
//! one; in a program built without the `xsd11` feature, the first `Ok` of
//! the process waits for one thread to compile the set once, so that `Ok`
//! always means that this build's validator accepts the document (the build
//! script compiled the schema as the `xsd11` build does). When the embedded
//! schema does not compile in this build, both functions say so
//! ([`SchemaUnavailable`]) on every call; `check` is not affected. Neither is
//! for the destructor of a thread-local value: the module's state and the
//! dynamic validator's own thread-locals may be gone by then, and a panic in
//! such a destructor aborts the process.
//!
//! The guide *Generated Validation* (`doc/GENERATED_VALIDATION.md` in the
//! repository) has the set-up, the costs and examples.

#![forbid(unsafe_code)]

// The version lock a generated module checks at compile time.
#[doc(hidden)]
pub mod abi;
// What a generated module calls, the harness's owned form of it, and the
// error types (re-exported below).
#[doc(hidden)]
pub mod fallback;
mod interp;
// The tables: their layout follows the crate version.
#[doc(hidden)]
pub mod model;
mod unions;
mod values;

#[cfg(feature = "plan-build")]
#[doc(hidden)]
pub mod alphabet;
#[cfg(feature = "plan-build")]
#[doc(hidden)]
pub mod builder;
#[cfg(feature = "plan-build")]
#[doc(hidden)]
pub mod delegate;
// The tables as Rust source, for the generator and the harness.
#[cfg(feature = "plan-build")]
#[doc(hidden)]
pub mod emit;
// A plan built in a running program: `Plan`, re-exported below.
#[cfg(feature = "plan-build")]
mod load;
#[cfg(feature = "plan-build")]
#[doc(hidden)]
pub mod pattern;

#[cfg(all(test, feature = "plan-build", feature = "xsd11"))]
mod t8;
#[cfg(all(test, feature = "plan-build"))]
mod tests;

pub use interp::{Scratch, UnknownReason, Verdict};
#[cfg(feature = "plan-build")]
pub use load::{Plan, PlanError, PlanReport};
// The harness's value tiers and pattern checks.
#[doc(hidden)]
pub use interp::{check_with, in_alphabet, table_accepts, Shipped, Stop, ValueTier};

// The raw tables and the functions over them: support for the generator, for
// generated modules, for `Plan` and for this crate's tests, and may change. A
// program builds and runs a plan through `Plan`, and limits a generated
// module to chosen roots with `codegen::Configuration::root`.
#[cfg(feature = "plan-build")]
#[doc(hidden)]
pub use builder::{build, build_roots, BuildReport};
#[doc(hidden)]
pub use interp::check;
#[doc(hidden)]
pub use model::{PlanData, PlanRef};

// The harness's delegating value tier.
#[cfg(feature = "plan-build")]
#[doc(hidden)]
pub use delegate::{dynamic_valid, Delegating};

pub use fallback::{Invalid, SchemaUnavailable, ValidateError};
