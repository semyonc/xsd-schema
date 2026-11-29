//! Without the `xsd11` feature, an XSD 1.1 schema set refuses the merge of two
//! all groups in an extension (Structures 1.1 §3.4.2.3.3 clause 4.2.3.2): the
//! merging matcher is compiled with the feature only, and the general matcher
//! would validate the merged group without its constraints (`<doc/>` valid
//! for required elements). Inline or through a group reference alike. With
//! the feature the merge is compiled (`xsd11_extension_all_group_reference`).

#![cfg(not(feature = "xsd11"))]

use xsd_schema::{SchemaSetBuilder, XsdVersion};

const XS: &str = r#"xmlns:xs="http://www.w3.org/2001/XMLSchema""#;

fn compile(version: XsdVersion, text: &str) -> Result<(), String> {
    SchemaSetBuilder::with_version(version)
        .add_source(text, "file:///default_build_all_merge.xsd")
        .and_then(|b| b.compile())
        .map(|_| ())
        .map_err(|e| e.to_string())
}

fn ext(base: &str, ext: &str) -> String {
    format!(
        r#"<xs:schema {XS}>
  <xs:group name="g1"><xs:all><xs:element name="e1"/></xs:all></xs:group>
  <xs:group name="g2"><xs:all><xs:element name="e2"/></xs:all></xs:group>
  <xs:complexType name="B">{base}</xs:complexType>
  <xs:complexType name="T"><xs:complexContent><xs:extension base="B">{ext}</xs:extension></xs:complexContent></xs:complexType>
  <xs:element name="doc" type="T"/>
</xs:schema>"#
    )
}

#[test]
fn an_xsd11_set_refuses_an_all_group_merge_without_the_feature() {
    let all1 = r#"<xs:all><xs:element name="e1"/></xs:all>"#;
    let all2 = r#"<xs:all><xs:element name="e2"/></xs:all>"#;
    for (label, text) in [
        ("two inline all groups", ext(all1, all2)),
        (
            "an inline base, a referenced extension",
            ext(all1, r#"<xs:group ref="g2"/>"#),
        ),
        (
            "a referenced base, an inline extension",
            ext(r#"<xs:group ref="g1"/>"#, all2),
        ),
    ] {
        let e = compile(XsdVersion::V1_1, &text).expect_err(label);
        assert!(
            e.contains("Feature not supported") && e.contains("`xsd11` feature"),
            "{label}: {e}"
        );
        // Under XSD 1.0 the sequence of clause 3.2.3 is refused as before.
        let e = compile(XsdVersion::V1_0, &text).expect_err(label);
        assert!(e.contains("cos-all-limited"), "{label}: {e}");
    }
}

/// Controls: extensions of an all-group base that merge nothing still compile
/// in this build under XSD 1.1.
#[test]
fn an_xsd11_set_compiles_an_extension_that_merges_nothing() {
    let all1 = r#"<xs:all><xs:element name="e1"/></xs:all>"#;
    for (label, text) in [
        ("attributes only", ext(all1, r#"<xs:attribute name="a"/>"#)),
        ("an empty sequence", ext(all1, "<xs:sequence/>")),
        ("an empty all group", ext(all1, "<xs:all/>")),
        (
            "an all group that occurs zero times",
            ext(
                all1,
                r#"<xs:all minOccurs="0" maxOccurs="0"><xs:element name="e2"/></xs:all>"#,
            ),
        ),
    ] {
        compile(XsdVersion::V1_1, &text).unwrap_or_else(|e| panic!("{label}: {e}"));
    }
}
