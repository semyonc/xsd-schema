//! The differential of a generated module's `validate` (`--plan-validate`,
//! feature `plan-build`).
//!
//! For each instance test whose schema compiles, the test's schema documents
//! are embedded as a generated module embeds them, and compiled again from
//! memory as the module's fallback compiles them. With `codegen` the
//! generator itself does the embedding, in this process, as a build script
//! would run it over the suite's directory; without it (a build without
//! `xsd11`) each document is keyed by its path relative to the suite, which
//! is what the generator writes for these tests. Per test:
//!
//! - whether the module would be written (with `codegen`: the generator
//!   accepts the schema) and whether its fallback compiles;
//! - whether the fallback's plan equals the plan of the set the driver
//!   compiled from the files (the same set, as far as the tables see it);
//! - whether `validate` (the module's plan, then the fallback's dynamic
//!   validator) answers as the dynamic validator over the driver's set does,
//!   with the same flags (the defaults, and assertions for XSD 1.1): both
//!   accept, or both refuse with the same errors.
//!
//! Messages that cite a schema document's location are compared with that
//! location as a key on both sides (the fallback's documents are at
//! `xsd-schema-module:///<key>`).
//!
//! A disagreement on a test whose plans are equal is printed as
//! `PLAN-VALIDATE-DIFFERS` and makes the run exit with code 3, as does a
//! fallback that does not compile where the driver's set did (outside the
//! documents the driver's own loader changes, below). Every line printed
//! here starts with `PLAN`, so the gate's `FAIL` / `ERROR` lists are the same
//! with the mode on and off.
//!
//! The driver's loader expands the entities a schema document's internal
//! DTD subset declares; a generated module embeds the bytes as they are, and
//! neither the generator nor the fallback expands them. Such tests are
//! counted apart.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, OnceLock};

use xsd_schema::plan::emit::first_difference;
use xsd_schema::plan::fallback::{Compiled, Documents};
use xsd_schema::plan::{self, PlanData, Scratch, ValidateError, Verdict};
use xsd_schema::validation::{
    drive_quick_xml_bytes, CollectingValidationSink, SchemaValidator, SchemaValidity,
    ValidationFlags,
};
use xsd_schema::SchemaSet;

/// Whether the mode is on.
pub static ENABLED: AtomicBool = AtomicBool::new(false);
/// The suite's directory: the crate root of the generator's run.
pub static SUITE: OnceLock<PathBuf> = OnceLock::new();

#[derive(Default)]
struct Stats {
    instances: usize,
    /// No embedding: a document outside the suite, or (with `codegen`) the
    /// generator refused the schema.
    not_embedded: usize,
    generator_refused: Vec<String>,
    fallback_failed: usize,
    plans_differ: usize,
    entity_documents: usize,
    compared: usize,
    agree: usize,
    disagree: usize,
    validate_ok: usize,
    answered_by_check: usize,
    false_valid: usize,
    failures: usize,
}

static STATS: Mutex<Option<Stats>> = Mutex::new(None);

/// What one schema set gives, kept for the instance tests that follow it.
struct Module {
    /// The module's tables.
    plan: PlanData,
    /// The fallback (`Err`: it does not compile).
    compiled: Result<Compiled, String>,
    /// Whether the fallback's plan equals the plan of the driver's set.
    plans_equal: bool,
    /// Whether a document declares entities in a DTD (the driver's loader
    /// expands them).
    entities: bool,
}

/// The module of the last schema set, by its files and version.
static LAST: Mutex<Option<(String, Option<Module>)>> = Mutex::new(None);

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|p| p.into_inner())
}

/// The key of `path` under the suite's directory (`/` between parts).
fn key_of(path: &Path, suite: &Path) -> Option<String> {
    let rest = path.strip_prefix(suite).ok()?;
    Some(
        rest.components()
            .map(|c| c.as_os_str().to_string_lossy().into_owned())
            .collect::<Vec<_>>()
            .join("/"),
    )
}

