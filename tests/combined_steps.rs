//! Verdicts that only the changes together give: white space in a CDATA
//! section inside an element whose type is an empty compositor under XSD 1.0;
//! the placement of an all group under both versions over the same bases; and
//! Element Declarations Consistent for model group definitions that hold
//! particles with minOccurs = maxOccurs = 0. Every expected verdict is the
//! Recommendation's (`V` valid, `I` invalid, `R` a schema error).

use xsd_schema::validation::{
    drive_navigator, drive_quick_xml, drive_quick_xml_bytes, CollectingValidationSink,
    SchemaValidator, SchemaValidity, ValidationFlags, ValidationRuntime,
};
use xsd_schema::{RoXmlNavigator, SchemaSet, SchemaSetBuilder, XsdVersion};

const XS: &str = r#"xmlns:xs="http://www.w3.org/2001/XMLSchema""#;
const XSI: &str = r#"xmlns:xsi="http://www.w3.org/2001/XMLSchema-instance""#;
const Z: &str = r#"minOccurs="0" maxOccurs="0""#;

fn compile(version: XsdVersion, text: &str) -> Result<SchemaSet, String> {
    SchemaSetBuilder::with_version(version)
        .add_source(text, "file:///combined_steps.xsd")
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

fn verdict(root: Option<SchemaValidity>, errors: usize) -> char {
    match (root, errors == 0) {
        (Some(SchemaValidity::Valid), true) => 'V',
        (Some(SchemaValidity::Invalid), false) => 'I',
        _ => '?',
    }
}

/// The verdict of each driver for `xml`.
fn verdicts(ss: &SchemaSet, xml: &str) -> Vec<(&'static str, char)> {
    let validator = SchemaValidator::new(ss, ValidationFlags::default());
    let run = |drive: &dyn Fn(
        &mut ValidationRuntime<'_, CollectingValidationSink<'_>>,
    ) -> Option<SchemaValidity>| {
        let (mut errors, mut warnings) = (Vec::new(), Vec::new());
        let mut rt = validator.start_run(CollectingValidationSink {
            errors: &mut errors,
            warnings: &mut warnings,
        });
        let root = drive(&mut rt);
        drop(rt);
        verdict(root, errors.len())
    };
    let mut out = vec![
        (
            "in place",
            run(&|rt| {
                drive_quick_xml_bytes(xml.as_bytes(), rt, ss)
                    .expect("drive")
                    .root_validity
            }),
        ),
        (
            "buffered",
            run(&|rt| {
                drive_quick_xml(xml.as_bytes(), rt, ss)
                    .expect("drive")
                    .root_validity
            }),
        ),
    ];
    let doc = roxmltree::Document::parse(xml).expect("well-formed");
    let nav = RoXmlNavigator::new(&doc);
    out.push((
        "navigator",
        run(&|rt| drive_navigator(&nav, rt, ss).expect("drive").root_validity),
    ));
    #[cfg(feature = "xsd11")]
    {
        use xsd_schema::document::{
            build_typed_document_with, BufferDocument, BufferDocumentOptions, TypedBuildOptions,
        };
        use xsd_schema::validation::{drive_buffer_document, NoopHandler};
        let arena = bumpalo::Bump::new();
        let buffer = BufferDocument::from_reader(
            xml.as_bytes(),
            &arena,
            &ss.name_table,
            BufferDocumentOptions::default(),
            None,
        )
        .expect("buffer build");
        out.push((
            "document buffer",
            run(&|rt| {
                drive_buffer_document(&buffer, rt, ss)
                    .expect("drive")
                    .root_validity
            }),
        ));
        let typed_arena = bumpalo::Bump::new();
        out.push((
            "typed builder",
            run(&|rt| {
                build_typed_document_with(
                    xml.as_bytes(),
                    &typed_arena,
                    ss,
                    rt,
                    &mut NoopHandler,
                    TypedBuildOptions::default(),
                )
                .expect("typed build")
                .outcome
                .root_validity
            }),
        ));
    }
    out
}

/// With `plan-build`: whether the plan answers `Valid`.
#[cfg(feature = "plan-build")]
fn plan_valid(ss: &SchemaSet, xml: &str) -> bool {
    use xsd_schema::plan;
    let (data, _) = plan::build(ss);
    let mut scratch = plan::Scratch::new();
    plan::check(data.as_ref(), xml.as_bytes(), &mut scratch) == plan::Verdict::Valid
}

/// Checks `rows` (documents and verdicts) of `text` under `version`.
fn check(
    version: XsdVersion,
    label: &str,
    text: &str,
    rows: &[(&str, char)],
    wrong: &mut Vec<String>,
) {
    let ss = match compile(version, text) {
        Ok(ss) => ss,
        Err(e) => {
            wrong.push(format!("{version:?} {label}: refused: {e}"));
            return;
        }
    };
    for (xml, want) in rows {
        for (driver, got) in verdicts(&ss, xml) {
            if got != *want {
                wrong.push(format!(
                    "{version:?} {label} {xml:?} ({driver}): {got}, want {want}"
                ));
            }
        }
        #[cfg(feature = "plan-build")]
        if *want == 'I' && plan_valid(&ss, xml) {
            wrong.push(format!("{version:?} {label} {xml:?}: plan Valid"));
        }
    }
}

/// White space in a CDATA section inside an element whose type is an empty
/// compositor (an empty {content type} under XSD 1.0 §3.4.2 clauses 2.1.2,
/// 2.1.3 and 2.1.5, under XSD 1.1 §3.4.2.3.3 clause 2.1) is invalid
/// (cvc-complex-type clause 2.1), in every driver.
#[test]
fn white_space_in_a_cdata_section_in_an_empty_compositor_type() {
    let ty = |content: &str, extra: &str| {
        format!(
            r#"<xs:schema {XS}>{extra}<xs:complexType name="T">{content}</xs:complexType><xs:element name="doc" type="T" nillable="true"/></xs:schema>"#
        )
    };
    let nil = format!(r#"<doc {XSI} xsi:nil="true"><![CDATA[ ]]></doc>"#);
    let rows: Vec<(&str, char)> = vec![
        ("<doc/>", 'V'),
        ("<doc><![CDATA[]]></doc>", 'V'),
        ("<doc> </doc>", 'I'),
        ("<doc><![CDATA[ ]]></doc>", 'I'),
        ("<doc><![CDATA[\t]]></doc>", 'I'),
        ("<doc><![CDATA[\n]]></doc>", 'I'),
        ("<doc><![CDATA[ ]]><![CDATA[ ]]></doc>", 'I'),
        (nil.as_str(), 'I'),
    ];
    let mut wrong = Vec::new();
    let types: Vec<(&str, String)> = vec![
        ("a type <xs:sequence/>", ty("<xs:sequence/>", "")),
        ("a type <xs:all/>", ty("<xs:all/>", "")),
        (
            r#"a type <xs:choice minOccurs="0"/>"#,
            ty(r#"<xs:choice minOccurs="0"/>"#, ""),
        ),
        (
            "an empty sequence base, extended by attributes only",
            ty(
                r#"<xs:complexContent><xs:extension base="B"><xs:attribute name="a"/></xs:extension></xs:complexContent>"#,
                r#"<xs:complexType name="B"><xs:sequence/></xs:complexType>"#,
            ),
        ),
        (
            "an empty all base, extended by an empty sequence",
            ty(
                r#"<xs:complexContent><xs:extension base="B"><xs:sequence/></xs:extension></xs:complexContent>"#,
                r#"<xs:complexType name="B"><xs:all/></xs:complexType>"#,
            ),
        ),
    ];
    for version in versions() {
        for (label, text) in &types {
            check(version, label, text, &rows, &mut wrong);
        }
        // Controls: a mixed empty sequence takes text; element-only content
        // takes white space.
        let mixed = format!(
            r#"<xs:schema {XS}><xs:complexType name="T" mixed="true"><xs:sequence/></xs:complexType><xs:element name="doc" type="T"/></xs:schema>"#
        );
        check(
            version,
            "a mixed type <xs:sequence/>",
            &mixed,
            &[
                ("<doc><![CDATA[ ]]></doc>", 'V'),
                ("<doc><![CDATA[x]]></doc>", 'V'),
            ],
            &mut wrong,
        );
        check(
            version,
            "a type sequence(optional e1)",
            &ty(
                r#"<xs:sequence><xs:element name="e1" minOccurs="0"/></xs:sequence>"#,
                "",
            ),
            &[
                ("<doc><![CDATA[ ]]></doc>", 'V'),
                ("<doc><![CDATA[x]]></doc>", 'I'),
            ],
            &mut wrong,
        );
    }
    assert!(
        wrong.is_empty(),
        "{} wrong:\n{}",
        wrong.len(),
        wrong.join("\n")
    );
}

/// An all group extending a base that is no empty base and has no all group
/// as its particle is refused under both versions (XSD 1.0 §3.4.2 clause
/// 3.2.3; XSD 1.1 §3.4.2.3.3 clause 4.2.3.3; All Group Limited): the
/// extension's content type would be a sequence holding it.
#[test]
fn an_all_group_over_a_base_that_is_no_empty_base_under_both_versions() {
    let groups = r#"<xs:group name="g2"><xs:all><xs:element name="e1"/><xs:element name="e2"/></xs:all></xs:group>"#;
    let ext = |base: &str, mixed: bool| {
        let m = if mixed { r#" mixed="true""# } else { "" };
        format!(
            r#"<xs:schema {XS}>{groups}<xs:complexType name="B"{m}>{base}</xs:complexType><xs:complexType name="T"{m}><xs:complexContent><xs:extension base="B"><xs:group ref="g2"/></xs:extension></xs:complexContent></xs:complexType><xs:element name="doc" type="T"/></xs:schema>"#
        )
    };
    let mut wrong = Vec::new();
    for version in versions() {
        for (label, text) in [
            (
                "a base <xs:choice/> with the default minOccurs",
                ext("<xs:choice/>", false),
            ),
            (
                "a mixed empty sequence base, mixed",
                ext("<xs:sequence/>", true),
            ),
            (
                "a base sequence(optional e0)",
                ext(
                    r#"<xs:sequence><xs:element name="e0" minOccurs="0"/></xs:sequence>"#,
                    false,
                ),
            ),
            ("a mixed base without content, mixed", ext("", true)),
        ] {
            match compile(version, &text) {
                Err(e) if e.contains("cos-all-limited") => {}
                result => wrong.push(format!("{version:?} {label}: {:?}", result.map(|_| ()))),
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

/// A model group definition is checked for Element Declarations Consistent
/// on its own, used or not, and a particle with minOccurs = maxOccurs = 0 in
/// it is no component: its declarations take no part.
#[test]
fn model_group_definitions_with_zero_occurrence_particles() {
    let schema = |groups: &str, content: &str| {
        format!(
            r#"<xs:schema {XS}>{groups}<xs:complexType name="T">{content}</xs:complexType><xs:element name="doc" type="T"/></xs:schema>"#
        )
    };
    let zero_decl = format!(
        r#"<xs:group name="g"><xs:sequence><xs:element name="e1" type="xs:int"/><xs:element name="e1" type="xs:string" {Z}/></xs:sequence></xs:group>"#
    );
    let bad = r#"<xs:group name="bad"><xs:sequence><xs:element name="e1" type="xs:int"/><xs:element name="e1" type="xs:string"/></xs:sequence></xs:group>"#;
    let zero_ref_to_bad = format!(
        r#"<xs:group name="g"><xs:sequence><xs:element name="x"/><xs:sequence {Z}><xs:group ref="bad"/></xs:sequence></xs:sequence></xs:group>"#
    );
    let plain = r#"<xs:sequence><xs:element name="x"/></xs:sequence>"#;
    let cases: Vec<(&str, String, char)> = vec![
        (
            "an unused definition with a zero-occurrence declaration of another type",
            schema(&zero_decl, plain),
            'V',
        ),
        (
            "the same definition, used",
            schema(&zero_decl, r#"<xs:sequence><xs:group ref="g"/></xs:sequence>"#),
            'V',
        ),
        (
            "the same definition, used only through a zero-occurrence reference",
            schema(&zero_decl, &format!(r#"<xs:sequence><xs:group ref="g" {Z}/><xs:element name="x"/></xs:sequence>"#)),
            'V',
        ),
        (
            "an unused definition that references an inconsistent one from a zero-occurrence compositor",
            schema(&format!("{bad}{zero_ref_to_bad}"), plain),
            'R',
        ),
        (
            "an inconsistent definition used only through a zero-occurrence reference",
            schema(bad, &format!(r#"<xs:sequence><xs:group ref="bad" {Z}/><xs:element name="x"/></xs:sequence>"#)),
            'R',
        ),
    ];
    let mut wrong = Vec::new();
    for version in versions() {
        for (label, text, want) in &cases {
            match (compile(version, text), want) {
                (Ok(_), 'V') => {}
                (Err(e), 'R') if e.contains("cos-element-consistent") => {}
                (result, _) => wrong.push(format!("{version:?} {label}: {:?}", result.map(|_| ()))),
            }
        }
    }
    // XSD 1.1: the type-table rule, with a zero-occurrence declaration in an
    // unused definition beside a lax wildcard.
    #[cfg(feature = "xsd11")]
    {
        let text = format!(
            r#"<xs:schema {XS}><xs:group name="gw"><xs:sequence><xs:element name="e1" type="xs:string" {Z}><xs:alternative test="@a" type="xs:token"/></xs:element><xs:any processContents="lax"/></xs:sequence></xs:group><xs:element name="e1" type="xs:string"/></xs:schema>"#
        );
        if let Err(e) = compile(XsdVersion::V1_1, &text) {
            wrong.push(format!("V1_1 an unused definition with a zero-occurrence declaration with a type table: {e}"));
        }
    }
    assert!(
        wrong.is_empty(),
        "{} wrong:\n{}",
        wrong.len(),
        wrong.join("\n")
    );
}
