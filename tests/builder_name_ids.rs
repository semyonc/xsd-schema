//! The push API of `BufferDocumentBuilder` by name: an element or attribute
//! name given as strings (`start_element`, `attribute`), or as ids of the
//! builder's name table (`start_element_interned`, `attribute_interned`). The
//! two build the same document, and an id entry refuses ids of another table
//! without changing the builder.

#![cfg(feature = "xsd11")]

use bumpalo::Bump;
use xsd_schema::document::serialize;
use xsd_schema::document::{
    BufferDocument, BufferDocumentBuilder, BufferDocumentError, BufferDocumentOptions,
};
use xsd_schema::namespace::NameTable;
use xsd_schema::navigator::DomNavigator;
use xsd_schema::SchemaSet;

/// The document every test builds, as text.
const TEXT: &str = concat!(
    r#"<r xmlns="urn:d" xmlns:p="urn:p">"#,
    r#"<p:a p:k="1" xml:id="first" plain="x">"#,
    r#"<b xmlns="">t</b>"#,
    r#"<b xmlns:q="urn:q" q:z="2"/>"#,
    r#"</p:a>"#,
    r#"<c xml:id="second">u<!--n--></c>"#,
    r#"</r>"#,
);

/// One call of the push API, the names as strings.
#[derive(Clone, Copy)]
enum Ev {
    /// local name, namespace URI, prefix, declarations
    Start(
        &'static str,
        &'static str,
        &'static str,
        &'static [(&'static str, &'static str)],
    ),
    /// local name, namespace URI, prefix, value
    Attr(&'static str, &'static str, &'static str, &'static str),
    EndAttrs,
    Text(&'static str),
    Comment(&'static str),
    End,
}

const XML: &str = "http://www.w3.org/XML/1998/namespace";

/// `TEXT` as calls of the push API.
const EVENTS: &[Ev] = &[
    Ev::Start("r", "urn:d", "", &[("", "urn:d"), ("p", "urn:p")]),
    Ev::EndAttrs,
    Ev::Start("a", "urn:p", "p", &[]),
    Ev::Attr("k", "urn:p", "p", "1"),
    Ev::Attr("id", XML, "xml", "first"),
    Ev::Attr("plain", "", "", "x"),
    Ev::EndAttrs,
    Ev::Start("b", "", "", &[("", "")]),
    Ev::EndAttrs,
    Ev::Text("t"),
    Ev::End,
    Ev::Start("b", "urn:d", "", &[("q", "urn:q")]),
    Ev::Attr("z", "urn:q", "q", "2"),
    Ev::EndAttrs,
    Ev::End,
    Ev::End,
    Ev::Start("c", "urn:d", "", &[]),
    Ev::Attr("id", XML, "xml", "second"),
    Ev::EndAttrs,
    Ev::Text("u"),
    Ev::Comment("n"),
    Ev::End,
    Ev::End,
];

fn builder<'a>(
    arena: &'a Bump,
    names: &'a NameTable,
    set: Option<&'a SchemaSet>,
) -> BufferDocumentBuilder<'a> {
    BufferDocumentBuilder::new(arena, names, set, BufferDocumentOptions::default())
        .expect("a builder")
}

/// One call of the push API with the names as strings.
fn by_text(builder: &mut BufferDocumentBuilder<'_>, ev: Ev) {
    match ev {
        Ev::Start(local, ns, prefix, decls) => {
            builder
                .start_element(local, ns, prefix, decls)
                .expect("start");
        }
        Ev::Attr(local, ns, prefix, value) => {
            builder
                .attribute(local, ns, prefix, value)
                .expect("attribute");
        }
        Ev::EndAttrs => builder.end_of_attributes(),
        Ev::Text(text) => builder.text(text),
        Ev::Comment(text) => builder.comment(text).expect("comment"),
        Ev::End => builder.end_element().expect("end"),
    }
}

/// The document as text, and the elements its `xml:id`s name.
fn shown(doc: &BufferDocument<'_>) -> (String, Option<u32>, Option<u32>) {
    let text =
        serialize::to_string(&doc.create_navigator(), &Default::default()).expect("serialize");
    (
        text,
        doc.get_element_by_id("first"),
        doc.get_element_by_id("second"),
    )
}

fn parsed(names: &NameTable, set: Option<&SchemaSet>) -> (String, Option<u32>, Option<u32>) {
    let arena = Bump::new();
    let doc = builder(&arena, names, set)
        .build_bytes(TEXT.as_bytes())
        .expect("parse");
    shown(&doc)
}

