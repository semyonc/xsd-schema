//! A complex type restriction cannot drop an attribute's type by declaring
//! the attribute without one, under XSD 1.0 and 1.1.
//!
//! Structures 1.1 §3.4.6.3 Derivation Valid (Restriction, Complex) clause 4:
//! "For any element or attribute information item, its ·locally declared
//! type· within T is ·validly substitutable· for its ·locally declared type·
//! within B, subject to the blocking keywords {extension, list, union}, if
//! the item has a ·locally declared type· both in T and in B." §3.2.2.1: an
//! attribute declaration with neither a `type` nor an inline simple type has
//! the {type definition} `xs:anySimpleType`, which is not derived from
//! `xs:int`. (Clause 3 says as much: `a="x"` is valid against the
//! restriction and not against its base.)

use xsd_schema::{SchemaSetBuilder, XsdVersion};

fn compile(version: XsdVersion, body: &str) -> Result<(), String> {
    let xsd = format!(
        r#"<xs:schema xmlns:xs="http://www.w3.org/2001/XMLSchema" xmlns:t="urn:t"
             targetNamespace="urn:t">{body}</xs:schema>"#
    );
    SchemaSetBuilder::with_version(version)
        .add_source(&xsd, "file:///restriction_untyped_attribute.xsd")
        .and_then(|b| b.compile())
        .map(|_| ())
        .map_err(|e| e.to_string())
}

fn restriction(base_attr: &str, derived_attr: &str, extra: &str) -> String {
    format!(
        r#"{extra}
  <xs:complexType name="B">{base_attr}</xs:complexType>
  <xs:complexType name="R"><xs:complexContent><xs:restriction base="t:B">{derived_attr}</xs:restriction></xs:complexContent></xs:complexType>"#
    )
}

