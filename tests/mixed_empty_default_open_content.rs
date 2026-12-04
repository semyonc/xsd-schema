//! XSD 1.1: a complex type with `mixed="true"` and no content model of its
//! own gets the schema's `<xs:defaultOpenContent>` also when that says
//! `appliesToEmpty="false"`: its explicit content type is mixed, not empty.
//!
//! Structures 1.1 §3.4.2.3.3: with no `<group>`, `<all>`, `<choice>` or
//! `<sequence>` (or an empty one) the ·explicit content· is empty (clause
//! 2.1); "3.1.1 If the ·effective mixed· is true, then A particle whose
//! properties are as follows: {min occurs} 1 {max occurs} 1 {term} a model
//! group whose {compositor} is sequence and whose {particles} is empty", so
//! the ·explicit content type· is mixed (clause 4.1.2), and the
//! `<defaultOpenContent>` applies by clause "5.2.1 the ·explicit content type·
//! has {variety} ≠ empty".
//!
//! `<xs:defaultOpenContent>` is read with the `xsd11` feature only.
#![cfg(feature = "xsd11")]

use xsd_schema::validation::{
    drive_navigator, drive_quick_xml, CollectingValidationSink, SchemaValidator, SchemaValidity,
    ValidationFlags,
};
use xsd_schema::{RoXmlNavigator, SchemaSet, SchemaSetBuilder, XsdVersion};

fn compile(types: &str) -> SchemaSet {
    let xsd = format!(
        r#"<xs:schema xmlns:xs="http://www.w3.org/2001/XMLSchema" xmlns:m="urn:m"
             targetNamespace="urn:m" elementFormDefault="qualified">
  <xs:defaultOpenContent appliesToEmpty="false" mode="interleave">
    <xs:any namespace="urn:o" processContents="lax"/>
  </xs:defaultOpenContent>
  {types}
</xs:schema>"#
    );
    SchemaSetBuilder::with_version(XsdVersion::V1_1)
        .add_source(&xsd, "file:///mixed_empty_default_open_content.xsd")
        .and_then(|b| b.compile())
        .expect("schema compiles")
        .into_schema_set()
}

fn valid(ss: &SchemaSet, xml: &str, navigator: bool) -> bool {
    let v = SchemaValidator::new(ss, ValidationFlags::default());
    let (mut errors, mut warnings) = (Vec::new(), Vec::new());
    let validity = {
        let mut rt = v.start_run(CollectingValidationSink {
            errors: &mut errors,
            warnings: &mut warnings,
        });
        if navigator {
            let doc = roxmltree::Document::parse(xml).expect("well-formed");
            let nav = RoXmlNavigator::new(&doc);
            drive_navigator(&nav, &mut rt, ss)
                .expect("drive")
                .root_validity
        } else {
            drive_quick_xml(xml.as_bytes(), &mut rt, ss)
                .expect("drive")
                .root_validity
        }
    };
    errors.is_empty() && validity == Some(SchemaValidity::Valid)
}

#[cfg(feature = "plan-build")]
fn plan_valid(ss: &SchemaSet, xml: &str) -> bool {
    use xsd_schema::plan;
    let (data, _) = plan::build(ss);
    let mut scratch = plan::Scratch::new();
    plan::check(data.as_ref(), xml.as_bytes(), &mut scratch) == plan::Verdict::Valid
}

