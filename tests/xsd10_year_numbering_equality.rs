//! XSD 1.0 compares date/time values in its own year count wherever values
//! are compared for equality — identity-constraint keys and key references,
//! `fixed` values of elements and attributes, and the `enumeration` of a list
//! or a union — as its facets already order them: with no year 0,
//! `-0001-12-31T23:00:00-01:00` is the instant `0001-01-01T00:00:00Z`. XSD
//! 1.1, where `-0001` is 2 BCE, keeps them apart.
//!
//! XML Schema 1.0 Part 2 (Second Edition) §3.2.7: "There is no year 0, and
//! '0000' is not a valid lexical representation. '-0001' is the lexical
//! representation of the year 1 Before Common Era". Structures §3.11.4
//! clause 4.2.2 (keys: no two key-sequences "pairwise equal"), §3.3.4.3
//! clause 5.2.2.2.2 ("the ·actual value· of E is equal or identical to
//! D.{value constraint}.{value}").

use xsd_schema::validation::{
    drive_navigator, drive_quick_xml, CollectingValidationSink, SchemaValidator, SchemaValidity,
    ValidationFlags,
};
use xsd_schema::{RoXmlNavigator, SchemaSet, SchemaSetBuilder, XsdVersion};

const SCHEMA: &str = r#"<xs:schema xmlns:xs="http://www.w3.org/2001/XMLSchema">
  <xs:simpleType name="L"><xs:restriction><xs:simpleType><xs:list itemType="xs:dateTime"/></xs:simpleType>
    <xs:enumeration value="0001-01-01T00:00:00Z"/></xs:restriction></xs:simpleType>
  <xs:simpleType name="U"><xs:restriction><xs:simpleType><xs:union memberTypes="xs:dateTime xs:boolean"/></xs:simpleType>
    <xs:enumeration value="0001-01-01T00:00:00Z"/></xs:restriction></xs:simpleType>
  <xs:simpleType name="E"><xs:restriction base="xs:dateTime">
    <xs:enumeration value="0001-01-01T00:00:00Z"/></xs:restriction></xs:simpleType>
  <xs:element name="r"><xs:complexType><xs:choice maxOccurs="unbounded">
    <xs:element name="u" type="xs:dateTime"/>
    <xs:element name="k" type="xs:dateTime"/>
    <xs:element name="ref" type="xs:dateTime"/>
    <xs:element name="f1" type="xs:dateTime" fixed="0001-01-01T00:00:00Z"/>
    <xs:element name="f2" type="xs:dateTime" fixed="-0001-12-31T23:00:00-01:00"/>
    <xs:element name="a"><xs:complexType>
      <xs:attribute name="v" type="xs:dateTime" fixed="0001-01-01T00:00:00Z"/>
    </xs:complexType></xs:element>
    <xs:element name="ua"><xs:complexType><xs:attribute name="v" type="xs:dateTime"/></xs:complexType></xs:element>
    <xs:element name="f3" type="xs:dateTime" fixed="0001-01-01T00:00:00"/>
    <xs:element name="f4" type="xs:dateTime" fixed="2024-01-01T00:00:00Z"/>
    <xs:element name="en" type="E"/>
    <xs:element name="l" type="L"/>
    <xs:element name="un" type="U"/>
  </xs:choice></xs:complexType>
  <xs:unique name="once"><xs:selector xpath="u"/><xs:field xpath="."/></xs:unique>
  <xs:unique name="onceA"><xs:selector xpath="ua"/><xs:field xpath="@v"/></xs:unique>
  <xs:key name="key"><xs:selector xpath="k"/><xs:field xpath="."/></xs:key>
  <xs:keyref name="toKey" refer="key"><xs:selector xpath="ref"/><xs:field xpath="."/></xs:keyref>
  </xs:element>
</xs:schema>"#;

fn compile(version: XsdVersion) -> SchemaSet {
    SchemaSetBuilder::with_version(version)
        .add_source(SCHEMA, "file:///xsd10_year_numbering_equality.xsd")
        .and_then(|b| b.compile())
        .expect("schema compiles")
        .into_schema_set()
}

