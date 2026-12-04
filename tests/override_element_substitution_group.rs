//! XSD 1.1: an element declaration `xs:override` replaces takes its
//! substitution-group affiliation with it: the replacement's own
//! `substitutionGroup` (or none) is what counts.
//!
//! Structures 1.1 §4.2.5 (and Appendix F.2): the overridden schema document is
//! transformed so that the overriding declaration stands in place of the
//! original; the original is no component of the schema.
#![cfg(feature = "xsd11")]

use std::fs;
use std::path::{Path, PathBuf};

use xsd_schema::validation::{
    drive_navigator, drive_quick_xml, CollectingValidationSink, SchemaValidator, SchemaValidity,
    ValidationFlags,
};
use xsd_schema::{RoXmlNavigator, SchemaSet, SchemaSetBuilder, XsdVersion};

const XS: &str = r#"xmlns:xs="http://www.w3.org/2001/XMLSchema""#;

fn compile(name: &str, replacement: &str) -> SchemaSet {
    let dir: PathBuf = Path::new(env!("CARGO_TARGET_TMPDIR"))
        .join("override_element_substitution_group")
        .join(name);
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    let base = format!(
        r#"<xs:schema {XS}>
  <xs:element name="head" type="xs:string"/>
  <xs:element name="m" type="xs:string" substitutionGroup="head"/>
  <xs:element name="r"><xs:complexType><xs:sequence>
    <xs:element ref="head"/><xs:element ref="m" minOccurs="0"/>
  </xs:sequence></xs:complexType></xs:element>
</xs:schema>"#
    );
    let main = format!(
        r#"<xs:schema {XS}><xs:override schemaLocation="base.xsd">{replacement}</xs:override></xs:schema>"#
    );
    fs::write(dir.join("base.xsd"), base).unwrap();
    fs::write(dir.join("main.xsd"), main).unwrap();
    SchemaSetBuilder::with_version(XsdVersion::V1_1)
        .add("", &dir.join("main.xsd").to_string_lossy())
        .and_then(|b| b.compile())
        .unwrap_or_else(|e| panic!("{name}: {e}"))
        .into_schema_set()
}

fn valid(ss: &SchemaSet, xml: &str, navigator: bool) -> bool {
    let v = SchemaValidator::new(ss, ValidationFlags::default());
    let (mut errors, mut warnings) = (Vec::new(), Vec::new());
    let validity = {
        let mut rt = v.start_run(CollectingValidationSink {
            errors: &mut errors,
            warnings: &mut warnings,
        });
        if navigator {
            let doc = roxmltree::Document::parse(xml).expect("well-formed");
            let nav = RoXmlNavigator::new(&doc);
            drive_navigator(&nav, &mut rt, ss)
                .expect("drive")
                .root_validity
        } else {
            drive_quick_xml(xml.as_bytes(), &mut rt, ss)
                .expect("drive")
                .root_validity
        }
    };
    errors.is_empty() && validity == Some(SchemaValidity::Valid)
}

#[cfg(feature = "plan-build")]
fn plan_valid(ss: &SchemaSet, xml: &str) -> bool {
    use xsd_schema::plan;
    let (data, _) = plan::build(ss);
    let mut scratch = plan::Scratch::new();
    plan::check(data.as_ref(), xml.as_bytes(), &mut scratch) == plan::Verdict::Valid
}

fn check(name: &str, ss: &SchemaSet, rows: &[(&str, bool)]) {
    for &(xml, expected) in rows {
        for navigator in [false, true] {
            assert_eq!(
                valid(ss, xml, navigator),
                expected,
                "{name} navigator {navigator}: {xml}"
            );
        }
        #[cfg(feature = "plan-build")]
        if plan_valid(ss, xml) {
            assert!(expected, "{name}: the tables answer Valid for {xml}");
        }
    }
}

#[test]
fn an_override_without_a_group_leaves_the_group() {
    let ss = compile("no-group", r#"<xs:element name="m" type="xs:int"/>"#);
    check(
        "no-group",
        &ss,
        &[
            ("<r><head>a</head><m>5</m></r>", true),
            ("<r><head>a</head><m>abc</m></r>", false),
            ("<r><m>5</m></r>", false),
        ],
    );
}

#[test]
fn an_override_with_the_group_stays_in_it() {
    let ss = compile(
        "with-group",
        r#"<xs:element name="m" type="xs:string" substitutionGroup="head"/>"#,
    );
    check(
        "with-group",
        &ss,
        &[
            ("<r><m>a</m></r>", true),
            ("<r><head>a</head><m>b</m></r>", true),
        ],
    );
}
