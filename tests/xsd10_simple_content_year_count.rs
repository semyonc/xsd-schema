//! XSD 1.0: a complex type with simple content reads date/time values in the
//! 1.0 year count, as a simple type does — when its `<simpleContent>`
//! restriction is compared with its base's facets, and when a value is
//! checked against its bounds and enumeration. With no year 0,
//! `-0001-12-31T23:00:00-01:00` and `0001-01-01T00:00:00Z` are one
//! `xs:dateTime` value. XSD 1.1, where `-0001` is 2 BCE, keeps them a year
//! apart, and is unchanged.
//!
//! XML Schema 1.0 Part 2 (Second Edition) §3.2.7: "There is no year 0, and
//! '0000' is not a valid lexical representation. '-0001' is the lexical
//! representation of the year 1 Before Common Era" (the 1.0 text is not in
//! the workspace; quoted as `tests/xsd10_year_numbering_equality.rs` quotes
//! it). Datatypes (1.1 numbering, the rules alike in 1.0) §4.3.5.5,
//! enumeration valid restriction: "It is an ·error· if any member of {value}
//! is not in the ·value space· of {base type definition}." §4.3.10.4,
//! minInclusive valid restriction: "It is an ·error· if any of the following
//! conditions is true: 1 minInclusive is among the members of {facets} of
//! {base type definition} and {value} is less than the {value} of that
//! minInclusive"; §4.3.10.1, {fixed}: "If {fixed} is true, then types for
//! which the current type is the {base type definition} cannot specify a
//! value for minInclusive other than {value}." §4.3.5.4, enumeration valid:
//! "the value is equal or identical to one of the values specified in
//! {value}"; §4.3.10.3, minInclusive Valid: "the value is greater than or
//! equal to {value}, according to the datatype's order relation".

use xsd_schema::validation::{
    drive_navigator, drive_quick_xml, CollectingValidationSink, SchemaValidator, SchemaValidity,
    ValidationFlags,
};
use xsd_schema::{RoXmlNavigator, SchemaSet, SchemaSetBuilder, XsdVersion};

const EARLY: &str = "-0001-12-31T23:00:00-01:00";
const LATE: &str = "0001-01-01T00:00:00Z";

/// `R2` restricts `R1`, which carries `base_facet`, with `derived_facet` —
/// as complex types with simple content or as simple types.
fn schema(simple_content: bool, base_facet: &str, derived_facet: &str) -> String {
    let types = if simple_content {
        format!(
            r#"<xs:complexType name="B"><xs:simpleContent><xs:extension base="xs:dateTime"/></xs:simpleContent></xs:complexType>
  <xs:complexType name="R1"><xs:simpleContent><xs:restriction base="B">{base_facet}</xs:restriction></xs:simpleContent></xs:complexType>
  <xs:complexType name="R2"><xs:simpleContent><xs:restriction base="R1">{derived_facet}</xs:restriction></xs:simpleContent></xs:complexType>"#
        )
    } else {
        format!(
            r#"<xs:simpleType name="R1"><xs:restriction base="xs:dateTime">{base_facet}</xs:restriction></xs:simpleType>
  <xs:simpleType name="R2"><xs:restriction base="R1">{derived_facet}</xs:restriction></xs:simpleType>"#
        )
    };
    format!(
        r#"<xs:schema xmlns:xs="http://www.w3.org/2001/XMLSchema">
  {types}
  <xs:element name="r" type="R2"/>
</xs:schema>"#
    )
}