/// The documents of `set` keyed by their paths under the suite: what the
/// generator writes for documents named by relative locations.
#[cfg(not(feature = "codegen"))]
fn embed(
    set: &SchemaSet,
    files: &[PathBuf],
    suite: &Path,
    xsd11: bool,
) -> Option<(Documents, PlanData)> {
    use std::borrow::Cow;
    let mut schemas = Vec::new();
    for location in set.loaded_schema_locations() {
        if location.starts_with("embedded://") {
            let bytes: &'static [u8] = match location {
                "embedded://xml.xsd" => xsd_schema::XML_XSD,
                "embedded://xlink.xsd" => xsd_schema::XLINK_XSD,
                _ => return None,
            };
            schemas.push((location.to_string(), Cow::Borrowed(bytes)));
            continue;
        }
        let path = Path::new(location);
        let bytes = std::fs::read(path).ok()?;
        schemas.push((key_of(path, suite)?, Cow::Owned(bytes)));
    }
    schemas.sort();
    let mut entries = Vec::new();
    for f in files {
        entries.push(key_of(&f.canonicalize().ok()?, suite)?);
    }
    let docs = Documents {
        schemas,
        entries,
        locations: Vec::new(),
        xsd11,
    };
    Some((docs, plan::build(set).0))
}

/// What the generator embeds for `files`, run over the suite's directory.
#[cfg(feature = "codegen")]
fn embed(
    _: &SchemaSet,
    files: &[PathBuf],
    suite: &Path,
    xsd11: bool,
) -> Option<(Documents, PlanData)> {
    let mut rel = Vec::new();
    for f in files {
        rel.push(PathBuf::from(key_of(&f.canonicalize().ok()?, suite)?));
    }
    match xsd_schema::codegen::harness_embedding(suite, &rel, xsd11) {
        Ok(e) => Some(e),
        Err(e) => {
            let mut g = lock(&STATS);
            let stats = g.get_or_insert_with(Stats::default);
            if stats.generator_refused.len() < 20 {
                stats
                    .generator_refused
                    .push(e.lines().next().unwrap_or_default().to_string());
            }
            None
        }
    }
}

fn module_of(set: &SchemaSet, files: &[PathBuf], suite: &Path, xsd11: bool) -> Option<Module> {
    let (docs, plan) = embed(set, files, suite, xsd11)?;
    let entities = docs
        .schemas
        .iter()
        .any(|(_, b)| String::from_utf8_lossy(b).contains("<!ENTITY"));
    let compiled = Compiled::compile(&docs).map_err(|e| e.to_string());
    let plans_equal = match &compiled {
        Ok(c) => {
            let fallback = plan::build(c.schema_set()).0;
            let files = plan::build(set).0;
            first_difference(&fallback.as_ref(), &files.as_ref()).is_none()
                && first_difference(&plan.as_ref(), &files.as_ref()).is_none()
        }
        Err(_) => false,
    };
    Some(Module {
        plan,
        compiled,
        plans_equal,
        entities,
    })
}

/// The flags of a module's `validate`.
fn flags(xsd11: bool) -> ValidationFlags {
    #[cfg(feature = "xsd11")]
    if xsd11 {
        return ValidationFlags::default() | ValidationFlags::PROCESS_ASSERTIONS;
    }
    let _ = xsd11;
    ValidationFlags::default()
}

/// The dynamic validator over `set`: `Ok`, or what it reported, as text.
fn dynamic(set: &SchemaSet, flags: ValidationFlags, input: &[u8]) -> Result<(), Vec<String>> {
    let validator = SchemaValidator::new(set, flags);
    let (mut errors, mut warnings) = (Vec::new(), Vec::new());
    let mut runtime = validator.start_run(CollectingValidationSink {
        errors: &mut errors,
        warnings: &mut warnings,
    });
    let outcome = drive_quick_xml_bytes(input, &mut runtime, set);
    drop(runtime);
    match outcome {
        Ok(o) if errors.is_empty() && o.root_validity == Some(SchemaValidity::Valid) => Ok(()),
        Ok(_) => Err(errors.iter().map(|e| e.to_string()).collect()),
        Err(e) => Err(vec![e.to_string()]),
    }
}

fn as_text(r: &Result<(), ValidateError>) -> Result<(), Vec<String>> {
    match r {
        Ok(()) => Ok(()),
        Err(ValidateError::Invalid(i)) => Err(i.errors().iter().map(|e| e.to_string()).collect()),
        Err(ValidateError::Drive(e)) => Err(vec![e.to_string()]),
        Err(e) => Err(vec![format!("no set: {e}")]),
    }
}

