//! A local element declaration without a type inside a named model group.
//!
//! Structures §3.3.2 maps an `<element>` to an Element Declaration whose
//! {type definition} is "The first of the following that applies: 1 The type
//! definition corresponding to the <simpleType> or <complexType> element
//! information item in the [children], if either is present. 2 The type
//! definition ·resolved· to by the ·actual value· of the type [attribute], if
//! it is present. 3 The declared {type definition} of the Element Declaration
//! ·resolved· to by the first QName in the ·actual value· of the
//! substitutionGroup [attribute], if present. 4 ·xs:anyType·." A local
//! declaration has no `substitutionGroup`, so one with neither a type nor an
//! anonymous type is `xs:anyType`'s wherever it is written: in a complex
//! type's content model or in a named model group (`<xs:group name>`). Such an
//! element takes any attributes, text and children.
//!
//! Every earlier release left the declaration inside a named group with no
//! type, and refused element children in it ("Element 'x' is not allowed at
//! this position"). These cases hold the group's element to `xs:anyType` where
//! the group is used directly, through another group, after `xs:redefine`, as
//! an `xs:all`, imported from another namespace and taken in by a chameleon
//! include; and an attribute without a type in a named attribute group to
//! `xs:anySimpleType` (any value), as one written in the complex type. Each
//! case runs under XSD 1.0 and (with `xsd11`) XSD 1.1, on the streaming and
//! the navigator driver.

use std::fs;
use std::path::{Path, PathBuf};

use xsd_schema::validation::{
    drive_navigator, drive_quick_xml, CollectingValidationSink, SchemaValidator, SchemaValidity,
    ValidationFlags,
};
use xsd_schema::{RoXmlNavigator, SchemaSet, SchemaSetBuilder, XsdVersion};

const XS: &str = r#"xmlns:xs="http://www.w3.org/2001/XMLSchema""#;

fn dir(name: &str, files: &[(&str, String)]) -> PathBuf {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR"))
        .join("typeless_group_element")
        .join(name);
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    for (file, text) in files {
        fs::write(dir.join(file), text).unwrap();
    }
    dir
}

fn compile(version: XsdVersion, main: &Path) -> SchemaSet {
    SchemaSetBuilder::with_version(version)
        .add("", &main.to_string_lossy())
        .expect("schema source accepted")
        .compile()
        .expect("schema compiles")
        .into_schema_set()
}

fn versions() -> Vec<XsdVersion> {
    if cfg!(feature = "xsd11") {
        vec![XsdVersion::V1_0, XsdVersion::V1_1]
    } else {
        vec![XsdVersion::V1_0]
    }
}

fn streaming(set: &SchemaSet, xml: &str) -> Option<SchemaValidity> {
    let validator = SchemaValidator::new(set, ValidationFlags::default());
    let (mut errors, mut warnings) = (Vec::new(), Vec::new());
    let mut runtime = validator.start_run(CollectingValidationSink {
        errors: &mut errors,
        warnings: &mut warnings,
    });
    drive_quick_xml(xml.as_bytes(), &mut runtime, set)
        .expect("driver completes")
        .root_validity
}

fn navigator(set: &SchemaSet, xml: &str) -> Option<SchemaValidity> {
    let validator = SchemaValidator::new(set, ValidationFlags::default());
    let doc = roxmltree::Document::parse(xml).expect("well-formed instance");
    let nav = RoXmlNavigator::new(&doc);
    let (mut errors, mut warnings) = (Vec::new(), Vec::new());
    let mut runtime = validator.start_run(CollectingValidationSink {
        errors: &mut errors,
        warnings: &mut warnings,
    });
    drive_navigator(&nav, &mut runtime, set)
        .expect("navigator drive completes")
        .root_validity
}

/// Compile the schema whose first document is `files[0]` under each version
/// and check each document on both drivers.
fn check(name: &str, files: &[(&str, String)], valid: &[&str], invalid: &[&str]) {
    let d = dir(name, files);
    for version in versions() {
        let set = compile(version, &d.join(files[0].0));
        for (driver, run) in [
            (
                "streaming",
                streaming as fn(&SchemaSet, &str) -> Option<SchemaValidity>,
            ),
            ("navigator", navigator),
        ] {
            for xml in valid {
                assert_eq!(
                    run(&set, xml),
                    Some(SchemaValidity::Valid),
                    "{name}, {version:?}, {driver}: {xml}"
                );
            }
            for xml in invalid {
                assert_eq!(
                    run(&set, xml),
                    Some(SchemaValidity::Invalid),
                    "{name}, {version:?}, {driver}: {xml}"
                );
            }
        }
    }
}

/// Anything an element of `xs:anyType` takes, for an element `n`.
fn any_type_contents(n: &str) -> Vec<String> {
    vec![
        format!("<{n}/>"),
        format!("<{n}>t</{n}>"),
        format!("<{n}><x/></{n}>"),
        format!("<{n} b=\"2\">t<x a=\"1\"><y/></x>u</{n}>"),
    ]
}

