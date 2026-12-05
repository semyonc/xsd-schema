//! Element Declarations Consistent for every model group definition, whether
//! a content model references it or not.
//!
//! The constraint is one on model groups (Structures §3.8.6.3: "If the
//! {particles} property contains, either directly, indirectly (that is,
//! within the {particles} property of a contained model group, recursively),
//! or ·implicitly·, two or more element declarations with the same expanded
//! name, then all their type definitions must be the same top-level
//! definition"), and a model group definition's {model group} is one, so a
//! definition no type uses is checked too.

use xsd_schema::{SchemaSetBuilder, XsdVersion};

const XS: &str = r#"xmlns:xs="http://www.w3.org/2001/XMLSchema""#;

fn compile(version: XsdVersion, text: &str) -> Result<(), String> {
    SchemaSetBuilder::with_version(version)
        .add_source(text, "file:///model_group_definition_edc.xsd")
        .and_then(|b| b.compile())
        .map(|_| ())
        .map_err(|e| e.to_string())
}

fn versions() -> Vec<XsdVersion> {
    if cfg!(feature = "xsd11") {
        vec![XsdVersion::V1_0, XsdVersion::V1_1]
    } else {
        vec![XsdVersion::V1_0]
    }
}

fn group(types: (&str, &str)) -> String {
    format!(
        r#"<xs:group name="g"><xs:sequence><xs:element name="e1" type="{}"/><xs:choice><xs:element name="e1" type="{}"/><xs:element name="e2"/></xs:choice></xs:sequence></xs:group>"#,
        types.0, types.1
    )
}

#[test]
fn an_unreferenced_model_group_definition_is_checked() {
    let mut wrong = Vec::new();
    for version in versions() {
        for (label, extra, refused) in [
            (
                "inconsistent, beside a type",
                r#"<xs:element name="doc" type="xs:string"/>"#,
                true,
            ),
            ("inconsistent, alone in the schema", "", true),
            (
                "consistent",
                r#"<xs:element name="doc" type="xs:string"/>"#,
                false,
            ),
        ] {
            let types = if refused {
                ("xs:int", "xs:string")
            } else {
                ("xs:int", "xs:int")
            };
            let text = format!(r#"<xs:schema {XS}>{}{extra}</xs:schema>"#, group(types));
            match (compile(version, &text), refused) {
                (Ok(()), false) => {}
                (Err(e), true) if e.contains("cos-element-consistent") => {}
                (result, _) => wrong.push(format!("{version:?} {label}: {result:?}")),
            }
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// XSD 1.1: the type-table rule (a local declaration beside a lax or strict
/// wildcard admitting its name has a type table equivalent to the top-level
/// declaration's) for an unreferenced definition too.
#[cfg(feature = "xsd11")]
#[test]
fn xsd11_an_unreferenced_definition_is_checked_for_type_tables() {
    let text = |alternative: &str| {
        format!(
            r#"<xs:schema {XS}>
  <xs:group name="gw"><xs:sequence><xs:element name="e1" type="xs:string">{alternative}</xs:element><xs:any processContents="lax"/></xs:sequence></xs:group>
  <xs:element name="e1" type="xs:string"/>
</xs:schema>"#
        )
    };
    let e = compile(
        XsdVersion::V1_1,
        &text(r#"<xs:alternative test="@a" type="xs:token"/>"#),
    )
    .expect_err("a type table unlike the global's");
    assert!(e.contains("cos-element-consistent"), "{e}");
    assert_eq!(compile(XsdVersion::V1_1, &text("")), Ok(()));
}
