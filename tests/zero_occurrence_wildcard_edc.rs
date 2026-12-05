//! An element matched by a wildcard is checked against the locally declared
//! type of its name (XSD 1.1 cvc-complex-type clause 5), which comes from an
//! element declaration "·contained· by CTD's content model" (Structures
//! §3.4.4.1). A particle with minOccurs = maxOccurs = 0 "maps to no component
//! at all" (§3.3.2, §3.7.2, §3.8.2) and is contained nowhere: a zero-occurrence
//! `e1` of another type than the global `e1` does not make a wildcard-matched
//! `e1` invalid, whatever its position, and a live `e1` beside it keeps its own
//! type. XSD 1.0 has no such clause. Every build, both versions.

use xsd_schema::validation::{
    drive_quick_xml, CollectingValidationSink, SchemaValidator, SchemaValidity, ValidationFlags,
};
use xsd_schema::{SchemaSet, SchemaSetBuilder, XsdVersion};

const XS: &str = r#"xmlns:xs="http://www.w3.org/2001/XMLSchema""#;
const Z: &str = r#"minOccurs="0" maxOccurs="0""#;

/// The global `e1`, then `body`; `doc` has type `T`.
fn schema(body: &str) -> String {
    format!(
        r#"<xs:schema {XS}>
  <xs:element name="e1" type="xs:string"/>
  {body}
  <xs:element name="doc" type="T"/>
</xs:schema>"#
    )
}

struct Case {
    label: &'static str,
    text: String,
    /// The schema is valid under XSD 1.0 and under XSD 1.1.
    valid: (bool, bool),
    instances: &'static [(&'static str, bool)],
}

const TWO_E1: &[(&str, bool)] = &[
    ("<doc><e1>x</e1><e1>y</e1></doc>", true),
    ("<doc><e1>x</e1><e2/></doc>", true),
    ("<doc><e1>x</e1></doc>", false),
];

fn cases() -> Vec<Case> {
    let mut out = vec![
        Case {
            label: "a zero-occurrence e1:int beside a lax wildcard",
            text: schema(&format!(
                r#"<xs:complexType name="T"><xs:sequence><xs:element name="e1" type="xs:int" {Z}/><xs:any processContents="lax"/></xs:sequence></xs:complexType>"#
            )),
            valid: (true, true),
            instances: &[
                ("<doc><e1>x</e1></doc>", true),
                ("<doc><e1>1</e1></doc>", true),
                ("<doc/>", false),
            ],
        },
        Case {
            label: "a zero-occurrence e1:int before a live e1:string and a lax wildcard",
            text: schema(&format!(
                r#"<xs:complexType name="T"><xs:sequence><xs:element name="e1" type="xs:int" {Z}/><xs:element name="e1" type="xs:string"/><xs:any processContents="lax"/></xs:sequence></xs:complexType>"#
            )),
            valid: (true, true),
            instances: TWO_E1,
        },
        Case {
            label: "a zero-occurrence e1:int after a live e1:string, before a lax wildcard",
            text: schema(&format!(
                r#"<xs:complexType name="T"><xs:sequence><xs:element name="e1" type="xs:string"/><xs:element name="e1" type="xs:int" {Z}/><xs:any processContents="lax"/></xs:sequence></xs:complexType>"#
            )),
            valid: (true, true),
            instances: TWO_E1,
        },
        Case {
            label: "the same with a strict wildcard",
            text: schema(&format!(
                r#"<xs:complexType name="T"><xs:sequence><xs:element name="e1" type="xs:int" {Z}/><xs:element name="e1" type="xs:string"/><xs:any processContents="strict"/></xs:sequence></xs:complexType>"#
            )),
            valid: (true, true),
            instances: &[
                ("<doc><e1>x</e1><e1>y</e1></doc>", true),
                ("<doc><e1>x</e1></doc>", false),
            ],
        },
        Case {
            label: "an all group (XSD 1.1: a wildcard in xs:all)",
            text: schema(&format!(
                r#"<xs:complexType name="T"><xs:all><xs:element name="e1" type="xs:int" {Z}/><xs:element name="e1" type="xs:string"/><xs:any processContents="lax"/></xs:all></xs:complexType>"#
            )),
            valid: (false, true),
            instances: TWO_E1,
        },
        Case {
            label: "the zero-occurrence e1:int in the base, the wildcard in the extension",
            text: schema(&format!(
                r#"<xs:complexType name="B"><xs:sequence><xs:element name="e1" type="xs:int" {Z}/></xs:sequence></xs:complexType>
  <xs:complexType name="T"><xs:complexContent><xs:extension base="B"><xs:sequence><xs:any processContents="lax"/></xs:sequence></xs:extension></xs:complexContent></xs:complexType>"#
            )),
            valid: (true, true),
            instances: &[("<doc><e1>x</e1></doc>", true), ("<doc/>", false)],
        },
        Case {
            label: "a live e1:string in the base, the zero-occurrence e1:int and the wildcard in the extension",
            text: schema(&format!(
                r#"<xs:complexType name="B"><xs:sequence><xs:element name="e1" type="xs:string"/></xs:sequence></xs:complexType>
  <xs:complexType name="T"><xs:complexContent><xs:extension base="B"><xs:sequence><xs:element name="e1" type="xs:int" {Z}/><xs:any processContents="lax"/></xs:sequence></xs:extension></xs:complexContent></xs:complexType>"#
            )),
            valid: (true, true),
            instances: TWO_E1,
        },
        Case {
            label: "e1:int in a group referenced with minOccurs = maxOccurs = 0",
            text: schema(&format!(
                r#"<xs:group name="gq"><xs:sequence><xs:element name="e1" type="xs:int"/></xs:sequence></xs:group>
  <xs:complexType name="T"><xs:sequence><xs:group ref="gq" {Z}/><xs:any processContents="lax"/></xs:sequence></xs:complexType>"#
            )),
            valid: (true, true),
            instances: &[("<doc><e1>x</e1></doc>", true), ("<doc/>", false)],
        },
    ];
    // Type tables (`xs:alternative`) are a construct of the `xsd11` feature.
    if cfg!(feature = "xsd11") {
        let alt = r#"<xs:alternative test="@a" type="xs:int"/>"#;
        out.push(Case {
            label: "a zero-occurrence e1:int with a type table beside a lax wildcard",
            text: schema(&format!(
                r#"<xs:complexType name="T"><xs:sequence><xs:element name="e1" type="xs:int" {Z}>{alt}</xs:element><xs:any processContents="lax"/></xs:sequence></xs:complexType>"#
            )),
            valid: (false, true),
            instances: &[
                ("<doc><e1>x</e1></doc>", true),
                ("<doc><e1>1</e1></doc>", true),
                ("<doc/>", false),
            ],
        });
        out.push(Case {
            label: "e1:int with a type table in a group referenced with minOccurs = maxOccurs = 0",
            text: schema(&format!(
                r#"<xs:group name="gq"><xs:sequence><xs:element name="e1" type="xs:int">{alt}</xs:element></xs:sequence></xs:group>
  <xs:complexType name="T"><xs:sequence><xs:group ref="gq" {Z}/><xs:any processContents="lax"/></xs:sequence></xs:complexType>"#
            )),
            valid: (false, true),
            instances: &[("<doc><e1>x</e1></doc>", true), ("<doc/>", false)],
        });
    }
    out
}