#[test]
fn a_group_element_without_a_type_is_any_type() {
    let main = format!(
        r#"<xs:schema {XS}>
  <xs:group name="g"><xs:sequence><xs:element name="r1"/></xs:sequence></xs:group>
  <xs:element name="doc"><xs:complexType><xs:sequence>
    <xs:group ref="g"/><xs:element name="r2"/>
  </xs:sequence></xs:complexType></xs:element>
</xs:schema>"#
    );
    let docs: Vec<String> = any_type_contents("r1")
        .into_iter()
        .map(|c| format!("<doc>{c}<r2><x/></r2></doc>"))
        .collect();
    let docs: Vec<&str> = docs.iter().map(String::as_str).collect();
    check(
        "direct",
        &[("main.xsd", main)],
        &docs,
        &["<doc><r2/></doc>", "<doc><r1/><r1/><r2/></doc>"],
    );
}

#[test]
fn through_another_group_and_in_an_all_group() {
    let main = format!(
        r#"<xs:schema {XS}>
  <xs:group name="inner"><xs:choice><xs:element name="c"/><xs:element name="d" type="xs:int"/></xs:choice></xs:group>
  <xs:group name="outer"><xs:sequence><xs:group ref="inner"/><xs:element name="e"/></xs:sequence></xs:group>
  <xs:group name="all"><xs:all><xs:element name="p"/><xs:element name="q" minOccurs="0"/></xs:all></xs:group>
  <xs:element name="doc"><xs:complexType><xs:choice>
    <xs:element name="s"><xs:complexType><xs:group ref="outer"/></xs:complexType></xs:element>
    <xs:element name="a"><xs:complexType><xs:group ref="all"/></xs:complexType></xs:element>
  </xs:choice></xs:complexType></xs:element>
</xs:schema>"#
    );
    check(
        "nested-and-all",
        &[("main.xsd", main)],
        &[
            "<doc><s><c><x/>t</c><e a=\"1\"><y/></e></s></doc>",
            "<doc><s><d>5</d><e/></s></doc>",
            "<doc><a><q><z/></q><p>t<x/></p></a></doc>",
        ],
        &[
            "<doc><s><d><x/></d><e/></s></doc>",
            "<doc><a><q/></a></doc>",
        ],
    );
}

#[test]
fn after_redefine() {
    let base = format!(
        r#"<xs:schema {XS}>
  <xs:group name="g"><xs:sequence><xs:element name="r1"/></xs:sequence></xs:group>
</xs:schema>"#
    );
    let main = format!(
        r#"<xs:schema {XS}>
  <xs:redefine schemaLocation="base.xsd">
    <xs:group name="g"><xs:sequence><xs:group ref="g"/><xs:element name="r3" minOccurs="0"/></xs:sequence></xs:group>
  </xs:redefine>
  <xs:element name="doc"><xs:complexType><xs:group ref="g"/></xs:complexType></xs:element>
</xs:schema>"#
    );
    check(
        "redefine",
        &[("main.xsd", main), ("base.xsd", base)],
        &[
            "<doc><r1><x/></r1></doc>",
            "<doc><r1>t</r1><r3 a=\"1\"><y/></r3></doc>",
        ],
        &["<doc><r3/></doc>"],
    );
}

#[test]
fn in_a_group_of_another_namespace_and_a_chameleon_include() {
    let other = format!(
        r#"<xs:schema {XS} targetNamespace="urn:o" elementFormDefault="qualified">
  <xs:group name="g"><xs:sequence><xs:element name="r1"/></xs:sequence></xs:group>
</xs:schema>"#
    );
    let chameleon = format!(
        r#"<xs:schema {XS} elementFormDefault="qualified">
  <xs:group name="h"><xs:sequence><xs:element name="r2"/></xs:sequence></xs:group>
</xs:schema>"#
    );
    let main = format!(
        r#"<xs:schema {XS} targetNamespace="urn:m" xmlns:m="urn:m" xmlns:o="urn:o" elementFormDefault="qualified">
  <xs:import namespace="urn:o" schemaLocation="other.xsd"/>
  <xs:include schemaLocation="chameleon.xsd"/>
  <xs:element name="doc"><xs:complexType><xs:sequence>
    <xs:group ref="o:g"/><xs:group ref="m:h"/>
  </xs:sequence></xs:complexType></xs:element>
</xs:schema>"#
    );
    check(
        "namespaces",
        &[
            ("main.xsd", main),
            ("other.xsd", other),
            ("chameleon.xsd", chameleon),
        ],
        &[
            r#"<m:doc xmlns:m="urn:m" xmlns:o="urn:o"><o:r1><x/></o:r1><m:r2 a="1">t<y/></m:r2></m:doc>"#,
        ],
        &[r#"<m:doc xmlns:m="urn:m" xmlns:o="urn:o"><m:r1/><m:r2/></m:doc>"#],
    );
}

#[test]
fn an_attribute_group_attribute_without_a_type_is_any_simple_type() {
    let main = format!(
        r#"<xs:schema {XS}>
  <xs:attributeGroup name="ag"><xs:attribute name="g"/><xs:attribute name="gf" fixed="x y"/></xs:attributeGroup>
  <xs:element name="doc"><xs:complexType>
    <xs:attribute name="a"/><xs:attribute name="af" fixed="x y"/><xs:attributeGroup ref="ag"/>
  </xs:complexType></xs:element>
</xs:schema>"#
    );
    check(
        "attribute-group",
        &[("main.xsd", main)],
        &[
            r#"<doc a="anything" g="&#9;any thing&#10;"/>"#,
            r#"<doc af="x y" gf="x y"/>"#,
            "<doc/>",
        ],
        &[
            r#"<doc gf="x  y"/>"#,
            r#"<doc af="x  y"/>"#,
            r#"<doc h="1"/>"#,
        ],
    );
}
