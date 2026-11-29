//! A union's {member type definitions} hold each member type once: the types
//! of its `memberTypes` attribute in order, then its `<xs:simpleType>`
//! children (Datatypes 1.1 §4.1.2: "the sequence of Simple Type Definitions
//! (a) ·resolved· to by the items in the ·actual value· of the memberTypes
//! [attribute], if any, and (b) corresponding to the <simpleType>s among the
//! [children] of <union>, if any, in order").
//!
//! Listed twice, every `memberTypes` entry made a walk over unions nested in
//! unions visit each level twice, and a value that no member accepts cost
//! time exponential in the nesting depth. The verdicts below do not depend
//! on the depth.

use xsd_schema::validation::{
    drive_quick_xml, CollectingValidationSink, SchemaValidator, SchemaValidity, ValidationFlags,
};
use xsd_schema::{SchemaSet, SchemaSetBuilder, XsdVersion};

const XS: &str = r#"xmlns:xs="http://www.w3.org/2001/XMLSchema""#;

fn compile(version: XsdVersion, text: &str) -> SchemaSet {
    SchemaSetBuilder::with_version(version)
        .add_source(text, "file:///union_member_types.xsd")
        .and_then(|b| b.compile())
        .unwrap_or_else(|e| panic!("{version:?}: {e}"))
        .into_schema_set()
}

fn verdict(ss: &SchemaSet, xml: &str) -> char {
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
    match (root, errors.is_empty()) {
        (Some(SchemaValidity::Valid), true) => 'V',
        (Some(SchemaValidity::Invalid), false) => 'I',
        _ => '?',
    }
}

/// The number of member types of the simple type named `name`.
fn member_count(ss: &SchemaSet, name: &str) -> usize {
    ss.arenas
        .simple_types
        .iter()
        .find(|(_, st)| st.name.is_some_and(|n| ss.name_table.resolve(n) == name))
        .map(|(_, st)| st.resolved_member_types.len())
        .unwrap_or_else(|| panic!("no simple type {name}"))
}

#[test]
fn each_member_type_is_listed_once() {
    let text = format!(
        r#"<xs:schema {XS}>
  <xs:simpleType name="ByName"><xs:union memberTypes="xs:QName xs:int"/></xs:simpleType>
  <xs:simpleType name="Inline"><xs:union>
    <xs:simpleType><xs:restriction base="xs:int"/></xs:simpleType>
    <xs:simpleType><xs:restriction base="xs:boolean"/></xs:simpleType>
  </xs:union></xs:simpleType>
  <xs:simpleType name="Both"><xs:union memberTypes="xs:int xs:date">
    <xs:simpleType><xs:restriction base="xs:boolean"/></xs:simpleType>
  </xs:union></xs:simpleType>
  <xs:simpleType name="Nested"><xs:union memberTypes="ByName Both xs:boolean"/></xs:simpleType>
  <xs:simpleType name="Restricted"><xs:restriction base="Both"><xs:enumeration value="1"/></xs:restriction></xs:simpleType>
  <xs:simpleType name="SameTwice"><xs:union memberTypes="xs:int xs:int"/></xs:simpleType>
  <xs:element name="both" type="Both"/>
</xs:schema>"#
    );
    for version in [XsdVersion::V1_0, XsdVersion::V1_1] {
        let ss = compile(version, &text);
        for (name, want) in [
            ("ByName", 2),
            ("Inline", 2),
            ("Both", 3),
            ("Nested", 3),
            // A restriction of a union has its base's member types.
            ("Restricted", 3),
            // What the schema document itself lists twice stays listed twice.
            ("SameTwice", 2),
        ] {
            assert_eq!(member_count(&ss, name), want, "{version:?} {name}");
        }
        // The members keep their order: `memberTypes`, then the children.
        for (doc, want) in [
            ("<both>7</both>", 'V'),
            ("<both>2000-01-01</both>", 'V'),
            ("<both>true</both>", 'V'),
            ("<both>x</both>", 'I'),
        ] {
            assert_eq!(verdict(&ss, doc), want, "{version:?} {doc}");
        }
    }
}

/// A row of the nested-union test: a label, the schema's components, and the
/// documents with their verdicts.
type Row = (&'static str, String, Vec<(&'static str, char)>);

