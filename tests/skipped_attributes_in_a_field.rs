//! Under XSD 1.1 a field may select any number of ·skipped· attributes beside
//! at most one node with a simple type: they do not count toward "field
//! matches more than one node". XSD 1.0 keeps counting them.
//!
//! Structures §3.11.4, Identity-constraint Satisfied clause 3: F "evaluates …
//! to a sequence of nodes S. S contains zero or more ·skipped· nodes, at most
//! one node whose ·governing· type definition is either a simple type
//! definition or a complex type definition with {variety} simple, and no
//! other nodes." §3.10.4.1: "An element or attribute information item is
//! skipped if it is ·attributed· to a skip wildcard or if one of its
//! ancestor elements is."

use xsd_schema::validation::{
    drive_navigator, drive_quick_xml, CollectingValidationSink, SchemaValidator, SchemaValidity,
    ValidationFlags,
};
use xsd_schema::{RoXmlNavigator, SchemaSet, SchemaSetBuilder, XsdVersion};

/// `S` takes `k` and `m` and skips other-namespace attributes; `uk` and `kk`
/// each carry one identity constraint on `@*` of their `a` children.
const SCHEMA: &str = r###"<xs:schema xmlns:xs="http://www.w3.org/2001/XMLSchema">
  <xs:complexType name="S">
    <xs:attribute name="k" type="xs:string"/>
    <xs:attribute name="m" type="xs:string"/>
    <xs:anyAttribute namespace="##other" processContents="skip"/>
  </xs:complexType>
  <xs:complexType name="Ss">
    <xs:sequence><xs:element name="a" type="S" maxOccurs="unbounded"/></xs:sequence>
  </xs:complexType>
  <xs:element name="u" type="Ss">
    <xs:unique name="u"><xs:selector xpath="a"/><xs:field xpath="@*"/></xs:unique>
  </xs:element>
  <xs:element name="k" type="Ss">
    <xs:key name="k"><xs:selector xpath="a"/><xs:field xpath="@*"/></xs:key>
  </xs:element>
</xs:schema>"###;

fn compile(version: XsdVersion) -> SchemaSet {
    SchemaSetBuilder::with_version(version)
        .add_source(SCHEMA, "file:///skipped_attributes_in_a_field.xsd")
        .and_then(|b| b.compile())
        .map(|c| c.into_schema_set())
        .expect("compiles")
}

/// The errors of `xml`, through the streaming reader and a navigator; both
/// must agree.
fn errors(ss: &SchemaSet, xml: &str) -> Vec<String> {
    let mut out = Vec::new();
    for navigator in [false, true] {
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
        let messages: Vec<String> = errors.iter().map(|e| e.message.clone()).collect();
        assert_eq!(
            messages.is_empty(),
            validity == Some(SchemaValidity::Valid),
            "{xml}: {messages:?}"
        );
        if navigator {
            assert_eq!(out, messages, "{xml}: the two drivers differ");
        } else {
            out = messages;
        }
    }
    out
}

const MORE_THAN_ONE: &str = "field 1 matches more than one node";

#[test]
fn xsd11_skipped_attributes_are_not_counted() {
    let ss = compile(XsdVersion::V1_1);
    for xml in [
        // Two skipped nodes: V absent, `unique` holds.
        r#"<u><a xmlns:o="urn:o" o:x="1" o:y="2"/></u>"#,
        // One typed node and a skipped one: V is `k`'s value.
        r#"<u><a xmlns:o="urn:o" k="v" o:x="1"/></u>"#,
        r#"<u><a xmlns:o="urn:o" o:x="1" k="v" o:y="2"/></u>"#,
        r#"<u><a xmlns:o="urn:o" k="v" o:x="1"/><a xmlns:o="urn:o" k="w" o:y="1"/></u>"#,
        r#"<k><a xmlns:o="urn:o" k="v" o:x="1"/><a xmlns:o="urn:o" k="w"/></k>"#,
    ] {
        let errors = errors(&ss, xml);
        assert!(errors.is_empty(), "{xml}: {errors:?}");
    }
}

