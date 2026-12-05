//! XSD 1.1: the declarations of a group that `xs:redefine` redefines with a
//! reference to itself are contained in the content models that use it, so
//! they give an element a wildcard takes its ·locally declared type·.
//!
//! Structures §4.2.4, Individual Component Redefinition clause 2: the
//! redefining `<group>` corresponds to a single component, "except that if and
//! when a self-reference based on a ref [attribute] whose ·actual value· is the
//! same as the item's name plus target namespace is ·resolved·, a component
//! which corresponds to the top-level definition item of that name and the
//! appropriate kind in S2 is used". §3.4.4.1: the ·locally declared type· comes
//! from an element declaration "·contained· by CTD's content model, whether
//! ·directly·, ·indirectly·, or ·implicitly·". So after `g` = (`g`, `b`) over
//! `g` = (`a` of `xs:int`), a content model (`g`, any lax*) refuses
//! `<r><a>1</a><b/><a>x</a></r>`, as the same model written in place does.
//!
//! The other walks over a group's references read the self-reference the same
//! way, under XSD 1.0 and 1.1: Element Declarations Consistent, a restriction
//! of a type whose content uses the group, the placement of an all group, and
//! the public view of a content model.

use std::fs;
use std::path::{Path, PathBuf};

use xsd_schema::validation::{
    drive_navigator, drive_quick_xml, CollectingValidationSink, SchemaValidator, SchemaValidity,
    ValidationFlags,
};
use xsd_schema::{RoXmlNavigator, SchemaSet, SchemaSetBuilder, XsdVersion};

const XS: &str = r#"xmlns:xs="http://www.w3.org/2001/XMLSchema""#;

#[cfg(feature = "xsd11")]
fn compile(name: &str, files: &[(&str, String)]) -> SchemaSet {
    compile_in(XsdVersion::V1_1, name, files).unwrap_or_else(|e| panic!("{name}: {e}"))
}

fn compile_in(
    version: XsdVersion,
    name: &str,
    files: &[(&str, String)],
) -> Result<SchemaSet, String> {
    let dir: PathBuf = Path::new(env!("CARGO_TARGET_TMPDIR"))
        .join("redefined_group_local_declarations")
        .join(name);
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    for (file, text) in files {
        fs::write(dir.join(file), text).unwrap();
    }
    SchemaSetBuilder::with_version(version)
        .add("", &dir.join("main.xsd").to_string_lossy())
        .and_then(|b| b.compile())
        .map(|c| c.into_schema_set())
        .map_err(|e| e.to_string())
}

