//! A set kept after its processing returned an error is not a compiled set:
//! its components may be left half processed, a type derived from itself
//! among them. The dynamic validator stops at the first element of every
//! document with an error, and a plan (feature `plan-build`) refuses the
//! set, where both followed the derivation without end and overflowed the
//! stack.

use xsd_schema::pipeline::{load_and_process_schema, parse_schema_only, process_loaded_schemas};
use xsd_schema::validation::{
    drive_quick_xml_bytes, CollectingValidationSink, DriveError, SchemaValidator, SchemaValidity,
    ValidationError, ValidationFlags,
};
use xsd_schema::SchemaSet;

/// Schemas whose processing fails on a circular derivation
/// (`ct-props-correct.3`, Structures §3.4.6.1 clause 3: "There are no
/// circular definitions, except for that of ·xs:anyType·"), each with a
/// global element `b` of the type.
const CIRCULAR: &[(&str, &str)] = &[
    (
        "an extension of itself",
        r#"<xs:schema xmlns:xs="http://www.w3.org/2001/XMLSchema">
  <xs:complexType name="t"><xs:complexContent><xs:extension base="t"/></xs:complexContent></xs:complexType>
  <xs:element name="b" type="t"/></xs:schema>"#,
    ),
    (
        "an extension of itself with an attribute",
        r#"<xs:schema xmlns:xs="http://www.w3.org/2001/XMLSchema">
  <xs:complexType name="t"><xs:complexContent><xs:extension base="t">
    <xs:attribute name="a" type="xs:string"/>
  </xs:extension></xs:complexContent></xs:complexType>
  <xs:element name="b" type="t"/></xs:schema>"#,
    ),
    (
        "two extensions of each other",
        r#"<xs:schema xmlns:xs="http://www.w3.org/2001/XMLSchema">
  <xs:complexType name="t"><xs:complexContent><xs:extension base="u">
    <xs:sequence><xs:element name="x" type="xs:string"/></xs:sequence>
  </xs:extension></xs:complexContent></xs:complexType>
  <xs:complexType name="u"><xs:complexContent><xs:extension base="t">
    <xs:sequence><xs:element name="y" type="xs:string"/></xs:sequence>
  </xs:extension></xs:complexContent></xs:complexType>
  <xs:element name="b" type="t"/></xs:schema>"#,
    ),
    (
        "two restrictions of each other",
        r#"<xs:schema xmlns:xs="http://www.w3.org/2001/XMLSchema">
  <xs:complexType name="t"><xs:complexContent><xs:restriction base="u"/></xs:complexContent></xs:complexType>
  <xs:complexType name="u"><xs:complexContent><xs:restriction base="t"/></xs:complexContent></xs:complexType>
  <xs:element name="b" type="t"/></xs:schema>"#,
    ),
];

const VALID: &str = r#"<xs:schema xmlns:xs="http://www.w3.org/2001/XMLSchema">
  <xs:element name="b" type="xs:string"/></xs:schema>"#;

/// Valid, and with no name in common with the others.
fn other(n: u32) -> String {
    format!(
        r#"<xs:schema xmlns:xs="http://www.w3.org/2001/XMLSchema" targetNamespace="urn:other{n}">
  <xs:element name="c" type="xs:string"/></xs:schema>"#
    )
}

fn new_set(v11: bool) -> SchemaSet {
    if v11 {
        SchemaSet::xsd11()
    } else {
        SchemaSet::new()
    }
}

/// The set after `load_and_process_schema` of `xsd` answered `Err`.
fn failed_set(what: &str, xsd: &str, v11: bool) -> SchemaSet {
    let mut set = new_set(v11);
    let err =
        load_and_process_schema(xsd.as_bytes(), "file:///bad.xsd", &mut set, None).expect_err(what);
    assert!(
        err.to_string().contains("ct-props-correct.3"),
        "{what}: {err}"
    );
    set
}

/// Validate `doc` over `set`: the drive's answer and the errors reported.
fn validate(
    set: &SchemaSet,
    doc: &str,
) -> (
    Result<Option<SchemaValidity>, DriveError>,
    Vec<ValidationError>,
) {
    let validator = SchemaValidator::new(set, ValidationFlags::default());
    let (mut errors, mut warnings) = (Vec::new(), Vec::new());
    let mut runtime = validator.start_run(CollectingValidationSink {
        errors: &mut errors,
        warnings: &mut warnings,
    });
    let outcome = drive_quick_xml_bytes(doc.as_bytes(), &mut runtime, set).map(|o| o.root_validity);
    drop(runtime);
    (outcome, errors)
}

/// The run stops at the first element with `validation-preparation-failed`,
/// which the drive returns.
fn assert_stopped(what: &str, set: &SchemaSet, doc: &str) {
    let (outcome, errors) = validate(set, doc);
    match outcome {
        Err(DriveError::Validation(e)) => {
            assert_eq!(e.constraint, "validation-preparation-failed", "{what}");
            assert!(
                e.message.contains("not a compiled set"),
                "{what}: {}",
                e.message
            );
        }
        other => panic!("{what}: {other:?}"),
    }
    assert_eq!(errors.len(), 1, "{what}: {errors:?}");
}

