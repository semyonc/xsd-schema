//! An element and an attribute of one name (the same local name, namespace
//! and prefix) are stored with one entry of the document's table of
//! qualified names. Each node keeps its own kind and value: through
//! navigation, serialization, a copy and a typed document.

#![cfg(feature = "xsd11")]

use bumpalo::Bump;
use xsd_schema::document::{
    build_typed_document, serialize, BufferDocument, BufferDocumentBuilder, BufferDocumentOptions,
    CopyOptions,
};
use xsd_schema::namespace::NameTable;
use xsd_schema::navigator::{DomNavigator, DomNodeType, TypedValue};
use xsd_schema::{SchemaSet, SchemaSetBuilder, XsdVersion};

const PLAIN: &str = r#"<a a="01"><a a="02"/></a>"#;
const PREFIXED: &str = r#"<p:a xmlns:p="urn:p" p:a="01"><p:a p:a="02"/></p:a>"#;
const BOTH: &str = r#"<p:a xmlns:p="urn:p" p:a="01" a="03"><a a="02" p:a="04"/></p:a>"#;

const PLAIN_SCHEMA: &str = r#"<xs:schema xmlns:xs="http://www.w3.org/2001/XMLSchema">
  <xs:element name="a" type="T"/>
  <xs:complexType name="T">
    <xs:sequence><xs:element ref="a" minOccurs="0"/></xs:sequence>
    <xs:attribute name="a" type="xs:int"/>
  </xs:complexType>
</xs:schema>"#;

const PREFIXED_SCHEMA: &str = r#"<xs:schema xmlns:xs="http://www.w3.org/2001/XMLSchema"
    xmlns:p="urn:p" targetNamespace="urn:p">
  <xs:element name="a" type="p:T"/>
  <xs:attribute name="a" type="xs:int"/>
  <xs:complexType name="T">
    <xs:sequence><xs:element ref="p:a" minOccurs="0"/></xs:sequence>
    <xs:attribute ref="p:a"/>
  </xs:complexType>
</xs:schema>"#;

/// Every element and attribute of the document, in document order: its kind,
/// its names, its value, and for an attribute whether its name ids are its
/// element's.
fn nodes(doc: &BufferDocument<'_>) -> Vec<String> {
    fn typed<N: DomNavigator>(node: &N) -> String {
        match node.typed_value() {
            TypedValue::Value(value) => format!("typed {}", value.to_string_value()),
            TypedValue::Untyped => "untyped".to_string(),
            TypedValue::Nilled => "nilled".to_string(),
            TypedValue::Absent => "absent".to_string(),
        }
    }
    fn visit<N: DomNavigator>(parent: &N, names: &NameTable, out: &mut Vec<String>) {
        let mut child = parent.clone();
        if !child.move_to_first_child() {
            return;
        }
        loop {
            if child.node_type() == DomNodeType::Element {
                out.push(format!(
                    "element {} = {{{}}}{} prefix '{}', {}",
                    child.name(),
                    child.namespace_uri(),
                    child.local_name(),
                    child.prefix(),
                    typed(&child),
                ));
                let ids = child.name_ids(names).expect("an element's ids");
                let mut attribute = child.clone();
                if attribute.move_to_first_attribute() {
                    loop {
                        let own = attribute.name_ids(names).expect("an attribute's ids");
                        let same = (own.local_name, own.namespace_uri, own.prefix)
                            == (ids.local_name, ids.namespace_uri, ids.prefix);
                        out.push(format!(
                            "  attribute {} = {{{}}}{} prefix '{}' value '{}', {}{}",
                            attribute.name(),
                            attribute.namespace_uri(),
                            attribute.local_name(),
                            attribute.prefix(),
                            attribute.value(),
                            typed(&attribute),
                            if same { ", the element's ids" } else { "" },
                        ));
                        if !attribute.move_to_next_attribute() {
                            break;
                        }
                    }
                }
                visit(&child, names, out);
            }
            if !child.move_to_next_sibling() {
                break;
            }
        }
    }
    let mut out = Vec::new();
    visit(&doc.create_navigator(), doc.names(), &mut out);
    out
}

fn text(doc: &BufferDocument<'_>) -> String {
    serialize::to_string(&doc.create_navigator(), &Default::default()).expect("serialize")
}

fn parsed<'a>(arena: &'a Bump, names: &'a NameTable, xml: &str) -> BufferDocument<'a> {
    BufferDocumentBuilder::new(arena, names, None, BufferDocumentOptions::default())
        .expect("a builder")
        .build_bytes(xml.as_bytes())
        .expect("parse")
}