fn valid(ss: &SchemaSet, xml: &str, navigator: bool) -> bool {
    let v = SchemaValidator::new(ss, ValidationFlags::default());
    let (mut errors, mut warnings) = (Vec::new(), Vec::new());
    let validity = {
        let mut rt = v.start_run(CollectingValidationSink {
            errors: &mut errors,
            warnings: &mut warnings,
        });
        if navigator {
            let doc = roxmltree::Document::parse(xml).expect("well-formed");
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
fn plan_valid(ss: &SchemaSet, xml: &str) -> bool {
    use xsd_schema::plan;
    let (data, _) = plan::build(ss);
    let mut scratch = plan::Scratch::new();
    plan::check(data.as_ref(), xml.as_bytes(), &mut scratch) == plan::Verdict::Valid
}

fn check(name: &str, ss: &SchemaSet, rows: &[(&str, bool)]) {
    for &(xml, expected) in rows {
        for navigator in [false, true] {
            assert_eq!(
                valid(ss, xml, navigator),
                expected,
                "{name}: navigator {navigator}: {xml}"
            );
        }
        #[cfg(feature = "plan-build")]
        if plan_valid(ss, xml) {
            assert!(expected, "{name}: the tables answer Valid for {xml}");
        }
    }
}

const BASE: &str = r#"<xs:group name="g"><xs:sequence><xs:element name="a" type="xs:int"/></xs:sequence></xs:group>"#;

#[cfg(feature = "xsd11")]
fn root(process: &str) -> String {
    format!(
        r#"<xs:element name="r"><xs:complexType><xs:sequence><xs:group ref="g"/>
  <xs:any processContents="{process}" minOccurs="0" maxOccurs="unbounded"/></xs:sequence></xs:complexType></xs:element>"#
    )
}

fn redefine(location: &str, group: &str) -> String {
    format!(
        r#"<xs:redefine schemaLocation="{location}"><xs:group name="g"><xs:sequence>{group}</xs:sequence></xs:group></xs:redefine>"#
    )
}

#[cfg(feature = "xsd11")]
#[test]
fn the_original_declarations_give_the_locally_declared_type() {
    for process in ["lax", "strict"] {
        // (redefinition of g, the valid document, the invalid one)
        for (case, group, ok, bad) in [
            (
                "first",
                r#"<xs:group ref="g"/><xs:element name="b"/>"#,
                "<r><a>1</a><b/><a>2</a></r>",
                "<r><a>1</a><b/><a>x</a></r>",
            ),
            (
                "last",
                r#"<xs:element name="b"/><xs:group ref="g"/>"#,
                "<r><b/><a>1</a><a>2</a></r>",
                "<r><b/><a>1</a><a>x</a></r>",
            ),
            (
                "middle",
                r#"<xs:element name="c" minOccurs="0"/><xs:group ref="g"/><xs:element name="b"/>"#,
                "<r><a>1</a><b/><a>2</a></r>",
                "<r><a>1</a><b/><a>x</a></r>",
            ),
        ] {
            let name = format!("{case}-{process}");
            let ss = compile(
                &name,
                &[
                    ("base.xsd", format!("<xs:schema {XS}>{BASE}</xs:schema>")),
                    (
                        "main.xsd",
                        format!(
                            "<xs:schema {XS}>{}{}</xs:schema>",
                            redefine("base.xsd", group),
                            root(process)
                        ),
                    ),
                ],
            );
            check(&name, &ss, &[(ok, true), (bad, false)]);
        }
    }
}

#[cfg(feature = "xsd11")]
#[test]
fn two_levels_of_redefine() {
    for process in ["lax", "strict"] {
        let name = format!("two-levels-{process}");
        let ss = compile(
            &name,
            &[
                ("base.xsd", format!("<xs:schema {XS}>{BASE}</xs:schema>")),
                (
                    "mid.xsd",
                    format!(
                        "<xs:schema {XS}>{}</xs:schema>",
                        redefine("base.xsd", r#"<xs:group ref="g"/><xs:element name="b"/>"#)
                    ),
                ),
                (
                    "main.xsd",
                    format!(
                        "<xs:schema {XS}>{}{}</xs:schema>",
                        redefine("mid.xsd", r#"<xs:group ref="g"/><xs:element name="c"/>"#),
                        root(process)
                    ),
                ),
            ],
        );
        check(
            &name,
            &ss,
            &[
                ("<r><a>1</a><b/><c/><a>2</a></r>", true),
                ("<r><a>1</a><b/><c/><a>x</a></r>", false),
            ],
        );
    }
}

#[cfg(feature = "xsd11")]
#[test]
fn through_an_extension() {
    for process in ["lax", "strict"] {
        let name = format!("extension-{process}");
        let main = format!(
            r#"<xs:schema {XS}>{}
  <xs:complexType name="B"><xs:sequence><xs:group ref="g"/></xs:sequence></xs:complexType>
  <xs:complexType name="E"><xs:complexContent><xs:extension base="B"><xs:sequence>
    <xs:any processContents="{process}" minOccurs="0" maxOccurs="unbounded"/></xs:sequence></xs:extension></xs:complexContent></xs:complexType>
  <xs:element name="r" type="E"/></xs:schema>"#,
            redefine("base.xsd", r#"<xs:group ref="g"/><xs:element name="b"/>"#)
        );
        let ss = compile(
            &name,
            &[
                ("base.xsd", format!("<xs:schema {XS}>{BASE}</xs:schema>")),
                ("main.xsd", main),
            ],
        );
        check(
            &name,
            &ss,
            &[
                ("<r><a>1</a><b/><a>2</a></r>", true),
                ("<r><a>1</a><b/><a>x</a></r>", false),
            ],
        );
    }
}

/// The same content model written in place, for comparison.
#[cfg(feature = "xsd11")]
#[test]
fn the_same_model_in_place() {
    let ss = compile(
        "in-place",
        &[(
            "main.xsd",
            format!(
                r#"<xs:schema {XS}><xs:group name="g"><xs:sequence><xs:element name="a" type="xs:int"/><xs:element name="b"/></xs:sequence></xs:group>{}</xs:schema>"#,
                root("lax")
            ),
        )],
    );
    check(
        "in-place",
        &ss,
        &[
            ("<r><a>1</a><b/><a>2</a></r>", true),
            ("<r><a>1</a><b/><a>x</a></r>", false),
        ],
    );
}

fn base_and_main(group: &str, rest: &str) -> Vec<(&'static str, String)> {
    vec![
        ("base.xsd", format!("<xs:schema {XS}>{BASE}</xs:schema>")),
        (
            "main.xsd",
            format!(
                "<xs:schema {XS}>{}{rest}</xs:schema>",
                redefine("base.xsd", group)
            ),
        ),
    ]
}

/// Element Declarations Consistent (§3.8.6.3) sees the original's `a`:
/// `a` of `xs:int` and `a` of `xs:string` in one content model is refused.
#[test]
fn element_declarations_consistent_sees_the_original() {
    for version in [XsdVersion::V1_0, XsdVersion::V1_1] {
        let files = base_and_main(
            r#"<xs:group ref="g"/><xs:element name="a" type="xs:string"/>"#,
            r#"<xs:element name="r"><xs:complexType><xs:group ref="g"/></xs:complexType></xs:element>"#,
        );
        let result = compile_in(version, &format!("edc-{version:?}"), &files);
        assert!(result.is_err(), "{version:?}: compiled");
        let files = base_and_main(
            r#"<xs:group ref="g"/><xs:element name="a" type="xs:int"/>"#,
            r#"<xs:element name="r"><xs:complexType><xs:group ref="g"/></xs:complexType></xs:element>"#,
        );
        let result = compile_in(version, &format!("edc-same-{version:?}"), &files);
        assert!(result.is_ok(), "{version:?}: {result:?}");
    }
}

/// A restriction of a type whose content uses the group is checked against
/// the original's particles: `a` of `xs:short` restricts `a` of `xs:int`,
/// `a` of `xs:string` does not.
#[test]
fn a_restriction_reads_the_original_particles() {
    for version in [XsdVersion::V1_0, XsdVersion::V1_1] {
        for (a_type, compiles) in [("xs:short", true), ("xs:string", false)] {
            let files = base_and_main(
                r#"<xs:group ref="g"/><xs:element name="b" minOccurs="0"/>"#,
                &format!(
                    r#"<xs:complexType name="B"><xs:group ref="g"/></xs:complexType>
  <xs:complexType name="R"><xs:complexContent><xs:restriction base="B"><xs:sequence>
    <xs:element name="a" type="{a_type}"/></xs:sequence></xs:restriction></xs:complexContent></xs:complexType>"#
                ),
            );
            let result = compile_in(
                version,
                &format!("restriction-{a_type}-{version:?}"),
                &files,
            );
            assert_eq!(result.is_ok(), compiles, "{version:?} {a_type}: {result:?}");
        }
    }
}

/// An all group reached through the self-reference is nested in a sequence:
/// refused (XSD 1.0 §3.8.6; 1.1 §3.8.6.2 All Group Limited).
#[test]
fn an_original_all_group_is_not_nested() {
    for version in [XsdVersion::V1_0, XsdVersion::V1_1] {
        let files = vec![
            (
                "base.xsd",
                format!(
                    r#"<xs:schema {XS}><xs:group name="g"><xs:all><xs:element name="a"/></xs:all></xs:group></xs:schema>"#
                ),
            ),
            (
                "main.xsd",
                format!(
                    r#"<xs:schema {XS}>{}<xs:complexType name="C"><xs:group ref="g"/></xs:complexType></xs:schema>"#,
                    redefine("base.xsd", r#"<xs:group ref="g"/><xs:element name="b"/>"#)
                ),
            ),
        ];
        let result = compile_in(version, &format!("all-{version:?}"), &files);
        assert!(result.is_err(), "{version:?}: compiled");
    }
}

/// An attribute group redefined with a reference to itself keeps the
/// original's attribute uses (§4.2.4 clause 2 for `<attributeGroup>`).
#[test]
fn a_redefined_attribute_group_keeps_the_original_uses() {
    for version in [XsdVersion::V1_0, XsdVersion::V1_1] {
        let files = vec![
            (
                "base.xsd",
                format!(
                    r#"<xs:schema {XS}><xs:attributeGroup name="ag"><xs:attribute name="a" type="xs:int"/></xs:attributeGroup></xs:schema>"#
                ),
            ),
            (
                "main.xsd",
                format!(
                    r#"<xs:schema {XS}><xs:redefine schemaLocation="base.xsd"><xs:attributeGroup name="ag"><xs:attributeGroup ref="ag"/><xs:attribute name="b"/></xs:attributeGroup></xs:redefine>
  <xs:element name="r"><xs:complexType><xs:attributeGroup ref="ag"/></xs:complexType></xs:element></xs:schema>"#
                ),
            ),
        ];
        let ss = compile_in(version, &format!("attribute-group-{version:?}"), &files).unwrap();
        check(
            &format!("attribute-group-{version:?}"),
            &ss,
            &[(r#"<r a="1" b="x"/>"#, true), (r#"<r a="x"/>"#, false)],
        );
    }
}

/// The public view of a content model shows the original group under the
/// self-reference, not a recursive reference.
#[test]
fn the_content_model_view_shows_the_original() {
    for version in [XsdVersion::V1_0, XsdVersion::V1_1] {
        let files = base_and_main(
            r#"<xs:group ref="g"/><xs:element name="b"/>"#,
            r#"<xs:complexType name="C"><xs:group ref="g"/></xs:complexType>"#,
        );
        let ss = compile_in(version, &format!("view-{version:?}"), &files).unwrap();
        let ct = xsd_schema::find_complex_type(&ss, None, "C").expect("C");
        let report = xsd_schema::inspect_content_model(&ss, ct).expect("compiles");
        let authored = format!("{:?}", report.authored);
        assert!(
            !authored.contains("recursive: true"),
            "{version:?}: {authored}"
        );
        assert_eq!(
            authored.matches("GroupRef(GroupRefView").count(),
            2,
            "{version:?}: {authored}"
        );
        assert!(authored.contains(r#"name: "a""#), "{version:?}: {authored}");
    }
}

/// src-redefine 6.2.2 over a chain: when the original is itself a
/// redefinition that refers to itself, that reference is its own original,
/// not the group under check (`base` g = (a); `m1` g = (g, b); `main` g =
/// (a, b) restricts (a, b)).
#[test]
fn a_restriction_over_a_self_referencing_original() {
    for version in [XsdVersion::V1_0, XsdVersion::V1_1] {
        for (model, compiles) in [
            (
                r#"<xs:element name="a" type="xs:int"/><xs:element name="b"/>"#,
                true,
            ),
            (
                r#"<xs:element name="a" type="xs:short"/><xs:element name="b"/>"#,
                true,
            ),
            (
                r#"<xs:element name="a" type="xs:string"/><xs:element name="b"/>"#,
                false,
            ),
            (
                r#"<xs:element name="a" type="xs:int"/><xs:element name="b"/><xs:element name="b"/>"#,
                false,
            ),
        ] {
            let files = vec![
                ("base.xsd", format!("<xs:schema {XS}>{BASE}</xs:schema>")),
                (
                    "m1.xsd",
                    format!(
                        "<xs:schema {XS}>{}</xs:schema>",
                        redefine("base.xsd", r#"<xs:group ref="g"/><xs:element name="b"/>"#)
                    ),
                ),
                (
                    "main.xsd",
                    format!(
                        r#"<xs:schema {XS}>{}<xs:element name="r"><xs:complexType><xs:group ref="g"/></xs:complexType></xs:element></xs:schema>"#,
                        redefine("m1.xsd", model)
                    ),
                ),
            ];
            let result = compile_in(version, &format!("chain-restriction-{version:?}"), &files);
            assert_eq!(result.is_ok(), compiles, "{version:?} {model}: {result:?}");
        }
    }
}

/// A self-reference is the group's name plus its target namespace (src-
/// redefine 6.1, 7.1): a group or attribute group of the same local name in
/// another namespace is no self-reference — neither counted against 6.1.1 /
/// 7.1, nor a reason to skip the restriction check of 6.2.2 / 7.2.2.
#[test]
fn a_self_reference_is_name_and_namespace() {
    let other = r#"<xs:schema xmlns:xs="http://www.w3.org/2001/XMLSchema" targetNamespace="urn:o">
  <xs:group name="g"><xs:sequence><xs:element name="x"/></xs:sequence></xs:group>
  <xs:attributeGroup name="ag"><xs:attribute name="x"/></xs:attributeGroup></xs:schema>"#;
    let base = r#"<xs:schema xmlns:xs="http://www.w3.org/2001/XMLSchema" targetNamespace="urn:t">
  <xs:group name="g"><xs:sequence><xs:element name="a" type="xs:int"/></xs:sequence></xs:group>
  <xs:attributeGroup name="ag"><xs:attribute name="a" type="xs:int"/></xs:attributeGroup></xs:schema>"#;
    let main = |content: &str| {
        format!(
            r#"<xs:schema xmlns:xs="http://www.w3.org/2001/XMLSchema" xmlns:t="urn:t" xmlns:o="urn:o" targetNamespace="urn:t">
  <xs:import namespace="urn:o" schemaLocation="o.xsd"/>
  <xs:redefine schemaLocation="baset.xsd">{content}</xs:redefine></xs:schema>"#
        )
    };
    for version in [XsdVersion::V1_0, XsdVersion::V1_1] {
        for (content, compiles) in [
            (
                r#"<xs:group name="g"><xs:sequence><xs:group ref="t:g"/><xs:group ref="o:g"/><xs:element name="b"/></xs:sequence></xs:group>"#,
                true,
            ),
            (
                r#"<xs:group name="g"><xs:sequence><xs:group ref="o:g"/><xs:element name="b"/></xs:sequence></xs:group>"#,
                false,
            ),
            (
                r#"<xs:attributeGroup name="ag"><xs:attributeGroup ref="t:ag"/><xs:attributeGroup ref="o:ag"/><xs:attribute name="b"/></xs:attributeGroup>"#,
                true,
            ),
            (
                r#"<xs:attributeGroup name="ag"><xs:attributeGroup ref="o:ag"/><xs:attribute name="b"/></xs:attributeGroup>"#,
                false,
            ),
        ] {
            let files = vec![
                ("o.xsd", other.to_string()),
                ("baset.xsd", base.to_string()),
                ("main.xsd", main(content)),
            ];
            let result = compile_in(version, &format!("namespace-{version:?}"), &files);
            assert_eq!(
                result.is_ok(),
                compiles,
                "{version:?} {content}: {result:?}"
            );
        }
    }
}
