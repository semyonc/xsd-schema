//! Two `<xs:attribute ref>` to one global attribute declaration are two
//! attribute uses, and two uses with one expanded name are an error — in a
//! complex type and in an attribute group.
//!
//! Structures §3.2.2: "If the <attribute> element information item has
//! <complexType> or <attributeGroup> as an ancestor, and the ref [attribute]
//! is ·present·, and the use [attribute] is not "prohibited", then it maps to
//! an Attribute Use component". §3.4.2.4: the {attribute uses} of a complex
//! type are "a union of sets of attribute uses": "1 The set of attribute uses
//! corresponding to the <attribute> [children], if any. 2 The {attribute
//! uses} of the attribute groups ·resolved· to by the ·actual value·s of the
//! ref [attribute] of the <attributeGroup> [children], if any. 3 … 3.1 If T is
//! a complex type definition and {derivation method} = extension, then the
//! attribute uses in T.{attribute uses} are inherited. 3.2 If T is a complex
//! type definition and {derivation method} = restriction, then the attribute
//! uses in T.{attribute uses} are inherited, with the exception of those with
//! an {attribute declaration} whose expanded name is one of the following:
//! 3.2.1 the expanded name of the {attribute declaration} of an attribute use
//! which has already been included in the set". §3.4.6.1 Complex Type
//! Definition Properties Correct, clause 4, and §3.6.6 Attribute Group
//! Definition Properties Correct, clause 2: "No two distinct members of the
//! {attribute uses} have {attribute declaration}s with the same expanded
//! name."
//!
//! One attribute group reached twice (a diamond, or the same group in a base
//! type and its extension) contributes its attribute uses once: a union of
//! sets.

use xsd_schema::validation::{
    drive_quick_xml, CollectingValidationSink, SchemaValidator, SchemaValidity, ValidationFlags,
};
use xsd_schema::{SchemaSet, SchemaSetBuilder, XsdVersion};

const VERSIONS: [XsdVersion; 2] = [XsdVersion::V1_0, XsdVersion::V1_1];

fn compile(version: XsdVersion, schema_attributes: &str, body: &str) -> Result<SchemaSet, String> {
    let xsd = format!(
        r#"<xs:schema xmlns:xs="http://www.w3.org/2001/XMLSchema" xmlns:t="urn:t"
    targetNamespace="urn:t" elementFormDefault="qualified" {schema_attributes}>
  <xs:attribute name="g" type="xs:string"/>
  <xs:attribute name="h" type="xs:string"/>{body}
</xs:schema>"#
    );
    SchemaSetBuilder::with_version(version)
        .add_source(&xsd, "file:///attribute_uses_of_one_declaration.xsd")
        .and_then(|b| b.compile())
        .map(|c| c.into_schema_set())
        .map_err(|e| e.to_string())
}

