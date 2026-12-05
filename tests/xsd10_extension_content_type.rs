//! The {content type} of an XSD 1.0 extension, decided once as §3.4.2 says,
//! and where an all group may stand in it (All Group Limited).
//!
//! XSD 1.0 §3.4.2 (2004 Recommendation), the effective content: "2.1 If one
//! of the following is true 2.1.1 There is no <group>, <all>, <choice> or
//! <sequence> among the [children]; 2.1.2 There is an <all> or <sequence>
//! among the [children] with no [children] of its own excluding
//! <annotation>; 2.1.3 There is a <choice> among the [children] with no
//! [children] of its own excluding <annotation> whose minOccurs [attribute]
//! has the ·actual value· 0; , then … 2.1.4 If the ·effective mixed· is true,
//! then A particle … {term} A model group whose {compositor} is sequence and
//! whose {particles} is empty. 2.1.5 otherwise empty 2.2 otherwise the
//! particle corresponding to the <all>, <choice>, <group> or <sequence> among
//! the [children]." The extension: "3.2.1 If the ·effective content· is
//! empty, then the {content type} of the type definition ·resolved· to by the
//! ·actual value· of the base [attribute] 3.2.2 If the type definition
//! ·resolved· to by the ·actual value· of the base [attribute] has a {content
//! type} of empty, then a pair as per clause 3.1.2 above; 3.2.3 otherwise a
//! pair of mixed or elementOnly … and a particle whose … {term} A model group
//! whose {compositor} is sequence and whose {particles} are the particle of
//! the {content type} of the [base] followed by the ·effective content·."
//! All Group Limited (§3.8.6): an all group "appears only as … 1.1 the {model
//! group} property of a model group definition. 1.2 the {term} property of a
//! particle with {max occurs}=1 which is part of a pair which constitutes the
//! {content type} of a complex type definition."
//!
//! Every expected verdict below is the Recommendation's, written down per row
//! (`V` valid, `I` invalid, one letter per document; `REFUSED` a schema
//! error, `REFUSED:x` one whose message names `x`). XSD 1.1 verdicts (Structures 1.1 §3.4.2.3.3, the same results for
//! these rows) are asserted where the `xsd11` build gives them; the rows
//! where it does not are left out of the XSD 1.1 column (`None`). Both builds
//! run the XSD 1.0 column.

use xsd_schema::validation::{
    drive_quick_xml, CollectingValidationSink, SchemaValidator, SchemaValidity, ValidationFlags,
};
use xsd_schema::{SchemaSet, SchemaSetBuilder, XsdVersion};

const XS: &str = r#"xmlns:xs="http://www.w3.org/2001/XMLSchema""#;
const Z: &str = r#"minOccurs="0" maxOccurs="0""#;

/// The documents of the one-element rows.
const DOCS1: &[&str] = &[
    "<doc/>",
    "<doc><e1/></doc>",
    "<doc><e1/><e1/></doc>",
    "<doc><e1/><e3/></doc>",
    "<doc> </doc>",
];
/// The documents of the two-element rows.
const DOCS2: &[&str] = &[
    "<doc/>",
    "<doc><e1/></doc>",
    "<doc><e1/><e1/></doc>",
    "<doc><e1/><e2/></doc>",
    "<doc><e2/><e1/></doc>",
    "<doc> </doc>",
];

/// The documents of the mixed rows.
const DOCS_MIXED: &[&str] = &[
    "<doc/>",
    "<doc><e1/></doc>",
    "<doc>t</doc>",
    "<doc>t<e1/>t</doc>",
];
/// The documents of the choice(e1 | e2) rows.
const DOCS_CHOICE: &[&str] = &[
    "<doc/>",
    "<doc><e1/></doc>",
    "<doc><e2/></doc>",
    "<doc><e1/><e2/></doc>",
];

/// The groups every schema carries: `g` = all(e1), `g2` = all(e1, e2), and
/// `emptyAll` = an empty all group.
const GROUPS: &str = r#"<xs:group name="g"><xs:all><xs:element name="e1"/></xs:all></xs:group>
  <xs:group name="g2"><xs:all><xs:element name="e1"/><xs:element name="e2"/></xs:all></xs:group>
  <xs:group name="emptyAll"><xs:all/></xs:group>"#;

