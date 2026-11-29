//! The generated modules against the plans built in this process from the
//! same schema documents: equal table by table and element by element, the
//! embedded documents equal to the files, and the same answers on the
//! fixture's documents and on mutants of them, none of them a `Valid` the
//! dynamic validator refuses.

use std::path::Path;

use xsd_schema::plan::emit::first_difference;
use xsd_schema::plan::{self, PlanData, PlanRef, Verdict};
use xsd_schema::validation::{SchemaValidator, ValidationFlags};
use xsd_schema::{LocationRequest, SchemaResolver, SchemaSet, SchemaSetBuilder};

#[allow(dead_code)]
#[path = "../modules.rs"]
mod modules;

use modules::{Module, MODULES};

type Documents = &'static [(&'static str, &'static [u8])];

/// The emitted plan and documents of a module this crate exports.
fn emitted(name: &str) -> Option<(PlanRef<'static>, Documents)> {
    use xsd_schema_codegen_fixture as fx;
    match name {
        "order" => Some((fx::order::PLAN, fx::order::SCHEMAS)),
        "wide" => Some((fx::wide::PLAN, fx::wide::SCHEMAS)),
        "utf16" => Some((fx::utf16::PLAN, fx::utf16::SCHEMAS)),
        #[cfg(feature = "v11-module")]
        "v11" => Some((fx::v11::PLAN, fx::v11::SCHEMAS)),
        _ => None,
    }
}

fn root() -> &'static Path {
    Path::new(env!("CARGO_MANIFEST_DIR"))
}

fn built(m: &Module) -> bool {
    !m.xsd11 || cfg!(feature = "v11-module")
}

/// The module's plan, built here the ordinary way: the default loaders, a
/// location rewriter for the mapped locations.
fn in_process(m: &Module) -> (SchemaSet, PlanData) {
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

fn path_string(p: &Path) -> String {
    p.to_string_lossy().into_owned()
}

#[test]
fn every_table_is_the_in_process_plan() {
    let mut compared = 0;
    for m in MODULES.iter().filter(|m| built(m)) {
        let Some((plan, _)) = emitted(m.name) else {
            continue;
        };
        let (_, data) = in_process(m);
        assert_eq!(
            first_difference(&plan, &data.as_ref()),
            None,
            "module {}",
            m.name
        );
        assert!(
            !plan.roots.is_empty() && !plan.types.is_empty(),
            "{}",
            m.name
        );
        compared += 1;
    }
    assert!(compared >= 3);
}

#[test]
fn the_embedded_documents_are_the_files() {
    for m in MODULES.iter().filter(|m| built(m)) {
        let Some((_, documents)) = emitted(m.name) else {
            continue;
        };
        let (set, _) = in_process(m);
        assert_eq!(
            documents.len(),
            set.loaded_schema_locations().count(),
            "module {}",
            m.name
        );
        let keys: Vec<&str> = documents.iter().map(|(k, _)| *k).collect();
        let mut sorted = keys.clone();
        sorted.sort_unstable();
        assert_eq!(keys, sorted, "sorted keys");
        for (key, bytes) in documents {
            let expected: Vec<u8> = if *key == "embedded://xml.xsd" {
                xsd_schema::XML_XSD.to_vec()
            } else if let Some((_, to)) = m.maps.iter().find(|(from, _)| from == key) {
                std::fs::read(root().join(to)).expect("mapped file")
            } else {
                assert!(!key.starts_with('/') && !key.contains('\\'), "{key}");
                std::fs::read(root().join(key)).expect("file")
            };
            assert!(*bytes == expected.as_slice(), "{key} differs");
        }
    }
    // The UTF-16 document is embedded as it is in the file: every byte.
    let (_, docs) = emitted("utf16").expect("utf16");
    let mut seen = [false; 256];
    for &b in docs[0].1 {
        seen[usize::from(b)] = true;
    }
    assert!(seen.iter().all(|&s| s), "every byte value");
}

/// Small edits of a document: each character deleted, a digit or letter
/// changed, a space inserted.
fn mutants(doc: &str) -> Vec<String> {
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

#[test]
fn the_same_answers_on_documents_and_mutants() {
    for m in MODULES.iter().filter(|m| built(m)) {
        let Some((plan, _)) = emitted(m.name) else {
            continue;
        };
        let (set, data) = in_process(m);
        let validator = SchemaValidator::new(&set, ValidationFlags::default());
        let mut scratch = plan::Scratch::new();
        let mut valid_shipped = 0;
        let mut checked = 0;
        for doc in m.documents {
            let text = std::fs::read_to_string(root().join(doc)).expect("document");
            let dynamic = plan::dynamic_valid(&validator, text.as_bytes());
            assert_eq!(dynamic, !doc.contains("invalid"), "{doc}");
            let mut inputs = vec![text.clone()];
            inputs.extend(mutants(&text));
            for (k, input) in inputs.iter().enumerate() {
                let bytes = input.as_bytes();
                let from_module = plan::check(plan, bytes, &mut scratch);
                let in_proc = plan::check(data.as_ref(), bytes, &mut scratch);
                assert_eq!(from_module, in_proc, "{doc} mutant {k}");
                let mut tier = plan::Delegating::new(&set, &data);
                let delegating = plan::check_with(plan, bytes, &mut scratch, &mut tier);
                let mut tier = plan::Delegating::new(&set, &data);
                let delegating_in = plan::check_with(data.as_ref(), bytes, &mut scratch, &mut tier);
                assert_eq!(delegating, delegating_in, "{doc} mutant {k} (delegating)");
                if from_module == Verdict::Valid || delegating == Verdict::Valid {
                    assert!(
                        plan::dynamic_valid(&validator, bytes),
                        "false Valid: {doc} mutant {k}: {input}"
                    );
                }
                if k == 0 && from_module == Verdict::Valid {
                    valid_shipped += 1;
                }
                checked += 1;
            }
        }
        assert!(checked > 0 || m.documents.is_empty());
        if !m.documents.is_empty() {
            assert!(valid_shipped > 0, "module {}: no document Valid", m.name);
        }
    }
}

#[test]
fn a_mapped_location_is_embedded_under_its_own_name() {
    let (_, docs) = emitted("order").expect("order");
    let keys: Vec<&str> = docs.iter().map(|(k, _)| *k).collect();
    assert_eq!(
        keys,
        [
            "embedded://xml.xsd",
            "https://example.com/fixture/vendor.xsd",
            "schemas/order/common/common.xsd",
            "schemas/order/main/order.xsd",
            "schemas/order/main/parts.xsd",
        ]
    );
}

#[test]
fn the_plans_are_static_and_shared() {
    fn shared<T: Sync + 'static>(_: &T) {}
    let (plan, docs) = emitted("order").expect("order");
    shared(&plan);
    shared(&docs);
}

#[test]
fn the_report_is_written_where_asked_for() {
    let out = Path::new(env!("OUT_DIR"));
    let report = std::fs::read_to_string(out.join("order.report")).expect("order.report");
    assert!(
        report.contains("https://example.com/fixture/vendor.xsd"),
        "{report}"
    );
    assert!(report.contains("not covered"), "{report}");
    assert!(!out.join("wide.report").exists());
}
