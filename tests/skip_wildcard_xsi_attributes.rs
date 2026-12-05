//! An element a `processContents="skip"` wildcard takes is not assessed, and
//! neither is anything inside it: its `xsi:` attributes are not checked
//! (`xsi:type` need not resolve, `xsi:nil` need not be a boolean,
//! `xsi:schemaLocation` need not hold pairs), under XSD 1.0 and 1.1.
//!
//! Structures §3.10.1, {process contents}, skip: "No constraints at all: the
//! item must simply be well-formed XML."

use xsd_schema::validation::{
    drive_navigator, drive_quick_xml, CollectingValidationSink, SchemaValidator, SchemaValidity,
    ValidationFlags,
};
use xsd_schema::{RoXmlNavigator, SchemaSet, SchemaSetBuilder, XsdVersion};

const SCHEMA: &str = r###"<xs:schema xmlns:xs="http://www.w3.org/2001/XMLSchema" xmlns:t="urn:t"
    targetNamespace="urn:t" elementFormDefault="qualified">
  <xs:element name="r"><xs:complexType><xs:sequence>
    <xs:element name="a" type="xs:int"/>
    <xs:any processContents="skip" namespace="##any" minOccurs="0" maxOccurs="unbounded"/>
  </xs:sequence></xs:complexType></xs:element>
</xs:schema>"###;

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

#[test]
fn skipped_content_has_its_xsi_attributes_unchecked() {
    for version in [XsdVersion::V1_0, XsdVersion::V1_1] {
        let ss = SchemaSetBuilder::with_version(version)
            .add_source(SCHEMA, "file:///skip_wildcard_xsi_attributes.xsd")
            .and_then(|b| b.compile())
            .expect("schema compiles")
            .into_schema_set();
        for (body, expected) in [
            (r#"<t:a xsi:type="t:nope">x</t:a>"#, true),
            (r#"<o:z xmlns:o="urn:o" xsi:type="q:nope">x</o:z>"#, true),
            (r#"<z xsi:nil="maybe"/>"#, true),
            (r#"<z><y xsi:nil="maybe" xsi:type="q:x"/></z>"#, true),
            (r#"<z xsi:schemaLocation="odd"/>"#, true),
            (r#"<z xsi:noNamespaceSchemaLocation="%%"/>"#, true),
            // The element before the wildcard is still assessed.
            ("", true),
        ] {
            let xml = format!(
                r#"<t:r xmlns:t="urn:t" xmlns:xsi="http://www.w3.org/2001/XMLSchema-instance"><t:a>1</t:a>{body}</t:r>"#
            );
            for navigator in [false, true] {
                assert_eq!(
                    valid(&ss, &xml, navigator),
                    expected,
                    "{version:?} navigator {navigator}: {body}"
                );
            }
        }
        // An assessed element's xsi:nil is still checked.
        let xml = r#"<t:r xmlns:t="urn:t" xmlns:xsi="http://www.w3.org/2001/XMLSchema-instance"><t:a xsi:nil="maybe">1</t:a></t:r>"#;
        for navigator in [false, true] {
            assert!(
                !valid(&ss, xml, navigator),
                "{version:?} navigator {navigator}"
            );
        }
        #[cfg(feature = "plan-build")]
        assert!(
            !plan_valid(&ss, xml),
            "{version:?}: the tables answer Valid"
        );
    }
}
