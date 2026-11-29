//! What the fixture's tests share: the in-process plans and sets of the
//! modules, and small edits of documents.

use std::path::Path;

use xsd_schema::plan::{self, PlanData};
use xsd_schema::{LocationRequest, SchemaResolver, SchemaSet, SchemaSetBuilder};

use super::modules::Module;

pub fn root() -> &'static Path {
    Path::new(env!("CARGO_MANIFEST_DIR"))
}

pub fn built(m: &Module) -> bool {
    !m.xsd11 || cfg!(feature = "v11-module")
}

/// The module's plan, built here the ordinary way: the default loaders, a
/// location rewriter for the mapped locations.
pub fn in_process(m: &Module) -> (SchemaSet, PlanData) {
    let mut b = if m.xsd11 {
        SchemaSetBuilder::xsd11()
    } else {
        SchemaSetBuilder::new()
    };
    let maps: Vec<(String, String)> = m
        .maps
        .iter()
        .map(|(from, to)| (from.to_string(), path_string(&root().join(to))))
        .collect();
    b.set_location_rewriter(
        move |r: &LocationRequest<'_>, _: &SchemaResolver| -> Option<String> {
            maps.iter()
                .find(|(from, _)| from == r.location)
                .map(|(_, to)| to.clone())
        },
    );
    for schema in m.schemas {
        b.try_add(&path_string(&root().join(schema))).expect("add");
    }
    let set = b.compile().expect("compile").into_schema_set();
    let roots: Vec<(String, String)> = m
        .roots
        .iter()
        .map(|(ns, local)| (ns.to_string(), local.to_string()))
        .collect();
    let (data, _) = plan::build_roots(&set, &roots).expect("plan");
    (set, data)
}

pub fn path_string(p: &Path) -> String {
    p.to_string_lossy().into_owned()
}

/// Small edits of a document: each character deleted, a digit or letter
/// changed, a space inserted.
pub fn mutants(doc: &str) -> Vec<String> {
    let mut out = Vec::new();
    for (i, c) in doc.char_indices() {
        let rest = &doc[i + c.len_utf8()..];
        out.push(format!("{}{rest}", &doc[..i]));
        out.push(format!("{} {}", &doc[..i], &doc[i..]));
        if c.is_ascii_digit() {
            out.push(format!("{}9{rest}", &doc[..i]));
            out.push(format!("{}0{rest}", &doc[..i]));
        } else if c.is_alphabetic() {
            out.push(format!("{}Q{rest}", &doc[..i]));
        }
    }
    out
}
