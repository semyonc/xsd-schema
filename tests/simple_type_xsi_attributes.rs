//! An element whose governing type is a simple type admits, of the attributes
//! in the XML Schema instance namespace, only `xsi:type`, `xsi:nil`,
//! `xsi:schemaLocation` and `xsi:noNamespaceSchemaLocation`: any other
//! (`xsi:bogus`) makes it invalid, as any other attribute does. Under XSD 1.0
//! and 1.1, on both readers.
//!
//! Structures §3.3.4.4 Element Locally Valid (Type) clause 3.1.1:
//! "E.[attributes] is empty, except for attributes named xsi:type, xsi:nil,
//! xsi:schemaLocation, or xsi:noNamespaceSchemaLocation."

use xsd_schema::validation::{
    drive_navigator, drive_quick_xml, CollectingValidationSink, SchemaValidator, SchemaValidity,
    ValidationFlags,
};
use xsd_schema::{RoXmlNavigator, SchemaSet, SchemaSetBuilder, XsdVersion};

const SCHEMA: &str = r###"<xs:schema xmlns:xs="http://www.w3.org/2001/XMLSchema" xmlns:t="urn:t"
    targetNamespace="urn:t" elementFormDefault="qualified">
  <xs:element name="s" type="xs:int"/>
  <xs:element name="n" type="xs:int" nillable="true"/>
  <xs:element name="c"><xs:complexType><xs:simpleContent>
    <xs:extension base="xs:int"/>
  </xs:simpleContent></xs:complexType></xs:element>
  <xs:element name="any"/>
  <xs:element name="r"><xs:complexType><xs:sequence>
    <xs:any processContents="skip" namespace="urn:o" minOccurs="0"/>
    <xs:any processContents="lax" namespace="urn:l" minOccurs="0"/>
  </xs:sequence></xs:complexType></xs:element>
</xs:schema>"###;

const NS: &str = r#"xmlns:t="urn:t" xmlns:xs="http://www.w3.org/2001/XMLSchema" xmlns:xsi="http://www.w3.org/2001/XMLSchema-instance""#;

