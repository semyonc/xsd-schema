//! Without the `xsd11` feature, an XSD 1.1 schema set refuses the merge of two
//! all groups in an extension (Structures 1.1 §3.4.2.3.3 clause 4.2.3.2): the
//! merging matcher is compiled with the feature only, and the general matcher
//! would validate the merged group without its constraints (`<doc/>` valid
//! for required elements). Inline or through a group reference alike. With
//! the feature the merge is compiled (`xsd11_extension_all_group_reference`).
//!
//! An extension that merges nothing keeps its base's all group, in every
//! build and under both versions, also when its own `<sequence>`, `<choice>`,
//! `<all>` or `<group>` has `maxOccurs="0"` and holds a declaration with a
//! `default` or `fixed` value. Structures 1.1 §3.4.2.3.3: the ·explicit
//! content· is empty when "2.1.4 The <group>, <all>, <choice> or <sequence>
//! element among the [children] has a maxOccurs [attribute] with an ·actual
//! value· of 0"; then "4.2.2 If the {base type definition} is a complex type
//! definition whose {content type}.{variety} = element-only or mixed and the
//! ·effective content· is empty, then {base type definition}.{content
//! type}", and for a mixed extension "4.2.3.1 If the {term} of the ·base
//! particle· has {compositor} all and the ·explicit content· is empty, then
//! the ·base particle·." XSD 1.0 (§3.8.2, §3.7.2): such an item "corresponds
//! to no component at all", so the effective content is empty and §3.4.2
//! clause 3.2.1 gives the extension "the {content type} of the type
//! definition ·resolved· to by the ·actual value· of the base [attribute]".

use xsd_schema::validation::{
    drive_quick_xml, CollectingValidationSink, SchemaValidator, SchemaValidity, ValidationFlags,
};
use xsd_schema::{SchemaSet, SchemaSetBuilder, XsdVersion};

const XS: &str = r#"xmlns:xs="http://www.w3.org/2001/XMLSchema""#;

fn compile_set(version: XsdVersion, text: &str) -> Result<SchemaSet, String> {
    SchemaSetBuilder::with_version(version)
        .add_source(text, "file:///default_build_all_merge.xsd")
        .and_then(|b| b.compile())
        .map(|c| c.into_schema_set())
        .map_err(|e| e.to_string())
}

