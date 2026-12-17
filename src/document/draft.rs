//! A document under construction.

use std::collections::HashMap;

use bumpalo::Bump;

use crate::namespace::NameTable;
use crate::schema::SchemaSet;
use crate::xml::{reader::XmlDeclRef, XmlDeclaration};

use super::arena_index::ArenaIndex;
use super::buffer::{next_document_serial, BufferDocument, IdSlot};
use super::namespace::{NamespaceScopes, ScopeWalk};
use super::{
    BindingRemapTable, BufferDocumentOptions, DocumentKind, NamespacePageFactory, NodePages,
    NodeSourceSpans, NsRef, QNameTable, StringStore,
};

/// The tables of a document while a
/// [`BufferDocumentBuilder`](super::BufferDocumentBuilder) fills them.
///
/// They grow and are searched by what the builder adds, so they are ordinary
/// vectors and hash maps, which the builder frees when it is dropped — after a
/// build that failed too. [`finish`](Self::finish) copies them into the arena,
/// each at its final length. The fields have the names of the fields of
/// [`BufferDocument`] they become.
pub(crate) struct DraftDocument<'a> {
    arena: &'a Bump,
    pub(crate) kind: DocumentKind,
    pub(crate) names: &'a NameTable,
    pub(crate) nodes: NodePages<'a>,
    pub(crate) qname_table: QNameTable,
    pub(crate) strings: StringStore<'a>,
    pub(crate) binding_remap: BindingRemapTable,
    pub(crate) has_type_annotations: bool,
    pub(crate) root: u32,
    options: BufferDocumentOptions,
    pub(crate) namespace_pages: NamespacePageFactory<'a>,
    pub(crate) xml_namespace: NsRef,
    pub(crate) ns_scopes: NamespaceScopes,
    pub(crate) source_spans: NodeSourceSpans,
    pub(crate) id_elements: HashMap<Box<str>, IdSlot>,
    pub(crate) idrefs: HashMap<Box<str>, Vec<u32>>,
    pub(crate) schema_set: Option<&'a SchemaSet>,
    pub(crate) xml_declaration: Option<XmlDeclaration>,
    serial: u64,
}

impl<'a> DraftDocument<'a> {
    /// A document without a node. Takes the document's serial.
    pub(crate) fn new(
        arena: &'a Bump,
        names: &'a NameTable,
        schema_set: Option<&'a SchemaSet>,
        options: BufferDocumentOptions,
    ) -> Self {
        Self {
            arena,
            serial: next_document_serial(),
            kind: options.kind,
            names,
            nodes: NodePages::new(arena),
            qname_table: QNameTable::new(),
            strings: StringStore::new(arena),
            binding_remap: BindingRemapTable::new(),
            has_type_annotations: false,
            root: super::buffer::DOCUMENT_NODE,
            options,
            namespace_pages: NamespacePageFactory::new(arena),
            xml_namespace: NsRef::NULL,
            ns_scopes: NamespaceScopes::default(),
            source_spans: NodeSourceSpans::new(),
            id_elements: HashMap::new(),
            idrefs: HashMap::new(),
            schema_set,
            xml_declaration: None,
        }
    }

    /// The finished document: every table copied into the arena at its final
    /// length, the growing one freed after it.
    ///
    /// Nothing of a [`BufferDocument`] is outside the arena, so it has no
    /// destructor. A host may move it into the arena, which runs none
    /// (`compose::Composer` does so with every document), and the arena still
    /// frees all of it.
    pub(crate) fn finish(self) -> BufferDocument<'a> {
        let arena = self.arena;
        BufferDocument {
            serial: self.serial,
            kind: self.kind,
            names: self.names,
            nodes: self.nodes.finish(),
            qname_table: self.qname_table.finish(arena),
            strings: self.strings.finish(),
            binding_remap: self.binding_remap.finish(arena),
            has_type_annotations: self.has_type_annotations,
            root: self.root,
            options: self.options,
            namespace_pages: self.namespace_pages.finish(),
            xml_namespace: self.xml_namespace,
            ns_scopes: self.ns_scopes.finish(arena),
            source_spans: self.source_spans.finish(arena),
            id_elements: ArenaIndex::new(arena, self.id_elements, |slot| slot.claims().0),
            idrefs: ArenaIndex::new(arena, self.idrefs, |nodes| nodes),
            schema_set: self.schema_set,
            fragment_base_uri: None,
            xml_declaration: self.xml_declaration.map(|declaration| XmlDeclRef {
                version: arena.alloc_str(&declaration.version),
                encoding: declaration.encoding.map(|name| &*arena.alloc_str(&name)),
                standalone: declaration.standalone,
            }),
        }
    }

    // ── What the builder asks of the part already built ────────────────
    //
    // The answers are those of the methods of the same name on
    // `BufferDocument`: both read through the same views.

    /// See [`BufferDocument::namespace_scope`].
    #[inline]
    pub(crate) fn namespace_scope(&self, node: u32) -> NsRef {
        self.ns_scopes.view().scope_at(node)
    }

    /// See [`BufferDocument::scope_walk`].
    #[inline]
    pub(crate) fn scope_walk(&self, head: NsRef) -> ScopeWalk<'_> {
        ScopeWalk::new(self.namespace_pages.view(), self.ns_scopes.view(), head)
    }

    /// See [`BufferDocument::first_child_of`].
    #[inline]
    pub(crate) fn first_child_of(&self, parent: u32) -> u32 {
        parent + 1
    }

    /// See [`BufferDocument::subtree_end`].
    pub(crate) fn subtree_end(&self, elem: u32) -> u32 {
        self.nodes.view().subtree_end(elem)
    }

    /// See [`BufferDocument::tree_root_of`].
    pub(crate) fn tree_root_of(&self, node: u32) -> u32 {
        self.nodes.view().tree_root_of(self.kind, node)
    }

    /// See [`BufferDocument::has_node`].
    #[inline]
    pub(crate) fn has_node(&self, node_ref: u32) -> bool {
        node_ref < self.nodes.len()
    }
}
