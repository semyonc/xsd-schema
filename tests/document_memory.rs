//! What a `BufferDocument` keeps on the heap after its arena is gone: nothing.
//!
//! A `bumpalo::Bump` runs no destructors, so a document a host moves into its
//! arena (`arena.alloc(doc)`, which is what a `compose::Composer` does with
//! every document it loads or builds) gives back only what is in the arena.
//! Every table of a finished document therefore has to be there.
#![cfg(feature = "xsd11")]

use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;

use bumpalo::Bump;
use xsd_schema::document::{
    build_typed_document, build_typed_document_with, BufferDocument, BufferDocumentBuilder,
    BufferDocumentOptions, CopyOptions, SilentValidationSink, TypedBuildOptions,
};
use xsd_schema::namespace::NameTable;
use xsd_schema::navigator::{DomNavigator, NamespaceAxisScope};
use xsd_schema::validation::{SchemaValidator, ValidationEventHandler, ValidationFlags};
use xsd_schema::xml::XmlDeclaration;
use xsd_schema::{SchemaSet, SchemaSetBuilder, XsdVersion};

thread_local! {
    /// The bytes this thread has allocated and not freed.
    static LIVE: Cell<isize> = const { Cell::new(0) };
}

struct Counting;

fn count(bytes: isize) {
    let _ = LIVE.try_with(|live| live.set(live.get() + bytes));
}

// SAFETY: every call is passed on to `System` unchanged.
unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        count(layout.size() as isize);
        System.alloc(layout)
    }
    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        count(-(layout.size() as isize));
        System.dealloc(ptr, layout)
    }
    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, size: usize) -> *mut u8 {
        count(size as isize - layout.size() as isize);
        System.realloc(ptr, layout, size)
    }
}

#[global_allocator]
static ALLOCATOR: Counting = Counting;

/// Runs `job` a few times to fill what is meant to last (the name table,
/// lazily built statics), then checks that further runs keep nothing.
fn assert_keeps_nothing(what: &str, mut job: impl FnMut()) {
    for _ in 0..3 {
        job();
    }
    let before = LIVE.get();
    for _ in 0..5 {
        job();
    }
    assert_eq!(LIVE.get() - before, 0, "bytes kept by five rounds: {what}");
}

/// [`assert_keeps_nothing`] for a document parsed from `xml` and moved into
/// the arena; `check` reads it there.
fn assert_parsed_keeps_nothing(
    what: &str,
    xml: &str,
    options: BufferDocumentOptions,
    check: impl for<'a> Fn(&'a BufferDocument<'a>),
) {
    let names = NameTable::new();
    assert_keeps_nothing(what, || {
        let arena = Bump::new();
        let doc = BufferDocument::from_reader(xml.as_bytes(), &arena, &names, options, None)
            .expect("well-formed");
        check(arena.alloc(doc));
    });
}

fn string_value(doc: &BufferDocument<'_>) -> String {
    doc.create_navigator().value()
}

const SCHEMA: &str = r#"<xs:schema xmlns:xs="http://www.w3.org/2001/XMLSchema">
  <xs:element name="list"><xs:complexType><xs:sequence>
    <xs:element name="item" maxOccurs="unbounded"><xs:complexType><xs:simpleContent>
      <xs:extension base="xs:int">
        <xs:attribute name="id" type="xs:ID"/>
        <xs:attribute name="refs" type="xs:IDREFS"/>
      </xs:extension></xs:simpleContent></xs:complexType></xs:element>
  </xs:sequence></xs:complexType></xs:element>
</xs:schema>"#;

const TYPED: &str =
    r#"<list><item id="a">1</item><item id="b" refs="a b">2</item><item refs="a">3</item></list>"#;

fn schema_set() -> SchemaSet {
    SchemaSetBuilder::with_version(XsdVersion::V1_1)
        .add_source(SCHEMA, "file:///document_memory.xsd")
        .expect("schema source accepted")
        .compile()
        .expect("schema compiles")
        .into_schema_set()
}

