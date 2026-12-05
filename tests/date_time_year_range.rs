//! `dateTime` values at the ends of the years the validator holds (`i32`),
//! end to end through the public drivers, under XSD 1.0 and 1.1.
//!
//! Datatypes 1.1 §3.3.7.2: "endOfDayFrag ... 24:00:00", and the value of a
//! literal ending a day so is the first instant of the next day. The day after
//! `2147483647-12-31` has a year past the `i32` years held: it is refused as
//! a larger year (`2147483648-01-01T00:00:00`) is, never wrapped to the
//! smallest year, which a bound, an enumeration, a fixed value or an identity
//! constraint would then compare as `-2147483648-01-01T00:00:00` (and which
//! overflowed in a debug build).

use xsd_schema::validation::{
    drive_navigator, drive_quick_xml, CollectingValidationSink, SchemaValidator, SchemaValidity,
    ValidationFlags,
};
use xsd_schema::{RoXmlNavigator, SchemaSet, SchemaSetBuilder, XsdVersion};

use SchemaValidity::{Invalid, Valid};

const VERSIONS: [XsdVersion; 2] = [XsdVersion::V1_0, XsdVersion::V1_1];

/// The end of the last day of the largest year held.
const LAST: &str = "2147483647-12-31T24:00:00";
/// What a wrapped year made of it.
const WRAPPED: &str = "-2147483648-01-01T00:00:00";

// ── Harness ───────────────────────────────────────────────────────────────

fn compile(version: XsdVersion, body: &str) -> Result<SchemaSet, String> {
    let xsd = format!(
        r#"<xs:schema xmlns:xs="http://www.w3.org/2001/XMLSchema" xmlns:t="urn:t"
             targetNamespace="urn:t" elementFormDefault="qualified">{body}</xs:schema>"#
    );
    SchemaSetBuilder::with_version(version)
        .add_source(&xsd, "file:///date_time_year_range.xsd")
        .and_then(|b| b.compile())
        .map(|c| c.into_schema_set())
        .map_err(|e| e.to_string())
}

fn schema(version: XsdVersion, body: &str) -> SchemaSet {
    compile(version, body).expect("schema compiles")
}

fn validator(ss: &SchemaSet, flags: ValidationFlags) -> SchemaValidator<'_> {
    #[cfg(feature = "xsd11")]
    {
        SchemaValidator::new_fragment_buffer(ss, flags | ValidationFlags::PROCESS_ASSERTIONS)
    }
    #[cfg(not(feature = "xsd11"))]
    {
        SchemaValidator::new(ss, flags)
    }
}

/// Root validity and error constraint codes of one run.
fn stream(
    ss: &SchemaSet,
    xml: &str,
    flags: ValidationFlags,
) -> (Option<SchemaValidity>, Vec<String>) {
    let v = validator(ss, flags);
    let (mut errors, mut warnings) = (Vec::new(), Vec::new());
    let validity = {
        let mut rt = v.start_run(CollectingValidationSink {
            errors: &mut errors,
            warnings: &mut warnings,
        });
        drive_quick_xml(xml.as_bytes(), &mut rt, ss)
            .expect("stream drive completes")
            .root_validity
    };
    (
        validity,
        errors.iter().map(|e| e.constraint.to_string()).collect(),
    )
}

fn dom(ss: &SchemaSet, xml: &str) -> (Option<SchemaValidity>, Vec<String>) {
    let v = validator(ss, ValidationFlags::default());
    let doc = roxmltree::Document::parse(xml).expect("well-formed instance");
    let nav = RoXmlNavigator::new(&doc);
    let (mut errors, mut warnings) = (Vec::new(), Vec::new());
    let validity = {
        let mut rt = v.start_run(CollectingValidationSink {
            errors: &mut errors,
            warnings: &mut warnings,
        });
        drive_navigator(&nav, &mut rt, ss)
            .expect("navigator drive completes")
            .root_validity
    };
    (
        validity,
        errors.iter().map(|e| e.constraint.to_string()).collect(),
    )
}