/// (case, schema body, the constraint the refusal names).
const REFUSED: &[(&str, &str, &str)] = &[
    (
        "w1: a ref in a type, a required ref in a group it references",
        r#"<xs:attributeGroup name="H"><xs:attribute ref="t:g" use="required"/></xs:attributeGroup>
  <xs:element name="r"><xs:complexType>
    <xs:attribute ref="t:g"/><xs:attributeGroup ref="t:H"/>
  </xs:complexType></xs:element>"#,
        "ct-props-correct",
    ),
    (
        "w2: a required ref in a type, a ref in a group it references",
        r#"<xs:attributeGroup name="H"><xs:attribute ref="t:g"/></xs:attributeGroup>
  <xs:element name="r"><xs:complexType>
    <xs:attribute ref="t:g" use="required"/><xs:attributeGroup ref="t:H"/>
  </xs:complexType></xs:element>"#,
        "ct-props-correct",
    ),
    (
        "w4: fixed x in a group, fixed y in a group it references (no type uses them)",
        r#"<xs:attributeGroup name="H"><xs:attribute ref="t:g" fixed="y"/></xs:attributeGroup>
  <xs:attributeGroup name="G"><xs:attribute ref="t:g" fixed="x"/><xs:attributeGroup ref="t:H"/></xs:attributeGroup>"#,
        "ag-props-correct",
    ),
    (
        "w4 used by a type",
        r#"<xs:attributeGroup name="H"><xs:attribute ref="t:g" fixed="y"/></xs:attributeGroup>
  <xs:attributeGroup name="G"><xs:attribute ref="t:g" fixed="x"/><xs:attributeGroup ref="t:H"/></xs:attributeGroup>
  <xs:element name="r"><xs:complexType><xs:attributeGroup ref="t:G"/></xs:complexType></xs:element>"#,
        "ct-props-correct",
    ),
    (
        "v04: two identical refs in a group",
        r#"<xs:attributeGroup name="G"><xs:attribute ref="t:g"/><xs:attribute ref="t:g"/></xs:attributeGroup>"#,
        "ag-props-correct",
    ),
    (
        "two identical refs in a type",
        r#"<xs:complexType name="T"><xs:attribute ref="t:g"/><xs:attribute ref="t:g"/></xs:complexType>"#,
        "ct-props-correct",
    ),
    (
        "a ref in each of two groups a type references",
        r#"<xs:attributeGroup name="G1"><xs:attribute ref="t:g"/></xs:attributeGroup>
  <xs:attributeGroup name="G2"><xs:attribute ref="t:g" use="required"/></xs:attributeGroup>
  <xs:complexType name="T"><xs:attributeGroup ref="t:G1"/><xs:attributeGroup ref="t:G2"/></xs:complexType>"#,
        "ct-props-correct",
    ),
    (
        "a ref in a base type and in its extension",
        r#"<xs:complexType name="B"><xs:attribute ref="t:g"/></xs:complexType>
  <xs:complexType name="D"><xs:complexContent><xs:extension base="t:B">
    <xs:attribute ref="t:g" use="required"/>
  </xs:extension></xs:complexContent></xs:complexType>"#,
        "ct-props-correct",
    ),
    (
        "identical refs in a base type and in its extension",
        r#"<xs:complexType name="B"><xs:attribute ref="t:g"/></xs:complexType>
  <xs:complexType name="D"><xs:complexContent><xs:extension base="t:B">
    <xs:attribute ref="t:g"/>
  </xs:extension></xs:complexContent></xs:complexType>"#,
        "ct-props-correct",
    ),
];

/// (case, schema body): each compiles.
const ACCEPTED: &[(&str, &str)] = &[
    (
        "one group reached through two groups (a diamond)",
        r#"<xs:attributeGroup name="K"><xs:attribute ref="t:g"/></xs:attributeGroup>
  <xs:attributeGroup name="H1"><xs:attributeGroup ref="t:K"/></xs:attributeGroup>
  <xs:attributeGroup name="H2"><xs:attributeGroup ref="t:K"/></xs:attributeGroup>
  <xs:element name="r"><xs:complexType>
    <xs:attributeGroup ref="t:H1"/><xs:attributeGroup ref="t:H2"/>
  </xs:complexType></xs:element>"#,
    ),
    (
        "one group in a base type and in its extension",
        r#"<xs:attributeGroup name="K"><xs:attribute ref="t:g" use="required"/></xs:attributeGroup>
  <xs:complexType name="B"><xs:attributeGroup ref="t:K"/></xs:complexType>
  <xs:complexType name="D"><xs:complexContent><xs:extension base="t:B">
    <xs:attributeGroup ref="t:K"/>
  </xs:extension></xs:complexContent></xs:complexType>"#,
    ),
    (
        "a ref in a base type and in its restriction",
        r#"<xs:complexType name="B"><xs:attribute ref="t:g"/></xs:complexType>
  <xs:complexType name="D"><xs:complexContent><xs:restriction base="t:B">
    <xs:attribute ref="t:g" use="required"/>
  </xs:restriction></xs:complexContent></xs:complexType>"#,
    ),
    (
        "refs to two declarations",
        r#"<xs:attributeGroup name="H"><xs:attribute ref="t:h" use="required"/></xs:attributeGroup>
  <xs:element name="r"><xs:complexType>
    <xs:attribute ref="t:g"/><xs:attributeGroup ref="t:H"/>
  </xs:complexType></xs:element>"#,
    ),
];