/// `T` extends `B` (`base`, mixed if `mixed_b`) by `ext` (mixed if
/// `mixed_t`); `doc` has type `T`; `extra` is added.
fn ext(base: &str, mixed_b: bool, ext: &str, mixed_t: bool, extra: &str) -> String {
    let mb = if mixed_b { r#" mixed="true""# } else { "" };
    let mt = if mixed_t { r#" mixed="true""# } else { "" };
    format!(
        r#"<xs:schema {XS}>
  {GROUPS}
  <xs:complexType name="B"{mb}>{base}</xs:complexType>
  <xs:complexType name="T"{mt}><xs:complexContent><xs:extension base="B">{ext}</xs:extension></xs:complexContent></xs:complexType>
  <xs:element name="doc" type="T"/>
  {extra}
</xs:schema>"#
    )
}

/// `doc` has type `T` with `content`.
fn plain(content: &str) -> String {
    format!(
        r#"<xs:schema {XS}><xs:complexType name="T">{content}</xs:complexType><xs:element name="doc" type="T"/></xs:schema>"#
    )
}

struct Row {
    label: String,
    text: String,
    docs: &'static [&'static str],
    /// The XSD 1.0 verdicts.
    v10: &'static str,
    /// The XSD 1.1 verdicts, where the `xsd11` build gives them.
    v11: Option<&'static str>,
}

fn row(
    label: impl Into<String>,
    text: String,
    docs: &'static [&'static str],
    v10: &'static str,
    v11: Option<&'static str>,
) -> Row {
    Row {
        label: label.into(),
        text,
        docs,
        v10,
        v11,
    }
}

