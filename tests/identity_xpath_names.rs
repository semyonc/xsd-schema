//! The names in an identity constraint's selector and field are XML's
//! (`NCName` of Namespaces in XML: XML 1.0 fifth edition's name characters,
//! no colon), under XSD 1.0 and 1.1.
//!
//! Structures §3.11.6.2 (the selector and field grammars): `NameTest ::=
//! QName | '*' | NCName ':' '*'`, with QName and NCName from Namespaces in
//! XML. U+1680 and U+2070 are name characters; U+00AA is not.

use xsd_schema::validation::{
    drive_quick_xml, CollectingValidationSink, SchemaValidator, SchemaValidity, ValidationFlags,
};
use xsd_schema::{SchemaSet, SchemaSetBuilder, XsdVersion};

fn compile(version: XsdVersion, selector: &str, field: &str) -> Result<SchemaSet, String> {
    let xsd = format!(
        r#"<xs:schema xmlns:xs="http://www.w3.org/2001/XMLSchema">
  <xs:element name="q"><xs:complexType><xs:choice minOccurs="0" maxOccurs="unbounded">
    <xs:element name="i"><xs:complexType><xs:attribute name="id&#x1680;"/></xs:complexType></xs:element>
    <xs:element name="&#x2070;i"><xs:complexType><xs:attribute name="id"/></xs:complexType></xs:element>
  </xs:choice></xs:complexType>
  <xs:unique name="u"><xs:selector xpath="{selector}"/><xs:field xpath="{field}"/></xs:unique></xs:element>
</xs:schema>"#
    );
    SchemaSetBuilder::with_version(version)
        .add_source(&xsd, "file:///identity_xpath_names.xsd")
        .and_then(|b| b.compile())
        .map(|c| c.into_schema_set())
        .map_err(|e| e.to_string())
}

fn valid(ss: &SchemaSet, xml: &str) -> bool {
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
fn identity_xpath_names_are_xml_names() {
    for version in [XsdVersion::V1_0, XsdVersion::V1_1] {
        // An attribute whose name ends in U+1680.
        let ss =
            compile(version, "./*", "@id&#x1680;").unwrap_or_else(|e| panic!("{version:?}: {e}"));
        assert!(
            !valid(&ss, "<q><i id\u{1680}=\"x\"/><i id\u{1680}=\"x\"/></q>"),
            "{version:?}"
        );
        assert!(
            valid(&ss, "<q><i id\u{1680}=\"x\"/><i id\u{1680}=\"y\"/></q>"),
            "{version:?}"
        );
        // A child whose name begins with U+2070.
        let ss =
            compile(version, "&#x2070;i", "@id").unwrap_or_else(|e| panic!("{version:?}: {e}"));
        assert!(
            !valid(&ss, "<q><\u{2070}i id=\"1\"/><\u{2070}i id=\"1\"/></q>"),
            "{version:?}"
        );
        // U+00AA is no name character.
        assert!(compile(version, "&#xAA;", "@id").is_err(), "{version:?}");
        assert!(compile(version, "./*", "@&#xAA;").is_err(), "{version:?}");
    }
}