fn compile(version: XsdVersion, text: &str) -> Result<(), String> {
    compile_set(version, text).map(|_| ())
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

#[cfg(not(feature = "xsd11"))]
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

/// Controls: extensions of an all-group base that merge nothing compile under
/// XSD 1.1, with the feature or without it.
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

/// With `plan-build`: whether a plan answers `Valid` for the document.
#[cfg(feature = "plan-build")]
fn plan_valid(ss: &SchemaSet, xml: &str) -> bool {
    use xsd_schema::plan;
    let (data, _) = plan::build(ss);
    let mut scratch = plan::Scratch::new();
    plan::check(data.as_ref(), xml.as_bytes(), &mut scratch) == plan::Verdict::Valid
}

/// The documents of the rows below: the base's all group holds `r` and `s`.
const DOCS: &[&str] = &[
    "<doc/>",
    "<doc><r/><r/></doc>",
    "<doc><r/><s/></doc>",
    "<doc><s/><r/></doc>",
    "<doc><r/></doc>",
    "<doc><r/><s/><x/></doc>",
    "<doc><r/><s/><r/></doc>",
];
/// Both members once, in either order.
const ALL: &str = "IIVVIII";
/// The same, the group as a whole optional.
const OPTIONAL_ALL: &str = "VIVVIII";
/// `r` then `s`.
const SEQUENCE: &str = "IIVIIII";

const RS: &str = r#"<xs:element name="r"/><xs:element name="s"/>"#;
const DEFAULT: &str = r#"<xs:element name="x" type="xs:string" default="ok"/>"#;
const FIXED: &str = r#"<xs:element name="x" type="xs:string" fixed="ok"/>"#;

/// `<xs:{compositor} minOccurs="0" maxOccurs="0">{inner}</xs:{compositor}>`.
fn zero(compositor: &str, inner: &str) -> String {
    format!(r#"<xs:{compositor} minOccurs="0" maxOccurs="0">{inner}</xs:{compositor}>"#)
}

fn all_base() -> String {
    format!(r#"<xs:complexType name="B"><xs:all>{RS}</xs:all></xs:complexType>"#)
}

/// `B` extends an all-group type `B0` by `inner`.
fn middle(inner: &str) -> String {
    format!(
        r#"<xs:complexType name="B0"><xs:all>{RS}</xs:all></xs:complexType>
  <xs:complexType name="B"><xs:complexContent><xs:extension base="B0">{inner}</xs:extension></xs:complexContent></xs:complexType>"#
    )
}

struct Row {
    label: &'static str,
    /// The definition of the base type `B` (and what it needs).
    base: String,
    /// The children of `T`'s `<xs:extension base="B">`.
    ext: String,
    /// `mixed="true"` on `T`'s `<xs:complexContent>`.
    mixed: bool,
    /// One letter per document of [`DOCS`], or `REFUSED:x`, a schema error
    /// whose message names `x`.
    v10: &'static str,
    v11: &'static str,
}

fn row(label: &'static str, base: String, ext: String, want: &'static str) -> Row {
    Row {
        label,
        base,
        ext,
        mixed: false,
        v10: want,
        v11: want,
    }
}

fn rows() -> Vec<Row> {
    let refused_all = "REFUSED:cos-all-limited";
    vec![
        row(
            "a zero-occurrence sequence, an element with a default",
            all_base(),
            zero("sequence", DEFAULT),
            ALL,
        ),
        row(
            "a zero-occurrence sequence, an element with a fixed value",
            all_base(),
            zero("sequence", FIXED),
            ALL,
        ),
        row(
            "a zero-occurrence choice, an element with a default",
            all_base(),
            zero("choice", DEFAULT),
            ALL,
        ),
        row(
            "a zero-occurrence reference to a group that holds a default",
            format!(
                r#"<xs:group name="G"><xs:sequence>{DEFAULT}</xs:sequence></xs:group>{}"#,
                all_base()
            ),
            r#"<xs:group ref="G" minOccurs="0" maxOccurs="0"/>"#.to_string(),
            ALL,
        ),
        // XSD 1.0 has no `<xs:all maxOccurs="0">` (§3.8.2: maxOccurs is 1).
        Row {
            v10: refused_all,
            ..row(
                "a zero-occurrence all group, an element with a default",
                all_base(),
                zero("all", DEFAULT),
                ALL,
            )
        },
        // The members of an all group that is no component are not held to
        // the XSD 1.0 limits of the general matcher.
        Row {
            v10: refused_all,
            ..row(
                "a zero-occurrence all group, a member that may occur five times",
                all_base(),
                zero(
                    "all",
                    r#"<xs:element name="x" type="xs:string" default="ok" maxOccurs="5"/>"#,
                ),
                ALL,
            )
        },
        row(
            "the all group reached through a type that adds an attribute",
            middle(r#"<xs:attribute name="a"/>"#),
            zero("sequence", DEFAULT),
            ALL,
        ),
        row(
            "the zero-occurrence sequence in a middle type, an attribute after it",
            middle(&zero("sequence", DEFAULT)),
            r#"<xs:attribute name="a"/>"#.to_string(),
            ALL,
        ),
        row(
            "a zero-occurrence sequence in a middle type, a zero-occurrence choice after it",
            middle(&zero("sequence", DEFAULT)),
            zero("choice", FIXED),
            ALL,
        ),
        row(
            "a base that refers to an all group",
            format!(
                r#"<xs:group name="GA"><xs:all>{RS}</xs:all></xs:group>
  <xs:complexType name="B"><xs:group ref="GA"/></xs:complexType>"#
            ),
            zero("sequence", DEFAULT),
            ALL,
        ),
        row(
            "an optional all group in the base",
            format!(
                r#"<xs:complexType name="B"><xs:all minOccurs="0">{RS}</xs:all></xs:complexType>"#
            ),
            zero("sequence", DEFAULT),
            OPTIONAL_ALL,
        ),
        row(
            "a base that extends an empty type by an all group",
            format!(
                r#"<xs:complexType name="B0"/>
  <xs:complexType name="B"><xs:complexContent><xs:extension base="B0"><xs:all>{RS}</xs:all></xs:extension></xs:complexContent></xs:complexType>"#
            ),
            zero("sequence", DEFAULT),
            ALL,
        ),
        // XSD 1.0 §3.4.2 clause 2.1.4: a mixed extension without a particle
        // has an empty sequence as its effective content, which clause 3.2.3
        // puts in a sequence with the base's all group. XSD 1.1 clause
        // 4.2.3.1: the base particle.
        Row {
            mixed: true,
            v10: refused_all,
            ..row(
                "a mixed base, a mixed extension",
                format!(
                    r#"<xs:complexType name="B" mixed="true"><xs:all>{RS}</xs:all></xs:complexType>"#
                ),
                zero("sequence", DEFAULT),
                ALL,
            )
        },
        // Controls: no particle is kept, or the base is no all group.
        row(
            "control: a zero-occurrence sequence, an element without a value",
            all_base(),
            zero("sequence", r#"<xs:element name="x" type="xs:string"/>"#),
            ALL,
        ),
        row(
            "control: attributes only",
            all_base(),
            r#"<xs:attribute name="a"/>"#.to_string(),
            ALL,
        ),
        row(
            "control: a sequence base",
            format!(r#"<xs:complexType name="B"><xs:sequence>{RS}</xs:sequence></xs:complexType>"#),
            zero("sequence", DEFAULT),
            SEQUENCE,
        ),
        // The kept particle is still checked.
        row(
            "a zero-occurrence sequence with a reference to no group",
            all_base(),
            zero("sequence", r#"<xs:group ref="Nope"/>"#),
            "REFUSED:unresolved group reference",
        ),
        row(
            "a zero-occurrence sequence, a default that its type refuses",
            all_base(),
            zero(
                "sequence",
                r#"<xs:element name="x" type="xs:int" default="q"/>"#,
            ),
            "REFUSED:e-props-correct.2",
        ),
        // A particle that is content: a sequence of the base's all group and it.
        row(
            "a sequence that holds a zero-occurrence sequence",
            all_base(),
            format!("<xs:sequence>{}</xs:sequence>", zero("sequence", DEFAULT)),
            refused_all,
        ),
        row(
            "a sequence after a middle type's zero-occurrence sequence",
            middle(&zero("sequence", DEFAULT)),
            r#"<xs:sequence><xs:element name="t"/></xs:sequence>"#.to_string(),
            refused_all,
        ),
        // The middle type's content is its base's all group: an all group
        // after it merges (XSD 1.1, with the feature; no document here has
        // the `t` it then requires) or is a sequence of two (XSD 1.0).
        Row {
            v10: refused_all,
            v11: if cfg!(feature = "xsd11") {
                "IIIIIII"
            } else {
                "REFUSED:`xsd11` feature"
            },
            ..row(
                "an all group after a middle type's zero-occurrence sequence",
                middle(&zero("sequence", DEFAULT)),
                r#"<xs:all><xs:element name="t"/></xs:all>"#.to_string(),
                ALL,
            )
        },
    ]
}

fn check(version: XsdVersion, r: &Row, want: &str, wrong: &mut Vec<String>) {
    let label = r.label;
    let mixed = if r.mixed { r#" mixed="true""# } else { "" };
    let text = format!(
        r#"<xs:schema {XS}>
  {}
  <xs:complexType name="T"><xs:complexContent{mixed}><xs:extension base="B">{}</xs:extension></xs:complexContent></xs:complexType>
  <xs:element name="doc" type="T"/>
</xs:schema>"#,
        r.base, r.ext
    );
    let refused = want.strip_prefix("REFUSED:");
    let ss = match (compile_set(version, &text), refused) {
        (Ok(ss), None) => ss,
        (Err(e), Some(reason)) => {
            if !e.contains(reason) {
                wrong.push(format!(
                    "{version:?} {label}: refused, but not for {reason}: {e}"
                ));
            }
            return;
        }
        (Ok(_), Some(_)) => {
            wrong.push(format!("{version:?} {label}: compiles"));
            return;
        }
        (Err(e), None) => {
            wrong.push(format!("{version:?} {label}: refused: {e}"));
            return;
        }
    };
    for (doc, want) in DOCS.iter().zip(want.chars()) {
        let got = verdict(&ss, doc);
        if got != want {
            wrong.push(format!("{version:?} {label} {doc}: {got}, want {want}"));
        }
        #[cfg(feature = "plan-build")]
        if want == 'I' && plan_valid(&ss, doc) {
            wrong.push(format!("{version:?} {label} {doc}: plan Valid"));
        }
    }
}

/// The base's all group stays an all group (each member once, the required
/// ones present) under an extension without content of its own, in every
/// build and under both versions; with `plan-build`, a plan answers `Valid` for
/// none of the invalid documents.
#[test]
fn an_extension_without_content_of_its_own_keeps_the_base_all_group() {
    let mut wrong = Vec::new();
    for r in rows() {
        check(XsdVersion::V1_0, &r, r.v10, &mut wrong);
        check(XsdVersion::V1_1, &r, r.v11, &mut wrong);
    }
    assert!(
        wrong.is_empty(),
        "{} wrong:\n{}",
        wrong.len(),
        wrong.join("\n")
    );
}
