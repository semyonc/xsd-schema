//! `enumeration` is not a facet of `xs:boolean` or of a type derived from it.
//!
//! Datatypes §4.1.5, Schema Component Constraint: Applicable Facets: "In all
//! other cases ({variety} is atomic and {primitive type definition} is not
//! absent), then the applicable facets are shown in the table below", whose
//! `boolean` row reads "pattern, whiteSpace, assertions"; §3.3.2.3: "Datatypes
//! derived by restriction from boolean may also specify values for the
//! following ·constraining facets·: pattern assertions". XSD 1.0 has the same
//! rule (its `boolean` takes `pattern` and `whiteSpace`; the 1.0 text is not in
//! the workspace).
//!
//! A list or a union is not atomic: an `enumeration` on a list of
//! `xs:boolean`, or on a union with a boolean member, applies (§4.1.5: "If
//! {variety} is list, then the applicable facets are assertions, length,
//! minLength, maxLength, pattern, enumeration, and whiteSpace. If {variety} is
//! union, then the applicable facets are pattern, enumeration, and
//! assertions.").

use xsd_schema::{SchemaSet, SchemaSetBuilder, XsdVersion};

const VERSIONS: [XsdVersion; 2] = [XsdVersion::V1_0, XsdVersion::V1_1];

fn compile(version: XsdVersion, body: &str) -> Result<SchemaSet, String> {
    let xsd = format!(
        r#"<xs:schema xmlns:xs="http://www.w3.org/2001/XMLSchema">{body}
  <xs:element name="r" type="xs:string"/>
</xs:schema>"#
    );
    SchemaSetBuilder::with_version(version)
        .add_source(&xsd, "file:///boolean_enumeration.xsd")
        .and_then(|b| b.compile())
        .map(|c| c.into_schema_set())
        .map_err(|e| e.to_string())
}

/// (case, schema body): each compiles under neither version.
const REFUSED: &[(&str, &str)] = &[
    (
        "a restriction of xs:boolean",
        r#"<xs:simpleType name="t"><xs:restriction base="xs:boolean">
             <xs:enumeration value="true"/></xs:restriction></xs:simpleType>"#,
    ),
    (
        "both literals of xs:boolean",
        r#"<xs:simpleType name="t"><xs:restriction base="xs:boolean">
             <xs:enumeration value="true"/><xs:enumeration value="false"/>
           </xs:restriction></xs:simpleType>"#,
    ),
    (
        "a restriction of a user type derived from xs:boolean",
        r#"<xs:simpleType name="b"><xs:restriction base="xs:boolean">
             <xs:pattern value="true|false"/></xs:restriction></xs:simpleType>
           <xs:simpleType name="t"><xs:restriction base="b">
             <xs:enumeration value="true"/></xs:restriction></xs:simpleType>"#,
    ),
    (
        "an anonymous type of an element",
        r#"<xs:element name="e"><xs:simpleType><xs:restriction base="xs:boolean">
             <xs:enumeration value="1"/></xs:restriction></xs:simpleType></xs:element>"#,
    ),
    (
        "a simple content restriction of a boolean extension",
        r#"<xs:complexType name="c"><xs:simpleContent><xs:extension base="xs:boolean"/>
           </xs:simpleContent></xs:complexType>
           <xs:complexType name="t"><xs:simpleContent><xs:restriction base="c">
             <xs:enumeration value="true"/></xs:restriction></xs:simpleContent></xs:complexType>"#,
    ),
    (
        "a simple content restriction over a user boolean type",
        r#"<xs:simpleType name="b"><xs:restriction base="xs:boolean">
             <xs:pattern value="true|false"/></xs:restriction></xs:simpleType>
           <xs:complexType name="c"><xs:simpleContent><xs:extension base="b"/>
           </xs:simpleContent></xs:complexType>
           <xs:complexType name="t"><xs:simpleContent><xs:restriction base="c">
             <xs:enumeration value="false"/></xs:restriction></xs:simpleContent></xs:complexType>"#,
    ),
    (
        "the anonymous simple type of a simple content restriction",
        r#"<xs:complexType name="c"><xs:simpleContent><xs:extension base="xs:boolean"/>
           </xs:simpleContent></xs:complexType>
           <xs:complexType name="t"><xs:simpleContent><xs:restriction base="c">
             <xs:simpleType><xs:restriction base="xs:boolean">
               <xs:enumeration value="true"/></xs:restriction></xs:simpleType>
           </xs:restriction></xs:simpleContent></xs:complexType>"#,
    ),
];

