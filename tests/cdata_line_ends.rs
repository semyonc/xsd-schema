//! Line ends inside a CDATA section are normalized as they are in text.
//!
//! XML 1.0 §2.11: "the XML processor MUST behave as if it normalized all line
//! breaks in external parsed entities (including the document entity) on
//! input, before parsing, by translating both the two-character sequence #xD
//! #xA and any #xD that is not followed by #xA to a single #xA character." A
//! CDATA section is part of the entity. In an XML 1.1 document U+0085 (also
//! after #xD) and U+2028 are line ends too (XML 1.1 §2.11). A character
//! reference such as `&#13;` is not a line break of the input: it keeps its
//! character.
//!
//! Every verdict below is the Recommendation's, for every driver that takes
//! part in the row (the streaming reader, in place and buffered; the navigator
//! over a roxmltree tree; with `xsd11` the document buffer and the typed
//! builder), under both versions where the build has them. roxmltree is an
//! XML 1.0 parser and keeps U+0085 and U+2028 in an XML 1.1 document, so the
//! rows of XML 1.1 line ends leave the navigator out
//! (`doc/IMPLEMENTATION_LIMITS.md`, "Known gaps").

use xsd_schema::validation::{
    drive_navigator, drive_quick_xml, drive_quick_xml_bytes, CollectingValidationSink,
    SchemaValidator, SchemaValidity, ValidationFlags, ValidationRuntime,
};
use xsd_schema::{RoXmlNavigator, SchemaSet, SchemaSetBuilder, XsdVersion};

const XS: &str = r#"xmlns:xs="http://www.w3.org/2001/XMLSchema""#;

