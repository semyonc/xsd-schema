//! Validates order documents with validation tables generated at build time.
//!
//! ```text
//! cargo run                      # the two sample orders
//! cargo run -- path/to/order.xml # your own documents
//! ```
//!
//! The schema is `schemas/order.xsd`. The build script (`build.rs`) compiled
//! it and wrote the module `order`; no schema file is read while this program
//! runs.

use std::process::ExitCode;

use xsd_schema::plan::{Scratch, ValidateError, Verdict};

// The module the build script wrote: `order::check`, `order::validate` and
// `order::with_schema_set`.
xsd_schema::include_validator!(order);

fn main() -> ExitCode {
    let mut paths: Vec<String> = std::env::args().skip(1).collect();
    if paths.is_empty() {
        let here = env!("CARGO_MANIFEST_DIR");
        paths = vec![
            format!("{here}/orders/valid.xml"),
            format!("{here}/orders/invalid.xml"),
        ];
    }

    // Buffers for `check`, reused from one document to the next.
    let mut scratch = Scratch::new();
    let mut all_valid = true;

    for path in &paths {
        let document = match std::fs::read(path) {
            Ok(bytes) => bytes,
            Err(e) => {
                println!("{path}: cannot read: {e}");
                all_valid = false;
                continue;
            }
        };

        // The fast path: the generated tables alone. `Valid` is final;
        // `Unknown` means "ask the dynamic validator", not "invalid".
        match order::check(&document, &mut scratch) {
            Verdict::Valid => {
                println!("{path}: valid (answered by the generated tables)");
                continue;
            }
            Verdict::Unknown(reason) => {
                println!("{path}: the tables do not answer ({reason:?})");
            }
        }

        // The dynamic validator, over the schema documents embedded in this
        // binary: the same verdict as without generated tables, with the
        // errors. (A program that does not need to know which path answered
        // calls `order::validate` alone: it runs `check` first itself.)
        match order::validate(&document) {
            Ok(()) => println!("{path}: valid (answered by the dynamic validator)"),
            Err(ValidateError::Invalid(report)) => {
                all_valid = false;
                println!("{path}: invalid, {} error(s):", report.errors().len());
                for error in report.errors() {
                    println!("  {error}");
                }
            }
            Err(other) => {
                all_valid = false;
                println!("{path}: not validated: {other}");
            }
        }
    }

    if all_valid {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}
