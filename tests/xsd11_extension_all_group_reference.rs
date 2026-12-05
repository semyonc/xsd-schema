//! Where an all group may stand in the {content type} of an XSD 1.1
//! extension when it is reached through a group reference.
//!
//! XSD 1.1 §3.4.2.3.3, the extension's explicit content type: "4.2.3.1 If the
//! {term} of the ·base particle· has {compositor} all and the ·explicit
//! content· is empty, then the ·base particle·. 4.2.3.2 If the {term} of the
//! ·base particle· has {compositor} all and the {term} of the ·effective
//! content· also has {compositor} all, then a Particle whose … {term} a model
//! group whose {compositor} is all and whose {particles} are the {particles}
//! of the {term} of the ·base particle· followed by the {particles} of the
//! {term} of the ·effective content·. 4.2.3.3 otherwise … a model group whose
//! {compositor} is sequence and whose {particles} are the ·base particle·
//! followed by the ·effective content·." All Group Limited (§3.8.6.1): an all
//! group "appears only as … 1.1 the {model group} property of a model group
//! definition. 1.2 the {term} property of a Particle with {max occurs} = 1
//! which is the {particle} of the {content type} of a complex type definition.
//! 1.3 the {term} property of a Particle P with {min occurs} = {max occurs} =
//! 1, where P is among the {particles} of a Model Group whose {compositor} is
//! all." The {term} of a particle written as `<xs:group ref>` is the
//! referenced model group, so a reference to an all group is placed as an
//! inline all group is.
//!
//! Expected verdicts are the Recommendation's (`V` valid, `I` invalid, one
//! letter per document; `REFUSED` a schema error), XSD 1.0 (§3.4.2 clause
//! 3.2.3 and All Group Limited, §3.8.6) and XSD 1.1. Not here, as the crate
//! still answers them wrongly under XSD 1.1: a reference to all(e1) extended
//! by the same reference (the merged all group holds two competing `e1`
//! particles, Unique Particle Attribution) and a reference to an empty all
//! group extended by a reference to all(e1) (4.2.3.2: all(e1)).

use xsd_schema::validation::{
    drive_quick_xml, CollectingValidationSink, SchemaValidator, SchemaValidity, ValidationFlags,
};
use xsd_schema::{SchemaSet, SchemaSetBuilder, XsdVersion};

const XS: &str = r#"xmlns:xs="http://www.w3.org/2001/XMLSchema""#;
const Z: &str = r#"minOccurs="0" maxOccurs="0""#;

/// `g` = all(e1), `g2` = all(e1, e2), `gE2` = all(e2), `gc` = choice(e3),
/// `gs` = sequence(e3), `emptyAll` = an empty all group.
const GROUPS: &str = r#"<xs:group name="g"><xs:all><xs:element name="e1"/></xs:all></xs:group>
  <xs:group name="g2"><xs:all><xs:element name="e1"/><xs:element name="e2"/></xs:all></xs:group>
  <xs:group name="gE2"><xs:all><xs:element name="e2"/></xs:all></xs:group>
  <xs:group name="gc"><xs:choice><xs:element name="e3"/></xs:choice></xs:group>
  <xs:group name="gs"><xs:sequence><xs:element name="e3"/></xs:sequence></xs:group>
  <xs:group name="emptyAll"><xs:all/></xs:group>"#;

const DOCS1: &[&str] = &[
    "<doc/>",
    "<doc><e1/></doc>",
    "<doc><e1/><e1/></doc>",
    "<doc><e1/><e3/></doc>",
    "<doc> </doc>",
];
const DOCS2: &[&str] = &[
    "<doc/>",
    "<doc><e1/></doc>",
    "<doc><e1/><e1/></doc>",
    "<doc><e1/><e2/></doc>",
    "<doc><e2/><e1/></doc>",
    "<doc> </doc>",
];
/// all(e0) as a base type, an attribute, and all(e1).
const B0: &str =
    r#"<xs:complexType name="B0"><xs:all><xs:element name="e0"/></xs:all></xs:complexType>"#;
const ATTR: &str = r#"<xs:attribute name="a"/>"#;
const ALL_E1: &str = r#"<xs:all><xs:element name="e1"/></xs:all>"#;

