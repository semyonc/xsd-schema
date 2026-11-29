//! `xsi:nil` is an `xs:boolean`, and its white space is collapsed.
//!
//! Structures 1.1 §3.3.1: E is ·nilled· with respect to D if "E has xsi:nil =
//! true" and "D.{nillable} = true"; the attribute's value is an `xs:boolean`,
//! whose `whiteSpace` is `collapse` (Datatypes §3.3.2), so `" true "`, a tab
//! before `1`, a line end after `true` all mean true, and `" false "` false.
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
        .add_source(text, "file:///xsi_nil_white_space.xsd")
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

/// Whether the runtime nils the root (its start `SchemaInfo`), read through a
/// handler: an invalid boolean refuses the document whether or not it nils,
/// so only this shows that other white space does not.
fn root_is_nil(ss: &SchemaSet, xml: &str) -> bool {
    use std::convert::Infallible;
    use xsd_schema::validation::{
        drive_quick_xml_with, ElementStartView, SchemaInfo, ValidationEventHandler,
    };
    struct Root(Option<bool>);
    impl ValidationEventHandler for Root {
        type Error = Infallible;
        fn after_element(
            &mut self,
            _view: ElementStartView<'_>,
            info: &SchemaInfo,
        ) -> Result<(), Self::Error> {
            self.0.get_or_insert(info.is_nil);
            Ok(())
        }
    }
    let validator = SchemaValidator::new(ss, ValidationFlags::default());
    let (mut errors, mut warnings) = (Vec::new(), Vec::new());
    let mut rt = validator.start_run(CollectingValidationSink {
        errors: &mut errors,
        warnings: &mut warnings,
    });
    let mut root = Root(None);
    drive_quick_xml_with(xml.as_bytes(), &mut rt, ss, &mut root).expect("drive");
    root.0.expect("a root element")
}

fn nil(value: &str, body: &str) -> String {
    format!(r#"<doc {XSI} xsi:nil="{value}">{body}</doc>"#)
}

#[test]
fn white_space_around_the_value_of_xsi_nil_is_collapsed() {
    // `doc` requires a child, so it is valid empty only when nilled.
    let schema = |nillable: bool, fixed: &str| {
        format!(
            r#"<xs:schema {XS}><xs:element name="doc" nillable="{nillable}"{fixed}><xs:complexType><xs:sequence><xs:element name="e1"/></xs:sequence></xs:complexType></xs:element></xs:schema>"#
        )
    };
    let simple_fixed = format!(
        r#"<xs:schema {XS}><xs:element name="doc" type="xs:string" nillable="true" fixed="f"/></xs:schema>"#
    );
    let rows: Vec<(&str, String, String, char)> = vec![
        ("' true ', empty", schema(true, ""), nil(" true ", ""), 'V'),
        ("tab 1, empty", schema(true, ""), nil("&#9;1", ""), 'V'),
        (
            "true and a line end, empty",
            schema(true, ""),
            nil("true&#10;", ""),
            'V',
        ),
        (
            "a line end literal, then true",
            schema(true, ""),
            nil("\ntrue", ""),
            'V',
        ),
        (
            "' true ' with a child",
            schema(true, ""),
            nil(" true ", "<e1/>"),
            'I',
        ),
        (
            "' true ', a fixed value",
            simple_fixed.clone(),
            nil(" true ", ""),
            'I',
        ),
        (
            "' true ', a declaration that is not nillable",
            schema(false, ""),
            nil(" true ", "<e1/>"),
            'I',
        ),
        // Controls.
        ("true, empty", schema(true, ""), nil("true", ""), 'V'),
        (
            "' false ', empty",
            schema(true, ""),
            nil(" false ", ""),
            'I',
        ),
        (
            "' false ' with a child",
            schema(true, ""),
            nil(" false ", "<e1/>"),
            'V',
        ),
        ("' 0 ', a fixed value", simple_fixed, nil(" 0 ", "f"), 'V'),
        (
            "'t r u e', no boolean",
            schema(true, ""),
            nil("t r u e", ""),
            'I',
        ),
        ("no xsi:nil, empty", schema(true, ""), "<doc/>".into(), 'I'),
    ];
    let mut wrong = Vec::new();
    for version in versions() {
        for (label, text, xml, want) in &rows {
            let ss = compile(version, text);
            for (driver, got) in verdicts(&ss, xml) {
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

/// Only XML white space is collapsed: a no-break space, U+2028 or U+0085
/// around `true` (as characters or references, in an XML 1.0 document) makes
/// no xs:boolean, and nils nothing.
#[test]
fn only_xml_white_space_around_xsi_nil_is_collapsed() {
    let schema = format!(
        r#"<xs:schema {XS}><xs:element name="doc" type="xs:string" nillable="true"/></xs:schema>"#
    );
    for version in versions() {
        let ss = compile(version, &schema);
        for (value, want) in [
            (" true ", true),
            ("&#13;1&#9;", true),
            ("true", true),
            (" false ", false),
            ("\u{A0}true", false),
            ("&#xA0;true", false),
            ("true\u{2028}", false),
            ("&#x85;1", false),
        ] {
            let xml = nil(value, "");
            assert_eq!(root_is_nil(&ss, &xml), want, "{version:?} {xml:?}");
        }
    }
}
