//! An extension of a base whose content is an empty `<xs:all/>`, by a
//! reference to a named all group (W3C `mgZ003`, `mgO007`), in every build.
//!
//! XSD 1.0 §3.4.2: the effective content of `<complexType name="B"><xs:all/>
//! </complexType>` is empty ("2.1.2 There is an <all> or <sequence> among
//! the [children] with no [children] of its own excluding <annotation>"), so
//! the {content type} of B is empty, and an extension of it takes its own
//! content: "3.2.2 If the type definition ·resolved· to by the ·actual
//! value· of the base [attribute] has a {content type} of empty, then a pair
//! as per clause 3.1.2 above" — the referenced all group is then the
//! {particle} of the content type, with each of its elements as required as
//! the group declares it (All Group Limited, §3.8.6, clause 1.2). XSD 1.1
//! §3.4.2.3.3 (clauses 2.1.2 and 4.2.1) gives the same content type.
//!
//! The verdicts below do not depend on the cargo features: the content
//! model of this shape is the same with and without `xsd11`, under both
//! `SchemaSet` versions. Without the feature an XSD 1.0 `SchemaSet` once
//! made the elements of the all group optional and accepted `<doc/>`.

use std::fs;
use std::path::Path;

use xsd_schema::validation::{
    drive_navigator, drive_quick_xml, CollectingValidationSink, SchemaValidator, SchemaValidity,
    ValidationFlags,
};
use xsd_schema::{RoXmlNavigator, SchemaSet, SchemaSetBuilder, XsdVersion};

const XS: &str = r#"xmlns:xs="http://www.w3.org/2001/XMLSchema""#;

/// The schema of W3C `mgZ003` (`mgO007` is the same schema with an XML
/// declaration).
const MGZ003: &str = r#"<xsd:schema xmlns:xsd="http://www.w3.org/2001/XMLSchema">
	<xsd:group name="group">
		<xsd:all>
			<xsd:element name="e1"/>
		</xsd:all>
	</xsd:group>
	<xsd:element name="doc" type="foo"/>
	<xsd:complexType name="foo">
		<xsd:complexContent>
			<xsd:extension base="bar">
				<xsd:group ref="group"/>
			</xsd:extension>
		</xsd:complexContent>
	</xsd:complexType>
	<xsd:complexType name="bar">
		<xsd:all minOccurs="1" maxOccurs="1"/>
	</xsd:complexType>
</xsd:schema>"#;

const ALL_E1: &str = r#"<xs:all><xs:element name="e1"/></xs:all>"#;
const GROUP_REF: &str = r#"<xs:group ref="g"/>"#;

/// The documents of `mgZ003`'s shape: `e1` once, and nothing else.
const E1_ONCE: &[(&str, bool)] = &[
    ("<doc/>", false),
    ("<doc><e1/></doc>", true),
    ("<doc><e1/><e1/></doc>", false),
    ("<doc><x/></doc>", false),
];

/// A schema with the all group `g`, the base `B` and `T`, an extension of
/// `B` by `ext`; `doc` has type `T`. `extra` is added at the end.
fn schema(group: &str, base: &str, ext: &str, extra: &str) -> String {
    format!(
        r#"<xs:schema {XS}>
  <xs:group name="g">{group}</xs:group>
  <xs:complexType name="B">{base}</xs:complexType>
  <xs:complexType name="T"><xs:complexContent><xs:extension base="B">{ext}</xs:extension></xs:complexContent></xs:complexType>
  <xs:element name="doc" type="T"/>
  {extra}
</xs:schema>"#
    )
}

/// How a case's schema is given.
enum Source {
    /// One schema document.
    Text(String),
    /// Schema documents written to a directory (the first is loaded).
    Files(&'static str, Vec<(&'static str, String)>),
}

struct Case {
    label: &'static str,
    source: Source,
    /// The schema is valid (under both versions).
    valid: bool,
    /// Documents and whether each is valid (under both versions).
    instances: &'static [(&'static str, bool)],
}