#[test]
fn a_simple_content_restriction_compares_in_the_10_year_count() {
    let enumeration = |v: &str| format!(r#"<xs:enumeration value="{v}"/>"#);
    let fixed_min = |v: &str| format!(r#"<xs:minInclusive value="{v}" fixed="true"/>"#);
    // (base facet, derived facet, compiles under 1.0, compiles under 1.1)
    let cases = [
        // The review's two cases: one value in 1.0, two in 1.1.
        (enumeration(EARLY), enumeration(LATE), true, false),
        (fixed_min(EARLY), fixed_min(LATE), true, false),
        (fixed_min(LATE), fixed_min(EARLY), true, false),
        // The same literal, and a value an hour away: unchanged.
        (enumeration(LATE), enumeration(LATE), true, true),
        (fixed_min(LATE), fixed_min(LATE), true, true),
        (
            enumeration(EARLY),
            enumeration("-0001-12-31T22:00:00-01:00"),
            false,
            false,
        ),
        (
            fixed_min(EARLY),
            fixed_min("0001-01-01T01:00:00Z"),
            false,
            false,
        ),
    ];
    let mut failures = Vec::new();
    for (base_facet, derived_facet, compiles10, compiles11) in &cases {
        for simple_content in [true, false] {
            for (version, compiles) in [
                (XsdVersion::V1_0, compiles10),
                (XsdVersion::V1_1, compiles11),
            ] {
                let xsd = schema(simple_content, base_facet, derived_facet);
                let result = SchemaSetBuilder::with_version(version)
                    .add_source(&xsd, "file:///xsd10_simple_content_year_count.xsd")
                    .and_then(|b| b.compile())
                    .map(|_| ())
                    .map_err(|e| e.to_string());
                if result.is_ok() != *compiles {
                    failures.push(format!(
                        "{version:?} simple_content={simple_content}: {derived_facet} restricting \
                         {base_facet}: expected compiles={compiles}, got {result:?}"
                    ));
                }
            }
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

/// Each facet once on a simple content restriction (`c…`) and on a simple
/// type (`s…`, the control).
const INSTANCE_SCHEMA: &str = r#"<xs:schema xmlns:xs="http://www.w3.org/2001/XMLSchema">
  <xs:complexType name="B"><xs:simpleContent><xs:extension base="xs:dateTime"/></xs:simpleContent></xs:complexType>
  <xs:complexType name="CE"><xs:simpleContent><xs:restriction base="B"><xs:enumeration value="0001-01-01T00:00:00Z"/></xs:restriction></xs:simpleContent></xs:complexType>
  <xs:complexType name="CM"><xs:simpleContent><xs:restriction base="B"><xs:minInclusive value="0001-01-01T00:00:00Z"/></xs:restriction></xs:simpleContent></xs:complexType>
  <xs:complexType name="CX"><xs:simpleContent><xs:restriction base="B"><xs:maxInclusive value="-0001-12-31T23:00:00-01:00"/></xs:restriction></xs:simpleContent></xs:complexType>
  <xs:complexType name="CN"><xs:simpleContent><xs:restriction base="B"><xs:minExclusive value="-0001-12-31T23:00:00-01:00"/></xs:restriction></xs:simpleContent></xs:complexType>
  <xs:simpleType name="SE"><xs:restriction base="xs:dateTime"><xs:enumeration value="0001-01-01T00:00:00Z"/></xs:restriction></xs:simpleType>
  <xs:simpleType name="SM"><xs:restriction base="xs:dateTime"><xs:minInclusive value="0001-01-01T00:00:00Z"/></xs:restriction></xs:simpleType>
  <xs:element name="r"><xs:complexType><xs:choice>
    <xs:element name="ce" type="CE"/>
    <xs:element name="cm" type="CM"/>
    <xs:element name="cx" type="CX"/>
    <xs:element name="cn" type="CN"/>
    <xs:element name="se" type="SE"/>
    <xs:element name="sm" type="SM"/>
  </xs:choice></xs:complexType></xs:element>
</xs:schema>"#;

fn valid(ss: &SchemaSet, xml: &str, navigator: bool) -> (bool, Vec<String>) {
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
    (
        messages.is_empty() && validity == Some(SchemaValidity::Valid),
        messages,
    )
}

#[test]
fn a_simple_content_value_is_checked_in_the_10_year_count() {
    // (element, content, valid under 1.0, valid under 1.1)
    let cases = [
        // One instant in 1.0, a year apart in 1.1.
        ("ce", EARLY, true, false),
        ("cm", EARLY, true, false),
        ("cx", LATE, true, false),
        ("cn", LATE, false, true),
        // An hour away: the same in both.
        ("ce", "-0001-12-31T22:00:00-01:00", false, false),
        ("cm", "-0001-12-31T22:00:00-01:00", false, false),
        ("cx", "0001-01-01T01:00:00Z", false, false),
        ("cn", "0001-01-01T01:00:00Z", true, true),
        // The literal itself, and a year with no negative sign around.
        ("ce", LATE, true, true),
        ("cm", "2024-01-01T00:00:00Z", true, true),
        // The simple types: already in the 1.0 count.
        ("se", EARLY, true, false),
        ("sm", EARLY, true, false),
    ];
    let mut failures = Vec::new();
    for (version, column) in [(XsdVersion::V1_0, 0), (XsdVersion::V1_1, 1)] {
        let ss = SchemaSetBuilder::with_version(version)
            .add_source(INSTANCE_SCHEMA, "file:///xsd10_simple_content_values.xsd")
            .and_then(|b| b.compile())
            .unwrap_or_else(|e| panic!("{version:?}: schema compiles: {e}"))
            .into_schema_set();
        for (element, content, valid10, valid11) in cases {
            let expected = [valid10, valid11][column];
            let xml = format!("<r><{element}>{content}</{element}></r>");
            for navigator in [false, true] {
                let (got, errors) = valid(&ss, &xml, navigator);
                if got != expected {
                    failures.push(format!(
                        "{version:?} navigator={navigator}: {xml}: expected valid={expected}, \
                         got errors={errors:?}"
                    ));
                }
            }
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

/// The generated tables never answer `Valid` where the validator refuses.
#[cfg(feature = "plan-build")]
#[test]
fn the_tables_do_not_answer_valid_where_the_validator_refuses() {
    use xsd_schema::plan;
    for version in [XsdVersion::V1_0, XsdVersion::V1_1] {
        let ss = SchemaSetBuilder::with_version(version)
            .add_source(INSTANCE_SCHEMA, "file:///xsd10_simple_content_values.xsd")
            .and_then(|b| b.compile())
            .expect("schema compiles")
            .into_schema_set();
        let (data, _) = plan::build(&ss);
        let mut scratch = plan::Scratch::new();
        for element in ["ce", "cm", "cx", "cn", "se", "sm"] {
            for content in [
                EARLY,
                LATE,
                "-0001-12-31T22:00:00-01:00",
                "0001-01-01T01:00:00Z",
            ] {
                let xml = format!("<r><{element}>{content}</{element}></r>");
                if plan::check(data.as_ref(), xml.as_bytes(), &mut scratch) == plan::Verdict::Valid
                {
                    assert!(
                        valid(&ss, &xml, false).0,
                        "{version:?}: tables Valid for {xml}"
                    );
                }
            }
        }
    }
}
