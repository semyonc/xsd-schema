//! A list type's whiteSpace is collapse and cannot be changed: a restriction
//! of a list (also as simple content) with `whiteSpace="preserve"` or
//! `"replace"` is refused, under XSD 1.0 and 1.1.
//!
//! Datatypes §4.3.6: "For all datatypes ·constructed· by ·list· the value of
//! whiteSpace is collapse and cannot be changed by a schema author." §4.3.6.4
//! whiteSpace valid restriction: "{value} is replace or preserve and the
//! {value} of the parent whiteSpace is collapse" is an error.

use xsd_schema::{SchemaSetBuilder, XsdVersion};

fn compiles(version: XsdVersion, body: &str) -> bool {
    let xsd = format!(
        r#"<xs:schema xmlns:xs="http://www.w3.org/2001/XMLSchema" xmlns:t="urn:t" targetNamespace="urn:t">
  <xs:simpleType name="I"><xs:list itemType="xs:int"/></xs:simpleType>
  <xs:complexType name="CI"><xs:simpleContent><xs:extension base="t:I"/></xs:simpleContent></xs:complexType>
  {body}
</xs:schema>"#
    );
    SchemaSetBuilder::with_version(version)
        .add_source(&xsd, "file:///list_white_space_facet.xsd")
        .and_then(|b| b.compile())
        .is_ok()
}

#[test]
fn a_list_restriction_keeps_white_space_collapse() {
    for version in [XsdVersion::V1_0, XsdVersion::V1_1] {
        for (ws, ok) in [("preserve", false), ("replace", false), ("collapse", true)] {
            let simple = format!(
                r#"<xs:simpleType name="I2"><xs:restriction base="t:I"><xs:whiteSpace value="{ws}"/></xs:restriction></xs:simpleType>"#
            );
            assert_eq!(compiles(version, &simple), ok, "{version:?}: {simple}");
            let content = format!(
                r#"<xs:complexType name="C2"><xs:simpleContent><xs:restriction base="t:CI"><xs:whiteSpace value="{ws}"/></xs:restriction></xs:simpleContent></xs:complexType>"#
            );
            assert_eq!(compiles(version, &content), ok, "{version:?}: {content}");
        }
    }
}
