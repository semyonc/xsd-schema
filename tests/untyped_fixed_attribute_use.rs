//! An attribute use's `fixed` value on a reference to a declaration without a
//! type is compared with the declaration's as written, under XSD 1.0 and 1.1.
//!
//! Structures 1.1 §3.5.6 Attribute Use Correct clause 3: "If U.{attribute
//! declaration} has {value constraint}.{variety} = fixed and U itself has a
//! {value constraint}, then U.{value constraint}.{variety} = fixed and
//! U.{value constraint}.{value} is identical to U.{attribute
//! declaration}.{value constraint}.{value}." A declaration without a type has
//! `xs:anySimpleType` (§3.2.2.1), whose ·normalized value· "must be determined
//! as in the preserve case" (§3.1.4): `" x"` is not `"x"`.

use xsd_schema::{SchemaSetBuilder, XsdVersion};

fn compiles(version: XsdVersion, decl: &str, use_fixed: &str) -> bool {
    let xsd = format!(
        r#"<xs:schema xmlns:xs="http://www.w3.org/2001/XMLSchema" xmlns:t="urn:t" targetNamespace="urn:t">
  {decl}
  <xs:complexType name="C"><xs:attribute ref="t:g" fixed="{use_fixed}"/></xs:complexType>
</xs:schema>"#
    );
    SchemaSetBuilder::with_version(version)
        .add_source(&xsd, "file:///untyped_fixed_attribute_use.xsd")
        .and_then(|b| b.compile())
        .is_ok()
}

