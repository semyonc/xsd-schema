//! The examples of the guide `doc/GENERATED_VALIDATION.md` that use the
//! `order` and `wide` modules, compiled and run here. `tests/guide_examples.rs`
//! of xsd-schema checks that each block the guide marks for this file, and
//! each output the guide shows for it, is in this file as the guide writes it.

use xsd_schema_codegen_fixture::{order, wide};

use xsd_schema::plan::{Scratch, UnknownReason, ValidateError, Verdict};

/// Validates an order and prints what the dynamic validator found.
pub fn validate_and_print(document: &[u8]) -> bool {
    match order::validate(document) {
        Ok(()) => true,
        Err(ValidateError::Invalid(report)) => {
            for error in report.errors() {
                println!("{error}");
            }
            false
        }
        Err(ValidateError::Drive(e)) => {
            println!("not validated: {e}");
            false
        }
        Err(e) => {
            println!("{e}");
            false
        }
    }
}

use std::cell::RefCell;
use std::collections::HashMap;

thread_local! {
    static SCRATCH: RefCell<Scratch> = RefCell::new(Scratch::new());
}

/// Accepts a document from the tables when they can, and otherwise asks the
/// dynamic validator; `fallbacks` counts why the tables could not.
pub fn accept(
    document: &[u8],
    fallbacks: &mut HashMap<UnknownReason, usize>,
) -> Result<(), ValidateError> {
    let verdict = SCRATCH.with(|s| order::check(document, &mut s.borrow_mut()));
    match verdict {
        Verdict::Valid => Ok(()),
        Verdict::Unknown(reason) => {
            *fallbacks.entry(reason).or_default() += 1;
            order::validate(document)
        }
    }
}

use std::sync::atomic::{AtomicUsize, Ordering};

/// Validates documents on four threads at once; returns how many are valid.
pub fn count_valid(documents: &[Vec<u8>]) -> usize {
    let next = AtomicUsize::new(0);
    let valid = AtomicUsize::new(0);
    std::thread::scope(|s| {
        for _ in 0..4 {
            s.spawn(|| {
                let mut scratch = Scratch::new();
                while let Some(document) = documents.get(next.fetch_add(1, Ordering::Relaxed)) {
                    let ok = order::check(document, &mut scratch) == Verdict::Valid
                        || order::validate(document).is_ok();
                    if ok {
                        valid.fetch_add(1, Ordering::Relaxed);
                    }
                }
            });
        }
    });
    valid.into_inner()
}

use xsd_schema::validation::{
    drive_quick_xml_bytes, CollectingValidationSink, SchemaValidator, ValidationFlags,
};

/// The errors of the dynamic validator with warnings counted as errors.
pub fn strict_errors(document: &[u8]) -> Result<usize, String> {
    order::with_schema_set(|set| {
        let flags = ValidationFlags::default() | ValidationFlags::STRICT_MODE;
        let validator = SchemaValidator::new(set, flags);
        let (mut errors, mut warnings) = (Vec::new(), Vec::new());
        let mut runtime = validator.start_run(CollectingValidationSink {
            errors: &mut errors,
            warnings: &mut warnings,
        });
        let outcome = drive_quick_xml_bytes(document, &mut runtime, set);
        drop(runtime);
        outcome.map(|_| errors.len()).map_err(|e| e.to_string())
    })
    .map_err(|e| e.to_string())?
}

/// Whether the tables of both modules accept their documents, with one
/// scratch for both.
pub fn both_valid(order_document: &[u8], wide_document: &[u8], scratch: &mut Scratch) -> bool {
    order::check(order_document, scratch) == Verdict::Valid
        && wide::check(wide_document, scratch) == Verdict::Valid
}

/// What `validate_and_print` prints for `order-invalid-2.xml`, as the guide
/// shows it.
const PRINTED: &str = r#"[cvc-identity-constraint.4.2.2] Unique constraint 'sku': duplicate key value detected (/order/line)
[cvc-fractionDigits-valid] fractionDigits constraint violation: value has 5 fraction digits, maximum is 4 (/order/total)
"#;

/// The report of the `order` module, as the guide shows it.
const REPORT: &str = r#"xsd-schema codegen report: module order