#[test]
fn the_validator_stops_at_the_first_element() {
    for v11 in [false, true] {
        for (what, xsd) in CIRCULAR {
            let set = failed_set(what, xsd, v11);
            assert_stopped(what, &set, "<b/>");
            assert_stopped(what, &set, r#"<b a="1"><x/><y/></b>"#);
            // An element no declaration governs stops the run as well.
            assert_stopped(what, &set, "<other/>");
        }
    }
}

#[test]
fn the_validator_prepares_nothing() {
    for v11 in [false, true] {
        for (what, xsd) in CIRCULAR {
            let set = failed_set(what, xsd, v11);
            let validator = SchemaValidator::new(&set, ValidationFlags::default());
            let failures = validator.content_model_failures();
            // Every complex type, `xs:anyType` and `t` among them.
            assert!(failures.len() >= 2, "{what}: {failures:?}");
            for (key, reason) in failures {
                assert!(reason.contains("not a compiled set"), "{what}: {reason}");
                assert!(validator.describe_content_model(key).is_none(), "{what}");
            }
        }
    }
}

#[test]
fn process_loaded_schemas_marks_the_set() {
    let (what, xsd) = CIRCULAR[0];
    for v11 in [false, true] {
        let mut set = new_set(v11);
        parse_schema_only(xsd.as_bytes(), "file:///bad.xsd", &mut set).expect(what);
        assert!(process_loaded_schemas(&mut set).is_err(), "{what}");
        assert_stopped(what, &set, "<b/>");
    }
}

/// `SchemaSet::processing_failed` is set by a processing that answers
/// `Err`, and never cleared: a set stays such a set whatever is loaded into
/// it later.
#[test]
fn processing_failed_is_set_once_and_never_cleared() {
    let (what, xsd) = CIRCULAR[0];
    for v11 in [false, true] {
        let mut set = new_set(v11);
        assert!(!set.processing_failed());
        assert!(
            load_and_process_schema(xsd.as_bytes(), "file:///bad.xsd", &mut set, None).is_err()
        );
        assert!(set.processing_failed());
        // A later load that succeeds: one that does not process.
        parse_schema_only(other(1).as_bytes(), "file:///other1.xsd", &mut set).expect("parsed");
        assert!(set.processing_failed());
        // A later load that processes goes over the bad components again.
        let later =
            load_and_process_schema(other(2).as_bytes(), "file:///other2.xsd", &mut set, None);
        assert!(later.is_err());
        assert!(set.processing_failed());
        assert_stopped(what, &set, "<b/>");
    }
}

/// A set that compiles never has the mark.
#[test]
fn a_compiled_set_has_no_mark() {
    for v11 in [false, true] {
        let mut set = new_set(v11);
        load_and_process_schema(VALID.as_bytes(), "file:///good.xsd", &mut set, None)
            .expect("valid");
        assert!(!set.processing_failed());
    }
}

/// A document that does not parse comes before any processing: the set
/// keeps what it had.
#[test]
fn a_document_that_does_not_parse_leaves_the_set_usable() {
    for v11 in [false, true] {
        let mut set = new_set(v11);
        load_and_process_schema(VALID.as_bytes(), "file:///good.xsd", &mut set, None)
            .expect("the valid schema");
        assert!(load_and_process_schema(
            b"<xs:schema xmlns:xs='http://www.w3.org/2001/XMLSchema'><xs:element",
            "file:///broken.xsd",
            &mut set,
            None,
        )
        .is_err());
        let (outcome, errors) = validate(&set, "<b>x</b>");
        assert_eq!(outcome.expect("a verdict"), Some(SchemaValidity::Valid));
        assert!(errors.is_empty(), "{errors:?}");
    }
}

/// The typed document build validates as it builds: over such a set it
/// ends, with the document and no type on it.
#[cfg(feature = "xsd11")]
#[test]
fn a_typed_document_build_ends() {
    use xsd_schema::document::{build_typed_document, BufferDocumentOptions};
    use xsd_schema::navigator::DomNavigator;
    for (what, xsd) in CIRCULAR {
        let set = failed_set(what, xsd, true);
        let arena = bumpalo::Bump::new();
        let doc = build_typed_document(
            r#"<b a="1"><x/></b>"#.as_bytes(),
            &arena,
            &set,
            BufferDocumentOptions::default(),
        )
        .expect(what);
        let mut nav = doc.create_navigator();
        assert!(nav.move_to_first_child(), "{what}");
        assert_eq!(nav.local_name(), "b", "{what}");
    }
}

#[cfg(feature = "plan-build")]
mod plan {
    use super::*;
    use xsd_schema::plan::{Plan, PlanError};

    #[test]
    fn a_plan_refuses_the_set() {
        for v11 in [false, true] {
            for (what, xsd) in CIRCULAR {
                let set = failed_set(what, xsd, v11);
                assert!(
                    matches!(Plan::build(&set), Err(PlanError::ProcessingFailed)),
                    "{what}"
                );
                assert!(
                    matches!(
                        Plan::build_for_roots(&set, &[("", "b")]),
                        Err(PlanError::ProcessingFailed)
                    ),
                    "{what}"
                );
                // The set is refused before its roots are looked for.
                assert!(
                    matches!(
                        Plan::build_for_roots(&set, &[("", "missing")]),
                        Err(PlanError::ProcessingFailed)
                    ),
                    "{what}"
                );
                assert!(
                    matches!(Plan::build_for_roots(&set, &[]), Err(PlanError::NoRoots)),
                    "{what}"
                );
            }
        }
        let set = failed_set(CIRCULAR[0].0, CIRCULAR[0].1, false);
        let err = Plan::build(&set).map(|_| ()).expect_err("refused");
        assert_eq!(
            err.to_string(),
            "the processing of the schema set returned an error: it is not a compiled set"
        );
    }

    #[test]
    fn a_document_that_does_not_parse_leaves_a_plan_possible() {
        let mut set = SchemaSet::new();
        load_and_process_schema(VALID.as_bytes(), "file:///good.xsd", &mut set, None)
            .expect("the valid schema");
        assert!(load_and_process_schema(
            b"<xs:schema xmlns:xs='http://www.w3.org/2001/XMLSchema'><xs:element",
            "file:///broken.xsd",
            &mut set,
            None,
        )
        .is_err());
        assert!(Plan::build(&set).is_ok());
    }
}
