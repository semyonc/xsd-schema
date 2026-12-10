//! An attribute use a base type inherited through a restriction is one of the
//! base's {attribute uses}, so an extension that declares the same expanded
//! name again has two uses with one name, and is refused — as when the
//! extension's base declares the use itself.
//!
//! Structures §3.4.2.4: the {attribute uses} are "a union of sets of attribute
//! uses as follows … 3 The attribute uses "inherited" from the {base type
//! definition} T, as described by the appropriate case among the following:
//! 3.1 If T is a complex type definition and {derivation method} = extension,
//! then the attribute uses in T.{attribute uses} are inherited. 3.2 If T is a
//! complex type definition and {derivation method} = restriction, then the
//! attribute uses in T.{attribute uses} are inherited, with the exception of
//! those with an {attribute declaration} whose expanded name is one of the
//! following: 3.2.1 the expanded name of the {attribute declaration} of an
//! attribute use which has already been included in the set, following the
//! rules in clause 1 or clause 2 above; 3.2.2 the expanded name of the
//! {attribute declaration} of what would have been an attribute use
//! corresponding to an <attribute> [child], if the <attribute> had not had use
//! = prohibited." §3.4.6.1 Complex Type Definition Properties Correct, clause
//! 4: "No two distinct members of the {attribute uses} have {attribute
//! declaration}s with the same expanded name."
//!
//! A restriction that states the name again (or prohibits it) keeps the base's
//! use out of its own set, so an extension of it may declare the name.

use xsd_schema::validation::{
    drive_quick_xml, CollectingValidationSink, SchemaValidator, SchemaValidity, ValidationFlags,
};
use xsd_schema::{SchemaSet, SchemaSetBuilder, XsdVersion};

const VERSIONS: [XsdVersion; 2] = [XsdVersion::V1_0, XsdVersion::V1_1];

fn compile(version: XsdVersion, body: &str) -> Result<SchemaSet, String> {
    let xsd = format!(
        r#"<xs:schema xmlns:xs="http://www.w3.org/2001/XMLSchema" xmlns:t="urn:t"
    targetNamespace="urn:t" elementFormDefault="qualified">
  <xs:attribute name="g" type="xs:string"/>
  <xs:attribute name="h" type="xs:string"/>{body}
  <xs:element name="d" type="t:D"/>
</xs:schema>"#
    );
    SchemaSetBuilder::with_version(version)
        .add_source(
            &xsd,
            "file:///attribute_uses_inherited_through_restriction.xsd",
        )
        .and_then(|b| b.compile())
        .map(|c| c.into_schema_set())
        .map_err(|e| e.to_string())
}

fn restriction(name: &str, base: &str, attributes: &str) -> String {
    format!(
        r#"
  <xs:complexType name="{name}"><xs:complexContent>
    <xs:restriction base="t:{base}">{attributes}</xs:restriction>
  </xs:complexContent></xs:complexType>"#
    )
}

fn extension(name: &str, base: &str, attributes: &str) -> String {
    format!(
        r#"
  <xs:complexType name="{name}"><xs:complexContent>
    <xs:extension base="t:{base}">{attributes}</xs:extension>
  </xs:complexContent></xs:complexType>"#
    )
}

const A_REF: &str = r#"
  <xs:complexType name="A"><xs:attribute ref="t:g"/></xs:complexType>"#;
const REQUIRED_REF: &str = r#"<xs:attribute ref="t:g" use="required"/>"#;