/// Open content for an empty base (XSD 1.1).
const OPEN_CONTENT: &str = r###"<xs:openContent mode="interleave"><xs:any namespace="##other" processContents="skip"/></xs:openContent>"###;

/// The documents of the mixed choice(e3) rows.
const DOCS_MIXED: &[&str] = &[
    "<doc/>",
    "<doc><e3/></doc>",
    "<doc>t<e3/>t</doc>",
    "<doc><e1/></doc>",
];
const DOCS3: &[&str] = &[
    "<doc/>",
    "<doc><e0/></doc>",
    "<doc><e0/><e3/></doc>",
    "<doc><e3/></doc>",
];

/// The documents of the rows whose base particle is all(e0).
const DOCS_E0: &[&str] = &[
    "<doc/>",
    "<doc><e0/></doc>",
    "<doc><e0/><e1/></doc>",
    "<doc><e1/><e0/></doc>",
    "<doc><e1/></doc>",
    "<doc><e0/><e1/><e1/></doc>",
];

/// A schema of the groups, `defs`, and `doc` of type `T`.
fn chain(defs: &str) -> String {
    format!(
        r#"<xs:schema {XS}>
  {GROUPS}
  {defs}
  <xs:element name="doc" type="T"/>
</xs:schema>"#
    )
}

