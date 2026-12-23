//! `xs:redefine` of an attribute group keeps a `fixed` value when the
//! redefining use has a fixed value *equal* to the original's — compared as
//! values of the type, not as text — under XSD 1.0 and 1.1, as a complex
//! type restriction does.
//!
//! Structures 1.1 §4.2.4, src-redefine 7.2.2: the redefining group's
//! {attribute uses} and {attribute wildcard} "viewed as the {attribute uses}
//! and {attribute wildcard} of a Complex Type Definition and the {attribute
//! uses} and {attribute wildcard} of that attribute group definition in S2
//! viewed as the {attribute uses} and {attribute wildcard} of the {base type
//! definition} satisfy clause 3 of Derivation Valid (Restriction, Complex)
//! (§3.4.6.3)", whose clause 3 asks that "B's ·default binding· for A
//! ·subsumes· that defined by T", and an attribute use G subsumes S (the
//! subsumption of default bindings, clause 5.2) when "5.2.1 GVC is ·absent· or has {variety} default. 5.2.2
//! SVC.{variety} = fixed and SVC.{value} is equal or identical to
//! GVC.{value}." `1` and `01` are one `xs:int`; `p:x` and `q:x` with `p` and
//! `q` bound to one namespace are one `xs:QName` (Datatypes §3.3.18); `x` and
//! `" x"` are one `xs:token`. Two literals spelled alike are not one value
//! when their prefixes are bound to different namespaces.

use xsd_schema::{SchemaSetBuilder, XsdVersion};

const XS: &str = r#"xmlns:xs="http://www.w3.org/2001/XMLSchema""#;

/// The original group `G` with `original` in `base.xsd` (whose `p` is bound
/// to `urn:x`), redefined with `redefinition` in `main.xsd` (whose `q` is
/// bound to `urn:x` and `p` to `main_p`); `Ok` when the set compiles.
fn compile(
    dir: &std::path::Path,
    version: XsdVersion,
    original: &str,
    redefinition: &str,
    main_p: &str,
) -> Result<(), String> {
    let base = format!(
        r#"<xs:schema {XS} xmlns:p="urn:x">
  <xs:attributeGroup name="G">{original}</xs:attributeGroup>
  <xs:element name="r"><xs:complexType><xs:attributeGroup ref="G"/></xs:complexType></xs:element>
</xs:schema>"#
    );
    let main = format!(
        r#"<xs:schema {XS} xmlns:q="urn:x" xmlns:p="{main_p}"><xs:redefine schemaLocation="base.xsd">
  <xs:attributeGroup name="G">{redefinition}</xs:attributeGroup>
</xs:redefine></xs:schema>"#
    );
    let _ = std::fs::remove_dir_all(dir);
    std::fs::create_dir_all(dir).unwrap();
    std::fs::write(dir.join("base.xsd"), base).unwrap();
    std::fs::write(dir.join("main.xsd"), main).unwrap();
    SchemaSetBuilder::with_version(version)
        .add("", &dir.join("main.xsd").to_string_lossy())
        .and_then(|b| b.compile())
        .map(|_| ())
        .map_err(|e| e.to_string())
}

#[test]
fn a_fixed_value_is_compared_as_a_value() {
    let dir = std::path::Path::new(env!("CARGO_TARGET_TMPDIR"))
        .join("redefine_attribute_group_fixed_value");
    // (type, original's value constraint, redefinition's, the binding of `p`
    // in main.xsd, compiles)
    let cases = [
        // The same value written another way: equal.
        ("xs:int", r#"fixed="1""#, r#"fixed="01""#, "urn:x", true),
        (
            "xs:QName",
            r#"fixed="p:x""#,
            r#"fixed="q:x""#,
            "urn:x",
            true,
        ),
        ("xs:token", r#"fixed="x""#, r#"fixed=" x""#, "urn:x", true),
        // The same text, as before.
        ("xs:int", r#"fixed="1""#, r#"fixed="1""#, "urn:x", true),
        (
            "xs:QName",
            r#"fixed="p:x""#,
            r#"fixed="p:x""#,
            "urn:x",
            true,
        ),
        // Another value: refused.
        ("xs:int", r#"fixed="1""#, r#"fixed="2""#, "urn:x", false),
        ("xs:token", r#"fixed="x""#, r#"fixed="y""#, "urn:x", false),
        // The same text with `p` bound to another namespace: another value.
        (
            "xs:QName",
            r#"fixed="p:x""#,
            r#"fixed="p:x""#,
            "urn:y",
            false,
        ),
        // `fixed` relaxed to `default`, or dropped (the W3C `schM10` case).
        (
            "xs:string",
            r#"fixed="abc""#,
            r#"default="abc""#,
            "urn:x",
            false,
        ),
        ("xs:string", r#"fixed="abc""#, "", "urn:x", false),
    ];
    let mut failures = Vec::new();
    for (i, (ty, original, redefinition, main_p, compiles)) in cases.into_iter().enumerate() {
        let original = format!(r#"<xs:attribute name="a" type="{ty}" {original}/>"#);
        let redefinition = format!(r#"<xs:attribute name="a" type="{ty}" {redefinition}/>"#);
        for version in [XsdVersion::V1_0, XsdVersion::V1_1] {
            let d = dir.join(format!("case-{i}-{version:?}"));
            let result = compile(&d, version, &original, &redefinition, main_p);
            if result.is_ok() != compiles {
                failures.push(format!(
                    "{version:?}: {redefinition} (p = {main_p}) redefining {original}: \
                     expected compiles={compiles}, got {result:?}"
                ));
            }
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

/// The W3C `schM10` fixture's shape — `fixed="abc"` relaxed to
/// `default="abc"` beside an untyped attribute — is still refused, by the
/// redefine check.
#[test]
fn the_schm10_relaxation_is_still_refused() {
    let dir =
        std::path::Path::new(env!("CARGO_TARGET_TMPDIR")).join("redefine_attribute_group_schm10");
    for version in [XsdVersion::V1_0, XsdVersion::V1_1] {
        let err = compile(
            &dir.join(format!("{version:?}")),
            version,
            r#"<xs:attribute name="a1"/><xs:attribute name="a2" type="xs:string" fixed="abc"/>"#,
            r#"<xs:attribute name="a1"/><xs:attribute name="a2" type="xs:string" default="abc"/>"#,
            "urn:x",
        )
        .expect_err("schM10 compiled");
        assert!(err.contains("fixed"), "{version:?}: {err}");
    }
}
