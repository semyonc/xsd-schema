//! White space in a CDATA section is character content: an element whose
//! {content type} is empty takes none.
//!
//! XSD 1.0 §3.4.4 cvc-complex-type: "2.1 If the {content type} is empty, then
//! the element information item has no character or element information item
//! [children]"; Structures 1.1 §3.4.4.2 Element Locally Valid (Complex Type):
//! "1.1 If T.{content type}.{variety} = empty, then E has no character or
//! element information item [children]." The characters of a CDATA section
//! are character information items, white space or not. An empty CDATA section
//! holds none. Element-only content takes white space, a CDATA section of it
//! too ("other than those whose [character code] is defined as a white space",
//! clause 2.3 / 1.3).
//!
//! Every verdict below is the Recommendation's, for every driver (the
//! streaming reader, in place and buffered; the navigator over a parsed tree;
//! with `xsd11` the document buffer and the typed builder), under both
//! versions where the build has them. With `plan-build` the plan answers
//! `Valid` for no document a row calls invalid.

use xsd_schema::validation::{
    drive_navigator, drive_quick_xml, drive_quick_xml_bytes, CollectingValidationSink,
    SchemaValidator, SchemaValidity, ValidationFlags,
};
use xsd_schema::{RoXmlNavigator, SchemaSet, SchemaSetBuilder, XsdVersion};

const XS: &str = r#"xmlns:xs="http://www.w3.org/2001/XMLSchema""#;
const XSI: &str = r#"xmlns:xsi="http://www.w3.org/2001/XMLSchema-instance""#;