fn compile(version: XsdVersion) -> SchemaSet {
    SchemaSetBuilder::with_version(version)
        .add_source(SCHEMA, "file:///simple_type_xsi_attributes.xsd")
        .and_then(|b| b.compile())
        .expect("schema compiles")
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

/// (document body with `{NS}` for the namespace declarations, valid?)
fn cases() -> Vec<(String, bool)> {
    [
        // The departure: another xsi: attribute on a simple-typed element.
        (r#"<t:s {NS} xsi:bogus="1">5</t:s>"#, false),
        (
            r#"<t:s {NS} xsi:type="xs:int" xsi:bogus="1">5</t:s>"#,
            false,
        ),
        (r#"<t:n {NS} xsi:nil="true" xsi:bogus="1"/>"#, false),
        // The governing type is the simple type `xsi:type` names, whichever
        // attribute comes first.
        (
            r#"<t:any {NS} xsi:type="xs:int" xsi:bogus="1">5</t:any>"#,
            false,
        ),
        (
            r#"<t:any {NS} xsi:bogus="1" xsi:type="xs:int">5</t:any>"#,
            false,
        ),
        // The four are allowed.
        (
            r#"<t:n {NS} xsi:type="xs:int" xsi:nil="false">5</t:n>"#,
            true,
        ),
        (r#"<t:n {NS} xsi:nil="true"/>"#, true),
        // Controls: an attribute of no namespace on a simple type; simple
        // content (a complex type, no attribute wildcard); xs:anyType (a lax
        // attribute wildcard takes it).
        (r#"<t:s {NS} a="1">5</t:s>"#, false),
        (r#"<t:c {NS} xsi:bogus="1">5</t:c>"#, false),
        (r#"<t:any {NS} xsi:bogus="1">5</t:any>"#, true),
        // Skipped content is not assessed; an undeclared element under a lax
        // wildcard has no governing type; with an `xsi:type` it does.
        (
            r#"<t:r {NS}><o:x xmlns:o="urn:o" xsi:bogus="1">5</o:x></t:r>"#,
            true,
        ),
        (
            r#"<t:r {NS}><l:x xmlns:l="urn:l" xsi:bogus="1">5</l:x></t:r>"#,
            true,
        ),
        (
            r#"<t:r {NS}><l:x xmlns:l="urn:l" xsi:type="xs:int" xsi:bogus="1">5</l:x></t:r>"#,
            false,
        ),
        (
            r#"<t:r {NS}><l:x xmlns:l="urn:l" xsi:type="xs:int">5</l:x></t:r>"#,
            true,
        ),
    ]
    .into_iter()
    .map(|(body, ok)| (body.replace("{NS}", NS), ok))
    .collect()
}

#[test]
fn only_the_four_xsi_attributes_on_a_simple_typed_element() {
    for version in [XsdVersion::V1_0, XsdVersion::V1_1] {
        let ss = compile(version);
        for (xml, expected) in cases() {
            for navigator in [false, true] {
                assert_eq!(
                    valid(&ss, &xml, navigator),
                    expected,
                    "{version:?} navigator={navigator}: {xml}"
                );
            }
        }
    }
}

/// The generated tables do not cover an `xsi:` attribute other than the four:
/// never `Valid` where the validator refuses.
#[cfg(feature = "plan-build")]
#[test]
fn the_tables_do_not_answer_valid_where_the_validator_refuses() {
    use xsd_schema::plan;
    for version in [XsdVersion::V1_0, XsdVersion::V1_1] {
        let ss = compile(version);
        let (data, _) = plan::build(&ss);
        let mut scratch = plan::Scratch::new();
        for (xml, expected) in cases() {
            let verdict = plan::check(data.as_ref(), xml.as_bytes(), &mut scratch);
            if verdict == plan::Verdict::Valid {
                assert!(expected, "{version:?}: tables Valid for {xml}");
            }
        }
    }
}

/// XSD 1.1, type alternatives: the attributes are assessed against the
/// selected type (§3.3.4.6, governing type definition: "3 An
/// ·instance-specified type definition· which ·overrides· the ·selected type
/// definition· of E. 4 The ·selected type definition· of E."), an `xsi:` name
/// other than the four as any other. A selected simple type admits no other
/// attribute (clause 3.1.1), the one its alternative tested included.
#[cfg(feature = "xsd11")]
const ALTERNATIVES: &str = r###"<xs:schema xmlns:xs="http://www.w3.org/2001/XMLSchema">
  <xs:complexType name="CW"><xs:simpleContent><xs:extension base="xs:int">
    <xs:anyAttribute processContents="lax"/></xs:extension></xs:simpleContent></xs:complexType>
  <xs:complexType name="CN"><xs:simpleContent><xs:restriction base="CW">
    <xs:attribute name="k"/></xs:restriction></xs:simpleContent></xs:complexType>
  <xs:complexType name="CL"><xs:simpleContent><xs:extension base="xs:int">
    <xs:attribute name="k"/><xs:anyAttribute processContents="lax"/></xs:extension></xs:simpleContent></xs:complexType>
  <xs:element name="h2" type="xs:int"><xs:alternative type="CW"/></xs:element>
  <xs:element name="h" type="xs:int"><xs:alternative test="@k = 'c'" type="CL"/></xs:element>
  <xs:element name="d"><xs:alternative type="xs:int"/></xs:element>
  <xs:element name="e"><xs:alternative test="@k = 'i'" type="xs:int"/><xs:alternative type="CL"/></xs:element>
  <xs:element name="w" type="CW"><xs:alternative test="@k = 'n'" type="CN"/></xs:element>
  <xs:element name="b"><xs:alternative type="xs:decimal"/></xs:element>
  <xs:element name="c"><xs:alternative type="CW"/></xs:element>
</xs:schema>"###;

#[cfg(feature = "xsd11")]
fn alternative_cases() -> Vec<(String, bool)> {
    let x = r#"xmlns:xs="http://www.w3.org/2001/XMLSchema" xmlns:xsi="http://www.w3.org/2001/XMLSchema-instance""#;
    [
        // A selected complex type whose wildcard takes the xsi: attribute.
        (r#"<h2 {X} xsi:bogus="1">5</h2>"#, true),
        (r#"<h {X} k="c" xsi:bogus="1">5</h>"#, true),
        (r#"<h {X} xsi:bogus="1" k="c">5</h>"#, true),
        (r#"<h {X} k="c">5</h>"#, true),
        // No alternative selected: the declared simple type.
        (r#"<h {X} xsi:bogus="1">5</h>"#, false),
        (r#"<h {X} k="x">5</h>"#, false),
        (r#"<h {X}>5</h>"#, true),
        // A selected simple type.
        (r#"<d {X} xsi:bogus="1">5</d>"#, false),
        (r#"<d {X} k="1">5</d>"#, false),
        (r#"<d {X}>5</d>"#, true),
        (r#"<d {X} xsi:type="xs:int">5</d>"#, true),
        (r#"<e {X} k="i">5</e>"#, false),
        (r#"<e {X} k="i" xsi:bogus="1">5</e>"#, false),
        (r#"<e {X} k="j">5</e>"#, true),
        (r#"<e {X} k="j" xsi:bogus="1">5</e>"#, true),
        // A selected complex type without a wildcard, the declared one with.
        (r#"<w {X} xsi:bogus="1">5</w>"#, true),
        (r#"<w {X} k="n">5</w>"#, true),
        (r#"<w {X} k="n" xsi:bogus="1">5</w>"#, false),
        // An xsi:type that overrides the selected type governs (§3.3.4.1,
        // governing type definition, clause 3); one that does not makes the
        // element invalid (§3.3.4.3 clause 4).
        (r#"<b {X} xsi:type="xs:int">5.5</b>"#, false),
        (r#"<b {X} xsi:type="xs:int">5</b>"#, true),
        (r#"<c {X} xsi:type="xs:int">5</c>"#, false),
        (r#"<c {X} xsi:type="xs:int" xsi:bogus="1">5</c>"#, false),
        (r#"<c {X} xsi:type="CW" xsi:bogus="1">5</c>"#, true),
        (r#"<e {X} xsi:type="CL" k="i">5</e>"#, true),
        (r#"<e {X} xsi:type="CL" k="i" xsi:bogus="1">5</e>"#, true),
        (r#"<e {X} xsi:type="xs:int" k="i">5</e>"#, false),
    ]
    .into_iter()
    .map(|(body, ok)| (body.replace("{X}", x), ok))
    .collect()
}

#[cfg(feature = "xsd11")]
#[test]
fn with_type_alternatives_the_selected_type_decides() {
    use xsd_schema::document::{build_typed_document_with, TypedBuildOptions};
    use xsd_schema::validation::NoopHandler;
    let ss = SchemaSetBuilder::with_version(XsdVersion::V1_1)
        .add_source(ALTERNATIVES, "file:///simple_type_xsi_alternatives.xsd")
        .and_then(|b| b.compile())
        .expect("schema compiles")
        .into_schema_set();
    for (xml, expected) in alternative_cases() {
        for navigator in [false, true] {
            assert_eq!(
                valid(&ss, &xml, navigator),
                expected,
                "navigator={navigator}: {xml}"
            );
        }
        // The typed build binds each deferred attribute from its result.
        let v = SchemaValidator::new(&ss, ValidationFlags::default());
        let arena = bumpalo::Bump::new();
        let (mut errors, mut warnings) = (Vec::new(), Vec::new());
        let mut rt = v.start_run(CollectingValidationSink {
            errors: &mut errors,
            warnings: &mut warnings,
        });
        let built = build_typed_document_with(
            xml.as_bytes(),
            &arena,
            &ss,
            &mut rt,
            &mut NoopHandler,
            TypedBuildOptions::default(),
        )
        .expect("typed build completes");
        let ok = built.outcome.root_validity == Some(SchemaValidity::Valid);
        drop(rt);
        assert_eq!(ok && errors.is_empty(), expected, "typed build: {xml}");
    }
    #[cfg(feature = "plan-build")]
    {
        use xsd_schema::plan;
        let (data, _) = plan::build(&ss);
        let mut scratch = plan::Scratch::new();
        for (xml, expected) in alternative_cases() {
            if plan::check(data.as_ref(), xml.as_bytes(), &mut scratch) == plan::Verdict::Valid {
                assert!(expected, "tables Valid for {xml}");
            }
        }
    }
}