/// `U0` is a union of `first` and `xs:int`; `U1` … `Un` are unions of the one
/// before and `xs:boolean`.
fn nested_unions(n: usize, first: &str) -> String {
    let mut s = format!(
        r#"<xs:simpleType name="U0"><xs:union memberTypes="{first} xs:int"/></xs:simpleType>"#
    );
    for i in 1..=n {
        s.push_str(&format!(
            r#"<xs:simpleType name="U{i}"><xs:union memberTypes="U{} xs:boolean"/></xs:simpleType>"#,
            i - 1
        ));
    }
    s
}

/// Unions nested 22, 70 and 120 deep (120 is inside the default nesting
/// limit): a value of the innermost member, one of an outer member, and
/// values no member accepts; an ID, an IDREF and a QName in the innermost
/// union. With every `memberTypes` entry listed twice, refusing one value at
/// depth 22 took four million attempts, and the deeper rows did not end.
#[test]
fn nested_unions_are_walked_once_per_level() {
    // root / g* / e: an element of an ID type identifies its parent (XSD
    // 1.1), so each `e` has a parent of its own.
    let grouped = |ty: &str, attribute: &str| {
        format!(
            r#"<xs:element name="root"><xs:complexType><xs:sequence><xs:element name="g" maxOccurs="unbounded"><xs:complexType><xs:sequence><xs:element name="e" type="{ty}" minOccurs="0"/></xs:sequence>{attribute}</xs:complexType></xs:element></xs:sequence></xs:complexType></xs:element>"#
        )
    };
    let mut wrong = Vec::new();
    for n in [22usize, 70, 120] {
        let last = format!("U{n}");
        let rows: Vec<Row> = vec![
            (
                "values of a date | int | boolean union",
                format!(
                    r#"{}<xs:element name="doc" type="{last}"/>"#,
                    nested_unions(n, "xs:date")
                ),
                vec![
                    ("<doc>2000-01-01</doc>", 'V'),
                    ("<doc>7</doc>", 'V'),
                    ("<doc>true</doc>", 'V'),
                    ("<doc>zzz</doc>", 'I'),
                    ("<doc/>", 'I'),
                ],
            ),
            (
                "a fixed value of that union",
                format!(
                    r#"{}<xs:element name="doc" type="{last}" fixed="7"/>"#,
                    nested_unions(n, "xs:date")
                ),
                vec![("<doc>7</doc>", 'V'), ("<doc>8</doc>", 'I')],
            ),
            (
                "xs:ID in the innermost union: one ID twice",
                format!("{}{}", nested_unions(n, "xs:ID"), grouped(&last, "")),
                vec![
                    ("<root><g><e>a</e></g><g><e>b</e></g></root>", 'V'),
                    ("<root><g><e>a</e></g><g><e>a</e></g></root>", 'I'),
                ],
            ),
            (
                "xs:IDREF in the innermost union: a defaulted attribute refers to no ID",
                format!(
                    "{}{}",
                    nested_unions(n, "xs:IDREF"),
                    grouped(
                        "xs:ID",
                        &format!(r#"<xs:attribute name="r" type="{last}" default="zz"/>"#)
                    )
                ),
                vec![
                    ("<root><g><e>zz</e></g></root>", 'V'),
                    ("<root><g><e>a</e></g></root>", 'I'),
                ],
            ),
            (
                "xs:QName in the innermost union: a fixed value is compared as a QName",
                format!(
                    r#"{}<xs:element name="doc" type="{last}" fixed="p:x" xmlns:p="urn:u"/>"#,
                    nested_unions(n, "xs:QName")
                ),
                vec![
                    (r#"<doc xmlns:q="urn:u">q:x</doc>"#, 'V'),
                    (r#"<doc xmlns:p="urn:other">p:x</doc>"#, 'I'),
                ],
            ),
        ];
        for (label, body, docs) in rows {
            let text = format!(r#"<xs:schema {XS}>{body}</xs:schema>"#);
            for version in [XsdVersion::V1_0, XsdVersion::V1_1] {
                let ss = compile(version, &text);
                for (doc, want) in &docs {
                    let got = verdict(&ss, doc);
                    if got != *want {
                        wrong.push(format!(
                            "depth {n} {version:?} {label} {doc}: {got}, want {want}"
                        ));
                    }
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