/// `doc` has type `T` with `content`; `doc` is nillable.
fn schema(content: &str, mixed: bool) -> String {
    let mixed = if mixed { r#" mixed="true""# } else { "" };
    format!(
        r#"<xs:schema {XS}><xs:complexType name="T"{mixed}>{content}</xs:complexType><xs:element name="doc" type="T" nillable="true"/></xs:schema>"#
    )
}

/// The documents of an empty content type and their verdicts.
fn empty_rows() -> Vec<(String, char)> {
    let nil = |body: &str| format!(r#"<doc {XSI} xsi:nil="true">{body}</doc>"#);
    vec![
        ("<doc/>".into(), 'V'),
        ("<doc></doc>".into(), 'V'),
        ("<doc><![CDATA[]]></doc>".into(), 'V'),
        ("<doc><![CDATA[]]><![CDATA[]]></doc>".into(), 'V'),
        ("<doc> </doc>".into(), 'I'),
        ("<doc><![CDATA[ ]]></doc>".into(), 'I'),
        ("<doc><![CDATA[\t]]></doc>".into(), 'I'),
        ("<doc><![CDATA[\n]]></doc>".into(), 'I'),
        ("<doc><![CDATA[\r]]></doc>".into(), 'I'),
        ("<doc><![CDATA[ ]]><![CDATA[ ]]></doc>".into(), 'I'),
        ("<doc><!--c--><![CDATA[ ]]></doc>".into(), 'I'),
        ("<doc><?p x?><![CDATA[ ]]></doc>".into(), 'I'),
        ("<doc><![CDATA[x]]></doc>".into(), 'I'),
        ("<doc>x</doc>".into(), 'I'),
        ("<doc>&#x20;</doc>".into(), 'I'),
        ("<doc>&#10;</doc>".into(), 'I'),
        ("<doc><![CDATA[]]>&#x20;</doc>".into(), 'I'),
        (nil(""), 'V'),
        (nil(" "), 'I'),
        (nil("<![CDATA[ ]]>"), 'I'),
    ]
}

fn compile(version: XsdVersion, text: &str) -> SchemaSet {
    SchemaSetBuilder::with_version(version)
        .add_source(text, "file:///cdata_white_space_empty_content.xsd")
        .and_then(|b| b.compile())
        .map(|c| c.into_schema_set())
        .unwrap_or_else(|e| panic!("{version:?}: {e}"))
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
    let mut out = Vec::new();
    let run = |drive: &dyn Fn(
        &mut xsd_schema::validation::ValidationRuntime<'_, CollectingValidationSink<'_>>,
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
    out.push((
        "in place",
        run(&|rt| {
            drive_quick_xml_bytes(xml.as_bytes(), rt, ss)
                .expect("drive")
                .root_validity
        }),
    ));
    out.push((
        "buffered",
        run(&|rt| {
            drive_quick_xml(xml.as_bytes(), rt, ss)
                .expect("drive")
                .root_validity
        }),
    ));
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

fn versions() -> Vec<XsdVersion> {
    if cfg!(feature = "xsd11") {
        vec![XsdVersion::V1_0, XsdVersion::V1_1]
    } else {
        vec![XsdVersion::V1_0]
    }
}

fn check(label: &str, text: &str, rows: &[(String, char)], wrong: &mut Vec<String>) {
    for version in versions() {
        let ss = compile(version, text);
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
}

#[test]
fn empty_content_takes_no_character_from_a_cdata_section() {
    let mut wrong = Vec::new();
    let rows = empty_rows();
    check(
        "a type without content",
        &schema("", false),
        &rows,
        &mut wrong,
    );
    let attributes: Vec<(String, char)> = rows
        .iter()
        .map(|(xml, want)| (xml.replacen("<doc", "<doc a=\"1\"", 1), *want))
        .collect();
    check(
        "a type with attributes only",
        &schema(r#"<xs:attribute name="a"/>"#, false),
        &attributes,
        &mut wrong,
    );
    // A particle with minOccurs = maxOccurs = 0 is no component: empty
    // content under both versions.
    check(
        "a type whose particle has minOccurs = maxOccurs = 0",
        &schema(
            r#"<xs:sequence minOccurs="0" maxOccurs="0"><xs:element name="z"/></xs:sequence>"#,
            false,
        ),
        &rows,
        &mut wrong,
    );
    assert!(
        wrong.is_empty(),
        "{} wrong:\n{}",
        wrong.len(),
        wrong.join("\n")
    );
}

#[test]
fn other_content_types_read_a_cdata_section_as_before() {
    let mut wrong = Vec::new();
    let seq = r#"<xs:sequence><xs:element name="e1" minOccurs="0"/></xs:sequence>"#;
    check(
        "element-only content",
        &schema(seq, false),
        &[
            ("<doc><![CDATA[ ]]></doc>".into(), 'V'),
            ("<doc> <![CDATA[ ]]> <e1/></doc>".into(), 'V'),
            ("<doc><![CDATA[x]]></doc>".into(), 'I'),
        ],
        &mut wrong,
    );
    check(
        "mixed content",
        &schema(seq, true),
        &[
            ("<doc><![CDATA[ ]]></doc>".into(), 'V'),
            ("<doc><![CDATA[x]]><e1/></doc>".into(), 'V'),
        ],
        &mut wrong,
    );
    let simple = |decl: &str| format!(r#"<xs:schema {XS}>{decl}</xs:schema>"#);
    check(
        "xs:string with minLength 1",
        &simple(
            r#"<xs:element name="doc"><xs:simpleType><xs:restriction base="xs:string"><xs:minLength value="1"/></xs:restriction></xs:simpleType></xs:element>"#,
        ),
        &[
            ("<doc><![CDATA[ ]]></doc>".into(), 'V'),
            ("<doc/>".into(), 'I'),
        ],
        &mut wrong,
    );
    check(
        "xs:int",
        &simple(r#"<xs:element name="doc" type="xs:int"/>"#),
        &[
            ("<doc><![CDATA[ ]]></doc>".into(), 'I'),
            ("<doc> <![CDATA[5]]> </doc>".into(), 'V'),
        ],
        &mut wrong,
    );
    check(
        "simple content",
        &simple(
            r#"<xs:element name="doc"><xs:complexType><xs:simpleContent><xs:extension base="xs:string"><xs:attribute name="a"/></xs:extension></xs:simpleContent></xs:complexType></xs:element>"#,
        ),
        &[("<doc><![CDATA[ ]]></doc>".into(), 'V')],
        &mut wrong,
    );
    check(
        "xs:anyType",
        &simple(r#"<xs:element name="doc" type="xs:anyType"/>"#),
        &[("<doc><![CDATA[ ]]></doc>".into(), 'V')],
        &mut wrong,
    );
    check(
        "a fixed value from text and a CDATA section",
        &simple(r#"<xs:element name="doc" type="xs:string" fixed="a b"/>"#),
        &[
            ("<doc>a<![CDATA[ ]]>b</doc>".into(), 'V'),
            ("<doc>ab</doc>".into(), 'I'),
        ],
        &mut wrong,
    );
    assert!(
        wrong.is_empty(),
        "{} wrong:\n{}",
        wrong.len(),
        wrong.join("\n")
    );
}
