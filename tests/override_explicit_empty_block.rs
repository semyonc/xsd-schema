//! XSD 1.1: a child of `<xs:override>` takes the overridden document's
//! `blockDefault` / `finalDefault` only where it has no `block` / `final` of
//! its own; an explicit empty value is the empty set.
//!
//! Structures 1.1 §3.3.2.1, {disallowed substitutions}: "A set depending on
//! the ·actual value· of the block [attribute], if present, otherwise on the
//! ·actual value· of the blockDefault [attribute] of the ancestor <schema>
//! element information item … 1 If the EBV is the empty string, then the
//! empty set" (§3.4.2, §3.16.2 alike for `final`); §4.2.5 / F.2: the override
//! children are placed in the overridden document.
#![cfg(feature = "xsd11")]

use std::fs;
use std::path::{Path, PathBuf};

use xsd_schema::validation::{
    drive_quick_xml, CollectingValidationSink, SchemaValidator, SchemaValidity, ValidationFlags,
};
use xsd_schema::{SchemaSet, SchemaSetBuilder, XsdVersion};

const XS: &str = r#"xmlns:xs="http://www.w3.org/2001/XMLSchema""#;

fn compile(name: &str, overriding: &str, extra: &str) -> Result<SchemaSet, String> {
    let dir: PathBuf = Path::new(env!("CARGO_TARGET_TMPDIR"))
        .join("override_explicit_empty_block")
        .join(name);
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    let base = format!(
        r##"<xs:schema {XS} blockDefault="#all" finalDefault="#all">
  <xs:complexType name="T"><xs:sequence><xs:element name="a" minOccurs="0"/></xs:sequence></xs:complexType>
  <xs:simpleType name="S"><xs:restriction base="xs:string"/></xs:simpleType>
  <xs:element name="e" type="T"/>
</xs:schema>"##
    );
    let main = format!(
        r#"<xs:schema {XS}><xs:override schemaLocation="base.xsd">{overriding}</xs:override>{extra}</xs:schema>"#
    );
    fs::write(dir.join("base.xsd"), base).unwrap();
    fs::write(dir.join("main.xsd"), main).unwrap();
    SchemaSetBuilder::with_version(XsdVersion::V1_1)
        .add("", &dir.join("main.xsd").to_string_lossy())
        .and_then(|b| b.compile())
        .map(|c| c.into_schema_set())
        .map_err(|e| e.to_string())
}

fn valid(ss: &SchemaSet, xml: &str) -> bool {
    let v = SchemaValidator::new(ss, ValidationFlags::default());
    let (mut errors, mut warnings) = (Vec::new(), Vec::new());
    let mut rt = v.start_run(CollectingValidationSink {
        errors: &mut errors,
        warnings: &mut warnings,
    });
    let out = drive_quick_xml(xml.as_bytes(), &mut rt, ss).expect("drive");
    drop(rt);
    errors.is_empty() && out.root_validity == Some(SchemaValidity::Valid)
}

const D: &str = r#"<xs:complexType name="D"><xs:complexContent><xs:extension base="T"><xs:sequence><xs:element name="b"/></xs:sequence></xs:extension></xs:complexContent></xs:complexType>"#;

/// An element's `block=""` against `blockDefault="#all"`.
#[test]
fn an_explicit_empty_block_is_kept() {
    let xml = r#"<e xmlns:xsi="http://www.w3.org/2001/XMLSchema-instance" xsi:type="D"><b/></e>"#;
    let open = compile(
        "block-empty",
        r#"<xs:element name="e" type="T" block=""/><xs:complexType name="T" block="" final=""><xs:sequence><xs:element name="a" minOccurs="0"/></xs:sequence></xs:complexType>"#,
        D,
    )
    .unwrap();
    assert!(
        valid(&open, xml),
        "block=\"\" on e and T: xsi:type=\"D\" allowed"
    );
    // No block of their own: the overridden document's #all applies.
    let closed = compile(
        "block-default",
        r#"<xs:element name="e" type="T"/><xs:complexType name="T" final=""><xs:sequence><xs:element name="a" minOccurs="0"/></xs:sequence></xs:complexType>"#,
        D,
    )
    .unwrap();
    assert!(
        !valid(&closed, xml),
        "blockDefault=\"#all\": xsi:type=\"D\" blocked"
    );
}

/// A type's `final=""` against `finalDefault="#all"`.
#[test]
fn an_explicit_empty_final_is_kept() {
    let derived = r#"<xs:simpleType name="S2"><xs:restriction base="S"/></xs:simpleType>"#;
    assert!(
        compile(
            "final-empty",
            r#"<xs:simpleType name="S" final=""><xs:restriction base="xs:string"/></xs:simpleType><xs:complexType name="T" final=""><xs:sequence/></xs:complexType>"#,
            &format!("{derived}{D}"),
        )
        .is_ok()
    );
    assert!(compile(
        "final-default-simple",
        r#"<xs:simpleType name="S"><xs:restriction base="xs:string"/></xs:simpleType>"#,
        derived,
    )
    .is_err());
    assert!(compile(
        "final-default-complex",
        r#"<xs:complexType name="T"><xs:sequence/></xs:complexType>"#,
        D,
    )
    .is_err());
}
