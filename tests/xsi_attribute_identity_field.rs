//! An attribute in the XML Schema instance namespace other than the four
//! built-in ones (`xsi:bogus`) is one node to an identity-constraint field,
//! as any other attribute is: a field `@*` or `@xsi:bogus` on an element whose
//! only attribute is `xsi:bogus` selects one node, not two. Under XSD 1.0 and
//! 1.1, on both readers, and under XSD 1.1 also with type alternatives.
//!
//! Structures §3.11.4, Identity-constraint Satisfied clause 3: F "evaluates
//! (as defined in XPath Evaluation (§3.13.4.2)) to a sequence of nodes S. S
//! contains zero or more ·skipped· nodes, at most one node whose ·governing·
//! type definition is either a simple type definition or a complex type
//! definition with {variety} simple, and no other nodes." (Clause 4.2.1 of
//! the XSD 1.0 text.)
//!
//! The fields are `xs:key` fields where that can tell the cases apart: an
//! attribute fed to field matching twice reports "matches more than one
//! node", one not fed at all leaves the key field absent; only one feed is
//! valid.

use xsd_schema::validation::{
    drive_navigator, drive_quick_xml, CollectingValidationSink, SchemaValidator, SchemaValidity,
    ValidationFlags,
};
use xsd_schema::{RoXmlNavigator, SchemaSet, SchemaSetBuilder, XsdVersion};

/// `L` takes other-namespace attributes laxly, `S` skips them. Each root
/// carries one identity constraint over its `a` children (`l:x` for `kn`).
const SCHEMA: &str = r###"<xs:schema xmlns:xs="http://www.w3.org/2001/XMLSchema"
    xmlns:xsi="http://www.w3.org/2001/XMLSchema-instance" xmlns:l="urn:l">
  <xs:complexType name="L">
    <xs:attribute name="k" type="xs:string"/>
    <xs:anyAttribute namespace="##other" processContents="lax"/>
  </xs:complexType>
  <xs:complexType name="S">
    <xs:attribute name="k" type="xs:string"/>
    <xs:anyAttribute namespace="##other" processContents="skip"/>
  </xs:complexType>
  <xs:complexType name="As">
    <xs:sequence><xs:element name="a" type="L" maxOccurs="unbounded"/></xs:sequence>
  </xs:complexType>
  <xs:complexType name="Ss">
    <xs:sequence><xs:element name="a" type="S" maxOccurs="unbounded"/></xs:sequence>
  </xs:complexType>

  <xs:element name="ul" type="As">
    <xs:unique name="ul"><xs:selector xpath="a"/><xs:field xpath="@xsi:bogus"/></xs:unique>
  </xs:element>
  <xs:element name="kl" type="As">
    <xs:key name="kl"><xs:selector xpath="a"/><xs:field xpath="@xsi:bogus"/></xs:key>
  </xs:element>
  <xs:element name="al" type="As">
    <xs:key name="al"><xs:selector xpath="a"/><xs:field xpath="@*"/></xs:key>
  </xs:element>
  <xs:element name="us" type="Ss">
    <xs:unique name="us"><xs:selector xpath="a"/><xs:field xpath="@xsi:bogus"/></xs:unique>
  </xs:element>
  <xs:element name="ks" type="Ss">
    <xs:key name="ks"><xs:selector xpath="a"/><xs:field xpath="@xsi:bogus"/></xs:key>
  </xs:element>
  <xs:element name="ki">
    <xs:complexType><xs:sequence>
      <xs:element name="a" type="xs:int" maxOccurs="unbounded"/>
    </xs:sequence></xs:complexType>
    <xs:key name="ki"><xs:selector xpath="a"/><xs:field xpath="@xsi:bogus"/></xs:key>
  </xs:element>
  <xs:element name="kn">
    <xs:complexType><xs:sequence>
      <xs:any namespace="urn:l" processContents="lax" maxOccurs="unbounded"/>
    </xs:sequence></xs:complexType>
    <xs:key name="kn"><xs:selector xpath="l:x"/><xs:field xpath="@xsi:bogus"/></xs:key>
  </xs:element>
</xs:schema>"###;

/// XSD 1.1: `a` has type alternatives, so its attributes other than the four
/// built-in `xsi:` ones are assessed after the selection.
#[cfg(feature = "xsd11")]
const SCHEMA_CTA: &str = r###"<xs:schema xmlns:xs="http://www.w3.org/2001/XMLSchema"
    xmlns:xsi="http://www.w3.org/2001/XMLSchema-instance">
  <xs:complexType name="L">
    <xs:attribute name="k" type="xs:string"/>
    <xs:anyAttribute namespace="##other" processContents="lax"/>
  </xs:complexType>
  <xs:complexType name="L2">
    <xs:complexContent><xs:extension base="L"/></xs:complexContent>
  </xs:complexType>
  <xs:complexType name="As">
    <xs:sequence>
      <xs:element name="a" type="L" maxOccurs="unbounded">
        <xs:alternative test="@k = 'two'" type="L2"/>
      </xs:element>
    </xs:sequence>
  </xs:complexType>
  <xs:element name="kl" type="As">
    <xs:key name="kl"><xs:selector xpath="a"/><xs:field xpath="@xsi:bogus"/></xs:key>
  </xs:element>
  <xs:element name="al" type="As">
    <xs:key name="al"><xs:selector xpath="a"/><xs:field xpath="@*"/></xs:key>
  </xs:element>