fn rows() -> Vec<Row> {
    let gref = r#"<xs:group ref="g"/>"#;
    let all1 = r#"<xs:all><xs:element name="e1"/></xs:all>"#;
    let g2 = r#"<xs:group ref="g2"/>"#;
    let g2opt = r#"<xs:group ref="g2" minOccurs="0"/>"#;
    let inline2 = r#"<xs:all><xs:element name="e1"/><xs:element name="e2"/></xs:all>"#;
    let zero_base = format!(r#"<xs:sequence {Z}><xs:element name="z"/></xs:sequence>"#);
    let zero_default = format!(
        r#"<xs:sequence {Z}><xs:element name="z" type="xs:string" default="v"/></xs:sequence>"#
    );
    let kept_zero = format!(
        r#"<xs:sequence {Z}><xs:group ref="g2"/><xs:element name="z" type="xs:string" default="v"/></xs:sequence>"#
    );
    let choice12 = r#"<xs:choice><xs:element name="e1"/><xs:element name="e2"/></xs:choice>"#;
    let mut out = vec![
        // An empty base: clause 3.2.2, the all group is the content type's.
        row("an empty all base, a reference to all(e1)", ext("<xs:all/>", false, gref, false, ""), DOCS1, "IVIII", Some("IVIII")),
        row("an empty sequence base, a reference to all(e1)", ext("<xs:sequence/>", false, gref, false, ""), DOCS1, "IVIII", Some("IVIII")),
        row("an empty choice minOccurs=0 base, a reference to all(e1)", ext(r#"<xs:choice minOccurs="0"/>"#, false, gref, false, ""), DOCS1, "IVIII", Some("IVIII")),
        row("an empty all base, an inline all(e1)", ext("<xs:all/>", false, all1, false, ""), DOCS1, "IVIII", Some("IVIII")),
        row("an empty sequence base, an inline all(e1)", ext("<xs:sequence/>", false, all1, false, ""), DOCS1, "IVIII", Some("IVIII")),
        row("a base without content, a reference to all(e1)", ext("", false, gref, false, ""), DOCS1, "IVIII", Some("IVIII")),
        row("a base whose particle has minOccurs = maxOccurs = 0, a reference to all(e1)", ext(&zero_base, false, gref, false, ""), DOCS1, "IVIII", Some("IVIII")),
        row("a non-mixed empty all base, a mixed extension by a reference to all(e1)", ext("<xs:all/>", false, gref, true, ""), DOCS1, "IVIII", None),
        // Clause 3.2.1: an empty effective content keeps the base's.
        row("all(e1), extended by attributes only", ext(all1, false, r#"<xs:attribute name="a"/>"#, false, ""), DOCS1, "IVIII", Some("IVIII")),
        row("all(e1), extended by an empty sequence", ext(all1, false, "<xs:sequence/>", false, ""), DOCS1, "IVIII", Some("IVIII")),
        row(
            "all(e1), extended by a sequence with minOccurs = maxOccurs = 0 holding a defaulted element",
            ext(all1, false, &format!(r#"<xs:sequence {Z}><xs:element name="z" type="xs:string" default="v"/></xs:sequence>"#), false, ""),
            DOCS1,
            "IVIII",
            Some("IVIII"),
        ),
        // Clause 3.2.3 with an all group on either side: a schema error.
        row("all(e1), extended by sequence(e3)", ext(all1, false, r#"<xs:sequence><xs:element name="e3"/></xs:sequence>"#, false, ""), DOCS1, ALL_IN_SEQUENCE, Some(ALL_IN_SEQUENCE)),
        row("a reference to all(e1), extended by a reference to all(e1)", ext(gref, false, gref, false, ""), DOCS1, ALL_IN_SEQUENCE, None),
        row("a reference to an empty all group, extended by a reference to all(e1)", ext(r#"<xs:group ref="emptyAll"/>"#, false, gref, false, ""), DOCS1, ALL_IN_SEQUENCE, None),
        row("a mixed empty all base, a mixed extension by a reference to all(e1)", ext("<xs:all/>", true, gref, true, ""), DOCS1, ALL_IN_SEQUENCE, Some(ALL_IN_SEQUENCE)),
        row(
            "an extension by all(e1) of a base without particle, extended again by sequence(e9)",
            ext(&zero_base, false, all1, false, r#"<xs:complexType name="T2"><xs:complexContent><xs:extension base="T"><xs:sequence><xs:element name="e9"/></xs:sequence></xs:extension></xs:complexContent></xs:complexType><xs:element name="doc2" type="T2"/>"#),
            DOCS1,
            ALL_IN_SEQUENCE,
            Some(ALL_IN_SEQUENCE),
        ),
        // A mixed extension without a particle of its own: its effective
        // content is an empty sequence (clause 2.1.4), not empty, so clause
        // 3.2.3 puts the base's all group into a sequence. XSD 1.1 keeps the
        // base particle (§3.4.2.3.3 clause 4.2.3.1).
        row("a mixed all(e1), extended by attributes only, mixed", ext(all1, true, r#"<xs:attribute name="a"/>"#, true, ""), DOCS_MIXED, ALL_IN_SEQUENCE, Some("IVIV")),
        row(
            "a mixed all(e1), extended by nothing with <complexContent mixed=\"true\">",
            format!(r#"<xs:schema {XS}>
  {GROUPS}
  <xs:complexType name="B" mixed="true">{all1}</xs:complexType>
  <xs:complexType name="T"><xs:complexContent mixed="true"><xs:extension base="B"/></xs:complexContent></xs:complexType>
  <xs:element name="doc" type="T"/>
</xs:schema>"#),
            DOCS_MIXED,
            ALL_IN_SEQUENCE,
            Some("IVIV"),
        ),
        row("a mixed reference to all(e1), extended by attributes only, mixed", ext(gref, true, r#"<xs:attribute name="a"/>"#, true, ""), DOCS_MIXED, ALL_IN_SEQUENCE, Some("IVIV")),
        row(
            "a mixed all(e1, e2), extended by a kept sequence with minOccurs = maxOccurs = 0, mixed",
            ext(inline2, true, &kept_zero, true, ""),
            DOCS2,
            ALL_IN_SEQUENCE,
            Some("IIIVVI"),
        ),
        // Clause 3.2.2 for other own content and other empty bases.
        row("an empty all base, an inline choice(e1 | e2)", ext("<xs:all/>", false, choice12, false, ""), DOCS_CHOICE, "IVVI", Some("IVVI")),
        row("an empty sequence base, an inline choice(e1 | e2)", ext("<xs:sequence/>", false, choice12, false, ""), DOCS_CHOICE, "IVVI", Some("IVVI")),
        row(
            "a base reference to all(e1, e2) with minOccurs = maxOccurs = 0, an inline all(e1, e2)",
            ext(&format!(r#"<xs:group ref="g2" {Z}/>"#), false, inline2, false, ""),
            DOCS2,
            "IIIVVI",
            Some("IIIVVI"),
        ),
        row("a base sequence with minOccurs = maxOccurs = 0, an inline all(e1, e2)", ext(&zero_base, false, inline2, false, ""), DOCS2, "IIIVVI", Some("IIIVVI")),
        row(
            "a base all with minOccurs = maxOccurs = 0 (XSD 1.1 only), an inline choice(e1 | e2)",
            ext(&format!(r#"<xs:all {Z}><xs:element name="z"/></xs:all>"#), false, choice12, false, ""),
            DOCS_CHOICE,
            "REFUSED",
            Some("IVVI"),
        ),
        // A mixed extension of a base with empty content (XSD 1.1:
        // cos-ct-extends 1.4.3.2.1 allows it too; the xsd11 build refuses it).
        row("an empty sequence base, a mixed extension by sequence(e1)", ext("<xs:sequence/>", false, r#"<xs:sequence><xs:element name="e1"/></xs:sequence>"#, true, ""), DOCS_MIXED, "IVIV", None),
        row("an empty sequence base, a mixed extension by nothing", ext("<xs:sequence/>", false, "", true, ""), DOCS_MIXED, "VIVI", None),
        row("an empty all base, a mixed extension by nothing", ext("<xs:all/>", false, "", true, ""), DOCS_MIXED, "VIVI", None),
        // Clause 3.2.1: a kept zero-occurrence particle is no content.
        row("all(e1, e2), extended by a sequence with minOccurs = maxOccurs = 0 holding a defaulted element", ext(inline2, false, &zero_default, false, ""), DOCS2, "IIIVVI", Some("IIIVVI")),
        row("all(e1, e2), extended by such a sequence that also references all(e1, e2)", ext(inline2, false, &kept_zero, false, ""), DOCS2, "IIIVVI", Some("IIIVVI")),
        // Controls that are no empty base.
        row("control: a base <xs:choice/> (minOccurs 1), a reference to all(e1, e2)", ext("<xs:choice/>", false, g2, false, ""), DOCS2, ALL_IN_SEQUENCE, None),
        row("control: a mixed empty sequence base, a mixed reference to all(e1, e2)", ext("<xs:sequence/>", true, g2, true, ""), DOCS2, ALL_IN_SEQUENCE, None),
        row(
            "control: a base sequence(optional e0), a reference to all(e1, e2)",
            ext(r#"<xs:sequence><xs:element name="e0" minOccurs="0"/></xs:sequence>"#, false, g2, false, ""),
            DOCS2,
            ALL_IN_SEQUENCE,
            None,
        ),
        // Types that are themselves an empty compositor: empty content, so
        // white space is invalid too (cvc-complex-type clause 2.1).
        row("a type <xs:choice/>", plain("<xs:choice/>"), DOCS2, "IIIIII", Some("IIIIII")),
        row("a type without content", plain(""), DOCS1, "VIIII", Some("VIIII")),
        row("a type <xs:sequence/>", plain("<xs:sequence/>"), DOCS1, "VIIII", Some("VIIII")),
        row("a type <xs:all/>", plain("<xs:all/>"), DOCS1, "VIIII", Some("VIIII")),
        row(r#"a type <xs:choice minOccurs="0"/>"#, plain(r#"<xs:choice minOccurs="0"/>"#), DOCS1, "VIIII", Some("VIIII")),
        // Clause 3.2.1 over an empty base: the base's empty content.
        row("an empty sequence base, extended by attributes only", ext("<xs:sequence/>", false, r#"<xs:attribute name="a"/>"#, false, ""), DOCS1, "VIIII", Some("VIIII")),
        row("an empty all base, extended by an empty sequence", ext("<xs:all/>", false, "<xs:sequence/>", false, ""), DOCS1, "VIIII", Some("VIIII")),
        // Controls: a mixed empty sequence (2.1.4) takes text; element-only
        // content takes white space.
        row("control: a mixed type <xs:sequence/>", format!(r#"<xs:schema {XS}><xs:complexType name="T" mixed="true"><xs:sequence/></xs:complexType><xs:element name="doc" type="T"/></xs:schema>"#), DOCS1, "VIIIV", Some("VIIIV")),
        row("control: a type sequence(optional e1)", plain(r#"<xs:sequence><xs:element name="e1" minOccurs="0"/></xs:sequence>"#), DOCS1, "VVIIV", Some("VVIIV")),
    ];
    for (base_name, base) in [
        ("empty sequence", "<xs:sequence/>"),
        ("empty choice minOccurs=0", r#"<xs:choice minOccurs="0"/>"#),
        ("empty all", "<xs:all/>"),
    ] {
        out.push(row(
            format!("an {base_name} base, a reference to all(e1, e2)"),
            ext(base, false, g2, false, ""),
            DOCS2,
            "IIIVVI",
            Some("IIIVVI"),
        ));
        out.push(row(
            format!("an {base_name} base, an optional reference to all(e1, e2)"),
            ext(base, false, g2opt, false, ""),
            DOCS2,
            "VIIVVV",
            Some("VIIVVV"),
        ));
        out.push(row(
            format!("an {base_name} base, an inline all(e1, e2)"),
            ext(base, false, inline2, false, ""),
            DOCS2,
            "IIIVVI",
            Some("IIIVVI"),
        ));
    }
    out
}

/// A schema error for an all group that clause 3.2.3 (XSD 1.1: 4.2.3.3)
/// would put into a sequence.
const ALL_IN_SEQUENCE: &str = "REFUSED:cos-all-limited";

fn compile(version: XsdVersion, text: &str) -> Result<SchemaSet, String> {
    SchemaSetBuilder::with_version(version)
        .add_source(text, "file:///xsd10_extension_content_type.xsd")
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
    let refused = want
        .strip_prefix("REFUSED")
        .map(|r| r.trim_start_matches(':'));
    let ss = match (compile(version, text), refused) {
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
fn the_content_type_of_an_xsd10_extension_is_decided_by_the_recommendation() {
    let mut wrong = Vec::new();
    for r in rows() {
        check(
            XsdVersion::V1_0,
            &r.label,
            &r.text,
            r.docs,
            r.v10,
            &mut wrong,
        );
        if cfg!(feature = "xsd11") {
            if let Some(v11) = r.v11 {
                check(XsdVersion::V1_1, &r.label, &r.text, r.docs, v11, &mut wrong);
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