/// (case, schema body): each compiles under both versions.
const ACCEPTED: &[(&str, &str)] = &[
    (
        "a pattern on xs:boolean",
        r#"<xs:simpleType name="t"><xs:restriction base="xs:boolean">
             <xs:pattern value="true|false"/></xs:restriction></xs:simpleType>"#,
    ),
    (
        "whiteSpace collapse on xs:boolean",
        r#"<xs:simpleType name="t"><xs:restriction base="xs:boolean">
             <xs:whiteSpace value="collapse"/></xs:restriction></xs:simpleType>"#,
    ),
    (
        "a list of xs:boolean",
        r#"<xs:simpleType name="l"><xs:list itemType="xs:boolean"/></xs:simpleType>
           <xs:simpleType name="t"><xs:restriction base="l">
             <xs:enumeration value="true false"/></xs:restriction></xs:simpleType>"#,
    ),
    (
        "a union with a boolean member",
        r#"<xs:simpleType name="u"><xs:union memberTypes="xs:boolean xs:int"/></xs:simpleType>
           <xs:simpleType name="t"><xs:restriction base="u">
             <xs:enumeration value="true"/><xs:enumeration value="7"/>
           </xs:restriction></xs:simpleType>"#,
    ),
    (
        "a list simple content of xs:boolean",
        r#"<xs:simpleType name="l"><xs:list itemType="xs:boolean"/></xs:simpleType>
           <xs:complexType name="c"><xs:simpleContent><xs:extension base="l"/>
           </xs:simpleContent></xs:complexType>
           <xs:complexType name="t"><xs:simpleContent><xs:restriction base="c">
             <xs:enumeration value="true"/></xs:restriction></xs:simpleContent></xs:complexType>"#,
    ),
    (
        "a union simple content with a boolean member",
        r#"<xs:simpleType name="u"><xs:union memberTypes="xs:boolean xs:int"/></xs:simpleType>
           <xs:complexType name="c"><xs:simpleContent><xs:extension base="u"/>
           </xs:simpleContent></xs:complexType>
           <xs:complexType name="t"><xs:simpleContent><xs:restriction base="c">
             <xs:enumeration value="false"/></xs:restriction></xs:simpleContent></xs:complexType>"#,
    ),
    (
        "a pattern on a boolean simple content",
        r#"<xs:complexType name="c"><xs:simpleContent><xs:extension base="xs:boolean"/>
           </xs:simpleContent></xs:complexType>
           <xs:complexType name="t"><xs:simpleContent><xs:restriction base="c">
             <xs:pattern value="true|false"/></xs:restriction></xs:simpleContent></xs:complexType>"#,
    ),
    (
        "an enumeration on the other primitives",
        r#"<xs:simpleType name="s"><xs:restriction base="xs:string">
             <xs:enumeration value="true"/></xs:restriction></xs:simpleType>
           <xs:simpleType name="d"><xs:restriction base="xs:decimal">
             <xs:enumeration value="1"/></xs:restriction></xs:simpleType>
           <xs:simpleType name="f"><xs:restriction base="xs:float">
             <xs:enumeration value="1"/></xs:restriction></xs:simpleType>
           <xs:simpleType name="h"><xs:restriction base="xs:hexBinary">
             <xs:enumeration value="01"/></xs:restriction></xs:simpleType>
           <xs:simpleType name="q"><xs:restriction base="xs:QName">
             <xs:enumeration value="xs:int"/></xs:restriction></xs:simpleType>
           <xs:simpleType name="g"><xs:restriction base="xs:gDay">
             <xs:enumeration value="---01"/></xs:restriction></xs:simpleType>"#,
    ),
];

