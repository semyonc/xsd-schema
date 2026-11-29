//! The XSD 1.1 Element Declarations Consistent check for a restriction of an
//! all group that removes a local element and keeps a wildcard admitting its
//! name (the "tighter EDC" of XSD 1.1, W3C `wild069`) applies to XSD 1.1
//! schema sets only. Under XSD 1.0 a wildcard inside `xs:all` is an error of
//! its own (All Group Limited: an all group's particles are element
//! declarations), and both builds report that XSD 1.0 reason.

use xsd_schema::pipeline::PipelineConfig;
use xsd_schema::{load_and_process_schema, SchemaSet, SchemaSetBuilder, XsdVersion};

/// W3C `wild069` (`saxonData/Wild/wild069.xsd`), invalid under XSD 1.1: `zang`
/// allows `<e/><f/>` with `e` matched by the wildcard as the global `e`
/// (`xs:duration`), where `zing`'s `e` has a date/time union type.
const WILD069: &str = r###"<xs:schema xmlns:xs="http://www.w3.org/2001/XMLSchema">
<xs:complexType name="zing">
  <xs:all>
    <xs:element name="e" minOccurs="0" maxOccurs="1">
      <xs:simpleType>
        <xs:union memberTypes="xs:date xs:time"/>
      </xs:simpleType>
    </xs:element>
    <xs:element name="f" type="xs:integer"/>
    <xs:any namespace="##local" processContents="lax"/>
  </xs:all>
</xs:complexType>
<xs:complexType name="zang">
  <xs:complexContent>
    <xs:restriction base="zing">
      <xs:all>
        <xs:element name="f" type="xs:integer"/>
        <xs:any namespace="##local" processContents="lax"/>
      </xs:all>
    </xs:restriction>
  </xs:complexContent>
</xs:complexType>
<xs:element name="doc" type="zang"/>
<xs:element name="e" type="xs:duration"/>
</xs:schema>"###;

/// The same with a named type for the base's `e`, so that the check also
/// fires when inline types are not assembled.
const NAMED_TYPE: &str = r###"<xs:schema xmlns:xs="http://www.w3.org/2001/XMLSchema">
  <xs:complexType name="zing"><xs:all>
    <xs:element name="e" minOccurs="0" maxOccurs="1" type="xs:date"/>
    <xs:element name="f" type="xs:integer"/>
    <xs:any namespace="##local" processContents="lax"/>
  </xs:all></xs:complexType>
  <xs:complexType name="zang"><xs:complexContent><xs:restriction base="zing"><xs:all>
    <xs:element name="f" type="xs:integer"/>
    <xs:any namespace="##local" processContents="lax"/>
  </xs:all></xs:restriction></xs:complexContent></xs:complexType>
  <xs:element name="doc" type="zang"/>
  <xs:element name="e" type="xs:duration"/>
</xs:schema>"###;

/// The XSD 1.0 reason, the same in both builds.
const XSD10_REFUSAL: &str =
    "In XSD 1.0, xs:any (wildcard) is not allowed inside an xs:all group (constraint: cos-all-limited)";

fn full(version: XsdVersion, text: &str) -> Result<(), String> {
    SchemaSetBuilder::with_version(version)
        .add_source(text, "file:///all_group_restriction_edc_version.xsd")
        .and_then(|b| b.compile())
        .map(|_| ())
        .map_err(|e| e.to_string())
}

/// The partial pipeline: inline types are not assembled, so the checks that
/// follow the allocation of local elements are left to the full pipeline.
fn partial(version: XsdVersion, text: &str) -> Result<(), String> {
    let mut set = match version {
        XsdVersion::V1_0 => SchemaSet::new(),
        XsdVersion::V1_1 => SchemaSet::xsd11(),
    };
    load_and_process_schema(
        text.as_bytes(),
        "file:///all_group_restriction_edc_version.xsd",
        &mut set,
        Some(PipelineConfig {
            assemble_inline_types: false,
            ..Default::default()
        }),
    )
    .map(|_| ())
    .map_err(|e| e.to_string())
}

#[test]
fn xsd10_refuses_a_wildcard_in_an_all_group_for_the_xsd10_reason() {
    for text in [WILD069, NAMED_TYPE] {
        let e = full(XsdVersion::V1_0, text).expect_err("a wildcard inside xs:all under XSD 1.0");
        assert!(e.contains(XSD10_REFUSAL), "{e}");
        assert!(!e.contains("cos-element-consistent"), "{e}");
    }
}

#[test]
fn the_partial_pipeline_gives_both_builds_the_same_xsd10_result() {
    // At this stage neither build checks All Group Limited, and the XSD 1.1
    // rule does not apply to an XSD 1.0 set: both accept, and leave the
    // structural check to the full pipeline.
    for text in [WILD069, NAMED_TYPE] {
        assert_eq!(partial(XsdVersion::V1_0, text), Ok(()));
    }
}

/// XSD 1.1 (a rule of the `xsd11` feature): wild069 stays invalid, refused by
/// the specialised check, with and without inline types assembled.
#[cfg(feature = "xsd11")]
#[test]
fn xsd11_keeps_refusing_wild069() {
    for (text, stages) in [
        (WILD069, &["full"][..]),
        (NAMED_TYPE, &["full", "partial"][..]),
    ] {
        for stage in stages {
            let result = match *stage {
                "full" => full(XsdVersion::V1_1, text),
                _ => partial(XsdVersion::V1_1, text),
            };
            let e = result.expect_err("wild069 is invalid under XSD 1.1");
            assert!(
                e.contains("tighter EDC for xs:all restriction")
                    && e.contains("cos-element-consistent"),
                "{stage}: {e}"
            );
        }
    }
}
