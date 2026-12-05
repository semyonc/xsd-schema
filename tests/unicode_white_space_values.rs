//! White space in instance values and `xsi:` attributes is the four XML
//! characters only, end to end through the public drivers, under XSD 1.0 and
//! 1.1.
//!
//! Datatypes §4.3.6: `whiteSpace="collapse"` replaces #x9, #xA and #xD by #x20,
//! collapses runs of #x20 and removes them at either end; no other character
//! is white space there. U+00A0 (no-break space) is not a name character and
//! U+1680 (Ogham space mark) is one, so a value with either is read with it:
//! `&#x1680;a:b` is a QName whose prefix is `&#x1680;a`, `a&#x1680;b` is one
//! NMTOKEN, and `x&#xA0;y` is no IDREF.

use xsd_schema::validation::{
    drive_navigator, drive_quick_xml, CollectingValidationSink, SchemaValidator, SchemaValidity,
    ValidationFlags,
};
use xsd_schema::{RoXmlNavigator, SchemaSet, SchemaSetBuilder, XsdVersion};

use SchemaValidity::{Invalid, Valid};

const VERSIONS: [XsdVersion; 2] = [XsdVersion::V1_0, XsdVersion::V1_1];

// ── Harness ───────────────────────────────────────────────────────────────

fn schema(version: XsdVersion, body: &str) -> SchemaSet {
    let xsd = format!(
        r#"<xs:schema xmlns:xs="http://www.w3.org/2001/XMLSchema" xmlns:t="urn:t"
             targetNamespace="urn:t" elementFormDefault="qualified">{body}</xs:schema>"#
    );
    SchemaSetBuilder::with_version(version)
        .add_source(&xsd, "file:///unicode_white_space_values.xsd")
        .expect("schema source accepted")
        .compile()
        .expect("schema compiles")
        .into_schema_set()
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
    format!(
        r#"<r xmlns="urn:t" xmlns:t="urn:t" xmlns:a="urn:a" xmlns:xsi="http://www.w3.org/2001/XMLSchema-instance">{body}</r>"#
    )
}

const SCHEMA: &str = r#"
  <xs:simpleType name="Small"><xs:restriction base="xs:int">
    <xs:maxInclusive value="9"/></xs:restriction></xs:simpleType>
  <xs:simpleType name="Small&#x1680;"><xs:restriction base="xs:int">
    <xs:maxInclusive value="99"/></xs:restriction></xs:simpleType>
  <xs:simpleType name="One"><xs:restriction base="xs:NMTOKENS">
    <xs:length value="1"/></xs:restriction></xs:simpleType>
  <xs:simpleType name="QE"><xs:restriction base="xs:QName">
    <xs:enumeration value="t:a"/></xs:restriction></xs:simpleType>
  <xs:simpleType name="QL"><xs:list itemType="xs:QName"/></xs:simpleType>
  <xs:simpleType name="QOrInt"><xs:union memberTypes="xs:int xs:QName"/></xs:simpleType>
  <xs:element name="r"><xs:complexType>
    <xs:choice minOccurs="0" maxOccurs="unbounded">
      <xs:element name="e"/>
      <xs:element name="q" type="xs:QName"/>
      <xs:element name="qe" type="t:QE"/>
      <xs:element name="qf" type="xs:QName" fixed="t:a"/>
      <xs:element name="qu" type="t:QOrInt"/>
      <xs:element name="n" type="xs:NMTOKENS"/>
      <xs:element name="one" type="t:One"/>
      <xs:element name="id"><xs:complexType><xs:attribute name="v" type="xs:ID"/></xs:complexType></xs:element>
      <xs:element name="k"><xs:complexType>
        <xs:attribute name="a" type="xs:QName"/>
        <xs:attribute name="l" type="t:QL"/>
        <xs:attribute name="ids" type="xs:IDREFS"/>
        <xs:attribute name="ents" type="xs:ENTITIES"/>
      </xs:complexType></xs:element>
    </xs:choice>
  </xs:complexType></xs:element>"#;

// ── xsi:type ──────────────────────────────────────────────────────────────

