#![cfg(feature = "xsd11")]
//! A text node whose value is the zero-length string, built by a host with
//! `BufferDocumentBuilder::empty_text`.
//!
//! XQuery 1.0 and XPath 2.0 Data Model (Second Edition) §6.7.1: "Text Nodes
//! must satisfy the following constraint: If the parent of a text node is not
//! empty, the Text Node must not contain the zero-length string as its
//! content." So a text node without a parent may be empty, and it is then an
//! item like any other. The same section, on content: "When a Document or
//! Element Node is constructed, Text Nodes that would be adjacent must be
//! combined into a single Text Node. If the resulting Text Node is empty, it
//! must never be placed among the children of its parent, it is simply
//! discarded." That is what `text` does, and what a copy into content does.
//!
//! A host builds the node under a holder element and hands it out through
//! `BufferDocNavigator::new_orphan`, which hides the holder.

use bumpalo::Bump;
use xsd_schema::document::copy::CopyOptions;
use xsd_schema::document::serialize::{serialize_node, SerializeOptions};
use xsd_schema::document::{
    BufferDocNavigator, BufferDocument, BufferDocumentBuilder, BufferDocumentOptions,
};
use xsd_schema::namespace::context::NamespaceContextSnapshot;
use xsd_schema::namespace::NameTable;
use xsd_schema::navigator::{DomNavigator, DomNodeType};
use xsd_schema::validation::{
    drive_buffer_document, CollectingValidationSink, SchemaValidator, SchemaValidity,
    ValidationFlags,
};
use xsd_schema::xpath::api::XPathExpr;
use xsd_schema::xpath::XPathContext;
use xsd_schema::{SchemaSet, SchemaSetBuilder, XsdVersion};

/// `<holder>` with the content `content` adds.
fn holder<'a>(
    arena: &'a Bump,
    names: &'a NameTable,
    content: impl FnOnce(&mut BufferDocumentBuilder<'a>),
) -> BufferDocument<'a> {
    let mut builder =
        BufferDocumentBuilder::new(arena, names, None, BufferDocumentOptions::fragment())
            .expect("a builder");
    builder
        .start_element("holder", "", "", &[])
        .expect("the holder");
    builder.end_of_attributes();
    content(&mut builder);
    builder.end_element().expect("the holder's end");
    builder.finalize().expect("the document")
}

/// The navigator on the holder element.
fn holder_element<'a>(doc: &'a BufferDocument<'a>) -> BufferDocNavigator<'a> {
    let mut nav = doc.create_navigator();
    assert!(nav.move_to_first_child(), "the document has the holder");
    assert_eq!(nav.node_type(), DomNodeType::Element);
    nav
}

/// The holder's children: kind and value of each.
fn children(doc: &BufferDocument<'_>) -> Vec<(DomNodeType, String)> {
    let mut nav = holder_element(doc);
    let mut out = Vec::new();
    if nav.move_to_first_child() {
        loop {
            out.push((nav.node_type(), nav.value()));
            if !nav.move_to_next_sibling() {
                break;
            }
        }
    }
    out
}

/// The holder's first child as a node without a parent.
fn parentless_first_child<'a>(doc: &'a BufferDocument<'a>) -> BufferDocNavigator<'a> {
    let mut child = holder_element(doc);
    assert!(child.move_to_first_child(), "the holder has a child");
    BufferDocNavigator::new_orphan(doc, child.current_ref())
}

/// The boolean an expression gives with `node` as the context item.
fn holds(expr: &str, names: &NameTable, node: &BufferDocNavigator<'_>) -> bool {
    let mut namespaces = NamespaceContextSnapshot::default();
    namespaces.bindings.push((
        names.add("xs"),
        names.add("http://www.w3.org/2001/XMLSchema"),
    ));
    let ctx = XPathContext::new(names).with_namespaces(namespaces);
    let compiled = XPathExpr::compile(expr, &ctx).unwrap_or_else(|e| panic!("`{expr}`: {e}"));
    compiled
        .evaluator(&ctx)
        .run_with_node(node.clone())
        .unwrap_or_else(|e| panic!("`{expr}`: {e}"))
        .as_bool()
        .unwrap_or_else(|| panic!("`{expr}` gives no boolean"))
}

