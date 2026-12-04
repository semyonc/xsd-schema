//! `notNamespace` and `notQName` on `xs:any` and `xs:anyAttribute` (XSD 1.1)
//! are read only in the build with the `xsd11` feature. Without it, an XSD 1.1
//! schema set (`SchemaSet::xsd11()`) refuses a schema that uses them, as it
//! refuses the other XSD 1.1 constructs that need the feature: ignored, they
//! would let the wildcard take the names they exclude. With the feature they
//! are applied; an XSD 1.0 schema set refuses them in both builds.
//!
//! Structures 1.1 §3.10.4.2 Wildcard allows Expanded Name: "For an expanded
//! name E … to be ·valid· with respect to a namespace constraint C all of the
//! following must be true: 1 The namespace name is ·valid· with respect to C
//! … 2 C.{disallowed names} does not contain E."

use xsd_schema::validation::{
    drive_quick_xml, CollectingValidationSink, SchemaValidator, SchemaValidity, ValidationFlags,
};
use xsd_schema::{SchemaSetBuilder, XsdVersion};

/// (schema body, a document the wildcard's exclusion makes invalid).
const CASES: &[(&str, &str)] = &[
    (
        r###"<xs:element name="r"><xs:complexType><xs:sequence>
          <xs:any notNamespace="##local" processContents="skip"/>
        </xs:sequence></xs:complexType></xs:element>"###,
        r#"<t:r xmlns:t="urn:t"><x/></t:r>"#,
    ),
    (
        r###"<xs:element name="a" type="xs:int"/>
        <xs:element name="r"><xs:complexType><xs:sequence>
          <xs:any notQName="t:a" processContents="lax"/>
        </xs:sequence></xs:complexType></xs:element>"###,
        r#"<t:r xmlns:t="urn:t"><t:a>1</t:a></t:r>"#,
    ),
    (
        r###"<xs:element name="a" type="xs:int"/>
        <xs:element name="r"><xs:complexType><xs:sequence>
          <xs:any notQName="##defined" processContents="lax"/>
        </xs:sequence></xs:complexType></xs:element>"###,
        r#"<t:r xmlns:t="urn:t"><t:a>1</t:a></t:r>"#,
    ),
    (
        r###"<xs:element name="r"><xs:complexType>
          <xs:anyAttribute notNamespace="##local" processContents="skip"/>
        </xs:complexType></xs:element>"###,
        r#"<t:r xmlns:t="urn:t" b="1"/>"#,
    ),
    (
        r###"<xs:element name="r"><xs:complexType>
          <xs:anyAttribute notQName="b" processContents="skip"/>
        </xs:complexType></xs:element>"###,
        r#"<t:r xmlns:t="urn:t" b="1"/>"#,
    ),
];

fn schema(body: &str) -> String {
    format!(
        r#"<xs:schema xmlns:xs="http://www.w3.org/2001/XMLSchema" xmlns:t="urn:t"
            targetNamespace="urn:t" elementFormDefault="qualified">{body}</xs:schema>"#
    )
}

#[test]
fn the_wildcard_exclusions_are_applied_or_refused() {
    for &(body, doc) in CASES {
        let xsd = schema(body);
        // XSD 1.0: refused in both builds.
        let r10 = SchemaSetBuilder::with_version(XsdVersion::V1_0)
            .add_source(&xsd, "file:///wildcard_exclusions.xsd")
            .and_then(|b| b.compile());
        assert!(r10.is_err(), "1.0 compiles: {xsd}");
        let r11 = SchemaSetBuilder::with_version(XsdVersion::V1_1)
            .add_source(&xsd, "file:///wildcard_exclusions.xsd")
            .and_then(|b| b.compile());
        if cfg!(feature = "xsd11") {
            let ss = r11.expect("schema compiles").into_schema_set();
            let v = SchemaValidator::new(&ss, ValidationFlags::default());
            let (mut errors, mut warnings) = (Vec::new(), Vec::new());
            let validity = {
                let mut rt = v.start_run(CollectingValidationSink {
                    errors: &mut errors,
                    warnings: &mut warnings,
                });
                drive_quick_xml(doc.as_bytes(), &mut rt, &ss)
                    .expect("drive")
                    .root_validity
            };
            assert!(
                validity != Some(SchemaValidity::Valid) && !errors.is_empty(),
                "the exclusion is applied: {doc}\n{xsd}"
            );
        } else {
            let e = match r11 {
                Ok(_) => panic!("refused without the xsd11 feature: {xsd}"),
                Err(e) => e.to_string(),
            };
            assert!(e.contains("s4s-att-not-allowed"), "{e}");
        }
    }
}
