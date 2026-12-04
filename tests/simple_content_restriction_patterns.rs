//! The patterns of a `<simpleContent>` restriction are regular expressions of
//! the schema's version, as those of a simple type: a malformed one makes the
//! schema invalid, and under XSD 1.0 `\d` reads the Unicode 3.0 categories.
//!
//! Datatypes §4.3.4 (pattern): "{value} … must be a ·regular expression·";
//! XSD 1.0 Datatypes §F.1.1 and the crate's XSD 1.0 reading (`\d` pinned to
//! Unicode 3.0), XSD 1.1 §G.4.2.5.

use xsd_schema::validation::{
    drive_quick_xml, CollectingValidationSink, SchemaValidator, SchemaValidity, ValidationFlags,
};
use xsd_schema::{SchemaSet, SchemaSetBuilder, XsdVersion};

fn compile(version: XsdVersion, pattern: &str, simple_content: bool) -> Result<SchemaSet, String> {
    let types = if simple_content {
        format!(
            r#"<xs:complexType name="B"><xs:simpleContent><xs:extension base="xs:string"><xs:attribute name="k"/></xs:extension></xs:simpleContent></xs:complexType>
  <xs:complexType name="T"><xs:simpleContent><xs:restriction base="B"><xs:pattern value="{pattern}"/></xs:restriction></xs:simpleContent></xs:complexType>"#
        )
    } else {
        format!(
            r#"<xs:simpleType name="S"><xs:restriction base="xs:string"><xs:pattern value="{pattern}"/></xs:restriction></xs:simpleType>
  <xs:complexType name="T"><xs:simpleContent><xs:extension base="S"><xs:attribute name="k"/></xs:extension></xs:simpleContent></xs:complexType>"#
        )
    };
    let xsd = format!(
        r#"<xs:schema xmlns:xs="http://www.w3.org/2001/XMLSchema">{types}<xs:element name="r" type="T"/></xs:schema>"#
    );
    SchemaSetBuilder::with_version(version)
        .add_source(&xsd, "file:///simple_content_restriction_patterns.xsd")
        .and_then(|b| b.compile())
        .map(|c| c.into_schema_set())
        .map_err(|e| e.to_string())
}

fn valid(ss: &SchemaSet, content: &str) -> bool {
    let xml = format!("<r>{content}</r>");
    let v = SchemaValidator::new(ss, ValidationFlags::default());
    let (mut errors, mut warnings) = (Vec::new(), Vec::new());
    let mut rt = v.start_run(CollectingValidationSink {
        errors: &mut errors,
        warnings: &mut warnings,
    });
    let out = drive_quick_xml(xml.as_bytes(), &mut rt, ss).expect("drive");
    drop(rt);
    errors.is_empty() && out.root_validity == Some(SchemaValidity::Valid)
}

#[test]
fn a_malformed_pattern_is_refused_with_the_schema() {
    for version in [XsdVersion::V1_0, XsdVersion::V1_1] {
        let r = compile(version, "[a", true);
        assert!(r.is_err(), "{version:?}: compiled");
        assert!(compile(version, "[a", false).is_err(), "{version:?}");
    }
}

#[test]
fn the_pattern_reads_the_schemas_version() {
    // U+1369 ETHIOPIC DIGIT ONE is a decimal digit in Unicode 3.0 (Nd), no
    // longer in later versions (No); U+1C50 OL CHIKI DIGIT ZERO came with
    // Unicode 5.1 (Nd).
    for version in [XsdVersion::V1_0, XsdVersion::V1_1] {
        let sc = compile(version, r"\d", true).expect("simple content");
        let st = compile(version, r"\d", false).expect("simple type");
        for content in ["7", "&#x1369;", "&#x1C50;", "x"] {
            assert_eq!(
                valid(&sc, content),
                valid(&st, content),
                "{version:?} {content}: simple content and simple type read the pattern alike"
            );
        }
        assert!(valid(&sc, "7") && !valid(&sc, "x"), "{version:?}");
    }
    let sc10 = compile(XsdVersion::V1_0, r"\d", true).unwrap();
    assert!(valid(&sc10, "&#x1369;") && !valid(&sc10, "&#x1C50;"));
}
