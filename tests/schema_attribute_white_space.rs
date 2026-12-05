//! The attributes of schema documents are read with `whiteSpace="collapse"`,
//! as their types in the schema for schema documents say, under XSD 1.0 and
//! 1.1: names, identifiers, derivation and keyword sets, namespace lists and
//! URIs written with leading or trailing white space are what they would be
//! without it.
//!
//! Structures §3.1.3: a property's value comes from the ·actual value· of the
//! attribute, its ·normalized value· with respect to its type; Datatypes
//! §4.3.6: `collapse` removes white space at either end and collapses runs.

use xsd_schema::validation::{
    drive_quick_xml, CollectingValidationSink, SchemaValidator, SchemaValidity, ValidationFlags,
};
use xsd_schema::{SchemaSet, SchemaSetBuilder, XsdVersion};

const VERSIONS: [XsdVersion; 2] = [XsdVersion::V1_0, XsdVersion::V1_1];

fn compile(version: XsdVersion, attrs: &str, body: &str) -> Result<SchemaSet, String> {
    let xsd = format!(
        r#"<xs:schema xmlns:xs="http://www.w3.org/2001/XMLSchema" xmlns:t="urn:t"
             targetNamespace="urn:t" elementFormDefault="qualified" {attrs}>{body}</xs:schema>"#
    );
    SchemaSetBuilder::with_version(version)
        .add_source(&xsd, "file:///schema_attribute_white_space.xsd")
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

const DOC: &str = r#"xmlns:t="urn:t" xmlns:xsi="http://www.w3.org/2001/XMLSchema-instance""#;

#[test]
fn names_identifiers_and_keyword_sets_are_collapsed() {
    for version in VERSIONS {
        let ss = compile(
            version,
            r#"id=" s1 ""#,
            r##"
  <xs:simpleType name=" Small&#9;" id=" st "><xs:restriction base="xs:int"><xs:maxInclusive value="9"/></xs:restriction></xs:simpleType>
  <xs:complexType name="C" block=" #all " final="&#9;#all">
    <xs:sequence><xs:any namespace=" ##other " processContents=" lax " minOccurs="0"/></xs:sequence>
    <xs:attribute name=" a " type="xs:int" use=" required "/>
  </xs:complexType>
  <xs:element name="e" type="t:Small"/>
  <xs:element name=" c " type="t:C"/>"##,
        )
        .unwrap_or_else(|e| panic!("{version:?}: {e}"));
        assert!(
            valid(&ss, &format!(r#"<t:e {DOC} xsi:type="t:Small">5</t:e>"#)),
            "{version:?}"
        );
        assert!(
            !valid(&ss, &format!(r#"<t:e {DOC}>50</t:e>"#)),
            "{version:?}"
        );
        assert!(
            valid(
                &ss,
                &format!(r#"<t:c {DOC} a="1"><o:x xmlns:o="urn:o"/></t:c>"#)
            ),
            "{version:?}"
        );
        // `use="required"` holds.
        assert!(!valid(&ss, &format!(r#"<t:c {DOC}/>"#)), "{version:?}");
        // `##other` does not take the target namespace.
        assert!(
            !valid(&ss, &format!(r#"<t:c {DOC} a="1"><t:e>1</t:e></t:c>"#)),
            "{version:?}"
        );
    }
}

#[test]
fn the_target_namespace_is_collapsed() {
    for version in VERSIONS {
        let xsd = r#"<xs:schema xmlns:xs="http://www.w3.org/2001/XMLSchema" targetNamespace=" urn:t ">
  <xs:element name="a" type="xs:int"/></xs:schema>"#;
        let ss = SchemaSetBuilder::with_version(version)
            .add_source(xsd, "file:///tns.xsd")
            .and_then(|b| b.compile())
            .expect("compiles")
            .into_schema_set();
        assert!(valid(&ss, r#"<a xmlns="urn:t">1</a>"#), "{version:?}");
    }
}

/// XSD 1.1: `xpathDefaultNamespace=" ##targetNamespace "` is the keyword, so
/// an unprefixed name in a selector is in the target namespace and the key
/// sees the duplicate.
#[cfg(feature = "xsd11")]
#[test]
fn xsd11_xpath_default_namespace_keyword_is_collapsed() {
    for (on_schema, on_selector) in [
        ("", r#"xpathDefaultNamespace=" ##targetNamespace ""#),
        (r###"xpathDefaultNamespace="##targetNamespace&#9;""###, ""),
    ] {
        let ss = compile(
            XsdVersion::V1_1,
            on_schema,
            &format!(
                r#"<xs:element name="r"><xs:complexType><xs:sequence>
    <xs:element name="i" type="xs:int" maxOccurs="unbounded"/></xs:sequence></xs:complexType>
  <xs:key name="k"><xs:selector xpath="i" {on_selector}/><xs:field xpath="."/></xs:key></xs:element>"#
            ),
        )
        .expect("compiles");
        assert!(
            !valid(&ss, r#"<r xmlns="urn:t"><i>1</i><i>1</i></r>"#),
            "[{on_schema}] [{on_selector}]"
        );
        assert!(
            valid(&ss, r#"<r xmlns="urn:t"><i>1</i><i>2</i></r>"#),
            "[{on_schema}] [{on_selector}]"
        );
    }
}

/// XSD 1.1: open content `mode`.
#[cfg(feature = "xsd11")]
#[test]
fn xsd11_open_content_mode_is_collapsed() {
    let ss = compile(
        XsdVersion::V1_1,
        "",
        r###"<xs:element name="r"><xs:complexType>
    <xs:openContent mode=" suffix "><xs:any namespace="##other" processContents="skip"/></xs:openContent>
    <xs:sequence><xs:element name="a" type="xs:int"/></xs:sequence></xs:complexType></xs:element>"###,
    )
    .expect("compiles");
    assert!(valid(
        &ss,
        r#"<r xmlns="urn:t"><a>1</a><x xmlns="urn:o"/></r>"#
    ));
    assert!(!valid(
        &ss,
        r#"<r xmlns="urn:t"><x xmlns="urn:o"/><a>1</a></r>"#
    ));
}

/// One tab, line feed or carriage return written as a character reference
/// inside a value becomes one space (the `replace` step of collapse), though
/// the length stays: `targetNamespace="urn:a&#9;b"` is the namespace
/// `urn:a b`.
#[test]
fn a_referenced_tab_inside_a_value_is_a_space() {
    for version in VERSIONS {
        for tns in ["urn:a&#9;b", "urn:a&#10;b", "urn:a&#13;b"] {
            let xsd = format!(
                r#"<xs:schema xmlns:xs="http://www.w3.org/2001/XMLSchema" targetNamespace="{tns}">
  <xs:element name="r" type="xs:int"/></xs:schema>"#
            );
            let ss = SchemaSetBuilder::with_version(version)
                .add_source(&xsd, "file:///tns-tab.xsd")
                .and_then(|b| b.compile())
                .expect("compiles")
                .into_schema_set();
            assert!(
                valid(&ss, r#"<r xmlns="urn:a b">1</r>"#),
                "{version:?} {tns}"
            );
            assert!(
                !valid(&ss, r#"<r xmlns="urn:a&#9;b">1</r>"#),
                "{version:?} {tns}"
            );
        }
    }
}

/// A local element declaration's `form` is `xs:formChoice` (`qualified` or
/// `unqualified`, after collapse), as an attribute declaration's is.
#[test]
fn an_element_form_is_qualified_or_unqualified() {
    for version in VERSIONS {
        let local = |form: &str| {
            format!(
                r#"<xs:element name="r"><xs:complexType><xs:sequence><xs:element name="a" form="{form}"/></xs:sequence></xs:complexType></xs:element>"#
            )
        };
        for form in ["bogus", "&#xA0;unqualified", "Qualified", ""] {
            assert!(
                compile(version, "", &local(form)).is_err(),
                "{version:?} form={form:?}"
            );
        }
        for form in ["qualified", " unqualified ", "&#9;qualified"] {
            let r = compile(version, "", &local(form));
            assert!(r.is_ok(), "{version:?} form={form:?}: {:?}", r.err());
        }
    }
}
