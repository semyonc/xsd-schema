//! A union's `pattern` reads the value with the white space of the member
//! type that takes it, under XSD 1.0 and 1.1, through both readers; with
//! `plan-build`, the tables answer `Valid` only where the validator accepts.
//!
//! Datatypes §4.3.6: "For all datatypes ·constructed· by ·union· whiteSpace
//! does not apply directly; however, the normalization behavior of ·union·
//! types is controlled by the value of whiteSpace on that one of the ·basic
//! members· against which the ·union· is successfully validated." Structures
//! §3.1.4: the ·normalized value· is normalized "according to the value of
//! the whiteSpace facet … associated with the simple type definition used in
//! its ·validation·". So with members `xs:string xs:int` (tried in that order)
//! and the pattern `\d+|[a-c]+`, `" abc"` is the string `" abc"`, which the
//! pattern does not match.

use xsd_schema::validation::{
    drive_navigator, drive_quick_xml, CollectingValidationSink, SchemaValidator, SchemaValidity,
    ValidationFlags,
};
use xsd_schema::{RoXmlNavigator, SchemaSet, SchemaSetBuilder, XsdVersion};

const SCHEMA: &str = r#"<xs:schema xmlns:xs="http://www.w3.org/2001/XMLSchema" xmlns:t="urn:t"
    targetNamespace="urn:t" elementFormDefault="qualified">
  <xs:simpleType name="SI"><xs:restriction>
    <xs:simpleType><xs:union memberTypes="xs:string xs:int"/></xs:simpleType>
    <xs:pattern value="\d+|[a-c]+"/></xs:restriction></xs:simpleType>
  <xs:simpleType name="IS"><xs:restriction>
    <xs:simpleType><xs:union memberTypes="xs:int xs:string"/></xs:simpleType>
    <xs:pattern value="\d+|[a-c]+"/></xs:restriction></xs:simpleType>
  <xs:simpleType name="TI"><xs:restriction>
    <xs:simpleType><xs:union memberTypes="xs:token xs:int"/></xs:simpleType>
    <xs:pattern value="\d+|[a-c]+"/></xs:restriction></xs:simpleType>
  <xs:simpleType name="L"><xs:list itemType="xs:int"/></xs:simpleType>
  <xs:simpleType name="LS"><xs:restriction>
    <xs:simpleType><xs:union memberTypes="t:L xs:string"/></xs:simpleType>
    <xs:pattern value="\d+( \d+)*|[a-c]+"/></xs:restriction></xs:simpleType>
  <xs:simpleType name="NS"><xs:restriction>
    <xs:simpleType><xs:union><xs:simpleType><xs:union memberTypes="xs:string xs:int"/></xs:simpleType></xs:union></xs:simpleType>
    <xs:pattern value="\d+|[a-c]+"/></xs:restriction></xs:simpleType>
  <xs:complexType name="C"><xs:simpleContent><xs:extension base="t:SI"/></xs:simpleContent></xs:complexType>
  <xs:simpleType name="AS"><xs:restriction>
    <xs:simpleType><xs:union memberTypes="ANY"/></xs:simpleType>
    <xs:pattern value="\s.*|abc"/></xs:restriction></xs:simpleType>
  <xs:simpleType name="AN"><xs:restriction>
    <xs:simpleType><xs:union><xs:simpleType><xs:union memberTypes="ANY"/></xs:simpleType></xs:union></xs:simpleType>
    <xs:pattern value="\s.*|abc"/></xs:restriction></xs:simpleType>
  <xs:element name="r"><xs:complexType><xs:choice minOccurs="0" maxOccurs="unbounded">
    <xs:element name="si" type="t:SI"/>
    <xs:element name="is" type="t:IS"/>
    <xs:element name="ti" type="t:TI"/>
    <xs:element name="ls" type="t:LS"/>
    <xs:element name="ns" type="t:NS"/>
    <xs:element name="c" type="t:C"/>
    <xs:element name="k"><xs:complexType><xs:attribute name="a" type="t:SI"/></xs:complexType></xs:element>
    <xs:element name="as" type="t:AS"/>
    <xs:element name="an" type="t:AN"/>
    <xs:element name="ka"><xs:complexType><xs:attribute name="a" type="t:AS"/></xs:complexType></xs:element>
  </xs:choice></xs:complexType></xs:element>