#[test]
fn the_text_entries_build_what_a_parse_builds() {
    let names = NameTable::new();
    let arena = Bump::new();
    let mut b = builder(&arena, &names, None);
    for &ev in EVENTS {
        by_text(&mut b, ev);
    }
    let doc = b.finalize().expect("finalize");
    let built = shown(&doc);
    assert_eq!(built, parsed(&names, None));
    assert!(built.1.is_some() && built.2.is_some());
    assert_eq!(
        built.0,
        concat!(
            r#"<r xmlns="urn:d" xmlns:p="urn:p">"#,
            r#"<p:a p:k="1" xml:id="first" plain="x">"#,
            r#"<b xmlns="">t</b>"#,
            r#"<b xmlns:q="urn:q" q:z="2"/>"#,
            r#"</p:a>"#,
            r#"<c xml:id="second">u<!--n--></c>"#,
            r#"</r>"#,
        )
    );
}

/// An attribute after content is refused with its qualified name, and the
/// builder goes on as if the call had not been made.
#[test]
fn an_attribute_after_content_is_refused_and_changes_nothing() {
    let names = NameTable::new();
    let arena = Bump::new();
    let mut b = builder(&arena, &names, None);
    for &ev in EVENTS {
        by_text(&mut b, ev);
        if let Ev::Text("t") = ev {
            let refused = b.attribute("k", "urn:p", "p", "late");
            assert!(
                matches!(&refused, Err(BufferDocumentError::AttributeAfterContent { name }) if name == "p:k"),
                "{refused:?}"
            );
            let refused = b.attribute("late", "", "", "late");
            assert!(
                matches!(&refused, Err(BufferDocumentError::AttributeAfterContent { name }) if name == "late"),
                "{refused:?}"
            );
        }
    }
    let doc = b.finalize().expect("finalize");
    assert_eq!(shown(&doc), parsed(&names, None));
}

/// A builder given a schema set interns into the set's table, not into the
/// `names` it was given, and the document keeps the set's table.
#[test]
fn a_builder_given_a_schema_set_keeps_the_sets_table() {
    let names = NameTable::new();
    let set = SchemaSet::new();
    let arena = Bump::new();
    let mut b = builder(&arena, &names, Some(&set));
    for &ev in EVENTS {
        by_text(&mut b, ev);
    }
    let doc = b.finalize().expect("finalize");
    assert!(std::ptr::eq(doc.names(), &set.name_table));
    assert!(!std::ptr::eq(doc.names(), &names));
    assert_eq!(shown(&doc), parsed(&names, Some(&set)));
}

// ── The id entries ──────────────────────────────────────────────────────

use xsd_schema::document::BufferDocNavigator;
use xsd_schema::namespace::{well_known, QNameIds};
use xsd_schema::navigator::{DomNodeType, NamespaceAxisScope};
use xsd_schema::NameId;

/// One call of the push API with the names as ids of the builder's table.
fn by_ids(builder: &mut BufferDocumentBuilder<'_>, ev: Ev) {
    let names = builder.names();
    match ev {
        Ev::Start(local, ns, prefix, decls) => {
            let decls: Vec<(NameId, NameId)> = decls
                .iter()
                .map(|&(prefix, uri)| (names.add(prefix), names.add(uri)))
                .collect();
            builder
                .start_element_interned(QNameIds::intern(names, local, ns, prefix), &decls)
                .expect("start");
        }
        Ev::Attr(local, ns, prefix, value) => {
            builder
                .attribute_interned(QNameIds::intern(names, local, ns, prefix), value)
                .expect("attribute");
        }
        other => by_text(builder, other),
    }
}

#[test]
fn the_id_entries_build_what_the_text_entries_build() {
    let names = NameTable::new();
    let set = SchemaSet::new();
    for set in [None, Some(&set)] {
        let arena = Bump::new();
        let mut b = builder(&arena, &names, set);
        for &ev in EVENTS {
            by_ids(&mut b, ev);
        }
        let doc = b.finalize().expect("finalize");
        assert_eq!(shown(&doc), parsed(&names, set));
    }
}

/// `names` is the table the builder interns into and the document keeps.
#[test]
fn names_is_the_table_the_document_keeps() {
    let names = NameTable::new();
    let set = SchemaSet::new();
    for (set, table) in [(None, &names), (Some(&set), &set.name_table)] {
        let arena = Bump::new();
        let b = builder(&arena, &names, set);
        assert!(std::ptr::eq(b.names(), table));
        let doc = b.finalize().expect("finalize");
        assert!(std::ptr::eq(doc.names(), table));
    }
}