fn cases() -> Vec<Case> {
    let all_e1_e2opt =
        r#"<xs:all><xs:element name="e1"/><xs:element name="e2" minOccurs="0"/></xs:all>"#;
    // The original schema of the xs:redefine cases.
    let original = schema(all_e1_e2opt, "<xs:all/>", GROUP_REF, "");
    let redefine = |children: &str| {
        format!(
            r#"<xs:schema {XS}><xs:redefine schemaLocation="original.xsd">{children}</xs:redefine></xs:schema>"#
        )
    };
    vec![
        Case {
            label: "mgZ003",
            source: Source::Text(MGZ003.to_string()),
            valid: true,
            instances: E1_ONCE,
        },
        Case {
            label: "mgO007",
            source: Source::Text(format!("<?xml version=\"1.0\"?>\n{MGZ003}")),
            valid: true,
            instances: E1_ONCE,
        },
        Case {
            label: "a base <xs:all minOccurs=\"0\"/>",
            source: Source::Text(schema(ALL_E1, r#"<xs:all minOccurs="0"/>"#, GROUP_REF, "")),
            valid: true,
            instances: E1_ONCE,
        },
        Case {
            label: "a base <xs:all/> with an attribute",
            source: Source::Text(schema(
                ALL_E1,
                r#"<xs:all/><xs:attribute name="a"/>"#,
                GROUP_REF,
                "",
            )),
            valid: true,
            instances: &[
                ("<doc/>", false),
                ("<doc a=\"1\"/>", false),
                ("<doc a=\"1\"><e1/></doc>", true),
                ("<doc><e1/></doc>", true),
                ("<doc><e1/><e1/></doc>", false),
            ],
        },
        Case {
            label: "an optional group reference",
            source: Source::Text(schema(
                ALL_E1,
                "<xs:all/>",
                r#"<xs:group ref="g" minOccurs="0"/>"#,
                "",
            )),
            valid: true,
            instances: &[
                ("<doc/>", true),
                ("<doc><e1/></doc>", true),
                ("<doc><e1/><e1/></doc>", false),
                ("<doc><x/></doc>", false),
            ],
        },
        Case {
            label: "a group reference with maxOccurs=\"2\"",
            source: Source::Text(schema(
                ALL_E1,
                "<xs:all/>",
                r#"<xs:group ref="g" maxOccurs="2"/>"#,
                "",
            )),
            valid: false,
            instances: &[],
        },
        Case {
            label: "two required elements",
            source: Source::Text(schema(
                r#"<xs:all><xs:element name="e1"/><xs:element name="e2"/></xs:all>"#,
                "<xs:all/>",
                GROUP_REF,
                "",
            )),
            valid: true,
            instances: &[
                ("<doc><e1/><e2/></doc>", true),
                ("<doc><e2/><e1/></doc>", true),
                ("<doc/>", false),
                ("<doc><e1/></doc>", false),
                ("<doc><e2/></doc>", false),
                ("<doc><e1/><e1/></doc>", false),
                ("<doc><e1/><e2/><e1/></doc>", false),
            ],
        },
        Case {
            label: "a required and an optional element",
            source: Source::Text(schema(all_e1_e2opt, "<xs:all/>", GROUP_REF, "")),
            valid: true,
            instances: &[
                ("<doc><e1/></doc>", true),
                ("<doc><e1/><e2/></doc>", true),
                ("<doc><e2/><e1/></doc>", true),
                ("<doc/>", false),
                ("<doc><e2/></doc>", false),
                ("<doc><e2/><e2/><e1/></doc>", false),
            ],
        },
        Case {
            label: "an element with maxOccurs=\"0\" in the group",
            source: Source::Text(schema(
                r#"<xs:all><xs:element name="e1"/><xs:element name="e2" minOccurs="0" maxOccurs="0"/></xs:all>"#,
                "<xs:all/>",
                GROUP_REF,
                "",
            )),
            valid: true,
            instances: &[
                ("<doc><e1/></doc>", true),
                ("<doc/>", false),
                ("<doc><e1/><e2/></doc>", false),
            ],
        },
        Case {
            label: "a member of a substitution group in the group",
            source: Source::Text(schema(
                r#"<xs:all><xs:element ref="h"/></xs:all>"#,
                "<xs:all/>",
                GROUP_REF,
                r#"<xs:element name="h"/><xs:element name="e1" substitutionGroup="h"/>"#,
            )),
            valid: true,
            instances: &[
                ("<doc><h/></doc>", true),
                ("<doc><e1/></doc>", true),
                ("<doc/>", false),
                ("<doc><h/><e1/></doc>", false),
            ],
        },
        Case {
            label: "a target namespace",
            source: Source::Text(
                schema(ALL_E1, "<xs:all/>", GROUP_REF, "").replace(
                    &format!("<xs:schema {XS}>"),
                    &format!(
                        r#"<xs:schema {XS} xmlns="urn:t" targetNamespace="urn:t" elementFormDefault="qualified">"#
                    ),
                ),
            ),
            valid: true,
            instances: &[
                (r#"<doc xmlns="urn:t"/>"#, false),
                (r#"<doc xmlns="urn:t"><e1/></doc>"#, true),
                (r#"<doc xmlns="urn:t"><e1/><e1/></doc>"#, false),
            ],
        },
        Case {
            label: "an anonymous extension",
            source: Source::Text(format!(
                r#"<xs:schema {XS}>
  <xs:group name="g">{ALL_E1}</xs:group>
  <xs:complexType name="B"><xs:all/></xs:complexType>
  <xs:element name="doc"><xs:complexType><xs:complexContent>
    <xs:extension base="B">{GROUP_REF}</xs:extension>
  </xs:complexContent></xs:complexType></xs:element>
</xs:schema>"#
            )),
            valid: true,
            instances: E1_ONCE,
        },
        // Nested extensions: of the empty base, and of the extension.
        Case {
            label: "a reference to an all group over an extension of an empty all",
            source: Source::Text(
                schema(
                    ALL_E1,
                    "<xs:all/>",
                    GROUP_REF,
                    r#"<xs:complexType name="B1"><xs:complexContent><xs:extension base="B"/></xs:complexContent></xs:complexType>"#,
                )
                .replace(r#"<xs:extension base="B"><xs:group"#, r#"<xs:extension base="B1"><xs:group"#),
            ),
            valid: true,
            instances: E1_ONCE,
        },
        Case {
            label: "an extension of the extension by an attribute",
            source: Source::Text(
                schema(
                    ALL_E1,
                    "<xs:all/>",
                    GROUP_REF,
                    r#"<xs:complexType name="T2"><xs:complexContent><xs:extension base="T"><xs:attribute name="a"/></xs:extension></xs:complexContent></xs:complexType>"#,
                )
                .replace(r#"<xs:element name="doc" type="T"/>"#, r#"<xs:element name="doc" type="T2"/>"#),
            ),
            valid: true,
            instances: E1_ONCE,
        },
        Case {
            label: "a restriction of the extension",
            source: Source::Text(
                schema(
                    ALL_E1,
                    "<xs:all/>",
                    GROUP_REF,
                    r#"<xs:complexType name="R"><xs:complexContent><xs:restriction base="T"><xs:group ref="g"/></xs:restriction></xs:complexContent></xs:complexType>"#,
                )
                .replace(r#"<xs:element name="doc" type="T"/>"#, r#"<xs:element name="doc" type="R"/>"#),
            ),
            valid: true,
            instances: E1_ONCE,
        },
        // The same through xs:redefine: of the group (the redefining group
        // restricts the original), of the base and of the extension.
        Case {
            label: "a redefined all group",
            source: Source::Files(
                "redefine-group",
                vec![
                    (
                        "main.xsd",
                        redefine(&format!(r#"<xs:group name="g">{ALL_E1}</xs:group>"#)),
                    ),
                    ("original.xsd", original.clone()),
                ],
            ),
            valid: true,
            instances: &[
                ("<doc><e1/></doc>", true),
                ("<doc/>", false),
                ("<doc><e1/><e2/></doc>", false),
                ("<doc><e1/><e1/></doc>", false),
            ],
        },
        Case {
            label: "a redefined base",
            source: Source::Files(
                "redefine-base",
                vec![
                    (
                        "main.xsd",
                        redefine(
                            r#"<xs:complexType name="B"><xs:complexContent><xs:extension base="B"><xs:attribute name="a"/></xs:extension></xs:complexContent></xs:complexType>"#,
                        ),
                    ),
                    ("original.xsd", original.clone()),
                ],
            ),
            valid: true,
            instances: &[
                ("<doc><e1/></doc>", true),
                ("<doc><e2/><e1/></doc>", true),
                ("<doc/>", false),
                ("<doc><e2/></doc>", false),
                ("<doc><e1/><e1/></doc>", false),
            ],
        },
        Case {
            label: "a redefined extension",
            source: Source::Files(
                "redefine-extension",
                vec![
                    (
                        "main.xsd",
                        redefine(
                            r#"<xs:complexType name="T"><xs:complexContent><xs:extension base="T"><xs:attribute name="a"/></xs:extension></xs:complexContent></xs:complexType>"#,
                        ),
                    ),
                    ("original.xsd", original),
                ],
            ),
            valid: true,
            instances: &[
                ("<doc><e1/></doc>", true),
                ("<doc><e2/><e1/></doc>", true),
                ("<doc/>", false),
                ("<doc><e2/></doc>", false),
                ("<doc><e1/><e1/></doc>", false),
            ],
        },
    ]
}

fn compile(version: XsdVersion, source: &Source) -> Result<SchemaSet, String> {
    let builder = SchemaSetBuilder::with_version(version);
    let builder = match source {
        Source::Text(text) => {
            builder.add_source(text, "file:///xsd10_empty_all_base_extension.xsd")
        }
        Source::Files(name, files) => {
            let dir = Path::new(env!("CARGO_TARGET_TMPDIR"))
                .join("xsd10_empty_all_base_extension")
                .join(format!("{name}-{version:?}"));
            let _ = fs::remove_dir_all(&dir);
            fs::create_dir_all(&dir).unwrap();
            for (file, text) in files {
                fs::write(dir.join(file), text).unwrap();
            }
            builder.add("", &dir.join(files[0].0).to_string_lossy())
        }
    };
    builder
        .map_err(|e| e.to_string())?
        .compile()
        .map(|c| c.into_schema_set())
        .map_err(|e| e.to_string())
}

/// The root validity and the number of errors, on the streaming driver
/// (with and without PSVI typed values) and the navigator driver.
fn verdicts(ss: &SchemaSet, xml: &str) -> Vec<(&'static str, Option<SchemaValidity>, usize)> {
    let mut out = Vec::new();
    for psvi in [true, false] {
        let mut flags = ValidationFlags::default();
        if !psvi {
            flags &= !ValidationFlags::BUILD_PSVI_TYPED_VALUES;
        }
        let v = SchemaValidator::new(ss, flags);
        let (mut errors, mut warnings) = (Vec::new(), Vec::new());
        let mut rt = v.start_run(CollectingValidationSink {
            errors: &mut errors,
            warnings: &mut warnings,
        });
        let root = drive_quick_xml(xml.as_bytes(), &mut rt, ss)
            .expect("drive")
            .root_validity;
        drop(rt);
        out.push((
            if psvi { "stream" } else { "stream/no-psvi" },
            root,
            errors.len(),
        ));
    }
    let v = SchemaValidator::new(ss, ValidationFlags::default());
    let doc = roxmltree::Document::parse(xml).expect("well-formed");
    let nav = RoXmlNavigator::new(&doc);
    let (mut errors, mut warnings) = (Vec::new(), Vec::new());
    let mut rt = v.start_run(CollectingValidationSink {
        errors: &mut errors,
        warnings: &mut warnings,
    });
    let root = drive_navigator(&nav, &mut rt, ss)
        .expect("drive")
        .root_validity;
    drop(rt);
    out.push(("navigator", root, errors.len()));
    out
}

/// A plan built from the schema set answers `Valid` only for a document the
/// dynamic validator accepts.
#[cfg(feature = "plan-build")]
fn plan_check(ss: &SchemaSet, case: &Case, version: XsdVersion, wrong: &mut Vec<String>) {
    use xsd_schema::plan;
    let (data, _) = plan::build(ss);
    let mut scratch = plan::Scratch::new();
    for &(xml, valid) in case.instances {
        let verdict = plan::check(data.as_ref(), xml.as_bytes(), &mut scratch);
        if verdict == plan::Verdict::Valid && !valid {
            wrong.push(format!("{version:?} {} {xml} (plan): Valid", case.label));
        }
    }
}

#[test]
fn an_extension_of_an_empty_all_by_an_all_group_reference_keeps_the_group() {
    let mut wrong = Vec::new();
    for version in [XsdVersion::V1_0, XsdVersion::V1_1] {
        for case in cases() {
            let ss = match (compile(version, &case.source), case.valid) {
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
                let want = if valid {
                    SchemaValidity::Valid
                } else {
                    SchemaValidity::Invalid
                };
                for (driver, root, errors) in verdicts(&ss, xml) {
                    if root != Some(want) || (errors == 0) != valid {
                        wrong.push(format!(
                            "{version:?} {} {xml} ({driver}): {root:?}, {errors} errors",
                            case.label
                        ));
                    }
                }
            }
            #[cfg(feature = "plan-build")]
            plan_check(&ss, &case, version, &mut wrong);
        }
    }
    assert!(
        wrong.is_empty(),
        "{} wrong:\n{}",
        wrong.len(),
        wrong.join("\n")
    );
}
