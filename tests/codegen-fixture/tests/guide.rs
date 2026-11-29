//! The code of the guide `doc/GENERATED_VALIDATION.md` ("The module's three
//! functions"), compiled and run here against the `order` module.
//! `tests/guide_examples.rs` of xsd-schema checks that each block of the
//! guide is in this file as the guide writes it.

use xsd_schema_codegen_fixture::order;

use xsd_schema::plan::{Scratch, UnknownReason, ValidateError, Verdict};

/// Accepts an order, or says why not, in the dynamic validator's words.
pub fn receive(document: &[u8]) -> Result<(), String> {
    match order::validate(document) {
        Ok(()) => Ok(()),
        Err(ValidateError::Invalid(report)) => Err(report
            .errors()
            .iter()
            .map(|e| e.to_string())
            .collect::<Vec<_>>()
            .join("\n")),
        Err(other) => Err(other.to_string()),
    }
}

use std::cell::RefCell;

thread_local! {
    static SCRATCH: RefCell<Scratch> = RefCell::new(Scratch::new());
}

/// Whether the tables alone accept the document; if not, where they stopped.
pub fn fast_path(document: &[u8]) -> Result<(), UnknownReason> {
    SCRATCH.with(|s| match order::check(document, &mut s.borrow_mut()) {
        Verdict::Valid => Ok(()),
        Verdict::Unknown(reason) => Err(reason),
    })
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

fn document(name: &str) -> Vec<u8> {
    std::fs::read(
        std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("documents")
            .join(name),
    )
    .expect("document")
}

#[test]
fn the_guides_functions_answer_as_the_dynamic_validator() {
    for name in [
        "order-valid-1.xml",
        "order-valid-2.xml",
        "order-valid-3.xml",
    ] {
        let doc = document(name);
        assert_eq!(receive(&doc), Ok(()), "{name}");
        assert_eq!(strict_errors(&doc), Ok(0), "{name}");
    }
    assert_eq!(fast_path(&document("order-valid-1.xml")), Ok(()));
    for name in [
        "order-invalid-1.xml",
        "order-invalid-2.xml",
        "order-invalid-3.xml",
    ] {
        let doc = document(name);
        let errors = receive(&doc).expect_err(name);
        assert!(errors.starts_with('['), "{name}: {errors}");
        assert!(fast_path(&doc).is_err(), "{name}");
        assert!(strict_errors(&doc).expect(name) > 0, "{name}");
    }
    assert!(receive(b"<order").is_err());
    assert_eq!(fast_path(b"<order"), Err(UnknownReason::Reader));
}
