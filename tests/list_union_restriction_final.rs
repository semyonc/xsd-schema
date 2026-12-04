//! A restriction of a list or union type whose base has `restriction` in its
//! {final} is refused, under XSD 1.0 and 1.1; `list` there does not stop a
//! restriction.
//!
//! Structures 1.1 §3.16.6.2 Derivation Valid (Restriction, Simple): for a
//! list D restricting another list B, clause 2.2.2.2 "B.{final} does not
//! contain restriction"; for a union, clause 3.2.2.2 the same.

use xsd_schema::{SchemaSetBuilder, XsdVersion};

fn compile(version: XsdVersion, attrs: &str, body: &str) -> Result<(), String> {
    let xsd = format!(
        r#"<xs:schema xmlns:xs="http://www.w3.org/2001/XMLSchema" xmlns:t="urn:t"
             targetNamespace="urn:t" {attrs}>{body}</xs:schema>"#
    );
    SchemaSetBuilder::with_version(version)
        .add_source(&xsd, "file:///list_union_restriction_final.xsd")
        .and_then(|b| b.compile())
        .map(|_| ())
        .map_err(|e| e.to_string())
}

fn list(final_attr: &str) -> String {
    format!(
        r#"<xs:simpleType name="I" {final_attr}><xs:list itemType="xs:int"/></xs:simpleType>
  <xs:simpleType name="I2"><xs:restriction base="t:I"><xs:maxLength value="3"/></xs:restriction></xs:simpleType>"#
    )
}

fn union(final_attr: &str) -> String {
    format!(
        r#"<xs:simpleType name="U" {final_attr}><xs:union memberTypes="xs:int xs:boolean"/></xs:simpleType>
  <xs:simpleType name="U2"><xs:restriction base="t:U"><xs:pattern value="\d+"/></xs:restriction></xs:simpleType>"#
    )
}

#[test]
fn a_base_final_for_restriction_is_not_restricted() {
    for version in [XsdVersion::V1_0, XsdVersion::V1_1] {
        for (attrs, final_attr, refused) in [
            ("", r#"final="restriction""#, true),
            ("", "final=\"#all\"", true),
            ("", r#"final="list union""#, false),
            ("", "", false),
            (r#"finalDefault="restriction""#, "", true),
            (r#"finalDefault="restriction""#, r#"final="""#, false),
        ] {
            for body in [list(final_attr), union(final_attr)] {
                let result = compile(version, attrs, &body);
                assert_eq!(
                    result.is_err(),
                    refused,
                    "{version:?} [{attrs}] {body}: {result:?}"
                );
                if let Err(e) = result {
                    assert!(e.contains("cos-st-restricts"), "{e}");
                }
            }
        }
    }
}

/// A `<simpleContent>` restriction without a `<simpleType>` of its own
/// restricts the simple type of its base's content (Structures 1.1 §3.4.2.2,
/// {content type} clause 1.2: the new type's "{base type definition}" is "the
/// {simple type definition} of the {content type} of the {base type
/// definition}"), so that type's {final} counts as well, for every variety
/// (§3.16.6.2 clauses 1.2, 2.2.2.2 and 3.2.2.2).
#[test]
fn a_simple_content_restriction_respects_the_final_of_its_content_type() {
    let types = r#"<xs:simpleType name="L" final="restriction"><xs:list itemType="xs:int"/></xs:simpleType>
  <xs:simpleType name="U" final="restriction"><xs:union memberTypes="xs:int xs:boolean"/></xs:simpleType>
  <xs:simpleType name="A" final="restriction"><xs:restriction base="xs:int"/></xs:simpleType>
  <xs:simpleType name="LL" final="list union"><xs:list itemType="xs:int"/></xs:simpleType>
  <xs:simpleType name="D"><xs:list itemType="xs:int"/></xs:simpleType>"#;
    let over = |content: &str, restriction: &str| {
        format!(
            r#"{types}
  <xs:complexType name="C1"><xs:simpleContent><xs:extension base="t:{content}"/></xs:simpleContent></xs:complexType>
  <xs:complexType name="C1b"><xs:simpleContent><xs:extension base="t:C1"/></xs:simpleContent></xs:complexType>
  <xs:complexType name="C2"><xs:simpleContent>{restriction}</xs:simpleContent></xs:complexType>
  <xs:element name="e" type="t:C2"/>"#
        )
    };
    for version in [XsdVersion::V1_0, XsdVersion::V1_1] {
        for (attrs, content, restriction, refused) in [
            (
                "",
                "L",
                r#"<xs:restriction base="t:C1"><xs:length value="2"/></xs:restriction>"#,
                true,
            ),
            ("", "L", r#"<xs:restriction base="t:C1"/>"#, true),
            (
                "",
                "L",
                r#"<xs:restriction base="t:C1b"><xs:length value="2"/></xs:restriction>"#,
                true,
            ),
            (
                "",
                "U",
                r#"<xs:restriction base="t:C1"><xs:pattern value="\d"/></xs:restriction>"#,
                true,
            ),
            (
                "",
                "A",
                r#"<xs:restriction base="t:C1"><xs:maxInclusive value="5"/></xs:restriction>"#,
                true,
            ),
            (
                r#"finalDefault="restriction""#,
                "D",
                r#"<xs:restriction base="t:C1"/>"#,
                true,
            ),
            (
                r##"finalDefault="#all""##,
                "D",
                r#"<xs:restriction base="t:C1"/>"#,
                true,
            ),
            // `list union` does not stop a restriction; nor does a final the
            // content type does not have.
            (
                "",
                "LL",
                r#"<xs:restriction base="t:C1"><xs:length value="2"/></xs:restriction>"#,
                false,
            ),
            (
                "",
                "D",
                r#"<xs:restriction base="t:C1b"><xs:length value="2"/></xs:restriction>"#,
                false,
            ),
            (
                r#"finalDefault="list""#,
                "D",
                r#"<xs:restriction base="t:C1"/>"#,
                false,
            ),
        ] {
            let result = compile(version, attrs, &over(content, restriction));
            assert_eq!(
                result.is_err(),
                refused,
                "{version:?} {attrs} {content}: {restriction}: {result:?}"
            );
        }
    }
}