/// Run one instance test.
pub fn observe(set: &SchemaSet, files: &[PathBuf], version: &str, instance: &Path, name: &str) {
    if !ENABLED.load(Ordering::Relaxed) {
        return;
    }
    let Some(suite) = SUITE.get() else {
        return;
    };
    let Ok(raw) = std::fs::read(instance) else {
        return;
    };
    let Ok(input) = xsd_schema::decode_xml_to_utf8_bytes(raw) else {
        return;
    };
    let xsd11 = version == "1.1";
    let key = format!("{version} {files:?}");
    let mut last = lock(&LAST);
    if last.as_ref().map(|(k, _)| k) != Some(&key) {
        let module = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            module_of(set, files, suite, xsd11)
        }))
        .unwrap_or_else(|_| {
            println!("  PLAN-VALIDATE-PANIC - {name}");
            None
        });
        *last = Some((key, module));
    }
    let module = last.as_ref().and_then(|(_, m)| m.as_ref());
    let mut g = lock(&STATS);
    let stats = g.get_or_insert_with(Stats::default);
    stats.instances += 1;
    let Some(m) = module else {
        stats.not_embedded += 1;
        return;
    };
    if m.entities {
        stats.entity_documents += 1;
        return;
    }
    let compiled = match &m.compiled {
        Ok(c) => c,
        Err(e) => {
            stats.fallback_failed += 1;
            stats.failures += 1;
            println!("  PLAN-VALIDATE-NOSET - {name}: {e}");
            return;
        }
    };
    if !m.plans_equal {
        stats.plans_differ += 1;
        stats.failures += 1;
        println!("  PLAN-VALIDATE-PLANS-DIFFER - {name}");
        return;
    }
    let mut scratch = Scratch::new();
    let got = compiled.validate(m.plan.as_ref(), &input, &mut scratch);
    let expected = dynamic(set, flags(xsd11), &input);
    stats.compared += 1;
    if plan::check(m.plan.as_ref(), &input, &mut scratch) == Verdict::Valid {
        stats.answered_by_check += 1;
        if expected.is_err() {
            stats.false_valid += 1;
            stats.failures += 1;
            println!("  PLAN-VALIDATE-FALSE-VALID - {name}");
        }
    }
    if got.is_ok() {
        stats.validate_ok += 1;
    }
    // A message that cites a schema document names it by its location: the
    // file in the driver's set, `xsd-schema-module:///<key>` in the
    // fallback's (the key is the path under the suite).
    let at = |r: Result<(), Vec<String>>| {
        let suite = format!("{}/", suite.to_string_lossy());
        r.map_err(|v| {
            v.into_iter()
                .map(|m| m.replace(&suite, "").replace("xsd-schema-module:///", ""))
                .collect::<Vec<_>>()
        })
    };
    if at(as_text(&got)) == at(expected.clone()) {
        stats.agree += 1;
    } else {
        stats.disagree += 1;
        stats.failures += 1;
        println!(
            "  PLAN-VALIDATE-DIFFERS - {name}: validate {:?}, dynamic {:?}",
            as_text(&got),
            expected
        );
    }
}

/// Print the totals; `true` when anything failed.
pub fn print_summary() -> bool {
    if !ENABLED.load(Ordering::Relaxed) {
        return false;
    }
    let g = lock(&STATS);
    let Some(s) = g.as_ref() else {
        println!("PLAN validate: no instance test");
        return false;
    };
    println!(
        "PLAN validate: instances {}, not embedded {}, schema documents with DTD entities {}, \
         fallback does not compile {}, plans differ {}, compared {}: agree {}, differ {}; \
         validate Ok {}, answered by check {}, false Valid {}",
        s.instances,
        s.not_embedded,
        s.entity_documents,
        s.fallback_failed,
        s.plans_differ,
        s.compared,
        s.agree,
        s.disagree,
        s.validate_ok,
        s.answered_by_check,
        s.false_valid
    );
    for e in &s.generator_refused {
        println!("PLAN validate: the generator refused: {e}");
    }
    s.failures > 0
}