#[test]
fn an_untyped_fixed_value_is_compared_as_written() {
    for version in [XsdVersion::V1_0, XsdVersion::V1_1] {
        for (decl, use_fixed, expected) in [
            (r#"<xs:attribute name="g" fixed="x"/>"#, " x", false),
            (r#"<xs:attribute name="g" fixed="x"/>"#, "x&#9;", false),
            (r#"<xs:attribute name="g" fixed="a  b"/>"#, "a b", false),
            (r#"<xs:attribute name="g" fixed="x"/>"#, "x", true),
            (r#"<xs:attribute name="g" fixed=" x "/>"#, " x ", true),
            // Typed declarations compare values in their type, as before.
            (
                r#"<xs:attribute name="g" type="xs:token" fixed="x"/>"#,
                " x",
                true,
            ),
            (
                r#"<xs:attribute name="g" type="xs:string" fixed="x"/>"#,
                " x",
                false,
            ),
        ] {
            assert_eq!(
                compiles(version, decl, use_fixed),
                expected,
                "{version:?}: {decl} with fixed=\"{use_fixed}\""
            );
        }
    }
}

/// The same holds for an attribute use an attribute group contributes, and
/// a local declaration in a group needs a valid default too: §3.5.6 is for
/// "All attribute uses", §3.2.6.1 clause 2 ("if there is a {value
/// constraint}, then it is a valid default with respect to the {type
/// definition}") for every declaration.
#[test]
fn the_uses_of_an_attribute_group_are_checked_too() {
    let compiles_in_group = |version: XsdVersion, decl: &str, group: &str| {
        let xsd = format!(
            r#"<xs:schema xmlns:xs="http://www.w3.org/2001/XMLSchema" xmlns:t="urn:t" xmlns:p="urn:p" targetNamespace="urn:t">
  {decl}
  <xs:attributeGroup name="AG">{group}</xs:attributeGroup>
  <xs:element name="r"><xs:complexType><xs:attributeGroup ref="t:AG"/></xs:complexType></xs:element>
</xs:schema>"#
        );
        SchemaSetBuilder::with_version(version)
            .add_source(&xsd, "file:///untyped_fixed_attribute_use_group.xsd")
            .and_then(|b| b.compile())
            .map(|_| ())
            .map_err(|e| e.to_string())
    };
    for version in [XsdVersion::V1_0, XsdVersion::V1_1] {
        for (decl, group, expected) in [
            (
                r#"<xs:attribute name="g" fixed="x"/>"#,
                r#"<xs:attribute ref="t:g" fixed=" x"/>"#,
                false,
            ),
            (
                r#"<xs:attribute name="g" type="xs:int" fixed="1"/>"#,
                r#"<xs:attribute ref="t:g" fixed="2"/>"#,
                false,
            ),
            (
                r#"<xs:attribute name="g" type="xs:int" fixed="1"/>"#,
                r#"<xs:attribute ref="t:g" default="1"/>"#,
                false,
            ),
            (
                r#"<xs:attribute name="g" type="xs:QName" fixed="p:x"/>"#,
                r#"<xs:attribute xmlns:p="urn:other" ref="t:g" fixed="p:x"/>"#,
                false,
            ),
            (
                r#"<xs:attribute name="g" type="xs:int"/>"#,
                r#"<xs:attribute ref="t:g" default="x"/>"#,
                false,
            ),
            (
                "",
                r#"<xs:attribute name="b" type="xs:int" default="x"/>"#,
                false,
            ),
            // The same value, a valid default.
            (
                r#"<xs:attribute name="g" type="xs:int" fixed="1"/>"#,
                r#"<xs:attribute ref="t:g" fixed="01"/>"#,
                true,
            ),
            (
                r#"<xs:attribute name="g" fixed="x"/>"#,
                r#"<xs:attribute ref="t:g" fixed="x"/>"#,
                true,
            ),
            (
                r#"<xs:attribute name="g" type="xs:QName" fixed="p:x"/>"#,
                r#"<xs:attribute xmlns:q="urn:p" ref="t:g" fixed="q:x"/>"#,
                true,
            ),
            (
                "",
                r#"<xs:attribute name="b" type="xs:int" default=" 7 "/>"#,
                true,
            ),
        ] {
            let result = compiles_in_group(version, decl, group);
            assert_eq!(
                result.is_ok(),
                expected,
                "{version:?}: {decl} with {group}: {result:?}"
            );
        }
    }
}

fn compile_body(version: XsdVersion, body: &str) -> Result<(), String> {
    let xsd = format!(
        r#"<xs:schema xmlns:xs="http://www.w3.org/2001/XMLSchema" xmlns:t="urn:t" targetNamespace="urn:t">
  <xs:simpleType name="MyID"><xs:restriction base="xs:ID"/></xs:simpleType>
  <xs:attribute name="gid" type="xs:ID"/>
  {body}
</xs:schema>"#
    );
    SchemaSetBuilder::with_version(version)
        .add_source(&xsd, "file:///untyped_fixed_attribute_use_id.xsd")
        .and_then(|b| b.compile())
        .map(|_| ())
        .map_err(|e| e.to_string())
}

/// XSD 1.0: an attribute declaration of type `xs:ID` (or derived) has no
/// value constraint — inside an attribute group too, as in a complex type
/// (XSD 1.1 dropped the rule).
#[test]
fn an_id_attribute_in_a_group_has_no_value_constraint_in_xsd10() {
    let used = r#"<xs:element name="r"><xs:complexType><xs:attributeGroup ref="t:G"/></xs:complexType></xs:element>"#;
    for group in [
        r#"<xs:attribute name="i" type="xs:ID" default="a"/>"#,
        r#"<xs:attribute name="i" type="xs:ID" fixed="a"/>"#,
        r#"<xs:attribute name="i" type="t:MyID" default="a"/>"#,
        r#"<xs:attribute ref="t:gid" default="a"/>"#,
    ] {
        for uses in [used, ""] {
            let body = format!(r#"<xs:attributeGroup name="G">{group}</xs:attributeGroup>{uses}"#);
            assert!(
                compile_body(XsdVersion::V1_0, &body).is_err(),
                "1.0: {body}"
            );
            let r = compile_body(XsdVersion::V1_1, &body);
            assert!(r.is_ok(), "1.1: {body}: {r:?}");
        }
    }
}

/// An attribute group satisfies Attribute Group Definition Properties
/// Correct on its own, whether a complex type uses it or not (§3.6.6 clause
/// 2: "No two distinct members of the {attribute uses} have {attribute
/// declaration}s with the same expanded name"; XSD 1.0: one `xs:ID` use).
#[test]
fn an_unused_attribute_group_is_checked_too() {
    for version in [XsdVersion::V1_0, XsdVersion::V1_1] {
        let dup = r#"<xs:attributeGroup name="G"><xs:attribute name="a"/><xs:attribute name="a"/></xs:attributeGroup>"#;
        assert!(compile_body(version, dup).is_err(), "{version:?}: {dup}");
        let nested = r#"<xs:attributeGroup name="H"><xs:attribute name="a"/></xs:attributeGroup>
  <xs:attributeGroup name="G"><xs:attribute name="a"/><xs:attributeGroup ref="t:H"/></xs:attributeGroup>"#;
        assert!(
            compile_body(version, nested).is_err(),
            "{version:?}: {nested}"
        );
        let two_ids = r#"<xs:attributeGroup name="G"><xs:attribute name="i" type="xs:ID"/><xs:attribute name="j" type="t:MyID"/></xs:attributeGroup>"#;
        assert_eq!(
            compile_body(version, two_ids).is_err(),
            version == XsdVersion::V1_0,
            "{version:?}: {two_ids}"
        );
        // Distinct names, one ID: fine; a group reached twice (through `H1`
        // and `H2`) adds its attribute uses once — {attribute uses} is a
        // union of sets.
        let ok = r#"<xs:attributeGroup name="K"><xs:attribute name="k"/><xs:attribute ref="t:gid"/></xs:attributeGroup>
  <xs:attributeGroup name="H1"><xs:attributeGroup ref="t:K"/></xs:attributeGroup>
  <xs:attributeGroup name="H2"><xs:attributeGroup ref="t:K"/></xs:attributeGroup>
  <xs:attributeGroup name="G"><xs:attribute name="a"/><xs:attributeGroup ref="t:H1"/><xs:attributeGroup ref="t:H2"/></xs:attributeGroup>"#;
        let r = compile_body(version, ok);
        assert!(r.is_ok(), "{version:?}: {ok}: {r:?}");
    }
}
