//! Element Declarations Consistent for a model group definition that a
//! content model references only from inside a particle with minOccurs =
//! maxOccurs = 0.
//!
//! Such a particle "corresponds to no component at all" (Structures §3.7.2,
//! §3.8.2), so nothing in it belongs to the content model; but the referenced
//! definition's {model group} is a component of its own, and Element
//! Declarations Consistent (§3.8.6.3) holds for every model group: "If the
//! {particles} property contains, either directly, indirectly (that is,
//! within the {particles} property of a contained model group, recursively),
//! or ·implicitly·, two or more element declarations with the same expanded
//! name, then all their type definitions must be the same top-level
//! definition". A group whose two `e1` declarations have different types is
//! refused wherever the reference stands; one whose declarations agree is
//! accepted.

use xsd_schema::{SchemaSetBuilder, XsdVersion};

const XS: &str = r#"xmlns:xs="http://www.w3.org/2001/XMLSchema""#;
const Z: &str = r#"minOccurs="0" maxOccurs="0""#;

/// The group `g`: two `e1` declarations with different types (`bad`) or
/// with one type (`good`). A schema holds only the group it references.
const BAD: &str = r#"<xs:group name="g"><xs:sequence><xs:element name="e1" type="xs:int"/><xs:element name="e1" type="xs:string"/></xs:sequence></xs:group>"#;
const GOOD: &str = r#"<xs:group name="g"><xs:sequence><xs:element name="e1" type="xs:int"/><xs:element name="e1" type="xs:int"/></xs:sequence></xs:group>"#;

fn schema(content: &str, groups: &str) -> String {
    format!(
        r#"<xs:schema {XS}>
  {groups}
  <xs:complexType name="T">{content}</xs:complexType>
  <xs:element name="doc" type="T"/>
</xs:schema>"#
    )
}

fn compile(version: XsdVersion, text: &str) -> Result<(), String> {
    SchemaSetBuilder::with_version(version)
        .add_source(text, "file:///zero_compositor_group_reference_edc.xsd")
        .and_then(|b| b.compile())
        .map(|_| ())
        .map_err(|e| e.to_string())
}

/// The content models, each referencing the group `g`.
const SHAPES: &[(&str, &str)] = &[
    (
        "a zero sequence",
        r#"<xs:sequence><xs:sequence {z}><xs:group ref="{g}"/></xs:sequence><xs:element name="x"/></xs:sequence>"#,
    ),
    (
        "a zero choice",
        r#"<xs:sequence><xs:choice {z}><xs:group ref="{g}"/><xs:element name="y"/></xs:choice><xs:element name="x"/></xs:sequence>"#,
    ),
    (
        "a zero sequence inside a zero sequence",
        r#"<xs:sequence><xs:sequence {z}><xs:sequence {z}><xs:group ref="{g}"/></xs:sequence></xs:sequence><xs:element name="x"/></xs:sequence>"#,
    ),
    (
        "live compositors inside a zero sequence",
        r#"<xs:sequence><xs:sequence {z}><xs:choice><xs:sequence><xs:group ref="{g}"/></xs:sequence></xs:choice></xs:sequence><xs:element name="x"/></xs:sequence>"#,
    ),
    (
        "a zero sequence as the whole content",
        r#"<xs:sequence {z}><xs:group ref="{g}"/></xs:sequence>"#,
    ),
    (
        "a zero reference (the case checked since minOccurs = maxOccurs = 0 makes no component)",
        r#"<xs:sequence><xs:group ref="{g}" {z}/><xs:element name="x"/></xs:sequence>"#,
    ),
];

fn shape(template: &str) -> String {
    template.replace("{z}", Z).replace("{g}", "g")
}

fn versions() -> Vec<XsdVersion> {
    if cfg!(feature = "xsd11") {
        vec![XsdVersion::V1_0, XsdVersion::V1_1]
    } else {
        vec![XsdVersion::V1_0]
    }
}

#[test]
fn an_inconsistent_group_inside_a_zero_compositor_is_refused() {
    let mut wrong = Vec::new();
    for version in versions() {
        for (label, template) in SHAPES {
            match compile(version, &schema(&shape(template), BAD)) {
                Err(e) if e.contains("cos-element-consistent") => {}
                Err(e) => wrong.push(format!(
                    "{version:?} {label}: refused for another reason: {e}"
                )),
                Ok(()) => wrong.push(format!("{version:?} {label}: accepted")),
            }
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

#[test]
fn a_consistent_group_inside_a_zero_compositor_is_accepted() {
    let mut wrong = Vec::new();
    for version in versions() {
        for (label, template) in SHAPES {
            if let Err(e) = compile(version, &schema(&shape(template), GOOD)) {
                wrong.push(format!("{version:?} {label}: {e}"));
            }
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// XSD 1.1 only: an all group may hold group references and may have
/// `maxOccurs="0"`; and the type-table rule of Element Declarations
/// Consistent (a local declaration beside a lax or strict wildcard admitting
/// its name must have a type table equivalent to the top-level
/// declaration's).
#[cfg(feature = "xsd11")]
#[test]
fn xsd11_all_groups_and_type_tables_inside_a_zero_compositor() {
    let all_group = |second: &str| {
        format!(
            r#"<xs:group name="ga"><xs:all><xs:element name="e1" type="xs:int"/><xs:element name="{second}" type="xs:string"/></xs:all></xs:group>"#
        )
    };
    let table_group = |alternative: &str| {
        format!(
            r#"<xs:group name="gw"><xs:sequence><xs:element name="e1" type="xs:string">{alternative}</xs:element><xs:any processContents="lax"/></xs:sequence></xs:group>
  <xs:element name="e1" type="xs:string"/>"#
        )
    };
    let zero_all = format!(r#"<xs:all {Z}><xs:element name="x"/><xs:group ref="ga"/></xs:all>"#);
    let zero_seq = format!(
        r#"<xs:sequence><xs:sequence {Z}><xs:group ref="gw"/></xs:sequence><xs:element name="x"/></xs:sequence>"#
    );
    let cases = [
        (
            "a zero all, an inconsistent all group",
            schema(&zero_all, &all_group("e1")),
            false,
        ),
        (
            "a zero all, a consistent all group",
            schema(&zero_all, &all_group("e2")),
            true,
        ),
        (
            "a zero sequence, a type table unlike the global's",
            schema(
                &zero_seq,
                &table_group(r#"<xs:alternative test="@a" type="xs:token"/>"#),
            ),
            false,
        ),
        (
            "a zero sequence, no type table on either",
            schema(&zero_seq, &table_group("")),
            true,
        ),
    ];
    let mut wrong = Vec::new();
    for (label, text, accepted) in &cases {
        match (compile(XsdVersion::V1_1, text), accepted) {
            (Ok(()), true) => {}
            (Err(e), false) if e.contains("cos-element-consistent") => {}
            (result, _) => wrong.push(format!("{label}: {result:?}")),
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}