#[test]
fn two_uses_of_one_declaration_are_refused() {
    let mut failures = Vec::new();
    for version in VERSIONS {
        for (case, body, constraint) in REFUSED {
            match compile(version, "", body) {
                Ok(_) => failures.push(format!("{version:?} {case}: compiles")),
                Err(e) if e.contains(constraint) && e.contains("'g'") => {}
                Err(e) => failures.push(format!("{version:?} {case}: refused otherwise: {e}")),
            }
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

#[test]
fn one_group_reached_twice_is_one_set_of_uses() {
    let mut failures = Vec::new();
    for version in VERSIONS {
        for (case, body) in ACCEPTED {
            if let Err(e) = compile(version, "", body) {
                failures.push(format!("{version:?} {case}: {e}"));
            }
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

/// XSD 1.1: the default attribute group is taken "as if there were an
/// <attributeGroup> [child] … appearing after any other <attributeGroup>
/// [children]" (§3.4.2.4), so a type that also writes a ref to one of its
/// declarations has two uses of it; `defaultAttributesApply="false"` leaves
/// the group out. A circular group (allowed in 1.1, §G.1) is one set of uses.
#[test]
fn the_default_attribute_group_and_a_cycle_in_xsd11() {
    let default_group =
        r#"<xs:attributeGroup name="D"><xs:attribute ref="t:g"/></xs:attributeGroup>"#;
    let refused = format!(
        r#"{default_group}
  <xs:complexType name="T"><xs:attribute ref="t:g" use="required"/></xs:complexType>"#
    );
    let r = compile(XsdVersion::V1_1, r#"defaultAttributes="t:D""#, &refused);
    assert!(
        r.as_ref()
            .is_err_and(|e| e.contains("ct-props-correct") && e.contains("'g'")),
        "{refused}: {:?}",
        r.map(|_| ())
    );
    let not_applied = format!(
        r#"{default_group}
  <xs:complexType name="T" defaultAttributesApply="false"><xs:attribute ref="t:g" use="required"/></xs:complexType>"#
    );
    let r = compile(XsdVersion::V1_1, r#"defaultAttributes="t:D""#, &not_applied);
    assert!(r.is_ok(), "{not_applied}: {:?}", r.map(|_| ()));
    let cycle = r#"<xs:attributeGroup name="G"><xs:attribute ref="t:g"/><xs:attributeGroup ref="t:H"/></xs:attributeGroup>
  <xs:attributeGroup name="H"><xs:attribute ref="t:h"/><xs:attributeGroup ref="t:G"/></xs:attributeGroup>
  <xs:complexType name="T"><xs:attributeGroup ref="t:G"/><xs:attributeGroup ref="t:H"/></xs:complexType>"#;
    let r = compile(XsdVersion::V1_1, "", cycle);
    assert!(r.is_ok(), "{cycle}: {:?}", r.map(|_| ()));
}

/// The schemas that compile keep their attribute uses: the required use of a
/// group reached twice is required, and the restriction's required use is
/// the one in effect.
#[test]
fn the_uses_that_remain_are_in_effect() {
    let schema = r#"<xs:attributeGroup name="K"><xs:attribute ref="t:g" use="required"/></xs:attributeGroup>
  <xs:attributeGroup name="H1"><xs:attributeGroup ref="t:K"/></xs:attributeGroup>
  <xs:attributeGroup name="H2"><xs:attributeGroup ref="t:K"/></xs:attributeGroup>
  <xs:complexType name="B"><xs:attribute ref="t:g"/></xs:complexType>
  <xs:complexType name="D"><xs:complexContent><xs:restriction base="t:B">
    <xs:attribute ref="t:g" use="required"/>
  </xs:restriction></xs:complexContent></xs:complexType>
  <xs:element name="w"><xs:complexType><xs:choice>
    <xs:element name="k"><xs:complexType>
      <xs:attributeGroup ref="t:H1"/><xs:attributeGroup ref="t:H2"/>
    </xs:complexType></xs:element>
    <xs:element name="d" type="t:D"/>
  </xs:choice></xs:complexType></xs:element>"#;
    for version in VERSIONS {
        let ss = compile(version, "", schema).expect("schema compiles");
        for (xml, expected) in [
            (r#"<t:w xmlns:t="urn:t"><t:k t:g="a"/></t:w>"#, true),
            (r#"<t:w xmlns:t="urn:t"><t:k/></t:w>"#, false),
            (r#"<t:w xmlns:t="urn:t"><t:d t:g="a"/></t:w>"#, true),
            (r#"<t:w xmlns:t="urn:t"><t:d/></t:w>"#, false),
        ] {
            let v = SchemaValidator::new(&ss, ValidationFlags::default());
            let (mut errors, mut warnings) = (Vec::new(), Vec::new());
            let mut rt = v.start_run(CollectingValidationSink {
                errors: &mut errors,
                warnings: &mut warnings,
            });
            let out = drive_quick_xml(xml.as_bytes(), &mut rt, &ss).expect("drive");
            drop(rt);
            let valid = errors.is_empty() && out.root_validity == Some(SchemaValidity::Valid);
            assert_eq!(valid, expected, "{version:?} {xml}: {errors:?}");
        }
    }
}