fn compile(version: XsdVersion, text: &str) -> Result<SchemaSet, String> {
    SchemaSetBuilder::with_version(version)
        .add_source(text, "file:///zero_occurrence_wildcard_edc.xsd")
        .map_err(|e| e.to_string())?
        .compile()
        .map(|c| c.into_schema_set())
        .map_err(|e| e.to_string())
}

/// The root validity and the number of errors (streaming driver).
fn verdict(ss: &SchemaSet, xml: &str) -> (Option<SchemaValidity>, usize) {
    let v = SchemaValidator::new(ss, ValidationFlags::default());
    let (mut errors, mut warnings) = (Vec::new(), Vec::new());
    let mut rt = v.start_run(CollectingValidationSink {
        errors: &mut errors,
        warnings: &mut warnings,
    });
    let root = drive_quick_xml(xml.as_bytes(), &mut rt, ss)
        .expect("drive")
        .root_validity;
    drop(rt);
    (root, errors.len())
}

#[test]
fn a_zero_occurrence_declaration_is_no_locally_declared_type() {
    let mut wrong = Vec::new();
    for version in [XsdVersion::V1_0, XsdVersion::V1_1] {
        for case in cases() {
            let want = if version == XsdVersion::V1_0 {
                case.valid.0
            } else {
                case.valid.1
            };
            let ss = match (compile(version, &case.text), want) {
                (Ok(ss), true) => ss,
                (Err(_), false) => continue,
                (Ok(_), false) => {
                    wrong.push(format!("{version:?} {}: compiles", case.label));
                    continue;
                }
                (Err(e), true) => {
                    wrong.push(format!("{version:?} {}: refused: {e}", case.label));
                    continue;
                }
            };
            for &(xml, valid) in case.instances {
                let (root, errors) = verdict(&ss, xml);
                let want = if valid {
                    SchemaValidity::Valid
                } else {
                    SchemaValidity::Invalid
                };
                if root != Some(want) || (errors == 0) != valid {
                    wrong.push(format!(
                        "{version:?} {} {xml}: {root:?}, {errors} errors",
                        case.label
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
