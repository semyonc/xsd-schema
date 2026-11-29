//! Both content types mixed, or both element-only, read from the content
//! types and not from the types' `mixed` flags.
//!
//! XSD 1.0 §3.4.6 Derivation Valid (Extension) (cos-ct-extends): "1.4.2 The
//! {content type} of both the {base type definition} and the complex type
//! definition itself must be empty. 1.4.3 All of the following must be true:
//! 1.4.3.1 The {content type} of the complex type definition itself must
//! specify a particle. 1.4.3.2 One of the following must be true: 1.4.3.2.1
//! The {content type} of the {base type definition} must be empty. 1.4.3.2.2
//! All of the following must be true: 1.4.3.2.2.1 Both {content type}s must be
//! mixed or both must be element-only." Structures 1.1 §3.4.6.2 says the same
//! of the {variety}s. A mixed type without a particle has a mixed content type
//! (its particle is an empty sequence), and an extension without content of
//! its own has its base's content type.
//!
//! Element Default Valid (Immediate) clause 2.1: a complex type's "{content
//! type} must be a simple type definition or mixed" for a `default` or `fixed`
//! value: again the content type.
//!
//! `V`/`I` per document; `REFUSED` a schema error.

use xsd_schema::validation::{
    drive_quick_xml, CollectingValidationSink, SchemaValidator, SchemaValidity, ValidationFlags,
};
use xsd_schema::{SchemaSet, SchemaSetBuilder, XsdVersion};

const XS: &str = r#"xmlns:xs="http://www.w3.org/2001/XMLSchema""#;

fn compile(version: XsdVersion, text: &str) -> Result<SchemaSet, String> {
    SchemaSetBuilder::with_version(version)
        .add_source(text, "file:///extension_mixed_parity.xsd")
        .and_then(|b| b.compile())
        .map(|c| c.into_schema_set())
        .map_err(|e| e.to_string())
}

fn versions() -> Vec<XsdVersion> {
    if cfg!(feature = "xsd11") {
        vec![XsdVersion::V1_0, XsdVersion::V1_1]
    } else {
        vec![XsdVersion::V1_0]
    }
}

fn verdict(ss: &SchemaSet, xml: &str) -> char {
    let v = SchemaValidator::new(ss, ValidationFlags::default());
    let (mut errors, mut warnings) = (Vec::new(), Vec::new());
    let mut rt = v.start_run(CollectingValidationSink {
        errors: &mut errors,
        warnings: &mut warnings,
    });
    let root = drive_quick_xml(xml.as_bytes(), &mut rt, ss)
        .expect("drive")
        .root_validity;
    drop(rt);
    match (root, errors.is_empty()) {
        (Some(SchemaValidity::Valid), true) => 'V',
        (Some(SchemaValidity::Invalid), false) => 'I',
        _ => '?',
    }
}