fn compile(version: XsdVersion, text: &str) -> SchemaSet {
    SchemaSetBuilder::with_version(version)
        .add_source(text, "file:///cdata_line_ends.xsd")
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
/// roxmltree tree, an XML 1.0 parser, which applies no XML 1.1 line-end
/// normalization (rows of XML 1.1 line ends leave it out).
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

/// A row: label, schema, document, verdict, whether the tree navigator takes part.
type Row = (&'static str, String, String, char, bool);

fn x11(body: &str) -> String {
    format!("<?xml version=\"1.1\"?>{body}")
}

fn restricted(base: &str, facet: &str) -> String {
    format!(
        r#"<xs:schema {XS}><xs:element name="doc"><xs:simpleType><xs:restriction base="{base}">{facet}</xs:restriction></xs:simpleType></xs:element></xs:schema>"#
    )
}

#[test]
fn line_ends_in_a_cdata_section_are_normalized() {
    let pattern = |p: &str| restricted("xs:string", &format!(r#"<xs:pattern value="{p}"/>"#));
    let length = |n: usize| restricted("xs:string", &format!(r#"<xs:length value="{n}"/>"#));
    let key = format!(
        r#"<xs:schema {XS}><xs:element name="doc"><xs:complexType><xs:sequence><xs:element name="k" type="xs:string" maxOccurs="unbounded"/></xs:sequence></xs:complexType><xs:key name="K"><xs:selector xpath="k"/><xs:field xpath="."/></xs:key></xs:element></xs:schema>"#
    );
    let element_only = format!(
        r#"<xs:schema {XS}><xs:element name="doc"><xs:complexType><xs:sequence><xs:element name="e1" minOccurs="0"/></xs:sequence></xs:complexType></xs:element></xs:schema>"#
    );
    let rows: Vec<Row> = vec![
        (
            "CR LF, pattern a\\nb",
            pattern("a\\nb"),
            "<doc><![CDATA[a\r\nb]]></doc>".into(),
            'V',
            true,
        ),
        (
            "a lone CR, pattern a\\nb",
            pattern("a\\nb"),
            "<doc><![CDATA[a\rb]]></doc>".into(),
            'V',
            true,
        ),
        (
            "CR CR LF, pattern a\\n\\nb",
            pattern("a\\n\\nb"),
            "<doc><![CDATA[a\r\r\nb]]></doc>".into(),
            'V',
            true,
        ),
        (
            "CR LF, length 3",
            length(3),
            "<doc><![CDATA[a\r\nb]]></doc>".into(),
            'V',
            true,
        ),
        (
            "CR LF, length 4",
            length(4),
            "<doc><![CDATA[a\r\nb]]></doc>".into(),
            'I',
            true,
        ),
        (
            "a CR at the end of the section, then LF",
            pattern("a\\n\\nb"),
            "<doc><![CDATA[a\r]]>\nb</doc>".into(),
            'V',
            true,
        ),
        (
            "enumeration a&#10;b",
            restricted("xs:string", r#"<xs:enumeration value="a&#10;b"/>"#),
            "<doc><![CDATA[a\r\nb]]></doc>".into(),
            'V',
            true,
        ),
        (
            "fixed a&#10;b",
            format!(
                r#"<xs:schema {XS}><xs:element name="doc" type="xs:string" fixed="a&#10;b"/></xs:schema>"#
            ),
            "<doc><![CDATA[a\r\nb]]></doc>".into(),
            'V',
            true,
        ),
        (
            "a key: the section equals a&#10;b",
            key,
            "<doc><k><![CDATA[a\r\nb]]></k><k>a&#10;b</k></doc>".into(),
            'I',
            true,
        ),
        // Controls, valid or invalid without the normalization as well: a CR
        // in text, a white-space facet that collapses, character references
        // (no line break of the input).
        (
            "a CR in text before the section, then LF inside",
            pattern("a\\n\\nb"),
            "<doc>a\r<![CDATA[\nb]]></doc>".into(),
            'V',
            true,
        ),
        (
            "xs:token collapses, enumeration 'a b'",
            restricted("xs:token", r#"<xs:enumeration value="a b"/>"#),
            "<doc><![CDATA[a\r\nb]]></doc>".into(),
            'V',
            true,
        ),
        (
            "text CR LF, length 3",
            length(3),
            "<doc>a\r\nb</doc>".into(),
            'V',
            true,
        ),
        (
            "&#13;&#10;, length 4",
            length(4),
            "<doc>a&#13;&#10;b</doc>".into(),
            'V',
            true,
        ),
        (
            "&#13;, pattern a\\nb",
            pattern("a\\nb"),
            "<doc>a&#13;b</doc>".into(),
            'I',
            true,
        ),
        // XML 1.0: U+0085 and U+2028 are characters; XML 1.1: line ends.
        (
            "XML 1.0: U+0085, length 3",
            length(3),
            "<doc><![CDATA[a\u{85}b]]></doc>".into(),
            'V',
            true,
        ),
        (
            "XML 1.0: U+0085, pattern a\\nb",
            pattern("a\\nb"),
            "<doc><![CDATA[a\u{85}b]]></doc>".into(),
            'I',
            true,
        ),
        (
            "XML 1.1: U+0085, pattern a\\nb",
            pattern("a\\nb"),
            x11("<doc><![CDATA[a\u{85}b]]></doc>"),
            'V',
            false,
        ),
        (
            "XML 1.1: U+2028, pattern a\\nb",
            pattern("a\\nb"),
            x11("<doc><![CDATA[a\u{2028}b]]></doc>"),
            'V',
            false,
        ),
        (
            "XML 1.1: CR U+0085, length 3",
            length(3),
            x11("<doc><![CDATA[a\r\u{85}b]]></doc>"),
            'V',
            false,
        ),
        (
            "XML 1.1: CR U+2028 (two line ends), pattern a\\n\\nb",
            pattern("a\\n\\nb"),
            x11("<doc><![CDATA[a\r\u{2028}b]]></doc>"),
            'V',
            false,
        ),
        (
            "XML 1.1: CR LF, pattern a\\nb",
            pattern("a\\nb"),
            x11("<doc><![CDATA[a\r\nb]]></doc>"),
            'V',
            true,
        ),
        // A line end in a CDATA section is white space in element-only content
        // (controls: element-only content takes any Unicode white space here).
        (
            "element-only: CR LF",
            element_only.clone(),
            "<doc><![CDATA[\r\n]]><e1/></doc>".into(),
            'V',
            true,
        ),
        (
            "element-only, XML 1.1: U+0085",
            element_only,
            x11("<doc><![CDATA[\u{85}]]><e1/></doc>"),
            'V',
            false,
        ),
    ];
    let mut wrong = Vec::new();
    for version in versions() {
        for (label, text, xml, want, tree) in &rows {
            let ss = compile(version, text);
            for (driver, got) in verdicts(&ss, xml, *tree) {
                if got != *want {
                    wrong.push(format!(
                        "{version:?} {label} ({driver}): {got}, want {want}"
                    ));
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

/// The document buffer's text node built from such a section holds #xA,
/// whether the builder reads through a buffer or the bytes in place.
#[cfg(feature = "xsd11")]
#[test]
fn the_document_buffer_holds_the_normalized_text() {
    use xsd_schema::document::{BufferDocument, BufferDocumentBuilder, BufferDocumentOptions};
    use xsd_schema::navigator::DomNavigator;
    let ss = compile(XsdVersion::V1_0, &format!(r#"<xs:schema {XS}/>"#));
    for (xml, want) in [
        ("<doc><![CDATA[a\r\nb]]></doc>", "a\nb"),
        ("<doc><![CDATA[a\rb]]></doc>", "a\nb"),
        ("<doc><![CDATA[a\nb]]></doc>", "a\nb"),
        (
            "<?xml version=\"1.1\"?><doc><![CDATA[a\u{85}b\u{2028}c]]></doc>",
            "a\nb\nc",
        ),
        ("<doc><![CDATA[a\u{85}b]]></doc>", "a\u{85}b"),
    ] {
        let arena = bumpalo::Bump::new();
        let buffered = BufferDocument::from_reader(
            xml.as_bytes(),
            &arena,
            &ss.name_table,
            BufferDocumentOptions::default(),
            None,
        )
        .expect("build");
        let in_place = BufferDocumentBuilder::new(
            &arena,
            &ss.name_table,
            None,
            BufferDocumentOptions::default(),
        )
        .expect("builder")
        .build_bytes(xml.as_bytes())
        .expect("build in place");
        for doc in [&buffered, &in_place] {
            let mut nav = doc.create_navigator();
            nav.move_to_root();
            assert!(
                nav.move_to_first_child() && nav.move_to_first_child(),
                "{xml:?}"
            );
            assert_eq!(nav.value_ref(), want, "{xml:?}");
        }
    }
}

/// A handler's `on_text` receives the section's text normalized, as the
/// runtime validates it.
#[test]
fn a_handler_receives_the_normalized_text() {
    use std::convert::Infallible;
    use xsd_schema::validation::{
        drive_quick_xml_with, drive_quick_xml_with_bytes, TextKind, ValidationEventHandler,
    };
    struct Sections(Vec<String>);
    impl ValidationEventHandler for Sections {
        type Error = Infallible;
        fn on_text(&mut self, kind: TextKind, text: &str) -> Result<(), Self::Error> {
            if matches!(kind, TextKind::CData) {
                self.0.push(text.to_owned());
            }
            Ok(())
        }
    }
    let ss = compile(
        XsdVersion::V1_0,
        &format!(r#"<xs:schema {XS}><xs:element name="doc" type="xs:string"/></xs:schema>"#),
    );
    let validator = SchemaValidator::new(&ss, ValidationFlags::default());
    for (xml, want) in [
        ("<doc><![CDATA[a\r\nb]]></doc>", "a\nb"),
        ("<doc><![CDATA[a\rb]]></doc>", "a\nb"),
        (
            "<?xml version=\"1.1\"?><doc><![CDATA[a\u{85}b\u{2028}c\r\u{85}d]]></doc>",
            "a\nb\nc\nd",
        ),
        ("<doc><![CDATA[a\u{85}b]]></doc>", "a\u{85}b"),
    ] {
        for in_place in [true, false] {
            let (mut errors, mut warnings) = (Vec::new(), Vec::new());
            let mut rt = validator.start_run(CollectingValidationSink {
                errors: &mut errors,
                warnings: &mut warnings,
            });
            let mut handler = Sections(Vec::new());
            let outcome = if in_place {
                drive_quick_xml_with_bytes(xml.as_bytes(), &mut rt, &ss, &mut handler)
            } else {
                drive_quick_xml_with(xml.as_bytes(), &mut rt, &ss, &mut handler)
            };
            assert!(outcome.is_ok(), "{xml:?}");
            drop(rt);
            assert!(errors.is_empty(), "{xml:?}: {errors:?}");
            assert_eq!(handler.0, [want], "{xml:?} (in place: {in_place})");
        }
    }
}

/// An XSD 1.1 assertion sees the normalized text: of a complex type with
/// simple content (`xs:assert`, on the element) and of a simple type
/// (`xs:assertion`, on the value).
#[cfg(feature = "xsd11")]
#[test]
fn an_assertion_sees_the_normalized_text() {
    let schemas = [
        format!(
            r#"<xs:schema {XS}><xs:element name="doc"><xs:complexType><xs:simpleContent><xs:extension base="xs:string"><xs:assert test="string(.) = &apos;a&#10;b&apos;"/></xs:extension></xs:simpleContent></xs:complexType></xs:element></xs:schema>"#
        ),
        restricted(
            "xs:string",
            r#"<xs:assertion test="$value = &apos;a&#10;b&apos;"/>"#,
        ),
    ];
    let flags = ValidationFlags::default() | ValidationFlags::PROCESS_ASSERTIONS;
    let mut wrong = Vec::new();
    for text in &schemas {
        let ss = compile(XsdVersion::V1_1, text);
        let validator = SchemaValidator::new(&ss, flags);
        for (xml, want) in [
            ("<doc><![CDATA[a\r\nb]]></doc>", 'V'),
            ("<doc><![CDATA[a\rb]]></doc>", 'V'),
            ("<doc><![CDATA[a\r\n\nb]]></doc>", 'I'),
        ] {
            for in_place in [true, false] {
                let (mut errors, mut warnings) = (Vec::new(), Vec::new());
                let mut rt = validator.start_run(CollectingValidationSink {
                    errors: &mut errors,
                    warnings: &mut warnings,
                });
                let root = if in_place {
                    drive_quick_xml_bytes(xml.as_bytes(), &mut rt, &ss)
                } else {
                    drive_quick_xml(xml.as_bytes(), &mut rt, &ss)
                }
                .expect("drive")
                .root_validity;
                drop(rt);
                let got = verdict(root, errors.len());
                if got != want {
                    wrong.push(format!(
                        "{xml:?} (in place: {in_place}): {got}, want {want}: {errors:?}"
                    ));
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