/// The destructor of a finished document has nothing to do: what a host that
/// leaks or arena-allocates one relies on.
#[test]
fn a_finished_document_needs_no_drop() {
    assert!(!std::mem::needs_drop::<BufferDocument<'static>>());
}

#[test]
fn a_small_document() {
    assert_parsed_keeps_nothing(
        "a small document",
        "<a n='1'><b>text</b><!--c--><?p d?></a>",
        BufferDocumentOptions::default(),
        |doc| assert_eq!(string_value(doc), "text"),
    );
}

#[test]
fn a_document_of_many_pages_and_names() {
    let mut xml = String::from("<r>");
    for i in 0..2_000 {
        xml.push_str(&format!("<e{0} a{0}='{i}'>t{i}</e{0}>", i % 300));
    }
    xml.push_str("</r>");
    assert_parsed_keeps_nothing(
        "many pages",
        &xml,
        BufferDocumentOptions::default(),
        |doc| assert!(string_value(doc).ends_with("t1998t1999")),
    );
}

#[test]
fn a_long_text_and_a_long_attribute_value() {
    let long = "0123456789".repeat(5_000);
    assert_parsed_keeps_nothing(
        "long strings",
        &format!("<a v='{long}'>{long}</a>"),
        BufferDocumentOptions::default(),
        |doc| assert_eq!(string_value(doc), long),
    );
}

#[test]
fn namespace_declarations() {
    let mut xml = String::from("<r xmlns='urn:0' xmlns:p='urn:p'>");
    for i in 0..200 {
        xml.push_str(&format!("<e xmlns='urn:{i}' xmlns:q{i}='urn:q'><p:f/></e>"));
    }
    xml.push_str("</r>");
    assert_parsed_keeps_nothing(
        "namespaces",
        &xml,
        BufferDocumentOptions::default(),
        |doc| {
            let mut nav = doc.create_navigator();
            assert!(nav.move_to_first_child() && nav.move_to_first_child());
            assert!(nav.move_to_first_namespace(NamespaceAxisScope::Local));
        },
    );
}

#[test]
fn source_spans() {
    // The root element's span is recorded last, on the first of many pages.
    let xml = format!("<a>{}</a>", "<b/>".repeat(1_000));
    let end = xml.len();
    assert_parsed_keeps_nothing("source spans", &xml, BufferDocumentOptions::full(), |doc| {
        let span = |node| doc.source_span(node).map(|span| (span.start, span.end));
        assert_eq!(span(doc.root() + 1), Some((0, end)));
        assert_eq!(span(doc.root() + 2), Some((3, 7)));
        assert_eq!(span(doc.root() + 1_001), Some((end - 8, end - 4)));
        assert_eq!(span(doc.root()), None);
    });
}

#[test]
fn ids() {
    assert_parsed_keeps_nothing(
        "xml:id",
        "<a xml:id='x'><b xml:id='y'/><b xml:id='z'/></a>",
        BufferDocumentOptions::default(),
        |doc| {
            for id in ["x", "y", "z"] {
                assert!(doc.get_element_by_id(id).is_some());
            }
        },
    );
}

#[test]
fn an_xml_declaration() {
    assert_parsed_keeps_nothing(
        "an XML declaration",
        "<?xml version='1.0' encoding='UTF-8' standalone='yes'?><a/>",
        BufferDocumentOptions::default(),
        |doc| {
            let declaration = doc.xml_declaration().expect("kept");
            assert_eq!(declaration.version, "1.0");
            assert_eq!(declaration.encoding.as_deref(), Some("UTF-8"));
            assert_eq!(declaration.standalone, Some(true));
        },
    );
}

/// A document whose XML declaration no other call returns: its encoding label
/// is 64 KB, as a peer that wants to fill the name table would make it.
fn with_a_new_declaration(rest: &str) -> String {
    thread_local!(static NEXT: Cell<u32> = const { Cell::new(0) });
    let number = NEXT.replace(NEXT.get() + 1);
    let label = "x".repeat(1 << 16);
    format!("<?xml version='1.0' encoding='{label}{number:06}'?>{rest}")
}

/// The declaration of a document is the peer's text, which no parse limit
/// covers: building a document leaves none of it in the name table, whether it
/// is accepted, not well-formed or refused for its declaration.
#[test]
fn different_xml_declarations_do_not_grow_the_name_table() {
    struct Refuse;
    impl ValidationEventHandler for Refuse {
        type Error = &'static str;
        fn on_xml_declaration(&mut self, _: &XmlDeclaration) -> Result<(), Self::Error> {
            Err("refused")
        }
    }

    let names = NameTable::new();
    // The names the documents and the builder itself use.
    BufferDocument::from_reader_default("<a/>".as_bytes(), &Bump::new(), &names).unwrap();
    let before = names.heap_bytes();
    assert_keeps_nothing("accepted documents", || {
        let arena = Bump::new();
        let xml = with_a_new_declaration("<a/>");
        arena.alloc(
            BufferDocument::from_reader_default(xml.as_bytes(), &arena, &names)
                .expect("well-formed"),
        );
    });
    assert_keeps_nothing("documents that are not well-formed", || {
        let arena = Bump::new();
        for rest in ["", "<a>"] {
            let xml = with_a_new_declaration(rest);
            BufferDocument::from_reader_default(xml.as_bytes(), &arena, &names)
                .map(|_| ())
                .expect_err("not well-formed");
        }
    });
    assert_eq!(names.heap_bytes(), before);

    let set = schema_set();
    let validator = SchemaValidator::new(&set, ValidationFlags::default());
    let before = set.name_table.heap_bytes();
    assert_keeps_nothing("documents the handler refuses", || {
        let arena = Bump::new();
        let mut runtime = validator.start_run(SilentValidationSink);
        build_typed_document_with(
            with_a_new_declaration(TYPED).as_bytes(),
            &arena,
            &set,
            &mut runtime,
            &mut Refuse,
            TypedBuildOptions::default(),
        )
        .map(|_| ())
        .expect_err("refused");
    });
    assert_eq!(set.name_table.heap_bytes(), before);
}

/// Asking for a declaration keeps one copy of it in the name table, which
/// counts it.
#[test]
fn an_xml_declaration_that_is_read_is_kept_once() {
    let names = NameTable::new();
    let arena = Bump::new();
    let xml = with_a_new_declaration("<a/>");
    let parse = || BufferDocument::from_reader_default(xml.as_bytes(), &arena, &names).unwrap();
    let docs = [parse(), parse()];
    let before = names.heap_bytes();
    let first = docs[0].xml_declaration().expect("kept");
    let after = names.heap_bytes();
    assert!((1 << 16..1 << 17).contains(&(after - before)));
    assert_eq!(
        first.encoding.as_ref().map(String::len),
        Some((1 << 16) + 6)
    );
    for doc in &docs {
        assert!(std::ptr::eq(first, doc.xml_declaration().unwrap()));
    }
    assert_eq!(names.heap_bytes(), after);
}

#[test]
fn a_typed_document() {
    let set = schema_set();
    assert_keeps_nothing("a typed document", || {
        let arena = Bump::new();
        let doc = build_typed_document(
            TYPED.as_bytes(),
            &arena,
            &set,
            BufferDocumentOptions::full(),
        )
        .expect("builds");
        let doc: &BufferDocument<'_> = arena.alloc(doc);
        assert!(doc.has_type_annotations());
        let nav = doc.create_navigator();
        assert_eq!(nav.find_nodes_by_idref("a").unwrap().len(), 2);
        assert!(doc.get_element_by_id("b").is_some());
    });
}

#[test]
fn a_fragment_with_several_claims_on_one_id() {
    let names = NameTable::new();
    assert_keeps_nothing("a fragment", || {
        let arena = Bump::new();
        let mut builder =
            BufferDocumentBuilder::new(&arena, &names, None, BufferDocumentOptions::fragment())
                .unwrap();
        for _ in 0..3 {
            builder.start_element("e", "", "", &[]).unwrap();
            builder.attribute("ref", "", "", "k m").unwrap();
            builder.end_of_attributes();
            builder.end_element().unwrap();
        }
        for elem in [1, 4, 7] {
            builder.register_xml_id("k", elem).unwrap();
            builder.register_idrefs(elem + 1);
        }
        let doc: &BufferDocument<'_> = arena.alloc(builder.finalize().unwrap());
        assert_eq!(doc.get_element_by_id_in_tree(4, "k"), Some(4));
        assert_eq!(doc.get_element_by_id("k"), Some(1));
    });
}

/// A build that does not finish drops its builder, which frees the tables of
/// the part already built.
#[test]
fn a_build_that_fails() {
    let names = NameTable::new();
    let long = "x".repeat(1_000);
    assert_keeps_nothing("an error", || {
        let arena = Bump::new();
        let xml = format!("<?xml version='1.0'?><a xml:id='i' xmlns:p='u'>{long}<b></a>");
        BufferDocument::from_reader_default(xml.as_bytes(), &arena, &names)
            .map(|_| ())
            .expect_err("not well-formed");
    });
}

#[test]
fn a_copied_document() {
    let names = NameTable::new();
    assert_keeps_nothing("a copy", || {
        let arena = Bump::new();
        let xml = "<a xmlns:p='u' xml:id='i'><p:b>text</p:b></a>";
        let source = BufferDocument::from_reader_default(xml.as_bytes(), &arena, &names).unwrap();
        let source: &BufferDocument<'_> = arena.alloc(source);
        let mut builder =
            BufferDocumentBuilder::new(&arena, &names, None, BufferDocumentOptions::default())
                .unwrap();
        builder
            .copy_subtree(&source.create_navigator(), CopyOptions::default())
            .unwrap();
        let copy: &BufferDocument<'_> = arena.alloc(builder.finalize().unwrap());
        assert_eq!(string_value(copy), "text");
    });
}

#[cfg(feature = "compose")]
mod compose {
    use super::*;
    use xsd_schema::compose::{Composer, Content, Form, Name};

    /// One composer per request: what it loads and builds goes with its arena.
    #[test]
    fn a_composer_loads_and_builds() {
        let names = NameTable::new();
        let long = "y".repeat(500);
        let xml = format!(
            "<?xml version='1.0' encoding='UTF-8'?><in xmlns:p='u'><i xml:id='k'>one</i><i>{long}</i></in>"
        );
        assert_keeps_nothing("a composer", || {
            let arena = Bump::new();
            let c = Composer::new(&arena, &names);
            let source = c.load_str(&xml).unwrap();
            for _ in 0..10 {
                let text = c
                    .eval("string((//i)[1])", &[], Some(source.root()), Vec::new())
                    .unwrap()
                    .string()
                    .unwrap();
                let mut out = Form::new(Name::local("out"));
                out.push(Content::Text(text));
                let built = c.build(out).unwrap();
                assert_eq!(string_value(built.inner()), "one");
            }
        });
    }

    /// A `Doc` may outlive its composer; only the arena frees it.
    #[test]
    fn a_document_outlives_its_composer() {
        let set = schema_set();
        assert_keeps_nothing("a document after its composer", || {
            let arena = Bump::new();
            let names = NameTable::new();
            let doc = {
                let c = Composer::new(&arena, &names).with_schema_set(&set);
                c.load_str(TYPED).unwrap()
            };
            assert_eq!(string_value(doc.inner()), "123");
        });
    }
}