#[test]
fn an_xsi_type_is_trimmed_of_xml_white_space_only() {
    for version in VERSIONS {
        let ss = schema(version, SCHEMA);
        for (body, expected, code) in [
            // The type whose name ends in U+1680 (up to 99), not `Small`.
            (r#"<e xsi:type="t:Small&#x1680;">50</e>"#, Valid, None),
            (
                r#"<e xsi:type="t:Small&#x1680;">500</e>"#,
                Invalid,
                Some("cvc-"),
            ),
            (
                r#"<e xsi:type="t:Small">50</e>"#,
                Invalid,
                Some("cvc-maxInclusive"),
            ),
            // U+00A0 is no name character: no QName.
            (
                r#"<e xsi:type="&#xA0;t:Small">5</e>"#,
                Invalid,
                Some("cvc-elt.4.1"),
            ),
            (
                r#"<e xsi:type="t:Small&#xA0;">5</e>"#,
                Invalid,
                Some("cvc-elt.4.1"),
            ),
            // A prefix that begins with U+1680 is not `t`.
            (
                r#"<e xsi:type="&#x1680;t:Small">5</e>"#,
                Invalid,
                Some("cvc-elt.4"),
            ),
            // XML white space is collapsed away.
            (" <e xsi:type=\" t:Small&#x9;&#xA;\">5</e>", Valid, None),
        ] {
            check(&ss, &doc(body), expected, code);
        }
        // A prefix that begins with U+1680, bound.
        check(
            &ss,
            &doc("<e xmlns:\u{1680}t=\"urn:t\" xsi:type=\"\u{1680}t:Small\">5</e>"),
            Valid,
            None,
        );
    }
}

// ── QName values ──────────────────────────────────────────────────────────

#[test]
fn a_qname_value_reads_its_prefix_with_the_unicode_space() {
    for version in VERSIONS {
        let ss = schema(version, SCHEMA);
        for (body, expected, code) in [
            // Element content: the prefix is "\u{1680}a", unbound.
            ("<q>&#x1680;a:b</q>", Invalid, Some("cvc-datatype-valid")),
            ("<q>a:b&#x1680;</q>", Valid, None),
            ("<q> a:b&#xA;</q>", Valid, None),
            ("<q>&#xA0;a:b</q>", Invalid, Some("cvc-datatype-valid")),
            ("<q xmlns:\u{1680}z=\"urn:z\">&#x1680;z:b</q>", Valid, None),
            ("<q xmlns:\u{1680}z=\"urn:z\">\u{1680}z:b</q>", Valid, None),
            // Against an enumeration, a fixed value, a union.
            ("<qe>&#x1680;t:a</qe>", Invalid, Some("cvc-")),
            ("<qe> t:a </qe>", Valid, None),
            ("<qf>&#x1680;t:a</qf>", Invalid, Some("cvc-")),
            ("<qf>t:a</qf>", Valid, None),
            ("<qu>&#x1680;a:b</qu>", Invalid, Some("cvc-")),
            ("<qu>a:b</qu>", Valid, None),
            // Attributes: also a prefix that is U+1680 alone.
            (
                r#"<k a="&#x1680;a:b"/>"#,
                Invalid,
                Some("cvc-datatype-valid"),
            ),
            (
                r#"<k a="&#x1680;:b"/>"#,
                Invalid,
                Some("cvc-datatype-valid"),
            ),
            (r#"<k a=" a:b "/>"#, Valid, None),
            (
                r#"<k l="a:b &#x1680;a:c"/>"#,
                Invalid,
                Some("cvc-datatype-valid"),
            ),
            (r#"<k l="a:b a:c&#x1680;"/>"#, Valid, None),
        ] {
            check(&ss, &doc(body), expected, code);
        }
        check(
            &ss,
            &doc("<k xmlns:\u{1680}=\"urn:z\" a=\"\u{1680}:b\"/>"),
            Valid,
            None,
        );
    }
}

// ── NMTOKENS, IDREFS, ENTITIES ────────────────────────────────────────────

#[test]
fn the_built_in_lists_split_on_xml_white_space_only() {
    for version in VERSIONS {
        let ss = schema(version, SCHEMA);
        for (body, expected) in [
            // One NMTOKEN with a name character U+1680 in it.
            ("<one>a&#x1680;b</one>", Valid),
            ("<one>a b</one>", Invalid),
            ("<n>&#x1680;</n>", Valid),
            // U+00A0 is no name character and no separator.
            ("<n>a&#xA0;b</n>", Invalid),
            ("<n> a&#x9;b </n>", Valid),
            (r#"<id v="x"/><id v="y"/><k ids="x&#xA0;y"/>"#, Invalid),
            (r#"<id v="x"/><id v="y"/><k ids=" x&#xA;y "/>"#, Valid),
            (r#"<k ents="a&#xA0;b"/>"#, Invalid),
        ] {
            check(&ss, &doc(body), expected, None);
        }
    }
}

// ── xsi:schemaLocation ────────────────────────────────────────────────────

#[test]
fn schema_location_pairs_are_separated_by_xml_white_space() {
    for version in VERSIONS {
        let ss = schema(version, SCHEMA);
        // One token: an odd count.
        check(
            &ss,
            &doc(r#"<e xsi:schemaLocation="urn:x&#xA0;x.xsd">1</e>"#),
            Invalid,
            Some("cvc-schema-location"),
        );
        check(
            &ss,
            &doc("<e xsi:schemaLocation=\" urn:x&#x9;x.xsd \">1</e>"),
            Valid,
            None,
        );
    }
}

// ── XPath (XSD 1.1 assertions) ────────────────────────────────────────────

/// The XPath reading of a lexical QName (`resolve-QName`, `QName`) trims
/// XML white space only.
#[cfg(feature = "xsd11")]
#[test]
fn xsd11_assertions_read_lexical_qnames_as_the_datatype_does() {
    let ss = schema(
        XsdVersion::V1_1,
        r#"
  <xs:element name="r"><xs:complexType>
    <xs:choice minOccurs="0" maxOccurs="unbounded">
      <xs:element name="s"><xs:complexType>
        <xs:attribute name="v" type="xs:string"/>
        <xs:assert test="namespace-uri-from-QName(resolve-QName(@v, .)) = 'urn:a'"/>
      </xs:complexType></xs:element>
    </xs:choice>
  </xs:complexType></xs:element>"#,
    );
    check(&ss, &doc(r#"<s v=" a:b "/>"#), Valid, None);
    check(
        &ss,
        &doc(r#"<s v="&#x1680;a:b"/>"#),
        Invalid,
        Some("cvc-assertion"),
    );
    check(
        &ss,
        &doc(r#"<s v="&#xA0;a:b"/>"#),
        Invalid,
        Some("cvc-assertion"),
    );
}
