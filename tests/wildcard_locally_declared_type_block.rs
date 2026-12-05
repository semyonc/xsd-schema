//! XSD 1.1: the governing type of an element a wildcard takes must be validly
//! substitutable for its ·locally declared type· "without limitation", and for
//! a complex locally declared type that still counts the type's own
//! {prohibited substitutions} (`block`, `blockDefault`).
//!
//! Structures 1.1 §3.4.4.2 Element Locally Valid (Complex Type) clause 5: "the
//! ·governing type definition· is the same as, or is ·validly substitutable·
//! for, the ·locally declared type·, ·without limitation·". §3.3.4.2: "A type
//! definition S is validly substitutable for another type T, subject to a set
//! of blocking keywords K […] if and only if either S and T are both complex
//! type definitions and S is validly derived from T subject to the blocking
//! keywords in the union of K and T. {prohibited substitutions} […] or S is a
//! simple type definition and S is validly ·derived· from T subject to the
//! blocking keywords in K"; "without limitation" is K empty.
#![cfg(feature = "xsd11")]

use xsd_schema::validation::{
    drive_navigator, drive_quick_xml, CollectingValidationSink, SchemaValidator, SchemaValidity,
    ValidationFlags,
};
use xsd_schema::{RoXmlNavigator, SchemaSet, SchemaSetBuilder, XsdVersion};