#[test]
fn the_node_is_a_text_node_with_no_characters() {
    let (arena, names) = (Bump::new(), NameTable::new());
    let doc = holder(&arena, &names, |b| b.empty_text().expect("the node"));

    assert_eq!(children(&doc), [(DomNodeType::Text, String::new())]);
    // The holder's string value is the concatenation of its text nodes.
    assert_eq!(holder_element(&doc).value(), "");
}

#[test]
fn text_still_makes_no_node_of_the_zero_length_string() {
    let (arena, names) = (Bump::new(), NameTable::new());
    let doc = holder(&arena, &names, |b| {
        b.text("");
        b.text("");
    });
    assert_eq!(children(&doc), []);
}

#[test]
fn the_node_is_merged_with_no_text_around_it() {
    let (arena, names) = (Bump::new(), NameTable::new());
    let doc = holder(&arena, &names, |b| {
        b.text("a");
        b.text("b");
        b.empty_text().expect("the node");
        b.empty_text().expect("a second one");
        b.text("c");
        b.comment("d").expect("a comment");
        b.empty_text().expect("a third one");
    });
    assert_eq!(
        children(&doc),
        [
            (DomNodeType::Text, "ab".to_string()),
            (DomNodeType::Text, String::new()),
            (DomNodeType::Text, String::new()),
            (DomNodeType::Text, "c".to_string()),
            (DomNodeType::Comment, "d".to_string()),
            (DomNodeType::Text, String::new()),
        ]
    );
    assert_eq!(holder_element(&doc).value(), "abc");
}

#[test]
fn without_its_holder_the_node_has_no_parent_and_no_siblings() {
    let (arena, names) = (Bump::new(), NameTable::new());
    let doc = holder(&arena, &names, |b| b.empty_text().expect("the node"));
    let node = parentless_first_child(&doc);

    assert_eq!(node.node_type(), DomNodeType::Text);
    assert_eq!(node.value(), "");
    let mut up = node.clone();
    assert!(!up.move_to_parent());
    let mut next = node.clone();
    assert!(!next.move_to_next_sibling());
}

#[test]
fn xpath_sees_one_text_node_whose_value_is_the_zero_length_string() {
    let (arena, names) = (Bump::new(), NameTable::new());
    let doc = holder(&arena, &names, |b| b.empty_text().expect("the node"));

    // Under the holder: a child like any other.
    let element = holder_element(&doc);
    for expr in [
        "count(node()) eq 1",
        "count(text()) eq 1",
        "exists(text())",
        "text() instance of text()",
        "string-length(text()) eq 0",
        "string(.) eq ''",
    ] {
        assert!(holds(expr, &names, &element), "{expr}");
    }

    // On its own: one item without a parent; atomized, the zero-length
    // string as xs:untypedAtomic.
    let node = parentless_first_child(&doc);
    for expr in [
        "count(.) eq 1",
        ". instance of text()",
        "empty(..)",
        "root(.) is .",
        "string(.) eq ''",
        "string-length(.) eq 0",
        "data(.) instance of xs:untypedAtomic",
        "count(data(.)) eq 1",
        "count((., .)) eq 2",
        "count(. | .) eq 1",
        "not(boolean(string(.)))",
    ] {
        assert!(holds(expr, &names, &node), "{expr}");
    }
}

#[test]
fn the_serializer_writes_nothing_for_the_node() {
    let (arena, names) = (Bump::new(), NameTable::new());
    let doc = holder(&arena, &names, |b| b.empty_text().expect("the node"));

    let mut out = Vec::new();
    serialize_node(
        &parentless_first_child(&doc),
        &mut out,
        &SerializeOptions::default(),
    )
    .expect("the node is written");
    assert_eq!(String::from_utf8(out).expect("UTF-8"), "");

    // Its holder has a child, so it is written with a start and an end tag.
    let mut out = Vec::new();
    serialize_node(
        &holder_element(&doc),
        &mut out,
        &SerializeOptions::default(),
    )
    .expect("the holder is written");
    assert_eq!(String::from_utf8(out).expect("UTF-8"), "<holder></holder>");
}