/// `name` extends `base` by `body`, mixed if `mixed`.
fn ext(name: &str, base: &str, mixed: bool, body: &str) -> String {
    let m = if mixed { r#" mixed="true""# } else { "" };
    format!(
        r#"<xs:complexType name="{name}"{m}><xs:complexContent><xs:extension base="{base}">{body}</xs:extension></xs:complexContent></xs:complexType>"#
    )
}

fn schema(defs: &str) -> String {
    format!(r#"<xs:schema {XS}>{defs}<xs:element name="doc" type="T"/></xs:schema>"#)
}

const SEQ_E1: &str = r#"<xs:sequence><xs:element name="e1"/></xs:sequence>"#;
const SEQ_E2: &str = r#"<xs:sequence><xs:element name="e2"/></xs:sequence>"#;
/// The documents of the rows that extend by sequence(e1).
const DOCS: &[&str] = &[
    "<doc/>",
    "<doc><e1/></doc>",
    "<doc>t<e1/>t</doc>",
    "<doc>t</doc>",
];
/// The documents of the rows whose base is mixed sequence(e1?) and whose
/// extension adds sequence(e2).
const DOCS_E1_E2: &[&str] = &[
    "<doc/>",
    "<doc><e1/><e2/></doc>",
    "<doc>t<e2/></doc>",
    "<doc><e1/></doc>",
];

#[test]
fn the_parity_of_an_extension_is_read_from_the_content_types() {
    let b0_mixed = r#"<xs:complexType name="B0" mixed="true"><xs:sequence><xs:element name="e1" minOccurs="0"/></xs:sequence></xs:complexType>"#;
    let rows: Vec<(&str, String, &[&str], &str)> = vec![
        // A mixed base without a particle is mixed.
        (
            "a mixed base without content, extended by sequence(e1), not mixed",
            schema(&format!(
                r#"<xs:complexType name="B" mixed="true"/>{}"#,
                ext("T", "B", false, SEQ_E1)
            )),
            DOCS,
            "REFUSED",
        ),
        (
            "a mixed base without content, extended by choice(e1 | e2), not mixed",
            schema(&format!(
                r#"<xs:complexType name="B" mixed="true"/>{}"#,
                ext(
                    "T",
                    "B",
                    false,
                    r#"<xs:choice><xs:element name="e1"/><xs:element name="e2"/></xs:choice>"#
                )
            )),
            DOCS,
            "REFUSED",
        ),
        (
            "a mixed base with attributes only, extended by sequence(e1), not mixed",
            schema(&format!(
                r#"<xs:complexType name="B" mixed="true"><xs:attribute name="a"/></xs:complexType>{}"#,
                ext("T", "B", false, SEQ_E1)
            )),
            DOCS,
            "REFUSED",
        ),
        (
            "a mixed base without content, extended by sequence(e1), mixed (control)",
            schema(&format!(
                r#"<xs:complexType name="B" mixed="true"/>{}"#,
                ext("T", "B", true, SEQ_E1)
            )),
            DOCS,
            "IVVI",
        ),
        // A base with empty content takes any extension (clause 1.4.3.2.1).
        (
            "control: a base without content, extended by sequence(e1), mixed",
            schema(&format!(
                r#"<xs:complexType name="B"/>{}"#,
                ext("T", "B", true, SEQ_E1)
            )),
            DOCS,
            "IVVI",
        ),
        (
            "a base <xs:sequence/>, extended by sequence(e1), mixed",
            schema(&format!(
                r#"<xs:complexType name="B"><xs:sequence/></xs:complexType>{}"#,
                ext("T", "B", true, SEQ_E1)
            )),
            DOCS,
            "IVVI",
        ),
        (
            "a base <xs:sequence/>, extended by all(e1), mixed",
            schema(&format!(
                r#"<xs:complexType name="B"><xs:sequence/></xs:complexType>{}"#,
                ext(
                    "T",
                    "B",
                    true,
                    r#"<xs:all><xs:element name="e1"/></xs:all>"#
                )
            )),
            DOCS,
            "IVVI",
        ),
        // A middle type without content of its own has its base's content type.
        (
            "mixed sequence(e1?), extended by nothing, then by sequence(e2), not mixed",
            schema(&format!(
                "{b0_mixed}{}{}",
                ext("B1", "B0", false, ""),
                ext("T", "B1", false, SEQ_E2)
            )),
            DOCS_E1_E2,
            "REFUSED",
        ),
        (
            "mixed sequence(e1?), extended by <xs:sequence/>, then by sequence(e2), not mixed",
            schema(&format!(
                "{b0_mixed}{}{}",
                ext("B1", "B0", false, "<xs:sequence/>"),
                ext("T", "B1", false, SEQ_E2)
            )),
            DOCS_E1_E2,
            "REFUSED",
        ),
        (
            "mixed sequence(e1?), extended by nothing, then by sequence(e2), mixed",
            schema(&format!(
                "{b0_mixed}{}{}",
                ext("B1", "B0", false, ""),
                ext("T", "B1", true, SEQ_E2)
            )),
            DOCS_E1_E2,
            "IVVI",
        ),
        // Controls.
        (
            "control: element-only sequence(e1?), extended by sequence(e2), not mixed",
            schema(&format!(
                r#"<xs:complexType name="B"><xs:sequence><xs:element name="e1" minOccurs="0"/></xs:sequence></xs:complexType>{}"#,
                ext("T", "B", false, SEQ_E2)
            )),
            DOCS_E1_E2,
            "IVII",
        ),
        (
            "control: element-only sequence(e1?), extended by sequence(e2), mixed",
            schema(&format!(
                r#"<xs:complexType name="B"><xs:sequence><xs:element name="e1" minOccurs="0"/></xs:sequence></xs:complexType>{}"#,
                ext("T", "B", true, SEQ_E2)
            )),
            DOCS_E1_E2,
            "REFUSED",
        ),
        (
            "control: element-only sequence(e1?), extended by nothing, mixed",
            schema(&format!(
                r#"<xs:complexType name="B"><xs:sequence><xs:element name="e1" minOccurs="0"/></xs:sequence></xs:complexType>{}"#,
                ext("T", "B", true, "")
            )),
            DOCS_E1_E2,
            "REFUSED",
        ),
    ];
    let mut wrong = Vec::new();
    for version in versions() {
        for (label, text, docs, want) in &rows {
            match (compile(version, text), *want == "REFUSED") {
                (Err(e), true) => {
                    if !e.contains("cos-ct-extends") {
                        wrong.push(format!(
                            "{version:?} {label}: refused for another reason: {e}"
                        ));
                    }
                }
                (Ok(_), true) => wrong.push(format!("{version:?} {label}: accepted")),
                (Err(e), false) => wrong.push(format!("{version:?} {label}: refused: {e}")),
                (Ok(ss), false) => {
                    let got: String = docs.iter().map(|d| verdict(&ss, d)).collect();
                    if got != *want {
                        wrong.push(format!("{version:?} {label}: {got}, want {want}"));
                    }
                }
            }
        }
    }
    assert!(
        wrong.is_empty(),
        "{} wrong:\n{}",
        wrong.len(),
        wrong.join("\n")
    );
}

#[test]
fn a_default_value_follows_the_content_type() {
    let mixed_base = r#"<xs:complexType name="B0" mixed="true"><xs:sequence><xs:element name="e1" minOccurs="0"/></xs:sequence></xs:complexType>"#;
    let with_default = |defs: &str| {
        format!(
            r#"<xs:schema {XS}>{defs}<xs:element name="doc" type="T" default="x"/></xs:schema>"#
        )
    };
    let mut wrong = Vec::new();
    for version in versions() {
        // An extension of a mixed base by nothing (or attributes) is mixed.
        for (label, defs) in [
            (
                "an extension by nothing",
                format!("{mixed_base}{}", ext("T", "B0", false, "")),
            ),
            (
                "an extension by attributes only",
                format!(
                    "{mixed_base}{}",
                    ext("T", "B0", false, r#"<xs:attribute name="a"/>"#)
                ),
            ),
        ] {
            match compile(version, &with_default(&defs)) {
                Ok(ss) => {
                    if verdict(&ss, "<doc/>") != 'V' {
                        wrong.push(format!("{version:?} {label}: <doc/> not valid"));
                    }
                }
                Err(e) => wrong.push(format!("{version:?} {label}: refused: {e}")),
            }
        }
        // Controls: element-only content takes no default.
        let element_only = r#"<xs:complexType name="T"><xs:sequence><xs:element name="e1" minOccurs="0"/></xs:sequence></xs:complexType>"#;
        match compile(version, &with_default(element_only)) {
            Err(e) if e.contains("src-element") => {}
            result => wrong.push(format!(
                "{version:?} element-only with a default: {:?}",
                result.map(|_| ())
            )),
        }
    }
    assert!(
        wrong.is_empty(),
        "{} wrong:\n{}",
        wrong.len(),
        wrong.join("\n")
    );
}

/// Rows of a schema, its documents and the verdicts (`V`/`I` per document),
/// or `REFUSED:` and the constraint the schema error names.
type Rows<'a> = [(&'a str, String, &'a [&'a str], &'a str)];

fn check_rows(versions: &[XsdVersion], rows: &Rows<'_>) -> Vec<String> {
    let mut wrong = Vec::new();
    for &version in versions {
        for (label, text, docs, want) in rows {
            match (compile(version, text), want.strip_prefix("REFUSED:")) {
                (Err(e), Some(code)) => {
                    if !e.contains(code) {
                        wrong.push(format!("{version:?} {label}: refused, not {code}: {e}"));
                    }
                }
                (Ok(_), Some(_)) => wrong.push(format!("{version:?} {label}: accepted")),
                (Err(e), None) => wrong.push(format!("{version:?} {label}: refused: {e}")),
                (Ok(ss), None) => {
                    let got: String = docs.iter().map(|d| verdict(&ss, d)).collect();
                    if got != *want {
                        wrong.push(format!("{version:?} {label}: {got}, want {want}"));
                    }
                }
            }
        }
    }
    wrong
}

fn assert_none_wrong(wrong: Vec<String>) {
    assert!(
        wrong.is_empty(),
        "{} wrong:\n{}",
        wrong.len(),
        wrong.join("\n")
    );
}

/// Structures 1.1 §3.4.2.3.3: an extension whose effective content is empty
/// has its base's content type when that is element-only or mixed (clause
/// 4.2.2), and open content keeps "The {variety} of the ·explicit content
/// type· if it's not empty; otherwise element-only" (clause 6.2). A mixed base
/// stays mixed under an extension that adds open content only, its own
/// `<xs:openContent>` or a `<xs:defaultOpenContent appliesToEmpty="true">`.
#[cfg(feature = "xsd11")]
#[test]
fn open_content_keeps_the_base_variety() {
    let default_oc = r#"<xs:defaultOpenContent appliesToEmpty="true" mode="interleave"><xs:any processContents="lax"/></xs:defaultOpenContent>"#;
    let b_mixed_e1 = r#"<xs:complexType name="B" mixed="true"><xs:sequence><xs:element name="e1" minOccurs="0"/></xs:sequence></xs:complexType>"#;
    let docs5: &[&str] = &[
        "<doc/>",
        "<doc>t</doc>",
        "<doc><e1/></doc>",
        "<doc>t<e1/>t</doc>",
        "<doc><x/></doc>",
    ];
    let docs3: &[&str] = &["<doc/>", "<doc>t</doc>", "<doc>t<x/>t</doc>"];
    let rows: Vec<(&str, String, &[&str], &str)> = vec![
        (
            "a default open content, a mixed base extended by an attribute",
            schema(&format!(
                "{default_oc}{b_mixed_e1}{}",
                ext("T", "B", false, r#"<xs:attribute name="a"/>"#)
            )),
            docs5,
            "VVVVV",
        ),
        (
            "a default open content, a mixed base extended by nothing",
            schema(&format!(
                "{default_oc}{b_mixed_e1}{}",
                ext("T", "B", false, "")
            )),
            docs5,
            "VVVVV",
        ),
        (
            "a mixed base extended by its own interleave open content",
            schema(&format!(
                "{b_mixed_e1}{}",
                ext(
                    "T",
                    "B",
                    false,
                    r#"<xs:openContent mode="interleave"><xs:any processContents="lax"/></xs:openContent>"#
                )
            )),
            docs5,
            "VVVVV",
        ),
        (
            "a mixed base without a particle extended by its own suffix open content",
            schema(&format!(
                r#"<xs:complexType name="B" mixed="true"/>{}"#,
                ext(
                    "T",
                    "B",
                    false,
                    r#"<xs:openContent mode="suffix"><xs:any processContents="lax"/></xs:openContent>"#
                )
            )),
            docs3,
            "VVV",
        ),
        (
            "a default open content, xs:anyType extended by an attribute",
            schema(&format!(
                "{default_oc}{}",
                ext("T", "xs:anyType", false, r#"<xs:attribute name="a"/>"#)
            )),
            docs3,
            "VVV",
        ),
        (
            "a default open content, a mixed base without a particle extended by an attribute",
            schema(&format!(
                r#"{default_oc}<xs:complexType name="B" mixed="true"/>{}"#,
                ext("T", "B", false, r#"<xs:attribute name="a"/>"#)
            )),
            &["<doc/>", "<doc>t</doc>"],
            "VV",
        ),
        (
            "a default value on a mixed extension by open content",
            format!(
                r#"<xs:schema {XS}>{default_oc}{b_mixed_e1}{}<xs:element name="doc" type="T" default="x"/></xs:schema>"#,
                ext("T", "B", false, r#"<xs:attribute name="a"/>"#)
            ),
            &["<doc/>"],
            "V",
        ),
        (
            "element-only content added to a mixed extension by open content",
            format!(
                r#"<xs:schema {XS}>{default_oc}{b_mixed_e1}{}{}<xs:element name="doc" type="U"/></xs:schema>"#,
                ext("T", "B", false, ""),
                ext("U", "T", false, SEQ_E2)
            ),
            &[],
            "REFUSED:cos-ct-extends",
        ),
        (
            "a default open content makes an empty base element-only, extended mixed",
            schema(&format!(
                r#"{default_oc}<xs:complexType name="B"/>{}"#,
                ext("T", "B", true, SEQ_E1)
            )),
            &[],
            "REFUSED:cos-ct-extends",
        ),
        (
            "control: a default open content not applied to empty content",
            schema(&format!(
                r#"<xs:defaultOpenContent mode="interleave"><xs:any processContents="lax"/></xs:defaultOpenContent>{b_mixed_e1}{}"#,
                ext("T", "B", false, r#"<xs:attribute name="a"/>"#)
            )),
            docs5,
            "VVVVV",
        ),
        (
            "control: its own open content of mode none",
            schema(&format!(
                "{b_mixed_e1}{}",
                ext("T", "B", false, r#"<xs:openContent mode="none"/>"#)
            )),
            &["<doc>t<e1/>t</doc>"],
            "V",
        ),
    ];
    assert_none_wrong(check_rows(&[XsdVersion::V1_1], &rows));
}

/// XSD 1.0 §3.4.2 clause 3.2.1: a `<complexContent>` extension without
/// content of its own of a type with simple content has that simple content.
/// cos-ct-extends clause 1.4 then holds only for an extension of the same
/// simple content (1.4.1); neither mixed nor element-only content extends it
/// (1.4.3.2). A `default` or `fixed` value of such a type is checked against
/// that simple content, facets included. Structures 1.1 refuses the
/// `<complexContent>` extension of a type with simple content itself.
#[test]
fn simple_content_through_an_extension() {
    let s = r#"<xs:complexType name="S"><xs:simpleContent><xs:extension base="xs:int"/></xs:simpleContent></xs:complexType>"#;
    let m = ext("M", "S", false, "");
    let s2 = r#"<xs:complexType name="S2"><xs:simpleContent><xs:restriction base="S"><xs:maxInclusive value="3"/></xs:restriction></xs:simpleContent></xs:complexType>"#;
    let m2 = ext("M", "S2", false, "");
    let with_value = |attr: &str| {
        format!(
            r#"<xs:schema {XS}>{s}{s2}{m2}<xs:element name="doc" type="M" {attr}/></xs:schema>"#
        )
    };
    let docs: &[&str] = &["<doc>1</doc>", "<doc>abc</doc>", "<doc/>"];
    let rows: Vec<(&str, String, &[&str], &str)> = vec![
        (
            "a mixed extension of it",
            schema(&format!("{s}{m}{}", ext("T", "M", true, ""))),
            &[],
            "REFUSED:cos-ct-extends",
        ),
        (
            "a mixed extension of it by sequence(e1)",
            schema(&format!("{s}{m}{}", ext("T", "M", true, SEQ_E1))),
            &[],
            "REFUSED:cos-ct-extends",
        ),
        (
            "an element-only extension of it by sequence(e1)",
            schema(&format!("{s}{m}{}", ext("T", "M", false, SEQ_E1))),
            &[],
            "REFUSED:cos-ct-extends",
        ),
        (
            "control: an extension of it by nothing",
            schema(&format!("{s}{m}{}", ext("T", "M", false, ""))),
            docs,
            "VII",
        ),
        (
            "control: the type itself",
            format!(r#"<xs:schema {XS}>{s}{m}<xs:element name="doc" type="M"/></xs:schema>"#),
            docs,
            "VII",
        ),
        (
            "a fixed value outside the facets of its simple content",
            with_value(r#"fixed="5""#),
            &[],
            "REFUSED:e-props-correct",
        ),
        (
            "a default value outside the facets of its simple content",
            with_value(r#"default="5""#),
            &[],
            "REFUSED:e-props-correct",
        ),
        (
            "a default value of its simple content",
            with_value(r#"default="2""#),
            &["<doc/>", "<doc>2</doc>", "<doc>5</doc>"],
            "VVI",
        ),
        (
            "a fixed value of its simple content",
            with_value(r#"fixed="2""#),
            &["<doc/>", "<doc>2</doc>", "<doc>3</doc>"],
            "VVI",
        ),
    ];
    assert_none_wrong(check_rows(&[XsdVersion::V1_0], &rows));
}

/// XSD 1.0 Element Declaration Properties Correct: "If the {type definition}
/// or {type definition}'s {content type} is or is derived from ID then there
/// must not be a {value constraint}" — also the simple content of a complex
/// type, and the simple content an extension without content of its own has
/// from its base. Structures 1.1 has no such clause.
#[test]
fn an_id_content_type_takes_no_value_constraint_under_xsd_1_0() {
    let s = r#"<xs:complexType name="S"><xs:simpleContent><xs:extension base="xs:ID"/></xs:simpleContent></xs:complexType>"#;
    let with_default = |defs: &str, ty: &str| {
        format!(
            r#"<xs:schema {XS}>{s}{defs}<xs:element name="doc" type="{ty}" default="a"/></xs:schema>"#
        )
    };
    let through_extension = with_default(&ext("M", "S", false, ""), "M");
    let on_simple_content = with_default("", "S");
    let on_id = with_default("", "xs:ID");
    let refused = "REFUSED:e-props-correct.5";
    let rows_10: Vec<(&str, String, &[&str], &str)> = vec![
        ("through an extension", through_extension, &[], refused),
        (
            "on the simple content",
            on_simple_content.clone(),
            &[],
            refused,
        ),
        ("control: on xs:ID", on_id.clone(), &[], refused),
    ];
    let mut wrong = check_rows(&[XsdVersion::V1_0], &rows_10);
    if cfg!(feature = "xsd11") {
        let rows_11: Vec<(&str, String, &[&str], &str)> = vec![
            ("on the simple content", on_simple_content, &["<doc/>"], "V"),
            ("on xs:ID", on_id, &["<doc/>"], "V"),
        ];
        wrong.extend(check_rows(&[XsdVersion::V1_1], &rows_11));
    }
    assert_none_wrong(wrong);
}

/// Element Default Valid (Immediate): mixed content takes a `default` or
/// `fixed` value only if "the particle T.{content type}.{particle} is
/// ·emptiable·" (Structures 1.1 clause 2.2; XSD 1.0 clause 2.2.2): the value
/// stands for content without elements.
#[test]
fn a_default_needs_an_emptiable_mixed_particle() {
    let b = |min: &str| {
        format!(
            r#"<xs:complexType name="B" mixed="true"><xs:sequence><xs:element name="e1"{min}/></xs:sequence></xs:complexType>"#
        )
    };
    let with_default = |defs: &str, ty: &str| {
        format!(
            r#"<xs:schema {XS}>{defs}<xs:element name="doc" type="{ty}" default="x"/></xs:schema>"#
        )
    };
    let rows: Vec<(&str, String, &[&str], &str)> = vec![
        (
            "a mixed type whose particle requires e1",
            with_default(&b(""), "B"),
            &[],
            "REFUSED:e-props-correct",
        ),
        (
            "an extension of it by nothing",
            with_default(&format!("{}{}", b(""), ext("T", "B", false, "")), "T"),
            &[],
            "REFUSED:e-props-correct",
        ),
        (
            "control: a mixed type whose particle is emptiable",
            with_default(&b(r#" minOccurs="0""#), "B"),
            &["<doc/>", "<doc>y<e1/></doc>"],
            "VV",
        ),
        (
            "control: an extension of it by nothing",
            with_default(
                &format!("{}{}", b(r#" minOccurs="0""#), ext("T", "B", false, "")),
                "T",
            ),
            &["<doc/>"],
            "V",
        ),
        (
            "control: the extension by nothing through xsi:type",
            with_default(
                &format!("{}{}", b(r#" minOccurs="0""#), ext("T", "B", false, "")),
                "B",
            ),
            &[r#"<doc xmlns:xsi="http://www.w3.org/2001/XMLSchema-instance" xsi:type="T"/>"#],
            "V",
        ),
        // Particle Emptiable is structural: a content model that the matcher
        // cannot prepare (here its configuration limit, which the runtime
        // reports as an operational failure) is no reason to refuse.
        (
            "an emptiable particle beyond the matcher's limits",
            with_default(
                r#"<xs:complexType name="B" mixed="true"><xs:sequence minOccurs="0" maxOccurs="100000"><xs:sequence minOccurs="0" maxOccurs="100000"><xs:element name="a" minOccurs="0"/></xs:sequence></xs:sequence></xs:complexType>"#,
                "B",
            ),
            &[],
            "",
        ),
    ];
    assert_none_wrong(check_rows(&versions(), &rows));
}

/// derivation-ok-restriction (XSD 1.0 clause 5.3; Structures 1.1 clause
/// 2.4.1.2): a mixed restriction needs a mixed base, and a base whose mixed
/// content type comes from its own base, through an extension without
/// content of its own, is mixed.
#[test]
fn a_mixed_restriction_reads_the_content_type_of_its_base() {
    let b0 = r#"<xs:complexType name="B0" mixed="true"><xs:sequence><xs:element name="e1" minOccurs="0"/></xs:sequence></xs:complexType>"#;
    let restriction = |base: &str| {
        format!(
            r#"<xs:complexType name="T" mixed="true"><xs:complexContent><xs:restriction base="{base}"><xs:sequence><xs:element name="e1" minOccurs="0"/></xs:sequence></xs:restriction></xs:complexContent></xs:complexType>"#
        )
    };
    let rows: Vec<(&str, String, &[&str], &str)> = vec![
        (
            "a mixed restriction of an extension of a mixed type by nothing",
            schema(&format!(
                "{b0}{}{}",
                ext("B1", "B0", false, ""),
                restriction("B1")
            )),
            &["<doc>t<e1/>t</doc>", "<doc/>"],
            "VV",
        ),
        (
            "control: a mixed restriction of an element-only type",
            schema(&format!(
                r#"<xs:complexType name="B1"><xs:sequence><xs:element name="e1" minOccurs="0"/></xs:sequence></xs:complexType>{}"#,
                restriction("B1")
            )),
            &[],
            "REFUSED:derivation-ok-restriction",
        ),
    ];
    assert_none_wrong(check_rows(&versions(), &rows));
}
