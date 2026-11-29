//! A nilled element has no character children, white space included.
//!
//! XSD 1.0 §3.3.4 cvc-elt: when `xsi:nil` is true, "3.2.1 The element
//! information item must have no character or element information item
//! [children]"; Structures 1.1 §3.3.4.3: "3.2.3 E has xsi:nil = true (that is,
//! E is ·nilled·), and all of the following are true: 3.2.3.1 E has no
//! character or element information item [children]." This holds for every
//! content type, element-only included: the white space element-only content
//! takes (§3.4.4.2 clause 1.3) is a rule for elements that are not nilled. An
//! empty text run or an empty CDATA section is no character; comments and
//! processing instructions are no character children.
//!
//! Every verdict below is the Recommendation's, for every driver, under both
//! versions where the build has them.

use xsd_schema::validation::{
    drive_navigator, drive_quick_xml, drive_quick_xml_bytes, CollectingValidationSink,
    SchemaValidator, SchemaValidity, ValidationFlags, ValidationRuntime,
};
use xsd_schema::{RoXmlNavigator, SchemaSet, SchemaSetBuilder, XsdVersion};

const XS: &str = r#"xmlns:xs="http://www.w3.org/2001/XMLSchema""#;
const XSI: &str = r#"xmlns:xsi="http://www.w3.org/2001/XMLSchema-instance""#;

fn compile(version: XsdVersion, text: &str) -> SchemaSet {
    SchemaSetBuilder::with_version(version)
        .add_source(text, "file:///nilled_element_characters.xsd")
        .and_then(|b| b.compile())
        .map(|c| c.into_schema_set())
        .unwrap_or_else(|e| panic!("{version:?}: {e}"))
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

fn nil(body: &str) -> String {
    format!(r#"<doc {XSI} xsi:nil="true">{body}</doc>"#)
}

#[test]
fn a_nilled_element_takes_no_character_in_any_content_type() {
    // Each schema with the verdicts of its content type, not nilled, for
    // `<doc> </doc>`, `<doc><![CDATA[ ]]></doc>` and `<doc>x</doc>`.
    let schemas: Vec<(&str, String, &str)> = vec![
        (
            "element-only content",
            format!(
                r#"<xs:schema {XS}><xs:element name="doc" nillable="true"><xs:complexType><xs:sequence><xs:element name="e1" minOccurs="0"/></xs:sequence></xs:complexType></xs:element></xs:schema>"#
            ),
            "VVI",
        ),
        (
            "mixed content",
            format!(
                r#"<xs:schema {XS}><xs:element name="doc" nillable="true"><xs:complexType mixed="true"><xs:sequence><xs:element name="e1" minOccurs="0"/></xs:sequence></xs:complexType></xs:element></xs:schema>"#
            ),
            "VVV",
        ),
        (
            "empty content",
            format!(
                r#"<xs:schema {XS}><xs:element name="doc" nillable="true"><xs:complexType/></xs:element></xs:schema>"#
            ),
            "III",
        ),
        (
            "xs:string",
            format!(
                r#"<xs:schema {XS}><xs:element name="doc" type="xs:string" nillable="true"/></xs:schema>"#
            ),
            "VVV",
        ),
        (
            "simple content",
            format!(
                r#"<xs:schema {XS}><xs:element name="doc" nillable="true"><xs:complexType><xs:simpleContent><xs:extension base="xs:string"><xs:attribute name="a"/></xs:extension></xs:simpleContent></xs:complexType></xs:element></xs:schema>"#
            ),
            "VVV",
        ),
    ];
    let rows: Vec<(&str, String, char)> = vec![
        ("nothing", nil(""), 'V'),
        ("an empty CDATA section", nil("<![CDATA[]]>"), 'V'),
        ("a comment", nil("<!--c-->"), 'V'),
        ("a processing instruction", nil("<?p x?>"), 'V'),
        ("a space", nil(" "), 'I'),
        ("a line end", nil("\n"), 'I'),
        ("white space around a comment", nil(" <!--c--> "), 'I'),
        ("a CDATA section of a space", nil("<![CDATA[ ]]>"), 'I'),
        ("&#x20;", nil("&#x20;"), 'I'),
        ("x", nil("x"), 'I'),
        ("a CDATA section of x", nil("<![CDATA[x]]>"), 'I'),
        // Controls: not nilled.
        ("not nilled, nothing", "<doc/>".into(), 'V'),
        (
            r#"xsi:nil="false", nothing"#,
            format!(r#"<doc {XSI} xsi:nil="false"/>"#),
            'V',
        ),
    ];
    let controls = ["<doc> </doc>", "<doc><![CDATA[ ]]></doc>", "<doc>x</doc>"];
    let mut wrong = Vec::new();
    for version in versions() {
        for (label, text, not_nilled) in &schemas {
            let ss = compile(version, text);
            let control_rows = controls
                .iter()
                .zip(not_nilled.chars())
                .map(|(xml, want)| ("control: not nilled", xml.to_string(), want));
            for (row, xml, want) in rows.iter().cloned().chain(control_rows) {
                let (row, xml, want) = (&row, &xml, &want);
                for (driver, got) in verdicts(&ss, xml) {
                    if got != *want {
                        wrong.push(format!(
                            "{version:?} {label} / {row} ({driver}): {got}, want {want}"
                        ));
                    }
                }
                // The plan answers `Unknown` for a document with `xsi:nil`, so
                // only the controls exercise this check.
                #[cfg(feature = "plan-build")]
                if *want == 'I' && plan_valid(&ss, xml) {
                    wrong.push(format!("{version:?} {label} / {row}: plan Valid"));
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