#[test]
fn an_enumeration_of_a_boolean_type_is_refused() {
    let mut failures = Vec::new();
    for version in VERSIONS {
        for (case, body) in REFUSED {
            match compile(version, body) {
                Ok(_) => failures.push(format!("{version:?} {case}: compiles")),
                Err(e) if e.contains("cos-applicable-facets") && e.contains("enumeration") => {}
                Err(e) => failures.push(format!("{version:?} {case}: refused otherwise: {e}")),
            }
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

#[test]
fn the_facets_boolean_takes_and_lists_and_unions_still_compile() {
    let mut failures = Vec::new();
    for version in VERSIONS {
        for (case, body) in ACCEPTED {
            if let Err(e) = compile(version, body) {
                failures.push(format!("{version:?} {case}: {e}"));
            }
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

/// The facet table answers per primitive: `enumeration` applies to every
/// primitive but `boolean`; `pattern` to all of them.
#[test]
fn the_facet_table_leaves_enumeration_out_for_boolean_only() {
    use xsd_schema::{facet_applicable, FacetApplicability};
    const PRIMITIVES: &[&str] = &[
        "string",
        "boolean",
        "decimal",
        "float",
        "double",
        "duration",
        "dateTime",
        "time",
        "date",
        "gYearMonth",
        "gYear",
        "gMonthDay",
        "gDay",
        "gMonth",
        "hexBinary",
        "base64Binary",
        "anyURI",
        "QName",
        "NOTATION",
    ];
    for primitive in PRIMITIVES {
        let expected = if *primitive == "boolean" {
            FacetApplicability::NotApplicable
        } else {
            FacetApplicability::Applicable
        };
        assert_eq!(
            facet_applicable(primitive, "enumeration"),
            expected,
            "enumeration on {primitive}"
        );
        assert_eq!(
            facet_applicable(primitive, "pattern"),
            FacetApplicability::Applicable,
            "pattern on {primitive}"
        );
    }
}

/// The tables never answer `Valid` where the validator refuses, for the
/// schemas that still compile.
#[cfg(feature = "plan-build")]
#[test]
fn the_tables_do_not_answer_valid_where_the_validator_refuses() {
    use xsd_schema::plan;
    use xsd_schema::validation::{
        drive_quick_xml, CollectingValidationSink, SchemaValidator, SchemaValidity, ValidationFlags,
    };
    let body = r#"
  <xs:simpleType name="p"><xs:restriction base="xs:boolean">
    <xs:pattern value="true|false"/></xs:restriction></xs:simpleType>
  <xs:simpleType name="l"><xs:list itemType="xs:boolean"/></xs:simpleType>
  <xs:simpleType name="le"><xs:restriction base="l">
    <xs:enumeration value="true false"/></xs:restriction></xs:simpleType>
  <xs:simpleType name="u"><xs:union memberTypes="xs:boolean xs:int"/></xs:simpleType>
  <xs:simpleType name="ue"><xs:restriction base="u">
    <xs:enumeration value="true"/><xs:enumeration value="7"/></xs:restriction></xs:simpleType>
  <xs:complexType name="c"><xs:simpleContent><xs:extension base="xs:boolean"/>
  </xs:simpleContent></xs:complexType>
  <xs:complexType name="cp"><xs:simpleContent><xs:restriction base="c">
    <xs:pattern value="true|false"/></xs:restriction></xs:simpleContent></xs:complexType>
  <xs:element name="w"><xs:complexType><xs:choice>
    <xs:element name="p" type="p"/><xs:element name="le" type="le"/>
    <xs:element name="ue" type="ue"/><xs:element name="cp" type="cp"/>
  </xs:choice></xs:complexType></xs:element>"#;
    for version in VERSIONS {
        let ss = compile(version, body).expect("schema compiles");
        let (data, _) = plan::build(&ss);
        let mut scratch = plan::Scratch::new();
        for element in ["p", "le", "ue", "cp"] {
            for content in [
                "true",
                "1",
                "false",
                " 0 ",
                "true false",
                "1 0",
                "7",
                "yes",
                "",
            ] {
                let xml = format!("<w><{element}>{content}</{element}></w>");
                if plan::check(data.as_ref(), xml.as_bytes(), &mut scratch) != plan::Verdict::Valid
                {
                    continue;
                }
                let v = SchemaValidator::new(&ss, ValidationFlags::default());
                let (mut errors, mut warnings) = (Vec::new(), Vec::new());
                let mut rt = v.start_run(CollectingValidationSink {
                    errors: &mut errors,
                    warnings: &mut warnings,
                });
                let out = drive_quick_xml(xml.as_bytes(), &mut rt, &ss).expect("drive");
                drop(rt);
                assert!(
                    errors.is_empty() && out.root_validity == Some(SchemaValidity::Valid),
                    "{version:?}: tables Valid for {xml}: {errors:?}"
                );
            }
        }
    }
}
