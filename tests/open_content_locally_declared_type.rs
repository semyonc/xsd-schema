//! XSD 1.1: an element the {open content} of its parent's type takes is
//! ·attributed· to the open content, which is no particle. When the parent's
//! type declares its name locally, it has no governing element declaration —
//! a global declaration of the same name plays no part — and its ·locally
//! declared type· governs it, or an `xsi:type` that overrides that type. An
//! element without a locally declared type is governed by the global
//! declaration of its name, as before.
//!
//! Structures 1.1 §3.4.4.4: "Other members of S1 are attributed to the {open
//! content} of CT." §3.3.4.6, governing element declaration: "3 A declaration
//! ·resolved· to by E's [local name] and [namespace name], provided that E is
//! ·attributed· either to a strict ·wildcard particle· or to a lax ·wildcard
//! particle·. 4 A declaration ·resolved· to by E's [local name] and [namespace
//! name], provided that none of the following is true: … 4.3 a ·non-absent·
//! ·locally declared type· exists for E"; governing type definition: "6 An
//! ·instance-specified type definition· which ·overrides· the ·locally declared
//! type·. 7 The ·locally declared type·."
#![cfg(feature = "xsd11")]

use xsd_schema::validation::{
    drive_navigator, drive_quick_xml, CollectingValidationSink, SchemaValidator, SchemaValidity,
    ValidationFlags,
};
use xsd_schema::{RoXmlNavigator, SchemaSet, SchemaSetBuilder, XsdVersion};

/// `{TYPES}` holds `B`, `D` and the global `a`; `{DEFAULT}` and `{OWN}` the
/// open content, at the schema or in `r`'s type.
const SCHEMA: &str = r###"<xs:schema xmlns:xs="http://www.w3.org/2001/XMLSchema">
  {DEFAULT}
  {TYPES}
  <xs:element name="g" type="xs:int"/>
  <xs:element name="r"><xs:complexType>{OWN}
    <xs:sequence><xs:element name="a" type="B"/></xs:sequence>
  </xs:complexType></xs:element>
</xs:schema>"###;

/// k1: `B` blocks extension; the global `a` has `D`, an extension of `B`.
const K1: &str = r#"<xs:complexType name="B" block="extension"><xs:attribute name="y" type="xs:string"/></xs:complexType>
  <xs:complexType name="D"><xs:complexContent><xs:extension base="B"><xs:attribute name="x"/></xs:extension></xs:complexContent></xs:complexType>
  <xs:element name="a" type="D"/>"#;
/// k2: no block; `D` adds a required `x`.
const K2: &str = r#"<xs:complexType name="B"><xs:attribute name="y" type="xs:string"/></xs:complexType>
  <xs:complexType name="D"><xs:complexContent><xs:extension base="B"><xs:attribute name="x" use="required"/></xs:extension></xs:complexContent></xs:complexType>
  <xs:element name="a" type="D"/>"#;
/// k3: the global `a` is `xs:string`.
const K3: &str = r#"<xs:complexType name="B"><xs:attribute name="y" type="xs:string"/></xs:complexType>
  <xs:element name="a" type="xs:string"/>"#;

const XSI: &str = r#"xmlns:xsi="http://www.w3.org/2001/XMLSchema-instance""#;

fn compile(types: &str, mode: &str, pc: &str, default: bool) -> SchemaSet {
    let any = format!(r#"<xs:any processContents="{pc}"/>"#);
    let (d, own) = if default {
        (
            format!(r#"<xs:defaultOpenContent mode="{mode}">{any}</xs:defaultOpenContent>"#),
            String::new(),
        )
    } else {
        (
            String::new(),
            format!(r#"<xs:openContent mode="{mode}">{any}</xs:openContent>"#),
        )
    };
    let xsd = SCHEMA
        .replace("{DEFAULT}", &d)
        .replace("{TYPES}", types)
        .replace("{OWN}", &own);
    SchemaSetBuilder::with_version(XsdVersion::V1_1)
        .add_source(&xsd, "file:///open_content_locally_declared_type.xsd")
        .and_then(|b| b.compile())
        .unwrap_or_else(|e| panic!("schema compiles: {e:?}\n{xsd}"))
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

/// (types, document, valid?) — each document's second `a` (and `g`, `zz`)
/// is one the open content takes.
fn cases() -> Vec<(&'static str, String, bool)> {
    let c = |types, body: &str, ok| (types, format!("<r {XSI}><a/>{body}</r>"), ok);
    vec![
        // k1: B governs the second `a`, not the global's D.
        c(K1, "<a/>", true),
        c(K1, r#"<a y="s"/>"#, true),
        c(K1, r#"<a x="1"/>"#, false),
        // An xsi:type that does not override B (B blocks extension).
        c(K1, r#"<a xsi:type="D" x="1"/>"#, false),
        // k2: B governs: no `x` required, and none allowed.
        c(K2, "<a/>", true),
        c(K2, r#"<a x="1"/>"#, false),
        // An xsi:type that overrides B governs instead.
        c(K2, r#"<a xsi:type="D" x="1"/>"#, true),
        c(K2, r#"<a xsi:type="D"/>"#, false),
        // k3: B governs, not the global's xs:string.
        c(K3, "<a/>", true),
        c(K3, "<a>text</a>", false),
        // No locally declared type: the global declaration governs (clause 4).
        c(K1, "<g>1</g>", true),
        c(K1, "<g>x</g>", false),
    ]
}

#[test]
fn an_open_content_child_with_a_locally_declared_type_has_no_governing_declaration() {
    for types_kind in ["own", "default"] {
        for mode in ["interleave", "suffix"] {
            for pc in ["lax", "strict"] {
                for (types, xml, expected) in cases() {
                    let ss = compile(types, mode, pc, types_kind == "default");
                    for navigator in [false, true] {
                        assert_eq!(
                            valid(&ss, &xml, navigator),
                            expected,
                            "{types_kind} {mode} {pc} navigator={navigator}: {xml}\n{types}"
                        );
                    }
                }
            }
        }
    }
}

/// An undeclared name stays as the wildcard says: invalid under `strict`
/// (cvc-wildcard), and under `lax` not assessed by a declaration, which
/// leaves the parent valid.
#[test]
fn an_undeclared_open_content_child_is_as_before() {
    for mode in ["interleave", "suffix"] {
        for pc in ["lax", "strict"] {
            let ss = compile(K1, mode, pc, false);
            let xml = format!("<r {XSI}><a/><zz/></r>");
            for navigator in [false, true] {
                assert_eq!(
                    valid(&ss, &xml, navigator),
                    pc == "lax",
                    "{mode} {pc}: {xml}"
                );
            }
        }
    }
}

/// The generated tables never answer `Valid` where the validator refuses.
#[cfg(feature = "plan-build")]
#[test]
fn the_tables_do_not_answer_valid_where_the_validator_refuses() {
    use xsd_schema::plan;
    for default in [false, true] {
        for (types, xml, expected) in cases() {
            let ss = compile(types, "interleave", "lax", default);
            let (data, _) = plan::build(&ss);
            let mut scratch = plan::Scratch::new();
            if plan::check(data.as_ref(), xml.as_bytes(), &mut scratch) == plan::Verdict::Valid {
                assert!(expected, "tables Valid for {xml}");
            }
        }
    }
}