#[test]
fn a_copy_into_content_is_no_node() {
    let (arena, names) = (Bump::new(), NameTable::new());
    let source = holder(&arena, &names, |b| b.empty_text().expect("the node"));
    let node = parentless_first_child(&source);

    // The node alone, and between two texts, which then are one text node.
    let alone = holder(&arena, &names, |b| {
        b.copy_subtree(&node, CopyOptions::default())
            .expect("the copy");
    });
    assert_eq!(children(&alone), []);

    let between = holder(&arena, &names, |b| {
        b.text("a");
        b.copy_subtree(&node, CopyOptions::default())
            .expect("the copy");
        b.text("b");
    });
    assert_eq!(children(&between), [(DomNodeType::Text, "ab".to_string())]);

    // A copy of the holder is a copy of an element whose content holds no
    // such node.
    let whole = holder(&arena, &names, |b| {
        b.copy_subtree(&holder_element(&source), CopyOptions::default())
            .expect("the copy");
    });
    let mut copied = holder_element(&whole);
    assert!(copied.move_to_first_child());
    assert_eq!(copied.node_type(), DomNodeType::Element);
    assert!(!copied.move_to_first_child());
}

fn compile(version: XsdVersion, text: &str) -> SchemaSet {
    SchemaSetBuilder::with_version(version)
        .add_source(text, "file:///zero_length_text_node.xsd")
        .and_then(|b| b.compile())
        .map(|c| c.into_schema_set())
        .unwrap_or_else(|e| panic!("{version:?}: {e}"))
}

/// The validity of `<holder>` with the content `content` adds, validated as a
/// tree, and the error codes.
fn validate(
    schema_set: &SchemaSet,
    content: impl for<'a> FnOnce(&mut BufferDocumentBuilder<'a>),
) -> (Option<SchemaValidity>, Vec<String>) {
    let arena = Bump::new();
    let mut builder = BufferDocumentBuilder::new(
        &arena,
        &schema_set.name_table,
        None,
        BufferDocumentOptions::default(),
    )
    .expect("a builder");
    builder
        .start_element("holder", "", "", &[])
        .expect("the element");
    builder.end_of_attributes();
    content(&mut builder);
    builder.end_element().expect("the element's end");
    let doc = builder.finalize().expect("the document");

    let validator = SchemaValidator::new(schema_set, ValidationFlags::default());
    let (mut errors, mut warnings) = (Vec::new(), Vec::new());
    let validity = {
        let mut runtime = validator.start_run(CollectingValidationSink {
            errors: &mut errors,
            warnings: &mut warnings,
        });
        drive_buffer_document(&doc, &mut runtime, schema_set)
            .expect("the drive completes")
            .root_validity
    };
    let codes = errors.iter().map(|e| e.constraint.to_string()).collect();
    (validity, codes)
}

/// A character information item is a character; a text node without one adds
/// none (Structures 1.1 §3.4.4.2 clause 1.1, empty content: "E has no
/// character or element information item [children]"), so a tree that holds
/// such a node gets the verdict of the tree without it.
#[test]
fn validation_of_a_tree_reads_no_character_from_the_node() {
    const XS: &str = r#"xmlns:xs="http://www.w3.org/2001/XMLSchema""#;
    let schemas = [
        // Empty content.
        (
            format!(
                r#"<xs:schema {XS}><xs:element name="holder"><xs:complexType/></xs:element></xs:schema>"#
            ),
            Some(SchemaValidity::Valid),
        ),
        // Element-only content, with nothing required.
        (
            format!(
                r#"<xs:schema {XS}><xs:element name="holder"><xs:complexType><xs:sequence>
                   <xs:element name="a" minOccurs="0"/></xs:sequence></xs:complexType></xs:element></xs:schema>"#
            ),
            Some(SchemaValidity::Valid),
        ),
        // A simple type the zero-length string is valid for.
        (
            format!(r#"<xs:schema {XS}><xs:element name="holder" type="xs:string"/></xs:schema>"#),
            Some(SchemaValidity::Valid),
        ),
        // And one it is not valid for.
        (
            format!(r#"<xs:schema {XS}><xs:element name="holder" type="xs:int"/></xs:schema>"#),
            Some(SchemaValidity::Invalid),
        ),
    ];
    for version in [XsdVersion::V1_0, XsdVersion::V1_1] {
        for (schema, expected) in &schemas {
            let schema_set = compile(version, schema);
            let without = validate(&schema_set, |_| {});
            let with = validate(&schema_set, |b| b.empty_text().expect("the node"));
            assert_eq!(without.0, *expected, "{version:?}, no node: {schema}");
            assert_eq!(with, without, "{version:?}: {schema}");
        }
    }
}