#[test]
fn xsd11_the_typed_node_still_counts() {
    let ss = compile(XsdVersion::V1_1);
    // Two typed nodes, a skipped one between them.
    let e = errors(&ss, r#"<u><a xmlns:o="urn:o" k="v" o:x="1" m="w"/></u>"#);
    assert!(e.iter().any(|m| m.contains(MORE_THAN_ONE)), "{e:?}");
    // The value beside a skipped node takes part in the comparison.
    let e = errors(
        &ss,
        r#"<u><a xmlns:o="urn:o" k="v" o:x="1"/><a xmlns:o="urn:o" k="v" o:y="2"/></u>"#,
    );
    assert!(
        !e.is_empty() && !e.iter().any(|m| m.contains(MORE_THAN_ONE)),
        "{e:?}"
    );
    // Only skipped nodes: a key has no value for the field.
    let e = errors(&ss, r#"<k><a xmlns:o="urn:o" o:x="1" o:y="2"/></k>"#);
    assert!(
        !e.is_empty() && !e.iter().any(|m| m.contains(MORE_THAN_ONE)),
        "{e:?}"
    );
}

/// Skipped elements were not counted before and are not now: the field
/// `*` selects a typed `k` and a skipped `o:x`.
#[test]
fn xsd11_skipped_elements_are_not_counted_either() {
    let schema = r###"<xs:schema xmlns:xs="http://www.w3.org/2001/XMLSchema">
  <xs:complexType name="E"><xs:sequence>
    <xs:element name="k" type="xs:string" minOccurs="0"/>
    <xs:any namespace="##other" processContents="skip" minOccurs="0" maxOccurs="unbounded"/>
  </xs:sequence></xs:complexType>
  <xs:element name="u"><xs:complexType><xs:sequence>
    <xs:element name="a" type="E" maxOccurs="unbounded"/>
  </xs:sequence></xs:complexType>
    <xs:unique name="u"><xs:selector xpath="a"/><xs:field xpath="*"/></xs:unique>
  </xs:element>
</xs:schema>"###;
    let ss = SchemaSetBuilder::xsd11()
        .add_source(schema, "file:///skipped_elements_in_a_field.xsd")
        .and_then(|b| b.compile())
        .map(|c| c.into_schema_set())
        .expect("compiles");
    for xml in [
        r#"<u><a xmlns:o="urn:o"><k>v</k><o:x/></a></u>"#,
        r#"<u><a xmlns:o="urn:o"><o:x/><o:y/></a></u>"#,
    ] {
        let errors = errors(&ss, xml);
        assert!(errors.is_empty(), "{xml}: {errors:?}");
    }
}

/// XSD 1.0 is unchanged: a skipped attribute counts as a node.
#[test]
fn xsd10_skipped_attributes_count_as_before() {
    let ss = compile(XsdVersion::V1_0);
    for xml in [
        r#"<u><a xmlns:o="urn:o" o:x="1" o:y="2"/></u>"#,
        r#"<u><a xmlns:o="urn:o" k="v" o:x="1"/></u>"#,
    ] {
        let e = errors(&ss, xml);
        assert!(e.iter().any(|m| m.contains(MORE_THAN_ONE)), "{xml}: {e:?}");
    }
    assert!(errors(&ss, r#"<u><a xmlns:o="urn:o" o:x="1"/></u>"#).is_empty());
}

/// The same with the type chosen by a type alternative: the attributes wait
/// for the selection, and the skipped ones are counted after it.
#[cfg(feature = "xsd11")]
#[test]
fn xsd11_a_type_alternative_selects_the_type_that_skips() {
    let schema = r###"<xs:schema xmlns:xs="http://www.w3.org/2001/XMLSchema">
  <xs:complexType name="S">
    <xs:attribute name="k" type="xs:string"/>
    <xs:anyAttribute namespace="##other" processContents="skip"/>
  </xs:complexType>
  <xs:element name="c">
    <xs:complexType><xs:sequence>
      <xs:element name="a" maxOccurs="unbounded">
        <xs:alternative test="@k" type="S"/>
        <xs:alternative type="S"/>
      </xs:element>
    </xs:sequence></xs:complexType>
    <xs:unique name="c"><xs:selector xpath="a"/><xs:field xpath="@*"/></xs:unique>
  </xs:element>
</xs:schema>"###;
    let ss = SchemaSetBuilder::xsd11()
        .add_source(schema, "file:///skipped_attributes_alternative.xsd")
        .and_then(|b| b.compile())
        .map(|c| c.into_schema_set())
        .expect("compiles");
    for xml in [
        r#"<c><a xmlns:o="urn:o" k="v" o:x="1"/></c>"#,
        r#"<c><a xmlns:o="urn:o" o:x="1" o:y="2"/></c>"#,
    ] {
        let errors = errors(&ss, xml);
        assert!(errors.is_empty(), "{xml}: {errors:?}");
    }
}
