//! The fixture's generated modules, read by `build.rs` and by the tests.

/// One generated module.
pub struct Module {
    /// The module's name.
    pub name: &'static str,
    /// Its schema documents, relative to the crate root.
    pub schemas: &'static [&'static str],
    /// Its roots (namespace, local name); none: every global element.
    pub roots: &'static [(&'static str, &'static str)],
    /// Locations read from files of the crate.
    pub maps: &'static [(&'static str, &'static str)],
    /// XSD 1.1 (built with the `v11-module` feature only).
    pub xsd11: bool,
    /// Whether the build writes a report.
    pub report: bool,
    /// Instance documents, relative to the crate root.
    pub documents: &'static [&'static str],
}

/// Every module.
pub const MODULES: &[Module] = &[
    Module {
        name: "order",
        schemas: &["schemas/order/main/order.xsd"],
        roots: &[("urn:fixture:order", "order")],
        maps: &[(
            "https://example.com/fixture/vendor.xsd",
            "schemas/vendor/vendor.xsd",
        )],
        xsd11: false,
        report: true,
        documents: &[
            "documents/order-valid-1.xml",
            "documents/order-valid-2.xml",
            "documents/order-valid-3.xml",
            "documents/order-invalid-1.xml",
            "documents/order-invalid-2.xml",
            "documents/order-invalid-3.xml",
        ],
    },
    Module {
        name: "wide",
        schemas: &["schemas/wide.xsd"],
        roots: &[],
        maps: &[],
        xsd11: false,
        report: false,
        documents: &["documents/wide-valid.xml"],
    },
    Module {
        name: "utf16",
        schemas: &["schemas/utf16.xsd"],
        roots: &[],
        maps: &[],
        xsd11: false,
        report: false,
        documents: &["documents/utf16-valid.xml"],
    },
    // The same schema as `wide`, in a private module.
    Module {
        name: "private_wide",
        schemas: &["schemas/wide.xsd"],
        roots: &[],
        maps: &[],
        xsd11: false,
        report: false,
        documents: &[],
    },
    Module {
        name: "v11",
        schemas: &["schemas/v11/v11.xsd"],
        roots: &[],
        maps: &[],
        xsd11: true,
        report: false,
        documents: &[
            "documents/v11-valid.xml",
            "documents/v11-valid-assert.xml",
            "documents/v11-invalid-assert.xml",
            "documents/v11-invalid-inherited-assert.xml",
            "documents/v11-invalid-assertion-facet.xml",
        ],
    },
];