fn valid(ss: &SchemaSet, body: &str, navigator: bool) -> bool {
    let xml = format!("<r>{body}</r>");
    let v = SchemaValidator::new(ss, ValidationFlags::default());
    let (mut errors, mut warnings) = (Vec::new(), Vec::new());
    let validity = {
        let mut rt = v.start_run(CollectingValidationSink {
            errors: &mut errors,
            warnings: &mut warnings,
        });
        if navigator {
            let doc = roxmltree::Document::parse(&xml).expect("well-formed");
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

/// (document body, valid under 1.0, valid under 1.1).
const CASES: &[(&str, bool, bool)] = &[
    // One instant twice under a unique constraint: a duplicate in 1.0.
    (
        "<u>-0001-12-31T23:00:00-01:00</u><u>0001-01-01T00:00:00Z</u>",
        false,
        true,
    ),
    (
        "<u>0001-01-01T00:30:00+01:00</u><u>-0001-12-31T23:30:00Z</u>",
        false,
        true,
    ),
    // The end of the year -0001 against the same instant written in a zone:
    // one instant in either count.
    (
        "<u>-0001-12-31T24:00:00Z</u><u>-0001-12-31T23:00:00-01:00</u>",
        false,
        false,
    ),
    // An attribute field.
    (
        r#"<ua v="-0001-12-31T23:00:00-01:00"/><ua v="0001-01-01T00:00:00Z"/>"#,
        false,
        true,
    ),
    // One hour apart: distinct in both.
    (
        "<u>-0001-12-31T23:00:00Z</u><u>0001-01-01T00:00:00Z</u>",
        true,
        true,
    ),
    // A key reference to the same instant.
    (
        "<k>0001-01-01T00:00:00Z</k><ref>-0001-12-31T23:00:00-01:00</ref>",
        true,
        false,
    ),
    (
        "<k>-0001-12-31T24:00:00Z</k><ref>-0001-12-31T23:00:00-01:00</ref>",
        true,
        true,
    ),
    // Fixed values, both ways round, element and attribute.
    ("<f1>-0001-12-31T23:00:00-01:00</f1>", true, false),
    ("<f2>0001-01-01T00:00:00Z</f2>", true, false),
    ("<f2>0001-01-01T01:00:00+01:00</f2>", true, false),
    (r#"<a v="-0001-12-31T23:00:00-01:00"/>"#, true, false),
    ("<f1>-0001-12-31T23:00:00Z</f1>", false, false),
    // Without a time zone: the end of 1 BCE (1.0) is 0001-01-01.
    (
        "<u>-0001-12-31T24:00:00</u><u>0001-01-01T00:00:00</u>",
        false,
        true,
    ),
    ("<f3>-0001-12-31T24:00:00</f3>", true, false),
    // Ordinary years, and negative years on both sides: nothing moves.
    (
        "<u>2024-01-01T00:00:00Z</u><u>2023-12-31T23:00:00-01:00</u>",
        false,
        false,
    ),
    (
        "<u>2024-01-01T00:00:00</u><u>2024-01-01T00:00:00Z</u>",
        true,
        true,
    ),
    (
        "<u>-0005-01-01T00:00:00Z</u><u>-0006-12-31T23:00:00-01:00</u>",
        false,
        false,
    ),
    ("<f4>2023-12-31T23:00:00-01:00</f4>", true, true),
    ("<f4>2024-01-01T00:00:00</f4>", false, false),
    // An atomic enumeration (the facets already compared in the 1.0 count).
    ("<en>-0001-12-31T23:00:00-01:00</en>", true, false),
    // The enumeration of a list and of a union.
    ("<l>-0001-12-31T23:00:00-01:00</l>", true, false),
    ("<un>-0001-12-31T23:00:00-01:00</un>", true, false),
    ("<un>-0001-12-31T22:00:00-01:00</un>", false, false),
];

#[test]
fn xsd10_values_are_equal_in_the_10_year_count() {
    for (version, column) in [(XsdVersion::V1_0, 1), (XsdVersion::V1_1, 2)] {
        let ss = compile(version);
        for &(body, ok10, ok11) in CASES {
            let expected = if column == 1 { ok10 } else { ok11 };
            for navigator in [false, true] {
                assert_eq!(
                    valid(&ss, body, navigator),
                    expected,
                    "{version:?} navigator={navigator}: {body}"
                );
            }
        }
    }
}

/// The generated tables never answer `Valid` where the validator refuses.
#[cfg(feature = "plan-build")]
#[test]
fn the_tables_do_not_answer_valid_where_the_validator_refuses() {
    use xsd_schema::plan;
    for version in [XsdVersion::V1_0, XsdVersion::V1_1] {
        let ss = compile(version);
        let (data, _) = plan::build(&ss);
        let mut scratch = plan::Scratch::new();
        for &(body, _, _) in CASES {
            let xml = format!("<r>{body}</r>");
            if plan::check(data.as_ref(), xml.as_bytes(), &mut scratch) == plan::Verdict::Valid {
                assert!(
                    valid(&ss, body, false),
                    "{version:?}: tables Valid for {body}"
                );
            }
        }
    }
}

/// A derived type's `enumeration` must be a subset of its base's (Datatypes
/// §4.3.5.4: "It is an ·error· if any member of {value} is not in the ·value
/// space· of {base type definition}"): under XSD 1.0 the two literals below
/// are one value.
#[test]
fn an_enumeration_subset_in_the_10_year_count() {
    let xsd = r#"<xs:schema xmlns:xs="http://www.w3.org/2001/XMLSchema">
  <xs:simpleType name="B"><xs:restriction base="xs:dateTime">
    <xs:enumeration value="-0001-12-31T23:00:00-01:00"/></xs:restriction></xs:simpleType>
  <xs:simpleType name="D"><xs:restriction base="B">
    <xs:enumeration value="0001-01-01T00:00:00Z"/></xs:restriction></xs:simpleType>
  <xs:element name="r" type="D"/>
</xs:schema>"#;
    for (version, compiles) in [(XsdVersion::V1_0, true), (XsdVersion::V1_1, false)] {
        let r = SchemaSetBuilder::with_version(version)
            .add_source(xsd, "file:///enumeration_subset.xsd")
            .and_then(|b| b.compile());
        assert_eq!(r.is_ok(), compiles, "{version:?}: {:?}", r.err());
    }
}
