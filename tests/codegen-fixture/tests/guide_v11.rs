//! The XSD 1.1 example of the guide `doc/GENERATED_VALIDATION.md`, compiled
//! and run here with the `v11-module` feature. `tests/guide_examples.rs` of
//! xsd-schema checks that the block and the output the guide shows are in this
//! file as the guide writes them.

#![cfg(feature = "v11-module")]

use xsd_schema::plan::ValidateError;
use xsd_schema_codegen_fixture::v11;

/// The first assertion the event breaks, if `validate` refuses it for one.
pub fn broken_assertion(event: &[u8]) -> Option<String> {
    match v11::validate(event) {
        Err(ValidateError::Invalid(report)) => report
            .errors()
            .iter()
            .find(|e| e.constraint == "cvc-assertion")
            .map(|e| e.to_string()),
        _ => None,
    }
}

/// What `broken_assertion` returns for `v11-invalid-assert.xml`, as the guide
/// shows it.
const ASSERTION: &str = r#"[cvc-assertion] Assertion 'low le high' failed (/event/checked)
"#;

fn document(name: &str) -> Vec<u8> {
    std::fs::read(
        std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("documents")
            .join(name),
    )
    .expect("document")
}

#[test]
fn broken_assertion_names_the_assertion() {
    assert_eq!(
        broken_assertion(&document("v11-invalid-assert.xml")).map(|e| e + "\n"),
        Some(ASSERTION.to_string())
    );
    assert!(broken_assertion(&document("v11-invalid-inherited-assert.xml")).is_some());
    assert!(broken_assertion(&document("v11-invalid-assertion-facet.xml")).is_some());
    assert_eq!(broken_assertion(&document("v11-valid-assert.xml")), None);
    assert_eq!(broken_assertion(&document("v11-valid.xml")), None);
}