/// (case, schema body): each declares `g` twice in the {attribute uses} of `D`.
fn refused() -> Vec<(&'static str, String)> {
    vec![
        (
            "a reference in A; B restricts A; D extends B with a reference",
            format!(
                "{A_REF}{}{}",
                restriction("B", "A", ""),
                extension("D", "B", REQUIRED_REF)
            ),
        ),
        (
            "the same with two local declarations",
            format!(
                r#"
  <xs:complexType name="A"><xs:attribute name="g" type="xs:string"/></xs:complexType>{}{}"#,
                restriction("B", "A", ""),
                extension(
                    "D",
                    "B",
                    r#"<xs:attribute name="g" type="xs:string" use="required"/>"#
                ),
            ),
        ),
        (
            "through two restrictions",
            format!(
                "{A_REF}{}{}{}",
                restriction("B", "A", ""),
                restriction("C", "B", ""),
                extension("D", "C", REQUIRED_REF),
            ),
        ),
        (
            "the use comes from an attribute group of the base's base",
            format!(
                r#"
  <xs:attributeGroup name="G"><xs:attribute ref="t:g"/></xs:attributeGroup>
  <xs:complexType name="A"><xs:attributeGroup ref="t:G"/></xs:complexType>{}{}"#,
                restriction("B", "A", ""),
                extension("D", "B", REQUIRED_REF),
            ),
        ),
        (
            "fixed x in A, fixed y in D",
            format!(
                r#"
  <xs:complexType name="A"><xs:attribute ref="t:g" fixed="x"/></xs:complexType>{}{}"#,
                restriction("B", "A", ""),
                extension("D", "B", r#"<xs:attribute ref="t:g" fixed="y"/>"#),
            ),
        ),
        (
            "required in A, optional in D",
            format!(
                r#"
  <xs:complexType name="A"><xs:attribute ref="t:g" use="required"/></xs:complexType>{}{}"#,
                restriction("B", "A", ""),
                extension("D", "B", r#"<xs:attribute ref="t:g"/>"#),
            ),
        ),
        (
            "simple content: B restricts A, D extends B",
            r#"
  <xs:complexType name="A"><xs:simpleContent><xs:extension base="xs:string">
    <xs:attribute ref="t:g"/>
  </xs:extension></xs:simpleContent></xs:complexType>
  <xs:complexType name="B"><xs:simpleContent>
    <xs:restriction base="t:A"/>
  </xs:simpleContent></xs:complexType>
  <xs:complexType name="D"><xs:simpleContent><xs:extension base="t:B">
    <xs:attribute ref="t:g" use="required"/>
  </xs:extension></xs:simpleContent></xs:complexType>"#
                .to_string(),
        ),
        (
            "a restriction of an extension: R states only h, so g of A reaches D",
            format!(
                "{A_REF}{}{}{}",
                extension("E", "A", r#"<xs:attribute ref="t:h"/>"#),
                restriction("R", "E", r#"<xs:attribute ref="t:h" use="required"/>"#),
                extension("D", "R", REQUIRED_REF),
            ),
        ),
    ]
}

/// (case, schema body): `D` has one use named `g`.
fn compiled() -> Vec<(&'static str, String)> {
    vec![
        (
            "B states g again; D extends B and adds nothing",
            format!(
                "{A_REF}{}{}",
                restriction("B", "A", REQUIRED_REF),
                extension("D", "B", ""),
            ),
        ),
        (
            "B prohibits g; D extends B with a reference",
            format!(
                "{A_REF}{}{}",
                restriction("B", "A", r#"<xs:attribute ref="t:g" use="prohibited"/>"#),
                extension("D", "B", REQUIRED_REF),
            ),
        ),
        (
            "B states g through an attribute group; D extends B and adds h",
            format!(
                r#"
  <xs:attributeGroup name="G"><xs:attribute ref="t:g" use="required"/></xs:attributeGroup>{A_REF}{}{}"#,
                restriction("B", "A", r#"<xs:attributeGroup ref="t:G"/>"#),
                extension("D", "B", r#"<xs:attribute ref="t:h"/>"#),
            ),
        ),
        (
            "one attribute group in A and in D: one set of uses",
            format!(
                r#"
  <xs:attributeGroup name="G"><xs:attribute ref="t:g"/></xs:attributeGroup>
  <xs:complexType name="A"><xs:attributeGroup ref="t:G"/></xs:complexType>{}{}"#,
                restriction("B", "A", ""),
                extension("D", "B", r#"<xs:attributeGroup ref="t:G"/>"#),
            ),
        ),
        (
            "a restriction of an extension states g; D extends it and adds nothing",
            format!(
                "{A_REF}{}{}{}",
                extension("E", "A", r#"<xs:attribute ref="t:h"/>"#),
                restriction("R", "E", REQUIRED_REF),
                extension("D", "R", ""),
            ),
        ),
    ]
}

#[test]
fn a_use_inherited_through_a_restriction_is_compared_with_the_extensions_own() {
    for version in VERSIONS {
        for (case, body) in refused() {
            let err = match compile(version, &body) {
                Ok(_) => panic!("{version:?}, {case}: compiled, expected a refusal"),
                Err(e) => e,
            };
            assert!(
                err.contains("ct-props-correct")
                    && err.contains("Complex type '{urn:t}D'")
                    && err.contains("same expanded name 'g'"),
                "{version:?}, {case}: {err}"
            );
        }
    }
}

#[test]
fn a_restriction_that_states_or_prohibits_the_name_keeps_the_base_use_out() {
    for version in VERSIONS {
        for (case, body) in compiled() {
            if let Err(e) = compile(version, &body) {
                panic!("{version:?}, {case}: refused: {e}");
            }
        }
    }
}

fn verdict(schema_set: &SchemaSet, xml: &str) -> bool {
    let validator = SchemaValidator::new(schema_set, ValidationFlags::default());
    let (mut errors, mut warnings) = (Vec::new(), Vec::new());
    let validity = {
        let mut run = validator.start_run(CollectingValidationSink {
            errors: &mut errors,
            warnings: &mut warnings,
        });
        drive_quick_xml(xml.as_bytes(), &mut run, schema_set)
            .expect("well-formed")
            .root_validity
    };
    validity == Some(SchemaValidity::Valid) && errors.is_empty()
}

#[test]
fn the_use_that_remains_is_in_effect() {
    let restated = &compiled()[0].1;
    let prohibited = &compiled()[1].1;
    for version in VERSIONS {
        for body in [restated, prohibited] {
            let schema_set = compile(version, body).expect("compiles");
            assert!(
                !verdict(&schema_set, r#"<t:d xmlns:t="urn:t"/>"#),
                "{version:?}"
            );
            assert!(
                verdict(&schema_set, r#"<t:d xmlns:t="urn:t" t:g="v"/>"#),
                "{version:?}"
            );
        }
    }
}

/// XSD 1.0 only: two attribute uses of `xs:ID` types are refused
/// (`ct-props-correct`); the one A declares counts in D through B.
#[test]
fn xsd10_an_inherited_id_use_counts_through_a_restriction() {
    let body = format!(
        r#"
  <xs:complexType name="A"><xs:attribute name="i" type="xs:ID"/></xs:complexType>{}{}"#,
        restriction("B", "A", ""),
        extension("D", "B", r#"<xs:attribute name="j" type="xs:ID"/>"#),
    );
    let err = compile(XsdVersion::V1_0, &body).expect_err("two ID uses in XSD 1.0");
    assert!(
        err.contains("ct-props-correct")
            && err.contains("Complex type '{urn:t}D'")
            && err.contains("both have xs:ID-derived types"),
        "{err}"
    );
    compile(XsdVersion::V1_1, &body).expect("XSD 1.1 allows two ID uses");
}

/// The smallest schema refused, with the message the upgrading guide quotes.
#[test]
fn the_smallest_schema_and_its_message() {
    let xsd = r#"<xs:schema xmlns:xs="http://www.w3.org/2001/XMLSchema"
           xmlns:t="urn:t" targetNamespace="urn:t">
  <xs:attribute name="g"/>
  <xs:complexType name="A"><xs:attribute ref="t:g"/></xs:complexType>
  <xs:complexType name="B"><xs:complexContent>
    <xs:restriction base="t:A"/>
  </xs:complexContent></xs:complexType>
  <xs:complexType name="D"><xs:complexContent>
    <xs:extension base="t:B"><xs:attribute ref="t:g" use="required"/></xs:extension>
  </xs:complexContent></xs:complexType>
</xs:schema>"#;
    for version in VERSIONS {
        let err = SchemaSetBuilder::with_version(version)
            .add_source(xsd, "file:///smallest.xsd")
            .and_then(|b| b.compile())
            .map(|_| ())
            .expect_err("refused");
        let err = err.to_string();
        assert!(
            err.contains(
                "Complex type '{urn:t}D': two attribute uses with the same expanded name 'g' \
                 (ct-props-correct clause 4 / ag-props-correct clause 2) (constraint: ct-props-correct)"
            ),
            "{version:?}: {err}"
        );
    }
}