</xs:schema>"###;

const XSI: &str = r#"xmlns:xsi="http://www.w3.org/2001/XMLSchema-instance""#;

fn compile(version: XsdVersion, schema: &str) -> SchemaSet {
    SchemaSetBuilder::with_version(version)
        .add_source(schema, "file:///xsi_attribute_identity_field.xsd")
        .and_then(|b| b.compile())
        .expect("schema compiles")
        .into_schema_set()
}

/// (valid?, the errors as `[constraint] message`).
fn run(ss: &SchemaSet, xml: &str, navigator: bool) -> (bool, Vec<String>) {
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
    let messages: Vec<String> = errors
        .iter()
        .map(|e| format!("[{}] {}", e.constraint, e.message))
        .collect();
    (
        messages.is_empty() && validity == Some(SchemaValidity::Valid),
        messages,
    )
}

/// What a case expects.
#[derive(Clone, Copy, Debug)]
enum Expect {
    Valid,
    /// Invalid, with a "matches more than one node" error.
    TwoNodes,
    /// Invalid for a reason other than identity constraints: no
    /// `cvc-identity-constraint` error at all.
    InvalidNoIdentityError,
    /// Invalid, with an identity-constraint error that is not "more than one
    /// node" (a key field left absent).
    KeyAbsent,
}

/// The cases that do not meet their expectation, one line each.
fn check(ss: &SchemaSet, label: &str, cases: &[(&str, Expect)]) -> Vec<String> {
    let mut failures = Vec::new();
    for &(body, expect) in cases {
        let xml = body.replace("{XSI}", XSI);
        for navigator in [false, true] {
            let (valid, errors) = run(ss, &xml, navigator);
            let two = errors.iter().any(|e| e.contains("more than one node"));
            let ic = errors
                .iter()
                .any(|e| e.starts_with("[cvc-identity-constraint"));
            let ok = match expect {
                Expect::Valid => valid,
                Expect::TwoNodes => !valid && two,
                Expect::InvalidNoIdentityError => !valid && !ic,
                Expect::KeyAbsent => !valid && ic && !two,
            };
            if !ok {
                failures.push(format!(
                    "{label} navigator={navigator}: {xml}\n  expected {expect:?}, got \
                     valid={valid} errors={errors:?}"
                ));
            }
        }
    }
    failures
}

#[test]
fn an_unknown_xsi_attribute_is_one_node_to_a_field() {
    use Expect::*;
    let mut failures = Vec::new();
    for version in [XsdVersion::V1_0, XsdVersion::V1_1] {
        let ss = compile(version, SCHEMA);
        failures.extend(check(
            &ss,
            &format!("{version:?}"),
            &[
                // The defect: one attribute, one node.
                (r#"<ul {XSI}><a xsi:bogus="1"/></ul>"#, Valid),
                (
                    r#"<ul {XSI}><a xsi:bogus="1"/><a xsi:bogus="2"/></ul>"#,
                    Valid,
                ),
                (r#"<kl {XSI}><a xsi:bogus="1"/></kl>"#, Valid),
                (r#"<al {XSI}><a xsi:bogus="1"/></al>"#, Valid),
                // Still two nodes beside a schema attribute.
                (r#"<al {XSI}><a k="x" xsi:bogus="1"/></al>"#, TwoNodes),
                (r#"<al {XSI}><a xsi:bogus="1" k="x"/></al>"#, TwoNodes),
                (r#"<al {XSI}><a k="x"/></al>"#, Valid),
                // The four built-in names are fed once as well.
                (r#"<al {XSI}><a xsi:type="L"/></al>"#, Valid),
                (r#"<al {XSI}><a k="x" xsi:type="L"/></al>"#, TwoNodes),
                // A skip wildcard: a ·skipped· node, counted once, with no
                // value (the key field is absent).
                (r#"<us {XSI}><a xsi:bogus="1"/></us>"#, Valid),
                (r#"<ks {XSI}><a xsi:bogus="1"/></ks>"#, KeyAbsent),
                // A simple type: not allowed (Element Locally Valid (Type)
                // clause 3.1.1), but fed once — no identity-constraint error.
                (
                    r#"<ki {XSI}><a xsi:bogus="1">5</a></ki>"#,
                    InvalidNoIdentityError,
                ),
                // No governing type (a lax wildcard, no declaration): fed once.
                (
                    r#"<kn {XSI}><l:x xmlns:l="urn:l" xsi:bogus="1">5</l:x></kn>"#,
                    Valid,
                ),
            ],
        ));
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

#[cfg(feature = "xsd11")]
#[test]
fn an_unknown_xsi_attribute_is_one_node_to_a_field_with_type_alternatives() {
    use Expect::*;
    let ss = compile(XsdVersion::V1_1, SCHEMA_CTA);
    let failures = check(
        &ss,
        "V1_1 type alternatives",
        &[
            (r#"<kl {XSI}><a xsi:bogus="1"/></kl>"#, Valid),
            (r#"<kl {XSI}><a k="two" xsi:bogus="1"/></kl>"#, Valid),
            (r#"<al {XSI}><a xsi:bogus="1"/></al>"#, Valid),
            (r#"<al {XSI}><a k="x" xsi:bogus="1"/></al>"#, TwoNodes),
            (r#"<al {XSI}><a xsi:bogus="1" k="two"/></al>"#, TwoNodes),
        ],
    );
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}
