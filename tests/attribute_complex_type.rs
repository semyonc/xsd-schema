//! An attribute declaration's type is a simple type: a local declaration (in
//! a complex type or an attribute group) whose `type` names a complex type is
//! refused, as a global one already was, under XSD 1.0 and 1.1.
//!
//! Structures 1.1 §3.2.1 (The Attribute Declaration Schema Component):
//! "{type definition} A Simple Type Definition component. Required."
//! §3.2.6.1 Attribute Declaration Properties Correct clause 1: "The values of
//! the properties of an attribute declaration are as described in the
//! property tableau in The Attribute Declaration Schema Component (§3.2.1)".

use xsd_schema::{SchemaSetBuilder, XsdVersion};

fn compile(version: XsdVersion, body: &str) -> Result<(), String> {
    let xsd = format!(
        r#"<xs:schema xmlns:xs="http://www.w3.org/2001/XMLSchema" xmlns:t="urn:t" targetNamespace="urn:t">
  <xs:complexType name="C"><xs:simpleContent><xs:extension base="xs:int"/></xs:simpleContent></xs:complexType>
  <xs:complexType name="E"><xs:sequence/></xs:complexType>
  <xs:simpleType name="S"><xs:restriction base="xs:int"/></xs:simpleType>
  {body}
</xs:schema>"#
    );
    SchemaSetBuilder::with_version(version)
        .add_source(&xsd, "file:///attribute_complex_type.xsd")
        .and_then(|b| b.compile())
        .map(|_| ())
        .map_err(|e| e.to_string())
}

#[test]
fn a_local_attribute_declaration_cannot_have_a_complex_type() {
    for version in [XsdVersion::V1_0, XsdVersion::V1_1] {
        for ty in ["xs:anyType", "t:C", "t:E"] {
            for body in [
                format!(
                    r#"<xs:complexType name="T"><xs:attribute name="a" type="{ty}"/></xs:complexType>"#
                ),
                format!(
                    r#"<xs:attributeGroup name="G"><xs:attribute name="a" type="{ty}"/></xs:attributeGroup>"#
                ),
                format!(
                    r#"<xs:element name="e"><xs:complexType><xs:attribute name="a" type="{ty}"/></xs:complexType></xs:element>"#
                ),
                format!(r#"<xs:attribute name="a" type="{ty}"/>"#),
            ] {
                let err = compile(version, &body)
                    .err()
                    .unwrap_or_else(|| panic!("{version:?}: {body} compiled"));
                assert!(err.contains("a-props-correct"), "{version:?}: {err}");
            }
        }
        for ty in ["xs:anySimpleType", "t:S", "xs:int"] {
            let body = format!(
                r#"<xs:complexType name="T"><xs:attribute name="a" type="{ty}"/></xs:complexType>
                   <xs:attributeGroup name="G"><xs:attribute name="b" type="{ty}"/></xs:attributeGroup>"#
            );
            assert!(compile(version, &body).is_ok(), "{version:?}: {body}");
        }
    }
}
