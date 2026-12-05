//! White space in element-only content is XML's: #x20, #x9, #xD and #xA.
//!
//! XSD 1.0 §3.4.4 cvc-complex-type: "2.3 If the {content type} is
//! element-only, then the element information item has no character
//! information item [children] other than those whose [character code] is
//! defined as a white space in [XML 1.0 (Second Edition)]"; Structures 1.1
//! §3.4.4.2: "1.3 If T.{content type}.{variety} = element-only, then E has no
//! character information item [children] other than those whose [character
//! code] is defined as a white space in [XML 1.1]." Both XML versions define
//! white space as those four characters (production `S`). U+00A0, U+3000,
//! U+2028 and U+0085 are white space to Unicode, not to XML. In an XML 1.1
//! document a literal U+0085 or U+2028 is a line end and becomes #xA before
//! anything else sees it (XML 1.1 §2.11), in text and in CDATA sections;
//! written as a character reference it stays what it is.
//!
//! Every verdict below is the Recommendation's, for every driver that takes
//! part in the row (the streaming reader, in place and buffered; the navigator
//! over a roxmltree tree; with `xsd11` the document buffer and the typed
//! builder), under both versions where the build has them. roxmltree reads an
//! XML 1.1 document as XML 1.0, so the rows of XML 1.1 line ends leave the
//! navigator out; `the_roxmltree_navigator_reads_xml_1_1_as_xml_1_0` records
//! what it gives there (`doc/IMPLEMENTATION_LIMITS.md`, "Known gaps"). With
//! `plan-build` the plan answers `Valid` for no document a row calls invalid.

use xsd_schema::validation::{
    drive_navigator, drive_quick_xml, drive_quick_xml_bytes, CollectingValidationSink,
    SchemaValidator, SchemaValidity, ValidationFlags, ValidationRuntime,
};
use xsd_schema::{RoXmlNavigator, SchemaSet, SchemaSetBuilder, XsdVersion};

const XS: &str = r#"xmlns:xs="http://www.w3.org/2001/XMLSchema""#;
const XSI: &str = r#"xmlns:xsi="http://www.w3.org/2001/XMLSchema-instance""#;