/// The tree below `nav` copied into `b`, the names through the navigator's
/// ids and the declarations by their strings.
fn copy(nav: &BufferDocNavigator<'_>, b: &mut BufferDocumentBuilder<'_>) {
    let names = b.names();
    match nav.node_type() {
        DomNodeType::Element => {
            let mut decls = Vec::new();
            let mut ns = nav.clone();
            if ns.move_to_first_namespace(NamespaceAxisScope::Local) {
                loop {
                    decls.push((names.add(ns.local_name()), names.add(&ns.value())));
                    if !ns.move_to_next_namespace(NamespaceAxisScope::Local) {
                        break;
                    }
                }
            }
            decls.reverse();
            b.start_element_interned(nav.name_ids(names).expect("an element's ids"), &decls)
                .expect("start");
            let mut attr = nav.clone();
            if attr.move_to_first_attribute() {
                loop {
                    b.attribute_interned(
                        attr.name_ids(names).expect("an attribute's ids"),
                        &attr.value(),
                    )
                    .expect("attribute");
                    if !attr.move_to_next_attribute() {
                        break;
                    }
                }
            }
            b.end_of_attributes();
            let mut child = nav.clone();
            if child.move_to_first_child() {
                loop {
                    copy(&child, b);
                    if !child.move_to_next_sibling() {
                        break;
                    }
                }
            }
            b.end_element().expect("end");
        }
        DomNodeType::Text => b.text(&nav.value()),
        DomNodeType::Comment => b.comment(&nav.value()).expect("comment"),
        _ => {}
    }
}

/// A document copied through `name_ids` and the id entries, into a builder
/// over the table the source was built over, is the source.
#[test]
fn a_copy_by_the_navigators_ids_is_the_document() {
    let names = NameTable::new();
    let source_arena = Bump::new();
    let source = builder(&source_arena, &names, None)
        .build_bytes(TEXT.as_bytes())
        .expect("parse");
    let arena = Bump::new();
    let mut b = builder(&arena, &names, None);
    let mut nav = source.create_navigator();
    assert!(nav.move_to_first_child());
    copy(&nav, &mut b);
    let doc = b.finalize().expect("finalize");
    assert_eq!(shown(&doc), shown(&source));
}

fn foreign(result: Result<u32, BufferDocumentError>) -> bool {
    matches!(result, Err(BufferDocumentError::ForeignNameIds))
}

/// Ids of another table, or ids the table does not hold, are refused before
/// anything is written: the builder goes on as if the call had not been made.
#[test]
fn ids_of_another_table_are_refused_and_change_nothing() {
    let names = NameTable::new();
    let other = NameTable::new();
    let arena = Bump::new();
    let mut b = builder(&arena, &names, None);
    let missing = NameId(u32::MAX);
    for &ev in EVENTS {
        if let Ev::Start(local, ns, prefix, _) | Ev::Attr(local, ns, prefix, _) = ev {
            let own = QNameIds::intern(&names, local, ns, prefix);
            let theirs = QNameIds::intern(&other, local, ns, prefix);
            for refused in [
                theirs,
                QNameIds {
                    local_name: missing,
                    ..own
                },
                QNameIds {
                    namespace_uri: missing,
                    ..own
                },
                QNameIds {
                    prefix: missing,
                    ..own
                },
            ] {
                assert!(foreign(b.start_element_interned(refused, &[])));
                assert!(foreign(b.attribute_interned(refused, "refused")));
            }
            for decls in [
                &[(well_known::EMPTY, missing)][..],
                &[(missing, well_known::EMPTY)][..],
                &[(names.add("v"), names.add("urn:v")), (missing, missing)][..],
            ] {
                assert!(foreign(b.start_element_interned(own, decls)));
            }
        }
        by_ids(&mut b, ev);
        if let Ev::Text("t") = ev {
            // The table is checked before the content.
            let theirs = QNameIds::intern(&other, "k", "urn:p", "p");
            assert!(foreign(b.attribute_interned(theirs, "late")));
            let own = QNameIds::intern(&names, "k", "urn:p", "p");
            let refused = b.attribute_interned(own, "late");
            assert!(
                matches!(&refused, Err(BufferDocumentError::AttributeAfterContent { name }) if name == "p:k"),
                "{refused:?}"
            );
        }
    }
    let doc = b.finalize().expect("finalize");
    assert_eq!(shown(&doc), parsed(&names, None));
    assert_eq!(
        BufferDocumentError::ForeignNameIds.to_string(),
        "the name ids are not ids of the builder's name table"
    );
}

/// A builder given a schema set takes ids of the set's table only: ids
/// interned into the `names` it was given are refused.
#[test]
fn a_builder_given_a_schema_set_refuses_ids_of_the_names_it_was_given() {
    let names = NameTable::new();
    let set = SchemaSet::new();
    let arena = Bump::new();
    let mut b = builder(&arena, &names, Some(&set));
    let given = QNameIds::intern(&names, "r", "", "");
    assert!(foreign(b.start_element_interned(given, &[])));
    assert!(foreign(b.attribute_interned(given, "1")));
    let set_ids = QNameIds::intern(b.names(), "r", "", "");
    b.start_element_interned(set_ids, &[]).expect("start");
    b.end_of_attributes();
    b.end_element().expect("end");
    let doc = b.finalize().expect("finalize");
    assert_eq!(
        serialize::to_string(&doc.create_navigator(), &Default::default()).expect("serialize"),
        "<r/>"
    );
}