/// Every driver — streaming with and without PSVI typed values, and the
/// navigator — reaches `expected`, with an error whose code starts with
/// `code` when one is named.
fn check(ss: &SchemaSet, xml: &str, expected: SchemaValidity, code: Option<&str>) {
    let lean = ValidationFlags::default() & !ValidationFlags::BUILD_PSVI_TYPED_VALUES;
    for (driver, (validity, errors)) in [
        ("stream", stream(ss, xml, ValidationFlags::default())),
        ("stream/no-psvi", stream(ss, xml, lean)),
        ("navigator", dom(ss, xml)),
    ] {
        assert_eq!(
            validity,
            Some(expected),
            "{driver}: {xml} (errors {errors:?})"
        );
        if let Some(code) = code {
            assert!(
                errors.iter().any(|e| e.starts_with(code)),
                "{driver}: expected a {code} error for {xml}, got {errors:?}"
            );
        }
    }
}

fn doc(body: &str) -> String {
    format!(r#"<r xmlns="urn:t" xmlns:xsi="http://www.w3.org/2001/XMLSchema-instance">{body}</r>"#)
}

// ── Element and attribute values, under the bounds ────────────────────────

const VALUES: &str = r#"
  <xs:simpleType name="Before2000"><xs:restriction base="xs:dateTime">
    <xs:maxInclusive value="2000-01-01T00:00:00"/></xs:restriction></xs:simpleType>
  <xs:simpleType name="From2000Z"><xs:restriction base="xs:dateTime">
    <xs:minInclusive value="2000-01-01T00:00:00Z"/></xs:restriction></xs:simpleType>
  <xs:simpleType name="Before2000Z"><xs:restriction base="xs:dateTime">
    <xs:maxInclusive value="2000-01-01T00:00:00Z"/></xs:restriction></xs:simpleType>
  <xs:simpleType name="Smallest"><xs:restriction base="xs:dateTime">
    <xs:enumeration value="-2147483648-01-01T00:00:00"/></xs:restriction></xs:simpleType>
  <xs:simpleType name="Dates"><xs:list itemType="xs:dateTime"/></xs:simpleType>
  <xs:simpleType name="DateOrInt"><xs:union memberTypes="xs:dateTime xs:int"/></xs:simpleType>
  <xs:element name="r"><xs:complexType>
    <xs:choice minOccurs="0" maxOccurs="unbounded">
      <xs:element name="dt" type="xs:dateTime"/>
      <xs:element name="b" type="t:Before2000"/>
      <xs:element name="bz" type="t:Before2000Z"/>
      <xs:element name="fz" type="t:From2000Z"/>
      <xs:element name="s" type="t:Smallest"/>
      <xs:element name="l" type="t:Dates"/>
      <xs:element name="u" type="t:DateOrInt"/>
      <xs:element name="any"/>
      <xs:element name="fx" type="xs:dateTime" fixed="-2147483648-01-01T00:00:00"/>
      <xs:element name="k"><xs:complexType><xs:attribute name="at" type="t:Before2000"/></xs:complexType></xs:element>
    </xs:choice>
  </xs:complexType>
  <xs:unique name="once"><xs:selector xpath="t:dt"/><xs:field xpath="."/></xs:unique>
  </xs:element>"#;

#[test]
fn the_end_of_the_largest_year_is_refused_as_a_larger_year_is() {
    for version in VERSIONS {
        let ss = schema(version, VALUES);
        for zone in ["", "Z", "+14:00", "-14:00", ".000-05:00"] {
            let last = format!("{LAST}{zone}");
            for body in [
                format!("<dt>{last}</dt>"),
                format!("<b>{last}</b>"),
                format!("<bz>{last}</bz>"),
                format!("<s>{last}</s>"),
                format!("<l>2000-01-01T00:00:00 {last}</l>"),
                format!("<u>{last}</u>"),
                format!(r#"<any xsi:type="xs:dateTime">{last}</any>"#),
                format!(r#"<k at="{last}"/>"#),
                format!("<fx>{last}</fx>"),
                // Both members of the key: equal only if the year wrapped.
                format!("<dt>{WRAPPED}</dt><dt>{last}</dt>"),
            ] {
                check(&ss, &doc(&body), Invalid, Some("cvc-"));
            }
            // A larger year is refused the same way.
            check(
                &ss,
                &doc(&format!("<dt>2147483648-01-01T00:00:00{zone}</dt>")),
                Invalid,
                Some("cvc-datatype-valid"),
            );
        }
        // The plain type's error is the datatype's, not a facet's.
        check(
            &ss,
            &doc(&format!("<b>{LAST}</b>")),
            Invalid,
            Some("cvc-datatype-valid"),
        );
    }
}

#[test]
fn the_days_before_it_and_the_other_end_keep_their_values() {
    for version in VERSIONS {
        let ss = schema(version, VALUES);
        for (body, expected) in [
            // The last day of the largest year, ended at 24:00 a day earlier.
            ("<dt>2147483647-12-30T24:00:00</dt>", Valid),
            ("<b>2147483647-12-30T24:00:00</b>", Invalid),
            ("<fz>2147483647-12-30T24:00:00Z</fz>", Valid),
            // A time zone that carries the instant past the year's end.
            ("<dt>2147483647-12-31T23:59:59-14:00</dt>", Valid),
            ("<fz>2147483647-12-31T23:59:59-14:00</fz>", Valid),
            ("<bz>2147483647-12-31T23:59:59-14:00</bz>", Invalid),
            // And one that carries it before the smallest year.
            ("<dt>-2147483648-01-01T00:00:00+14:00</dt>", Valid),
            ("<bz>-2147483648-01-01T00:00:00+14:00</bz>", Valid),
            ("<fz>-2147483648-01-01T00:00:00+14:00</fz>", Invalid),
            ("<s>-2147483648-01-01T00:00:00</s>", Valid),
            ("<fx>-2147483648-01-01T00:00:00</fx>", Valid),
            ("<u>2147483647-12-30T24:00:00</u>", Valid),
            ("<dt>-2147483648-12-31T24:00:00</dt>", Valid),
            (r#"<k at="2147483647-12-31T23:59:59-14:00"/>"#, Invalid),
            (r#"<k at="-2147483648-01-01T00:00:00+14:00"/>"#, Valid),
        ] {
            check(&ss, &doc(body), expected, None);
        }
    }
}

/// A schema that writes the value is refused: the value is not one the
/// validator holds, so no bound, enumeration or value constraint is made of
/// a wrapped year.
#[test]
fn a_schema_that_writes_it_is_refused() {
    for version in VERSIONS {
        for body in [
            format!(
                r#"<xs:simpleType name="T"><xs:restriction base="xs:dateTime">
                     <xs:maxInclusive value="{LAST}"/></xs:restriction></xs:simpleType>"#
            ),
            format!(
                r#"<xs:simpleType name="T"><xs:restriction base="xs:dateTime">
                     <xs:enumeration value="{LAST}"/></xs:restriction></xs:simpleType>"#
            ),
            format!(r#"<xs:element name="e" type="xs:dateTime" fixed="{LAST}"/>"#),
            format!(r#"<xs:element name="e" type="xs:dateTime" default="{LAST}Z"/>"#),
        ] {
            assert!(compile(version, &body).is_err(), "{version:?}: {body}");
        }
    }
}

/// XSD 1.1: `dateTimeStamp`, and an assertion that constructs the value.
#[cfg(feature = "xsd11")]
#[test]
fn xsd11_date_time_stamps_and_assertions() {
    let ss = schema(
        XsdVersion::V1_1,
        r#"
  <xs:simpleType name="Stamp"><xs:restriction base="xs:dateTimeStamp">
    <xs:maxInclusive value="2000-01-01T00:00:00Z"/></xs:restriction></xs:simpleType>
  <xs:element name="r"><xs:complexType>
    <xs:choice minOccurs="0" maxOccurs="unbounded">
      <xs:element name="st" type="t:Stamp"/>
      <xs:element name="a"><xs:complexType>
        <xs:attribute name="v" type="xs:string"/>
        <xs:assert test="xs:dateTime(@v) lt xs:dateTime('2000-01-01T00:00:00')"/>
      </xs:complexType></xs:element>
    </xs:choice>
  </xs:complexType></xs:element>"#,
    );
    check(
        &ss,
        &doc(&format!("<st>{LAST}Z</st>")),
        Invalid,
        Some("cvc-datatype-valid"),
    );
    check(&ss, &doc(&format!("<st>{WRAPPED}Z</st>")), Valid, None);
    check(
        &ss,
        &doc(&format!(r#"<a v="{LAST}"/>"#)),
        Invalid,
        Some("cvc-assertion"),
    );
    check(&ss, &doc(&format!(r#"<a v="{WRAPPED}"/>"#)), Valid, None);
}