schema documents (5):
  embedded://xml.xsd (8836 bytes)
  https://example.com/fixture/vendor.xsd (579 bytes)
  schemas/order/common/common.xsd (515 bytes)
  schemas/order/main/order.xsd (2745 bytes)
  schemas/order/main/parts.xsd (1806 bytes)

not covered (1): a document that needs one of these is left to the dynamic validator
  value type (anonymous): Uncovered (union)

pattern facets: 2 with a table, 0 without:
"#;

fn document(name: &str) -> Vec<u8> {
    std::fs::read(
        std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("documents")
            .join(name),
    )
    .expect("document")
}

const VALID: [&str; 3] = [
    "order-valid-1.xml",
    "order-valid-2.xml",
    "order-valid-3.xml",
];
const INVALID: [&str; 3] = [
    "order-invalid-1.xml",
    "order-invalid-2.xml",
    "order-invalid-3.xml",
];

#[test]
fn validate_and_print_prints_the_dynamic_validators_errors() {
    for name in VALID {
        assert!(validate_and_print(&document(name)), "{name}");
    }
    for name in INVALID {
        assert!(!validate_and_print(&document(name)), "{name}");
    }
    // What it prints is each error's `Display`.
    let Err(ValidateError::Invalid(report)) = order::validate(&document("order-invalid-2.xml"))
    else {
        panic!("not refused");
    };
    let lines: Vec<String> = report.errors().iter().map(|e| e.to_string()).collect();
    assert_eq!(format!("{}\n", lines.join("\n")), PRINTED);
    assert!(!validate_and_print(b"<order"));
}

#[test]
fn accept_counts_the_fallbacks() {
    let mut fallbacks = HashMap::new();
    for name in VALID {
        assert!(accept(&document(name), &mut fallbacks).is_ok(), "{name}");
    }
    for name in INVALID {
        assert!(accept(&document(name), &mut fallbacks).is_err(), "{name}");
    }
    // One count for each document the tables do not answer `Valid`: the
    // invalid ones by a value, a valid one that uses a construct the tables
    // do not cover by that.
    let answered = VALID
        .iter()
        .filter(|n| order::check(&document(n), &mut Scratch::new()) == Verdict::Valid)
        .count();
    assert!(answered >= 2, "{answered}");
    assert_eq!(fallbacks.values().sum::<usize>(), 6 - answered);
    assert_eq!(fallbacks.get(&UnknownReason::Value), Some(&3));
}

#[test]
fn count_valid_on_four_threads() {
    let mut documents: Vec<Vec<u8>> = Vec::new();
    for _ in 0..20 {
        documents.extend(VALID.iter().map(|n| document(n)));
        documents.extend(INVALID.iter().map(|n| document(n)));
    }
    assert_eq!(count_valid(&documents), 60);
}

#[test]
fn strict_errors_through_the_lent_set() {
    for name in VALID {
        assert_eq!(strict_errors(&document(name)), Ok(0), "{name}");
    }
    for name in INVALID {
        assert!(strict_errors(&document(name)).expect(name) > 0, "{name}");
    }
}

#[test]
fn both_modules_with_one_scratch() {
    let mut scratch = Scratch::new();
    let wide_document = document("wide-valid.xml");
    assert!(both_valid(
        &document("order-valid-1.xml"),
        &wide_document,
        &mut scratch
    ));
    assert!(!both_valid(
        &document("order-invalid-1.xml"),
        &wide_document,
        &mut scratch
    ));
}

#[test]
fn another_root_is_left_to_the_dynamic_validator() {
    let stamp = br#"<stamp xmlns="urn:fixture:vendor" by="clerk-7">ok</stamp>"#;
    assert!(matches!(
        order::check(stamp, &mut Scratch::new()),
        Verdict::Unknown(_)
    ));
    assert!(order::validate(stamp).is_ok());
}

#[test]
fn the_report_is_the_guides() {
    let out = std::path::Path::new(env!("OUT_DIR"));
    let report = std::fs::read_to_string(out.join("order.report")).expect("order.report");
    assert_eq!(report, REPORT);
}