fn compile(schema_attrs: &str, body: &str) -> SchemaSet {
    let xsd = format!(
        r#"<xs:schema xmlns:xs="http://www.w3.org/2001/XMLSchema" {schema_attrs}>{body}</xs:schema>"#
    );
    SchemaSetBuilder::with_version(XsdVersion::V1_1)
        .add_source(&xsd, "file:///wildcard_locally_declared_type_block.xsd")
        .and_then(|b| b.compile())
        .unwrap_or_else(|e| panic!("{body}: {e}"))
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

fn check(label: &str, ss: &SchemaSet, rows: &[(&str, bool)]) {
    for &(xml, expected) in rows {
        for navigator in [false, true] {
            assert_eq!(
                valid(ss, xml, navigator),
                expected,
                "{label}: navigator {navigator}: {xml}"
            );
        }
        #[cfg(feature = "plan-build")]
        if plan_valid(ss, xml) {
            assert!(expected, "{label}: the tables answer Valid for {xml}");
        }
    }
}

/// `r` = (local `a` of `B`, any*); global `a` of `D`, which `method`s `B`.
fn schema(b_attrs: &str, method: &str, process: &str, global: bool) -> String {
    let d = match method {
        "extension" => {
            r#"<xs:complexType name="D"><xs:complexContent><xs:extension base="B"><xs:attribute name="x"/></xs:extension></xs:complexContent></xs:complexType>"#
        }
        _ => {
            r#"<xs:complexType name="D"><xs:complexContent><xs:restriction base="B"><xs:attribute name="y" use="prohibited"/></xs:restriction></xs:complexContent></xs:complexType>"#
        }
    };
    let global = if global {
        r#"<xs:element name="a" type="D"/>"#
    } else {
        ""
    };
    format!(
        r#"<xs:complexType name="B" {b_attrs}><xs:attribute name="y" type="xs:string"/></xs:complexType>
  {d}{global}
  <xs:element name="r"><xs:complexType><xs:sequence><xs:element name="a" type="B"/>
    <xs:any processContents="{process}" minOccurs="0" maxOccurs="unbounded"/></xs:sequence></xs:complexType></xs:element>"#
    )
}

#[test]
fn the_locally_declared_types_block_counts() {
    for process in ["lax", "strict"] {
        for (schema_attrs, b_attrs, method) in [
            ("", r#"block="extension""#, "extension"),
            ("", "block=\"#all\"", "extension"),
            (r#"blockDefault="extension""#, "", "extension"),
            ("", r#"block="restriction""#, "restriction"),
            ("", "block=\"#all\"", "restriction"),
            (r#"blockDefault="restriction""#, "", "restriction"),
        ] {
            let label = format!("{process} {schema_attrs} {b_attrs} {method}");
            let ss = compile(schema_attrs, &schema(b_attrs, method, process, true));
            check(
                &label,
                &ss,
                &[("<r><a/></r>", true), ("<r><a/><a/></r>", false)],
            );
        }
        // Not blocked: the global declaration's type may stand in.
        for (b_attrs, method) in [
            (r#"block="restriction""#, "extension"),
            (r#"block="extension""#, "restriction"),
            ("", "extension"),
        ] {
            let label = format!("{process} {b_attrs} {method}");
            let ss = compile("", &schema(b_attrs, method, process, true));
            check(&label, &ss, &[("<r><a/><a/></r>", true)]);
        }
    }
}

/// An `xsi:type` on the wildcard's element overrides the locally declared
/// type only where that type's `block` allows (§3.3.4.2, ·overrides·).
#[test]
fn an_xsi_type_respects_the_locally_declared_types_block() {
    for process in ["lax", "strict"] {
        let xsi = r#"xmlns:xsi="http://www.w3.org/2001/XMLSchema-instance""#;
        let ss = compile(
            "",
            &schema(r#"block="extension""#, "extension", process, false),
        );
        check(
            process,
            &ss,
            &[
                (&format!(r#"<r {xsi}><a/><a xsi:type="B"/></r>"#), true),
                (
                    &format!(r#"<r {xsi}><a/><a xsi:type="D" x="y"/></r>"#),
                    false,
                ),
            ],
        );
        let ss = compile("", &schema("", "extension", process, false));
        check(
            process,
            &ss,
            &[(
                &format!(r#"<r {xsi}><a/><a xsi:type="D" x="y"/></r>"#),
                true,
            )],
        );
    }
}

/// A simple locally declared type has no {prohibited substitutions}: only K,
/// which is empty here.
#[test]
fn a_simple_locally_declared_type_blocks_nothing() {
    let ss = compile(
        "",
        r#"<xs:element name="a" type="xs:int"/>
  <xs:element name="r"><xs:complexType><xs:sequence><xs:element name="a" type="xs:decimal"/>
    <xs:any processContents="lax" minOccurs="0" maxOccurs="unbounded"/></xs:sequence></xs:complexType></xs:element>"#,
    );
    check(
        "simple",
        &ss,
        &[
            ("<r><a>1.5</a><a>2</a></r>", true),
            ("<r><a>1.5</a><a>2.5</a></r>", false),
        ],
    );
}

/// A substitution-group member's name has the member's own declared type as
/// its locally declared type (§3.4.4.1 clause 2, §3.8.6.3 "implicitly
/// contains"): with `m` of `D` (an extension of `B`, whose `block` is
/// `restriction`) in `h`'s group, an `xsi:type` restricting `D` on a wildcard's
/// `m` is compared with `D`, which blocks nothing.
#[test]
fn a_substitution_members_own_type_is_its_locally_declared_type() {
    for process in ["lax", "strict"] {
        let ss = compile(
            "",
            &format!(
                r#"<xs:complexType name="B" block="restriction"><xs:attribute name="y" type="xs:string"/></xs:complexType>
  <xs:complexType name="D"><xs:complexContent><xs:extension base="B"><xs:attribute name="x"/></xs:extension></xs:complexContent></xs:complexType>
  <xs:complexType name="X"><xs:complexContent><xs:restriction base="D"><xs:attribute name="x" use="prohibited"/></xs:restriction></xs:complexContent></xs:complexType>
  <xs:element name="h" type="B"/>
  <xs:element name="m" type="D" substitutionGroup="h"/>
  <xs:element name="r"><xs:complexType><xs:sequence><xs:element ref="h"/>
    <xs:any processContents="{process}" minOccurs="0" maxOccurs="unbounded"/></xs:sequence></xs:complexType></xs:element>"#
            ),
        );
        let xsi = r#"xmlns:xsi="http://www.w3.org/2001/XMLSchema-instance""#;
        check(
            process,
            &ss,
            &[
                (&format!(r#"<r {xsi}><h/><m xsi:type="X"/></r>"#), true),
                (&format!(r#"<r {xsi}><h/><m x="1"/></r>"#), true),
                (&format!(r#"<r {xsi}><h/><m z="1"/></r>"#), false),
            ],
        );
    }
}