/// `name` extends `base` by `body`, mixed if `mixed`.
fn link(name: &str, base: &str, mixed: bool, body: &str) -> String {
    let mixed = if mixed { r#" mixed="true""# } else { "" };
    format!(
        r#"<xs:complexType name="{name}"><xs:complexContent{mixed}><xs:extension base="{base}">{body}</xs:extension></xs:complexContent></xs:complexType>"#
    )
}

/// `T` extends `B` (`base`, mixed if `mixed_b`) by `ext` (mixed if
/// `mixed_t`); `doc` has type `T`.
fn ext(base: &str, mixed_b: bool, ext: &str, mixed_t: bool) -> String {
    let mb = if mixed_b { r#" mixed="true""# } else { "" };
    let mt = if mixed_t { r#" mixed="true""# } else { "" };
    format!(
        r#"<xs:schema {XS}>
  {GROUPS}
  <xs:complexType name="B"{mb}>{base}</xs:complexType>
  <xs:complexType name="T"{mt}><xs:complexContent><xs:extension base="B">{ext}</xs:extension></xs:complexContent></xs:complexType>
  <xs:element name="doc" type="T"/>
</xs:schema>"#
    )
}

/// (label, schema, documents, XSD 1.0 verdicts, XSD 1.1 verdicts).
fn rows() -> Vec<(
    &'static str,
    String,
    &'static [&'static str],
    &'static str,
    &'static str,
)> {
    let g = r#"<xs:group ref="g"/>"#;
    let g2 = r#"<xs:group ref="g2"/>"#;
    let all1 = r#"<xs:all><xs:element name="e1"/></xs:all>"#;
    let seq0 = r#"<xs:sequence><xs:element name="e0"/></xs:sequence>"#;
    let inline2 = r#"<xs:all><xs:element name="e1"/><xs:element name="e2"/></xs:all>"#;
    let zero_ref = r#"<xs:group ref="g" minOccurs="0" maxOccurs="0"/>"#.to_string();
    let zero_all =
        r#"<xs:all minOccurs="0" maxOccurs="0"><xs:element name="z"/></xs:all>"#.to_string();
    let choice3 = r#"<xs:choice><xs:element name="e3"/></xs:choice>"#;
    let all2_only = r#"<xs:all><xs:element name="e2"/></xs:all>"#;
    vec![
        // 4.2.3.3 with an all group reached by reference: a schema error.
        (
            "a base <xs:choice/> (minOccurs 1), a reference to all(e1, e2)",
            ext("<xs:choice/>", false, g2, false),
            DOCS2,
            "REFUSED",
            "REFUSED",
        ),
        (
            "a mixed empty sequence base, a mixed reference to all(e1, e2)",
            ext("<xs:sequence/>", true, g2, true),
            DOCS2,
            "REFUSED",
            "REFUSED",
        ),
        (
            "a base sequence(optional e0), a reference to all(e1, e2)",
            ext(
                r#"<xs:sequence><xs:element name="e0" minOccurs="0"/></xs:sequence>"#,
                false,
                g2,
                false,
            ),
            DOCS2,
            "REFUSED",
            "REFUSED",
        ),
        (
            "all(e1), extended by a reference to choice(e3)",
            ext(all1, false, r#"<xs:group ref="gc"/>"#, false),
            DOCS1,
            "REFUSED",
            "REFUSED",
        ),
        (
            "a reference to all(e1), extended by sequence(e3)",
            ext(
                g,
                false,
                r#"<xs:sequence><xs:element name="e3"/></xs:sequence>"#,
                false,
            ),
            DOCS1,
            "REFUSED",
            "REFUSED",
        ),
        (
            "a reference to all(e1), extended by a reference to sequence(e3)",
            ext(g, false, r#"<xs:group ref="gs"/>"#, false),
            DOCS1,
            "REFUSED",
            "REFUSED",
        ),
        // 4.2.3.2: two all groups merge (XSD 1.0: a sequence, refused).
        (
            "all(e1), extended by a reference to all(e2)",
            ext(all1, false, r#"<xs:group ref="gE2"/>"#, false),
            DOCS2,
            "REFUSED",
            "IIIVVI",
        ),
        (
            "a reference to all(e1), extended by all(e2)",
            ext(
                g,
                false,
                r#"<xs:all><xs:element name="e2"/></xs:all>"#,
                false,
            ),
            DOCS2,
            "REFUSED",
            "IIIVVI",
        ),
        // A base particle with minOccurs = maxOccurs = 0 is no component
        // (clause 2.1.4): a mixed base's particle is then the empty sequence
        // of clause 3.1.1, no all group.
        ("a mixed base reference to all(e1) with minOccurs = maxOccurs = 0, a mixed choice(e3)", ext(&zero_ref, true, choice3, true), DOCS_MIXED, "IVVI", "IVVI"),
        ("a mixed base reference to all(e1) with minOccurs = maxOccurs = 0, a mixed reference to choice(e3)", ext(&zero_ref, true, r#"<xs:group ref="gc"/>"#, true), DOCS_MIXED, "IVVI", "IVVI"),
        ("a mixed base reference to all(e1) with minOccurs = maxOccurs = 0, a mixed all(e2)", ext(&zero_ref, true, all2_only, true), DOCS2, "REFUSED", "REFUSED"),
        ("a mixed base reference to all(e1) with minOccurs = maxOccurs = 0, a mixed reference to all(e2)", ext(&zero_ref, true, r#"<xs:group ref="gE2"/>"#, true), DOCS2, "REFUSED", "REFUSED"),
        ("a mixed base all with minOccurs = maxOccurs = 0 (XSD 1.1 only), a mixed all(e2)", ext(&zero_all, true, all2_only, true), DOCS2, "REFUSED", "REFUSED"),
        ("a mixed base all with minOccurs = maxOccurs = 0 (XSD 1.1 only), a mixed choice(e3)", ext(&zero_all, true, choice3, true), DOCS_MIXED, "REFUSED", "IVVI"),
        // A mixed base without a particle: its base particle is the empty
        // sequence of clause 3.1.1, no all group, so an all group extending it
        // is a member of the sequence of 4.2.3.3; a choice or a sequence is
        // not. (Under XSD 1.0 the same by §3.4.2 clauses 2.1.4 and 3.2.3.)
        ("a mixed base without a particle, a mixed reference to all(e1)", ext("", true, g, true), DOCS1, "REFUSED", "REFUSED"),
        ("a mixed base without a particle, a mixed all(e1, e2)", ext("", true, inline2, true), DOCS2, "REFUSED", "REFUSED"),
        ("a mixed base with attributes only, a mixed reference to all(e1)", ext(r#"<xs:attribute name="a"/>"#, true, g, true), DOCS1, "REFUSED", "REFUSED"),
        ("a mixed base without a particle, a reference to all(e1), not mixed", ext("", true, g, false), DOCS1, "REFUSED", "REFUSED"),
        ("a mixed base without a particle, an all(e1, e2), not mixed", ext("", true, inline2, false), DOCS2, "REFUSED", "REFUSED"),
        ("a mixed base without a particle, a mixed choice(e3)", ext("", true, choice3, true), DOCS_MIXED, "IVVI", "IVVI"),
        ("a mixed base without a particle, a mixed sequence(e3)", ext("", true, r#"<xs:sequence><xs:element name="e3"/></xs:sequence>"#, true), DOCS_MIXED, "IVVI", "IVVI"),
        ("a mixed base with attributes only, a mixed choice(e3)", ext(r#"<xs:attribute name="a"/>"#, true, choice3, true), DOCS_MIXED, "IVVI", "IVVI"),
        ("a mixed base <xs:all/>, a mixed choice(e3)", ext("<xs:all/>", true, choice3, true), DOCS_MIXED, "IVVI", "IVVI"),
        ("a mixed base <xs:all/>, a mixed reference to all(e1)", ext("<xs:all/>", true, g, true), DOCS1, "REFUSED", "REFUSED"),
        // An empty base with open content (XSD 1.1 only): its base particle is
        // the empty sequence of clause 6.2.
        ("an empty base with open content, a reference to all(e1)", ext(OPEN_CONTENT, false, g, false), DOCS1, "REFUSED", "REFUSED"),
        ("an empty base with open content, all(e1)", ext(OPEN_CONTENT, false, r#"<xs:all><xs:element name="e1"/></xs:all>"#, false), DOCS1, "REFUSED", "REFUSED"),
        // A base that references an empty all group: its particle is that all
        // group, so any extension with content puts it into a sequence.
        ("a base reference to an empty all group, a choice(e3)", ext(r#"<xs:group ref="emptyAll"/>"#, false, choice3, false), DOCS1, "REFUSED", "REFUSED"),
        ("a base reference to an empty all group, a sequence(e3)", ext(r#"<xs:group ref="emptyAll"/>"#, false, r#"<xs:sequence><xs:element name="e3"/></xs:sequence>"#, false), DOCS1, "REFUSED", "REFUSED"),
        // The base particle is the particle of the base's content type: a
        // middle type whose own explicit content is empty has its base's
        // (clause 4.2.2; 4.2.3.1 when mixed), so two all groups still merge
        // (4.2.3.2; XSD 1.0: the sequence of 3.2.3, refused).
        ("all(e0), extended by an attribute, then by all(e1)", chain(&format!("{B0}{}{}", link("B", "B0", false, ATTR), link("T", "B", false, ALL_E1))), DOCS_E0, "REFUSED", "IIVVII"),
        ("all(e0), extended by an attribute, then by a reference to all(e1)", chain(&format!("{B0}{}{}", link("B", "B0", false, ATTR), link("T", "B", false, r#"<xs:group ref="g"/>"#))), DOCS_E0, "REFUSED", "IIVVII"),
        ("all(e0), extended by <xs:sequence/>, then by all(e1)", chain(&format!("{B0}{}{}", link("B", "B0", false, "<xs:sequence/>"), link("T", "B", false, ALL_E1))), DOCS_E0, "REFUSED", "IIVVII"),
        (
            "all(e0), extended by a sequence with minOccurs = maxOccurs = 0, then by all(e1)",
            chain(&format!("{B0}{}{}", link("B", "B0", false, &format!(r#"<xs:sequence {Z}><xs:element name="z"/></xs:sequence>"#)), link("T", "B", false, ALL_E1))),
            DOCS_E0,
            "REFUSED",
            "IIVVII",
        ),
        (
            "all(e0), extended by two attributes in turn, then by all(e1)",
            chain(&format!("{B0}{}{}{}", link("B1", "B0", false, ATTR), link("B", "B1", false, r#"<xs:attribute name="b"/>"#), link("T", "B", false, ALL_E1))),
            DOCS_E0,
            "REFUSED",
            "IIVVII",
        ),
        (
            "a mixed all(e0), extended mixed by an attribute, then mixed by all(e1)",
            chain(&format!(r#"<xs:complexType name="B0" mixed="true"><xs:all><xs:element name="e0"/></xs:all></xs:complexType>{}{}"#, link("B", "B0", true, ATTR), link("T", "B", true, ALL_E1))),
            DOCS_E0,
            "REFUSED",
            "IIVVII",
        ),
        ("control: all(e0), then all(e1), no middle type", chain(&format!("{B0}{}", link("T", "B0", false, ALL_E1))), DOCS_E0, "REFUSED", "IIVVII"),
        (
            "control: all(e0), extended by an attribute, then by sequence(e1)",
            chain(&format!("{B0}{}{}", link("B", "B0", false, ATTR), link("T", "B", false, r#"<xs:sequence><xs:element name="e1"/></xs:sequence>"#))),
            DOCS_E0,
            "REFUSED",
            "REFUSED",
        ),
        (
            "control: sequence(e0), extended by an attribute, then by all(e1)",
            chain(&format!(r#"<xs:complexType name="B0"><xs:sequence><xs:element name="e0"/></xs:sequence></xs:complexType>{}{}"#, link("B", "B0", false, ATTR), link("T", "B", false, ALL_E1))),
            DOCS_E0,
            "REFUSED",
            "REFUSED",
        ),
        // Controls without an all group.
        (
            "control: sequence(e0), extended by a reference to sequence(e3)",
            ext(seq0, false, r#"<xs:group ref="gs"/>"#, false),
            DOCS3,
            "IIVI",
            "IIVI",
        ),
        (
            "control: sequence(e0), extended by a reference to choice(e3)",
            ext(seq0, false, r#"<xs:group ref="gc"/>"#, false),
            DOCS3,
            "IIVI",
            "IIVI",
        ),
    ]
}

fn compile(version: XsdVersion, text: &str) -> Result<SchemaSet, String> {
    SchemaSetBuilder::with_version(version)
        .add_source(text, "file:///xsd11_extension_all_group_reference.xsd")
        .map_err(|e| e.to_string())?
        .compile()
        .map(|c| c.into_schema_set())
        .map_err(|e| e.to_string())
}

/// `V` or `I` for the dynamic validator (root validity and the sink agree),
/// `?` otherwise.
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

/// With `plan-build`: a plan answers `Valid` for no document the row calls
/// invalid.
#[cfg(feature = "plan-build")]
fn plan_valid(ss: &SchemaSet, xml: &str) -> bool {
    use xsd_schema::plan;
    let (data, _) = plan::build(ss);
    let mut scratch = plan::Scratch::new();
    plan::check(data.as_ref(), xml.as_bytes(), &mut scratch) == plan::Verdict::Valid
}

fn check(
    version: XsdVersion,
    label: &str,
    text: &str,
    docs: &[&str],
    want: &str,
    wrong: &mut Vec<String>,
) {
    let ss = match (compile(version, text), want == "REFUSED") {
        (Ok(ss), false) => ss,
        (Err(_), true) => return,
        (Ok(_), true) => {
            wrong.push(format!("{version:?} {label}: compiles"));
            return;
        }
        (Err(e), false) => {
            wrong.push(format!("{version:?} {label}: refused: {e}"));
            return;
        }
    };
    for (doc, want) in docs.iter().zip(want.chars()) {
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

#[test]
fn an_all_group_reached_by_reference_is_placed_as_an_inline_one() {
    let mut wrong = Vec::new();
    for (label, text, docs, v10, v11) in rows() {
        check(XsdVersion::V1_0, label, &text, docs, v10, &mut wrong);
        if cfg!(feature = "xsd11") {
            check(XsdVersion::V1_1, label, &text, docs, v11, &mut wrong);
        }
    }
    assert!(
        wrong.is_empty(),
        "{} wrong:\n{}",
        wrong.len(),
        wrong.join("\n")
    );
}

/// Without the `xsd11` feature the merging matcher of clause 4.2.3.2 is not
/// compiled: an XSD 1.1 schema set refuses a merge through a group
/// reference there rather than validate it without the all groups'
/// constraints.
#[cfg(not(feature = "xsd11"))]
#[test]
fn without_the_xsd11_feature_a_merge_through_a_reference_is_refused() {
    let all1 = r#"<xs:all><xs:element name="e1"/></xs:all>"#;
    for text in [
        ext(all1, false, r#"<xs:group ref="gE2"/>"#, false),
        ext(
            r#"<xs:group ref="g"/>"#,
            false,
            r#"<xs:all><xs:element name="e2"/></xs:all>"#,
            false,
        ),
    ] {
        let e = compile(XsdVersion::V1_1, &text).expect_err("no merging matcher in this build");
        assert!(
            e.contains("Feature not supported") && e.contains("`xsd11` feature"),
            "{e}"
        );
    }
}
