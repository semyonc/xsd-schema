//! XSD 1.0 has no year 0: the lexical year `0000` is refused before `24:00:00`
//! moves a value into the next day, and `-0001-12-31T24:00:00` (the end of
//! 1 BCE) is the first instant of 0001-01-01. XSD 1.1, where `0000` is 1 BCE,
//! is unchanged.
//!
//! XML Schema 1.0 Part 2 (Second Edition) §3.2.7: "There is no year 0, and
//! '0000' is not a valid lexical representation. '-0001' is the lexical
//! representation of the year 1 Before Common Era"; §3.2.7.1: "'0000' is
//! prohibited", and "'24' is permitted if the minutes and seconds represented
//! are zero, and the dateTime value so represented is the first instant of the
//! following day".

use xsd_schema::validation::{
    drive_navigator, drive_quick_xml, CollectingValidationSink, SchemaValidator, SchemaValidity,
    ValidationFlags,
};
use xsd_schema::{RoXmlNavigator, SchemaSet, SchemaSetBuilder, XsdVersion};

fn compile(version: XsdVersion) -> SchemaSet {
    let xsd = r#"<xs:schema xmlns:xs="http://www.w3.org/2001/XMLSchema">
  <xs:simpleType name="FromYearOne"><xs:restriction base="xs:dateTime">
    <xs:minInclusive value="0001-01-01T00:00:00"/></xs:restriction></xs:simpleType>
  <xs:element name="r"><xs:complexType><xs:choice maxOccurs="unbounded">
    <xs:element name="dt" type="xs:dateTime"/>
    <xs:element name="d" type="xs:date"/>
    <xs:element name="y" type="xs:gYear"/>
    <xs:element name="ym" type="xs:gYearMonth"/>
    <xs:element name="one" type="FromYearOne"/>
    <xs:element name="fixed" type="xs:dateTime" fixed="0001-01-01T00:00:00"/>
    <xs:element name="u" type="xs:dateTime"/>
  </xs:choice></xs:complexType>
  <xs:unique name="once"><xs:selector xpath="u"/><xs:field xpath="."/></xs:unique>
  </xs:element>
</xs:schema>"#;
    SchemaSetBuilder::with_version(version)
        .add_source(xsd, "file:///xsd10_year_zero_end_of_day.xsd")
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

#[cfg(feature = "plan-build")]
fn plan_valid(ss: &SchemaSet, body: &str) -> bool {
    use xsd_schema::plan;
    let (data, _) = plan::build(ss);
    let mut scratch = plan::Scratch::new();
    let xml = format!("<r>{body}</r>");
    plan::check(data.as_ref(), xml.as_bytes(), &mut scratch) == plan::Verdict::Valid
}

fn check(version: XsdVersion, rows: &[(&str, bool)]) {
    let ss = compile(version);
    for &(body, expected) in rows {
        for navigator in [false, true] {
            assert_eq!(
                valid(&ss, body, navigator),
                expected,
                "{version:?} navigator {navigator}: {body}"
            );
        }
        #[cfg(feature = "plan-build")]
        if plan_valid(&ss, body) {
            assert!(expected, "{version:?}: the tables answer Valid for {body}");
        }
    }
}

#[test]
fn xsd10_refuses_the_lexical_year_zero() {
    check(
        XsdVersion::V1_0,
        &[
            ("<dt>0000-12-31T24:00:00</dt>", false),
            ("<dt>-0000-12-31T24:00:00</dt>", false),
            ("<dt>0000-06-01T12:00:00</dt>", false),
            ("<d>0000-01-01</d>", false),
            ("<y>0000</y>", false),
            ("<y>0000Z</y>", false),
            ("<ym>0000-05</ym>", false),
            ("<dt>0001-01-01T00:00:00</dt>", true),
            ("<y>10000</y>", true),
        ],
    );
}

#[test]
fn xsd10_end_of_1_bce_is_the_first_instant_of_year_one() {
    check(
        XsdVersion::V1_0,
        &[
            ("<dt>-0001-12-31T24:00:00</dt>", true),
            ("<one>-0001-12-31T24:00:00</one>", true),
            ("<one>-0001-12-31T23:59:59</one>", false),
            ("<fixed>-0001-12-31T24:00:00</fixed>", true),
            (
                "<u>-0001-12-31T24:00:00</u><u>0001-01-01T00:00:00</u>",
                false,
            ),
            (
                "<u>-0001-12-31T23:00:00</u><u>0001-01-01T00:00:00</u>",
                true,
            ),
        ],
    );
}

#[test]
fn xsd11_is_unchanged() {
    check(
        XsdVersion::V1_1,
        &[
            ("<dt>0000-12-31T24:00:00</dt>", true),
            ("<y>0000</y>", true),
            // In 1.1, -0001 is 2 BCE: its end is the first instant of 1 BCE.
            ("<dt>-0001-12-31T24:00:00</dt>", true),
            ("<one>-0001-12-31T24:00:00</one>", false),
            ("<one>0000-12-31T24:00:00</one>", true),
            (
                "<u>-0001-12-31T24:00:00</u><u>0001-01-01T00:00:00</u>",
                true,
            ),
        ],
    );
}