/// The document element of `doc` copied into a new document over `names`.
fn copied<'a>(
    arena: &'a Bump,
    names: &'a NameTable,
    doc: &BufferDocument<'_>,
) -> BufferDocument<'a> {
    let mut root = doc.create_navigator();
    assert!(root.move_to_first_child());
    let mut builder =
        BufferDocumentBuilder::new(arena, names, None, BufferDocumentOptions::default())
            .expect("a builder");
    builder
        .copy_subtree(&root, CopyOptions::default())
        .expect("copy");
    builder.finalize().expect("finalize")
}

fn schema(text: &str) -> SchemaSet {
    SchemaSetBuilder::with_version(XsdVersion::V1_1)
        .add_source(text, "file:///shared_name_atom.xsd")
        .expect("schema source accepted")
        .compile()
        .expect("schema compiles")
        .into_schema_set()
}

#[test]
fn an_element_and_an_attribute_of_one_name_stay_apart() {
    let cases: [(&str, &[&str]); 3] = [
        (
            PLAIN,
            &[
                "element a = {}a prefix '', untyped",
                "  attribute a = {}a prefix '' value '01', untyped, the element's ids",
                "element a = {}a prefix '', untyped",
                "  attribute a = {}a prefix '' value '02', untyped, the element's ids",
            ],
        ),
        (
            PREFIXED,
            &[
                "element p:a = {urn:p}a prefix 'p', untyped",
                "  attribute p:a = {urn:p}a prefix 'p' value '01', untyped, the element's ids",
                "element p:a = {urn:p}a prefix 'p', untyped",
                "  attribute p:a = {urn:p}a prefix 'p' value '02', untyped, the element's ids",
            ],
        ),
        (
            BOTH,
            &[
                "element p:a = {urn:p}a prefix 'p', untyped",
                "  attribute p:a = {urn:p}a prefix 'p' value '01', untyped, the element's ids",
                "  attribute a = {}a prefix '' value '03', untyped",
                "element a = {}a prefix '', untyped",
                "  attribute a = {}a prefix '' value '02', untyped, the element's ids",
                "  attribute p:a = {urn:p}a prefix 'p' value '04', untyped",
            ],
        ),
    ];
    for (xml, expected) in cases {
        let names = NameTable::new();
        let arena = Bump::new();
        let doc = parsed(&arena, &names, xml);
        assert_eq!(nodes(&doc), expected, "{xml}: navigation");
        assert_eq!(text(&doc), xml, "{xml}: serialization");

        // A copy over the same table, and one over another table.
        let same_arena = Bump::new();
        let same = copied(&same_arena, &names, &doc);
        assert_eq!(nodes(&same), expected, "{xml}: a copy over the same table");
        assert_eq!(text(&same), xml, "{xml}: a copy over the same table");
        let other_names = NameTable::new();
        let other_arena = Bump::new();
        let other = copied(&other_arena, &other_names, &doc);
        assert_eq!(nodes(&other), expected, "{xml}: a copy over another table");
        assert_eq!(text(&other), xml, "{xml}: a copy over another table");
    }
}

#[test]
fn a_typed_document_types_each_node_by_its_own_declaration() {
    let cases: [(&str, &str, &[&str]); 2] = [
        (
            PLAIN,
            PLAIN_SCHEMA,
            &[
                "element a = {}a prefix '', absent",
                "  attribute a = {}a prefix '' value '01', typed 1, the element's ids",
                "element a = {}a prefix '', absent",
                "  attribute a = {}a prefix '' value '02', typed 2, the element's ids",
            ],
        ),
        (
            PREFIXED,
            PREFIXED_SCHEMA,
            &[
                "element p:a = {urn:p}a prefix 'p', absent",
                "  attribute p:a = {urn:p}a prefix 'p' value '01', typed 1, the element's ids",
                "element p:a = {urn:p}a prefix 'p', absent",
                "  attribute p:a = {urn:p}a prefix 'p' value '02', typed 2, the element's ids",
            ],
        ),
    ];
    for (xml, schema_text, expected) in cases {
        let set = schema(schema_text);
        let arena = Bump::new();
        let doc = build_typed_document(
            xml.as_bytes(),
            &arena,
            &set,
            BufferDocumentOptions::default(),
        )
        .expect("typed build");
        assert_eq!(nodes(&doc), expected, "{xml}: typed navigation");
        assert_eq!(text(&doc), xml, "{xml}: typed serialization");

        // An untyped copy over the set's table keeps the names apart too.
        let copy_arena = Bump::new();
        let copy = copied(&copy_arena, doc.names(), &doc);
        assert_eq!(text(&copy), xml, "{xml}: a copy of the typed document");
    }
}