fn compile(version: XsdVersion, text: &str) -> SchemaSet {
    SchemaSetBuilder::with_version(version)
        .add_source(text, "file:///xml_white_space_element_only.xsd")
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

/// The verdict of each driver for `xml`; `tree` adds the navigator over a
/// roxmltree tree (an XML 1.0 parser: it applies no XML 1.1 line-end
/// normalization, so rows that depend on it leave it out).
fn verdicts(ss: &SchemaSet, xml: &str, tree: bool) -> Vec<(&'static str, char)> {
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
    if tree {
        let doc = roxmltree::Document::parse(xml).expect("well-formed");
        let nav = RoXmlNavigator::new(&doc);
        out.push((
            "navigator",
            run(&|rt| drive_navigator(&nav, rt, ss).expect("drive").root_validity),
        ));
    }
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

/// A row: label, document, verdict, whether the tree navigator takes part.
type Row = (&'static str, String, char, bool);

fn check(label: &str, text: &str, rows: &[Row], wrong: &mut Vec<String>) {
    for version in versions() {
        let ss = compile(version, text);
        for (row, xml, want, tree) in rows {
            for (driver, got) in verdicts(&ss, xml, *tree) {
                if got != *want {
                    wrong.push(format!(
                        "{version:?} {label} / {row} ({driver}): {got}, want {want}"
                    ));
                }
            }
            #[cfg(feature = "plan-build")]
            if *want == 'I' && plan_valid(&ss, xml) {
                wrong.push(format!("{version:?} {label} / {row}: plan Valid"));
            }
        }
    }
}

fn x11(body: &str) -> String {
    format!("<?xml version=\"1.1\"?>{body}")
}

fn nil(body: &str) -> String {
    format!(r#"<doc {XSI} xsi:nil="true">{body}</doc>"#)
}

#[test]
fn element_only_content_takes_xml_white_space_only() {
    let schema = format!(
        r#"<xs:schema {XS}><xs:element name="doc" nillable="true"><xs:complexType><xs:sequence><xs:element name="e1" minOccurs="0"/></xs:sequence></xs:complexType></xs:element></xs:schema>"#
    );
    let rows: Vec<Row> = vec![
        (
            "the four XML characters",
            "<doc> \t\r\n<e1/> \t\r\n</doc>".into(),
            'V',
            true,
        ),
        (
            "&#x20;&#x9;&#xD;&#xA;",
            "<doc>&#x20;&#x9;&#xD;&#xA;<e1/></doc>".into(),
            'V',
            true,
        ),
        (
            "CDATA of the four",
            "<doc><![CDATA[ \t\n]]><e1/></doc>".into(),
            'V',
            true,
        ),
        (
            "a raw no-break space",
            "<doc>\u{A0}<e1/></doc>".into(),
            'I',
            true,
        ),
        ("&#xA0;", "<doc>&#xA0;<e1/></doc>".into(), 'I', true),
        (
            "a no-break space in CDATA",
            "<doc><![CDATA[\u{A0}]]><e1/></doc>".into(),
            'I',
            true,
        ),
        ("U+3000", "<doc>\u{3000}<e1/></doc>".into(), 'I', true),
        (
            "a space and U+2003",
            "<doc> \u{2003}<e1/></doc>".into(),
            'I',
            true,
        ),
        (
            "XML 1.0: a raw U+0085",
            "<doc>\u{85}<e1/></doc>".into(),
            'I',
            true,
        ),
        (
            "XML 1.0: a raw U+2028",
            "<doc>\u{2028}<e1/></doc>".into(),
            'I',
            true,
        ),
        (
            "XML 1.0: &#x85;",
            "<doc>&#x85;<e1/></doc>".into(),
            'I',
            true,
        ),
        (
            "XML 1.0: &#x2028;",
            "<doc>&#x2028;<e1/></doc>".into(),
            'I',
            true,
        ),
        (
            "XML 1.0: U+0085 in CDATA",
            "<doc><![CDATA[\u{85}]]><e1/></doc>".into(),
            'I',
            true,
        ),
        // A literal U+0085 / U+2028 in an XML 1.1 document is a line end.
        (
            "XML 1.1: a raw U+0085",
            x11("<doc>\u{85}<e1/></doc>"),
            'V',
            false,
        ),
        (
            "XML 1.1: a raw U+2028",
            x11("<doc>\u{2028}<e1/></doc>"),
            'V',
            false,
        ),
        (
            "XML 1.1: a raw U+0085 in CDATA",
            x11("<doc><![CDATA[\u{85}]]><e1/></doc>"),
            'V',
            false,
        ),
        (
            "XML 1.1: CR and a raw U+2028 in CDATA",
            x11("<doc><![CDATA[\r\u{2028}]]><e1/></doc>"),
            'V',
            false,
        ),
        ("XML 1.1: &#x85;", x11("<doc>&#x85;<e1/></doc>"), 'I', true),
        (
            "XML 1.1: &#x2028;",
            x11("<doc>&#x2028;<e1/></doc>"),
            'I',
            true,
        ),
        ("nilled, a no-break space", nil("\u{A0}"), 'I', true),
        (
            "nilled, a no-break space in CDATA",
            nil("<![CDATA[\u{A0}]]>"),
            'I',
            true,
        ),
    ];
    let mut wrong = Vec::new();
    check("element-only content", &schema, &rows, &mut wrong);
    assert!(
        wrong.is_empty(),
        "{} wrong:\n{}",
        wrong.len(),
        wrong.join("\n")
    );
}

#[test]
fn other_content_types_keep_their_verdicts() {
    let mut wrong = Vec::new();
    let mixed = format!(
        r#"<xs:schema {XS}><xs:element name="doc"><xs:complexType mixed="true"><xs:sequence><xs:element name="e1" minOccurs="0"/></xs:sequence></xs:complexType></xs:element></xs:schema>"#
    );
    check(
        "mixed content",
        &mixed,
        &[
            (
                "a no-break space",
                "<doc>\u{A0}<e1/></doc>".into(),
                'V',
                true,
            ),
            ("&#x2028;", "<doc>&#x2028;</doc>".into(), 'V', true),
        ],
        &mut wrong,
    );
    let empty = format!(
        r#"<xs:schema {XS}><xs:element name="doc"><xs:complexType/></xs:element></xs:schema>"#
    );
    check(
        "empty content",
        &empty,
        &[
            ("a no-break space", "<doc>\u{A0}</doc>".into(), 'I', true),
            ("a space", "<doc> </doc>".into(), 'I', true),
        ],
        &mut wrong,
    );
    let string = format!(
        r#"<xs:schema {XS}><xs:element name="doc" type="xs:string" nillable="true"/></xs:schema>"#
    );
    check(
        "xs:string",
        &string,
        &[
            ("a no-break space", "<doc>\u{A0}</doc>".into(), 'V', true),
            ("nilled, a no-break space", nil("\u{A0}"), 'I', true),
        ],
        &mut wrong,
    );
    let int = format!(r#"<xs:schema {XS}><xs:element name="doc" type="xs:int"/></xs:schema>"#);
    check(
        "xs:int",
        &int,
        &[
            (
                "XML white space around the value",
                "<doc> \t5\n</doc>".into(),
                'V',
                true,
            ),
            (
                "a no-break space before the value",
                "<doc>\u{A0}5</doc>".into(),
                'I',
                true,
            ),
        ],
        &mut wrong,
    );
    let simple_content = format!(
        r#"<xs:schema {XS}><xs:element name="doc"><xs:complexType><xs:simpleContent><xs:extension base="xs:string"><xs:attribute name="a"/></xs:extension></xs:simpleContent></xs:complexType></xs:element></xs:schema>"#
    );
    check(
        "simple content",
        &simple_content,
        &[("a no-break space", "<doc>\u{A0}</doc>".into(), 'V', true)],
        &mut wrong,
    );
    assert!(
        wrong.is_empty(),
        "{} wrong:\n{}",
        wrong.len(),
        wrong.join("\n")
    );
}

/// roxmltree 0.19 reads an XML 1.1 document as XML 1.0: a literal U+0085 or
/// U+2028 stays that character, so the navigator over its tree refuses it in
/// element-only content where the other readers see a line end (#xA). A known
/// gap (`doc/IMPLEMENTATION_LIMITS.md`); this records it, and fails once the
/// navigator gives the Recommendation's verdict, `V`.
#[test]
fn the_roxmltree_navigator_reads_xml_1_1_as_xml_1_0() {
    let schema = format!(
        r#"<xs:schema {XS}><xs:element name="doc"><xs:complexType><xs:sequence><xs:element name="e1" minOccurs="0"/></xs:sequence></xs:complexType></xs:element></xs:schema>"#
    );
    for version in versions() {
        let ss = compile(version, &schema);
        for body in [
            "<doc>\u{85}<e1/></doc>",
            "<doc>\u{2028}<e1/></doc>",
            "<doc><![CDATA[\u{85}]]><e1/></doc>",
        ] {
            let xml = x11(body);
            for (driver, verdict) in verdicts(&ss, &xml, true) {
                let want = if driver == "navigator" { 'I' } else { 'V' };
                assert_eq!(verdict, want, "{version:?} {xml:?} ({driver})");
            }
        }
    }
}
