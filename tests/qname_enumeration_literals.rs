//! The literals of an `xs:enumeration` on a type derived from `xs:QName` are
//! checked where the schema is compiled, under XSD 1.0 and 1.1.
//!
//! Datatypes §4.3.5.5 (enumeration valid restriction): "It is an ·error· if
//! any member of {value} is not in the ·value space· of {base type
//! definition}." A QName literal maps to a value when it is a lexical QName,
//! `(NCName ':')? NCName` after `whiteSpace` collapse (XML white space only,
//! §4.3.6), and, §3.3.18: "The mapping from lexical space to value space for a
//! particular QName ·literal· depends on the namespace bindings in scope where
//! the literal occurs" — its prefix is bound on the `xs:enumeration` element.

use xsd_schema::validation::{
    drive_quick_xml, CollectingValidationSink, SchemaValidator, SchemaValidity, ValidationFlags,
};
use xsd_schema::{SchemaSet, SchemaSetBuilder, XsdVersion};

const VERSIONS: [XsdVersion; 2] = [XsdVersion::V1_0, XsdVersion::V1_1];

fn compile(version: XsdVersion, enumerations: &str) -> Result<SchemaSet, String> {
    let xsd = format!(
        r#"<xs:schema xmlns:xs="http://www.w3.org/2001/XMLSchema" xmlns:t="urn:t"
             targetNamespace="urn:t" elementFormDefault="qualified">
  <xs:simpleType name="Q"><xs:restriction base="xs:QName">{enumerations}</xs:restriction></xs:simpleType>
  <xs:element name="q" type="t:Q"/>
</xs:schema>"#
    );
    SchemaSetBuilder::with_version(version)
        .add_source(&xsd, "file:///qname_enumeration_literals.xsd")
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

fn enumeration(value: &str) -> String {
    format!(r#"<xs:enumeration value="{value}"/>"#)
}

#[test]
fn a_literal_that_is_no_qname_or_has_an_unbound_prefix_is_refused() {
    for version in VERSIONS {
        for literal in [
            "",
            "1abc",
            "a:b:c",
            ":b",
            "b:",
            "&#xA0;",
            "&#xA0;b",
            "t:a&#x3000;",
            "zz:b",
        ] {
            let err = compile(version, &enumeration(literal))
                .err()
                .unwrap_or_else(|| panic!("{version:?}: '{literal}' compiled"));
            assert!(
                err.contains("enumeration-valid-restriction"),
                "{version:?}: '{literal}': {err}"
            );
        }
        // One bad literal among good ones.
        assert!(compile(
            version,
            &format!("{}{}", enumeration("t:a"), enumeration("zz:b"))
        )
        .is_err());
    }
}

#[test]
fn a_qname_literal_is_read_with_its_own_bindings() {
    for version in VERSIONS {
        let ss = compile(
            version,
            &[
                enumeration("t:a"),
                enumeration(" xs:b&#9;"),
                enumeration("c"),
                enumeration("xml:lang"),
                enumeration("&#x1680;"),
                r#"<xs:enumeration xmlns:zz="urn:z" value="zz:d"/>"#.to_string(),
            ]
            .concat(),
        )
        .unwrap_or_else(|e| panic!("{version:?}: {e}"));
        for (body, expected) in [
            (r#"<q xmlns="urn:t" xmlns:u="urn:t">u:a</q>"#, true),
            (
                r#"<t:q xmlns:t="urn:t" xmlns:x="http://www.w3.org/2001/XMLSchema">x:b</t:q>"#,
                true,
            ),
            (r#"<t:q xmlns:t="urn:t">c</t:q>"#, true),
            (r#"<t:q xmlns:t="urn:t">xml:lang</t:q>"#, true),
            (r#"<t:q xmlns:t="urn:t">&#x1680;</t:q>"#, true),
            (r#"<t:q xmlns:t="urn:t" xmlns:y="urn:z">y:d</t:q>"#, true),
            (r#"<t:q xmlns:t="urn:t" xmlns:y="urn:y">y:d</t:q>"#, false),
            (r#"<t:q xmlns:t="urn:t">t:b</t:q>"#, false),
        ] {
            assert_eq!(valid(&ss, body), expected, "{version:?}: {body}");
        }
    }
}

fn compile_body(version: XsdVersion, body: &str) -> Result<SchemaSet, String> {
    let xsd = format!(
        r#"<xs:schema xmlns:xs="http://www.w3.org/2001/XMLSchema" xmlns:t="urn:t"
             targetNamespace="urn:t" elementFormDefault="qualified">{body}</xs:schema>"#
    );
    SchemaSetBuilder::with_version(version)
        .add_source(&xsd, "file:///qname_enumeration_literals_2.xsd")
        .and_then(|b| b.compile())
        .map(|c| c.into_schema_set())
        .map_err(|e| e.to_string())
}

/// The same check for a simple content restriction of QName or NOTATION
/// content, for a restriction of a list of QName, and of a union with a QName
/// member: the literal is read with its own element's bindings in the base's
/// value space.
#[test]
fn qname_literals_of_simple_content_lists_and_unions_are_checked() {
    let cq = r#"<xs:complexType name="CQ"><xs:simpleContent><xs:extension base="xs:QName"/></xs:simpleContent></xs:complexType>"#;
    let ce = r#"<xs:complexType name="CE"><xs:simpleContent><xs:restriction base="t:CQ"><xs:enumeration value="t:a"/></xs:restriction></xs:simpleContent></xs:complexType>"#;
    let ql = r#"<xs:simpleType name="QL"><xs:list itemType="xs:QName"/></xs:simpleType>"#;
    let qu =
        r#"<xs:simpleType name="QU"><xs:union memberTypes="xs:QName xs:int"/></xs:simpleType>"#;
    let qs =
        r#"<xs:simpleType name="QS"><xs:union memberTypes="xs:QName xs:string"/></xs:simpleType>"#;
    let sc = |base: &str, value: &str| {
        format!(
            r#"{cq}{ce}<xs:complexType name="CR"><xs:simpleContent><xs:restriction base="{base}"><xs:enumeration value="{value}"/></xs:restriction></xs:simpleContent></xs:complexType>"#
        )
    };
    let st = |types: &str, base: &str, value: &str| {
        format!(
            r#"{types}<xs:simpleType name="R"><xs:restriction base="{base}"><xs:enumeration value="{value}"/></xs:restriction></xs:simpleType>"#
        )
    };
    for version in VERSIONS {
        for (body, compiles) in [
            (sc("t:CQ", "1abc"), false),
            (sc("t:CQ", "zz:b"), false),
            (sc("t:CQ", "t:b"), true),
            (sc("t:CE", "t:zzz"), false),
            (sc("t:CE", "t:a"), true),
            (st(ql, "t:QL", "t:a zz:b"), false),
            (st(ql, "t:QL", "t:a 1abc"), false),
            (st(ql, "t:QL", "t:a xs:b"), true),
            (st(qu, "t:QU", "zz:b"), false),
            (st(qu, "t:QU", "t:b"), true),
            (st(qu, "t:QU", "12"), true),
            // Taken by the string member: a string, no QName.
            (st(qs, "t:QS", "zz:b"), true),
        ] {
            assert_eq!(
                compile_body(version, &body).is_ok(),
                compiles,
                "{version:?}: {body}"
            );
        }
        // A binding declared on the enumeration element itself.
        let local = format!(
            r#"{ql}<xs:simpleType name="R"><xs:restriction base="t:QL"><xs:enumeration xmlns:zz="urn:z" value="zz:b t:a"/></xs:restriction></xs:simpleType>"#
        );
        assert!(
            compile_body(version, &local).is_ok(),
            "{version:?}: {local}"
        );
    }
}