#[test]
fn an_untyped_attribute_does_not_restrict_a_typed_one() {
    let globals = r#"<xs:attribute name="g"/><xs:attribute name="gi" type="xs:int"/>
  <xs:attributeGroup name="AG"><xs:attribute name="a"/></xs:attributeGroup>"#;
    for version in [XsdVersion::V1_0, XsdVersion::V1_1] {
        for (base, derived) in [
            (
                r#"<xs:attribute name="a" type="xs:int"/>"#,
                r#"<xs:attribute name="a"/>"#,
            ),
            (
                r#"<xs:attribute ref="t:gi"/>"#,
                r#"<xs:attribute ref="t:g"/>"#,
            ),
            (
                r#"<xs:attribute name="a" type="xs:int"/>"#,
                r#"<xs:attributeGroup ref="t:AG"/>"#,
            ),
        ] {
            let err = compile(version, &restriction(base, derived, globals))
                .err()
                .unwrap_or_else(|| panic!("{version:?}: {derived} restricting {base} compiled"));
            assert!(
                err.contains("derivation-ok-restriction"),
                "{version:?}: {err}"
            );
        }
        // The other way round, and the same type, are restrictions.
        for (base, derived) in [
            (
                r#"<xs:attribute name="a"/>"#,
                r#"<xs:attribute name="a" type="xs:int"/>"#,
            ),
            (r#"<xs:attribute name="a"/>"#, r#"<xs:attribute name="a"/>"#),
            (
                r#"<xs:attribute ref="t:g"/>"#,
                r#"<xs:attribute ref="t:g"/>"#,
            ),
            (
                r#"<xs:attribute name="a" type="xs:int"/>"#,
                r#"<xs:attribute name="a" type="xs:int"/>"#,
            ),
            (
                r#"<xs:attribute name="a" type="xs:int"/>"#,
                r#"<xs:attribute name="a" use="prohibited"/>"#,
            ),
        ] {
            assert!(
                compile(version, &restriction(base, derived, globals)).is_ok(),
                "{version:?}: {derived} restricting {base}: {:?}",
                compile(version, &restriction(base, derived, globals))
            );
        }
    }
}

/// XSD 1.1: an attribute a type declares must have a type validly
/// substitutable for the ·locally declared type· its name has within the
/// base, also where a restriction between them prohibited the name
/// (Derivation Valid (Extension) §3.4.6.2 clause 1.6, Derivation Valid
/// (Restriction, Complex) §3.4.6.3 clause 4); XSD 1.0 has no locally
/// declared type.
#[test]
fn a_prohibited_attribute_keeps_its_type_for_the_types_below() {
    let base = r#"<xs:attribute name="g" type="xs:string"/>
  <xs:attribute name="gi" type="xs:short"/>
  <xs:complexType name="B"><xs:attribute name="a" form="qualified" type="xs:int"/><xs:anyAttribute processContents="lax"/></xs:complexType>
  <xs:complexType name="R"><xs:complexContent><xs:restriction base="t:B"><xs:attribute name="a" form="qualified" use="prohibited"/><xs:anyAttribute processContents="lax"/></xs:restriction></xs:complexContent></xs:complexType>"#;
    let derived = |method: &str, attr: &str| {
        format!(
            r#"{base}<xs:complexType name="E"><xs:complexContent><xs:{method} base="t:R">{attr}<xs:anyAttribute processContents="lax"/></xs:{method}></xs:complexContent></xs:complexType>"#
        )
    };
    let string_a = r#"<xs:attribute name="a" form="qualified" type="xs:string"/>"#;
    let short_a = r#"<xs:attribute name="a" form="qualified" type="xs:short"/>"#;
    for method in ["extension", "restriction"] {
        let wrong = derived(method, string_a);
        assert!(
            compile(XsdVersion::V1_1, &wrong).is_err(),
            "1.1 {method}: {wrong}"
        );
        // xs:short is derived from xs:int.
        let right = derived(method, short_a);
        assert!(
            compile(XsdVersion::V1_1, &right).is_ok(),
            "1.1 {method}: {right}: {:?}",
            compile(XsdVersion::V1_1, &right)
        );
        // XSD 1.0 reads no locally declared type here.
        if method == "extension" {
            assert!(compile(XsdVersion::V1_0, &wrong).is_ok(), "1.0 {method}");
        }
    }
}

/// The same holds where `xs:redefine` restricts an attribute group: the
/// redefining group's uses must satisfy clause 3 of Derivation Valid
/// (Restriction, Complex) against the original's (src-redefine 7.2.2), and an
/// untyped declaration has `xs:anySimpleType`, not the original's type.
#[test]
fn a_redefined_attribute_group_does_not_drop_a_type() {
    let dir =
        std::path::Path::new(env!("CARGO_TARGET_TMPDIR")).join("restriction_untyped_attribute");
    let xs = r#"xmlns:xs="http://www.w3.org/2001/XMLSchema""#;
    let base = |attrs: &str| {
        format!(
            r#"<xs:schema {xs}><xs:attribute name="g" type="xs:int"/>
  <xs:attributeGroup name="G">{attrs}</xs:attributeGroup>
  <xs:element name="r"><xs:complexType><xs:attributeGroup ref="G"/></xs:complexType></xs:element>
</xs:schema>"#
        )
    };
    let main = |attrs: &str| {
        format!(
            r#"<xs:schema {xs}><xs:redefine schemaLocation="base.xsd">
  <xs:attributeGroup name="G">{attrs}</xs:attributeGroup>
</xs:redefine></xs:schema>"#
        )
    };
    let cases = [
        // (original, redefinition, compiles)
        (
            r#"<xs:attribute name="a" type="xs:int"/>"#,
            r#"<xs:attribute name="a"/>"#,
            false,
        ),
        (
            r#"<xs:attribute ref="g"/>"#,
            r#"<xs:attribute name="g"/>"#,
            false,
        ),
        (
            r#"<xs:attribute name="a" type="xs:int"/>"#,
            r#"<xs:attribute name="a" type="xs:short"/>"#,
            true,
        ),
        (
            r#"<xs:attribute name="a"/>"#,
            r#"<xs:attribute name="a"/>"#,
            true,
        ),
        (
            r#"<xs:attribute name="a"/>"#,
            r#"<xs:attribute name="a" type="xs:int"/>"#,
            true,
        ),
    ];
    for (i, (original, redefinition, compiles)) in cases.into_iter().enumerate() {
        let d = dir.join(format!("redefine-{i}"));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        std::fs::write(d.join("base.xsd"), base(original)).unwrap();
        std::fs::write(d.join("main.xsd"), main(redefinition)).unwrap();
        for version in [XsdVersion::V1_0, XsdVersion::V1_1] {
            let result = SchemaSetBuilder::with_version(version)
                .add("", &d.join("main.xsd").to_string_lossy())
                .and_then(|b| b.compile())
                .map(|_| ())
                .map_err(|e| e.to_string());
            assert_eq!(
                result.is_ok(),
                compiles,
                "{version:?}: {redefinition} redefining {original}: {result:?}"
            );
        }
    }
}