fn check(types: &str, rows: &[(&str, bool)]) {
    let ss = compile(types);
    for &(body, expected) in rows {
        let xml = format!(r#"<m:t xmlns:m="urn:m" xmlns:o="urn:o">{body}</m:t>"#);
        for navigator in [false, true] {
            assert_eq!(
                valid(&ss, &xml, navigator),
                expected,
                "{types}: navigator {navigator}: {body}"
            );
        }
        #[cfg(feature = "plan-build")]
        if plan_valid(&ss, &xml) {
            assert!(expected, "{types}: the tables answer Valid for {body}");
        }
    }
}

#[test]
fn a_mixed_type_without_content_gets_the_default_open_content() {
    for types in [
        r#"<xs:element name="t"><xs:complexType mixed="true"/></xs:element>"#,
        r#"<xs:element name="t"><xs:complexType mixed="true"><xs:attribute name="a"/></xs:complexType></xs:element>"#,
        r#"<xs:element name="t"><xs:complexType mixed="true"><xs:sequence/></xs:complexType></xs:element>"#,
        r#"<xs:element name="t"><xs:complexType><xs:complexContent mixed="true"><xs:restriction base="xs:anyType"/></xs:complexContent></xs:complexType></xs:element>"#,
        r#"<xs:complexType name="T" mixed="true"/><xs:element name="t" type="m:T"/>"#,
    ] {
        check(
            types,
            &[
                ("x<o:z/>y", true),
                ("<o:z/><o:w>1</o:w>", true),
                ("text", true),
                ("", true),
                ("<m:z/>", false),
            ],
        );
    }
}

#[test]
fn an_empty_type_does_not_get_it() {
    for types in [
        r#"<xs:element name="t"><xs:complexType/></xs:element>"#,
        r#"<xs:element name="t"><xs:complexType mixed="false"><xs:sequence/></xs:complexType></xs:element>"#,
    ] {
        check(types, &[("", true), ("<o:z/>", false), ("x", false)]);
    }
}

fn compile_files(name: &str, files: &[(&str, String)]) -> Result<SchemaSet, String> {
    let dir = std::path::Path::new(env!("CARGO_TARGET_TMPDIR"))
        .join("mixed_empty_default_open_content")
        .join(name);
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    for (file, text) in files {
        std::fs::write(dir.join(file), text).unwrap();
    }
    SchemaSetBuilder::with_version(XsdVersion::V1_1)
        .add("", &dir.join("main.xsd").to_string_lossy())
        .and_then(|b| b.compile())
        .map(|c| c.into_schema_set())
        .map_err(|e| e.to_string())
}

fn rows(name: &str, ss: &SchemaSet, rows: &[(&str, bool)]) {
    for &(body, expected) in rows {
        let xml = format!(
            r#"<m:t xmlns:m="urn:m" xmlns:o="urn:o" xmlns:p="urn:p" xmlns:q="urn:q">{body}</m:t>"#
        );
        for navigator in [false, true] {
            assert_eq!(
                valid(ss, &xml, navigator),
                expected,
                "{name}: navigator {navigator}: {body}"
            );
        }
        #[cfg(feature = "plan-build")]
        if plan_valid(ss, &xml) {
            assert!(expected, "{name}: the tables answer Valid for {body}");
        }
    }
}

const SCHEMA_OPEN: &str = r#"<xs:schema xmlns:xs="http://www.w3.org/2001/XMLSchema" xmlns:m="urn:m"
  targetNamespace="urn:m" elementFormDefault="qualified">"#;

fn default_oc(applies_to_empty: bool, mode: &str, ns: &str) -> String {
    format!(
        r#"<xs:defaultOpenContent appliesToEmpty="{applies_to_empty}" mode="{mode}"><xs:any namespace="{ns}" processContents="lax"/></xs:defaultOpenContent>"#
    )
}

/// An extension that adds no content takes its base's {content type} when
/// that is element-only or mixed (§3.4.2.3.3 clause 4.2.2), so its explicit
/// content type is not empty and its document's default open content applies
/// (clause 5.2.1), with `appliesToEmpty="false"` too.
#[test]
fn an_extension_without_content_of_a_non_empty_base_gets_it() {
    let ext = r#"<xs:element name="t"><xs:complexType><xs:complexContent><xs:extension base="m:B"/></xs:complexContent></xs:complexType></xs:element>"#;
    // One document: a mixed base with its own `mode="none"`.
    let main = format!(
        r#"{SCHEMA_OPEN}{}<xs:complexType name="B" mixed="true"><xs:openContent mode="none"/></xs:complexType>{ext}</xs:schema>"#,
        default_oc(false, "interleave", "urn:o")
    );
    let ss = compile_files("mixed-none", &[("main.xsd", main)]).unwrap();
    rows("mixed-none", &ss, &[("x<o:z/>", true), ("<m:z/>", false)]);

    // One document: an empty base with its own open content (element-only by
    // clause 6.2): the extension's wildcard is the union of both.
    let main = format!(
        r#"{SCHEMA_OPEN}{}<xs:complexType name="B"><xs:openContent><xs:any namespace="urn:p" processContents="lax"/></xs:openContent></xs:complexType>{ext}</xs:schema>"#,
        default_oc(false, "interleave", "urn:o")
    );
    let ss = compile_files("empty-own", &[("main.xsd", main)]).unwrap();
    rows("empty-own", &ss, &[("<o:z/><p:z/>", true), ("x", false)]);

    // Two documents: a mixed base in a document without a default.
    let inc = format!(r#"{SCHEMA_OPEN}<xs:complexType name="B" mixed="true"/></xs:schema>"#);
    let main = format!(
        r#"{SCHEMA_OPEN}<xs:include schemaLocation="inc.xsd"/>{}{ext}</xs:schema>"#,
        default_oc(false, "interleave", "urn:o")
    );
    let ss = compile_files("mixed-other", &[("inc.xsd", inc), ("main.xsd", main)]).unwrap();
    rows("mixed-other", &ss, &[("x<o:z/>y", true), ("<m:z/>", false)]);

    // Two documents: an empty base in a document whose default applies to
    // empty types.
    let inc = format!(
        r#"{SCHEMA_OPEN}{}<xs:complexType name="B"/></xs:schema>"#,
        default_oc(true, "interleave", "urn:q")
    );
    let main = format!(
        r#"{SCHEMA_OPEN}<xs:include schemaLocation="inc.xsd"/>{}{ext}</xs:schema>"#,
        default_oc(false, "interleave", "urn:o")
    );
    let ss = compile_files("empty-applies", &[("inc.xsd", inc), ("main.xsd", main)]).unwrap();
    rows(
        "empty-applies",
        &ss,
        &[("<o:z/><q:z/>", true), ("x", false)],
    );

    // An empty base without open content: the extension stays empty.
    let main = format!(
        r#"{SCHEMA_OPEN}{}<xs:complexType name="B"/>{ext}</xs:schema>"#,
        default_oc(false, "interleave", "urn:o")
    );
    let ss = compile_files("empty-plain", &[("main.xsd", main)]).unwrap();
    rows("empty-plain", &ss, &[("", true), ("<o:z/>", false)]);

    // A suffix default over the base's interleave open content: refused
    // (§3.4.6.2 clause 1.4.3.2.2.3).
    let main = format!(
        r#"{SCHEMA_OPEN}{}<xs:complexType name="B"><xs:openContent><xs:any namespace="urn:p" processContents="lax"/></xs:openContent></xs:complexType>{ext}</xs:schema>"#,
        default_oc(false, "suffix", "urn:o")
    );
    assert!(compile_files("suffix-over-interleave", &[("main.xsd", main)]).is_err());
}