</xs:schema>"#;

/// The schema with `ANY` as `xs:anySimpleType` under XSD 1.0, and as
/// `xs:string` under XSD 1.1, which takes no special type as a union member
/// (Structures 1.1 §3.16.6.2 clause 3.1).
fn compile(version: XsdVersion) -> SchemaSet {
    let any = match version {
        XsdVersion::V1_0 => "xs:anySimpleType",
        _ => "xs:string",
    };
    SchemaSetBuilder::with_version(version)
        .add_source(
            &SCHEMA.replace("\"ANY\"", &format!("\"{any}\"")),
            "file:///union_pattern_white_space.xsd",
        )
        .expect("source")
        .compile()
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

#[cfg(feature = "plan-build")]
fn plan_valid(ss: &SchemaSet, xml: &str) -> bool {
    use xsd_schema::plan;
    let (data, _) = plan::build(ss);
    let mut scratch = plan::Scratch::new();
    plan::check(data.as_ref(), xml.as_bytes(), &mut scratch) == plan::Verdict::Valid
}

/// (element, value, valid).
const ROWS: &[(&str, &str, bool)] = &[
    // `xs:string` first: the string keeps its spaces.
    ("si", " abc", false),
    ("si", "abc", true),
    ("si", "12 ", false),
    ("si", " 12", false),
    ("si", "12", true),
    ("si", "abc\t", false),
    // `xs:int` first: an int collapses; a string still keeps its spaces.
    ("is", "12 ", true),
    ("is", " 12", true),
    ("is", " abc", false),
    ("is", "abc", true),
    // `xs:token` collapses.
    ("ti", " abc", true),
    ("ti", "abc\t", true),
    ("ti", "12 ", true),
    // A list member collapses.
    ("ls", " 1 2 ", true),
    ("ls", "12 ", true),
    ("ls", " abc", false),
    // A union member stands for its own members.
    ("ns", " abc", false),
    ("ns", "12 ", false),
    ("ns", "abc", true),
    // Simple content and an attribute.
    ("c", " abc", false),
    ("c", "abc", true),
    ("k", " abc", false),
    ("k", "abc", true),
    // An `xs:anySimpleType` member (XSD 1.0; `xs:string` under 1.1) keeps
    // the value as written (Structures §3.1.4, the preserve case), also
    // inside a nested union.
    ("as", " x", true),
    ("as", "\t12", true),
    ("as", "x", false),
    ("as", "abc", true),
    ("an", " x", true),
    ("an", "x", false),
    ("ka", " x", true),
    ("ka", "x", false),
];

#[test]
fn a_union_pattern_reads_the_white_space_of_the_member_that_takes_the_value() {
    for version in [XsdVersion::V1_0, XsdVersion::V1_1] {
        let ss = compile(version);
        for &(element, value, expected) in ROWS {
            let body = if element == "k" || element == "ka" {
                format!(r#"<t:{element} a="{value}"/>"#)
            } else {
                format!("<t:{element}>{value}</t:{element}>")
            };
            let xml = format!(r#"<t:r xmlns:t="urn:t">{body}</t:r>"#);
            for navigator in [false, true] {
                assert_eq!(
                    valid(&ss, &xml, navigator),
                    expected,
                    "{version:?} navigator {navigator}: {body:?}"
                );
            }
            #[cfg(feature = "plan-build")]
            if !expected {
                assert!(
                    !plan_valid(&ss, &xml),
                    "{version:?}: the tables answer Valid for {body:?}"
                );
            }
        }
    }
}
