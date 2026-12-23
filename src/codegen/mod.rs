//! The generator of validation modules, for a build script (feature
//! `codegen`).
//!
//! A usual business application works with a fixed set of schemas that is
//! known when the project is created: the invoices, orders, tax messages or
//! bank files it accepts are defined by schemas that are part of the project,
//! and they change with a release of the application, not while it runs. So
//! the project can compile them when it is built. Its `build.rs` names them:
//!
//! ```no_run
//! # fn main() -> Result<(), Box<dyn std::error::Error>> {
//! xsd_schema::codegen::Configuration::new()
//!     .schema("schema/maindoc/UBL-Invoice-2.1.xsd")
//!     .module("invoice")
//!     .process()?;
//! # Ok(())
//! # }
//! ```
//!
//! and its source declares the module with
//! `xsd_schema::include_validator!(pub invoice);` (feature `plan` of the
//! dependency). The generator compiles the schema, builds its validation
//! tables and writes them to `$OUT_DIR/<module>.rs`, with every schema
//! document it read embedded. The schema is checked when the project is
//! built, the tables ship inside the binary, and there is no schema file to
//! deploy and no schema to compile at start-up; what the module's functions
//! answer is in the [`plan`] module's documentation. A program
//! that receives its schemas while it runs does not use this: it compiles
//! them with [`SchemaSetBuilder`].
//!
//! The build dependency and the dependency must be the same version of this
//! crate: a module written by another version does not compile, and says so.
//! The generator reads a schema as the `xsd11` build of this crate does (the
//! feature implies `xsd11`), so a schema error fails the build script, a
//! `pattern` that is not an XSD regular expression included. The dependency
//! needs `plan`, and `xsd11` only for an XSD 1.1 module: the tables of an XSD
//! 1.0 schema are read by a dependency with or without `xsd11`.
//!
//! A build script does not fetch schemas: documents are read from the file
//! system only, and a remote location (an `http:` import, say) fails the
//! build with its name unless [`Configuration::map_location`] maps it to a
//! file of the crate. Cargo is told to run the build script again when
//! `build.rs` or any document it read changes. Before it writes the module,
//! the generator compiles the embedded documents once more, from memory and
//! by their keys, as the module's fallback will: a module whose documents do
//! not compile that way is not written.
//!
//! The guide *Generated Validation* (`doc/GENERATED_VALIDATION.md` in the
//! repository) has the costs, measured on three real schemas, and examples.

use std::collections::{BTreeMap, BTreeSet};
use std::error::Error;
use std::fmt::Write as _;
use std::path::{Component, Path, PathBuf};
use std::sync::{Arc, Mutex};

use crate::builder::SchemaSetBuilder;
use crate::error::{SchemaError, SchemaResult};
use crate::parser::resolver::{
    decode_xml_bytes, EmbeddedLoader, LocationRequest, SchemaLoader, SchemaResolver,
};
use crate::plan::emit::{byte_string, emit_tables, str_literal};
use crate::plan::{self, BuildReport, PlanData};
use crate::schema::model::XsdVersion;
use crate::schema::SchemaSet;

/// For this crate's tests: what a module generated from `schemas`
/// (relative to the crate root `manifest`) embeds for its fallback, and its
/// tables, as [`Configuration::process`] would write them.
#[doc(hidden)]
pub fn harness_embedding(
    manifest: &Path,
    schemas: &[PathBuf],
    xsd11: bool,
) -> Result<(crate::plan::fallback::Documents, PlanData), String> {
    let mut c = Configuration::new();
    for s in schemas {
        c.schema(s);
    }
    c.module("harness");
    if xsd11 {
        c.xsd_version(XsdVersion::V1_1);
    }
    let g = c.generate(manifest)?;
    Ok((g.fallback, g.plan))
}

/// The settings of one generated module.
///
/// Every setter returns the configuration, so that a build script can chain
/// them and end with [`process`](Self::process).
#[derive(Clone, Debug)]
pub struct Configuration {
    schemas: Vec<PathBuf>,
    module: Option<String>,
    roots: Vec<(String, String)>,
    version: XsdVersion,
    maps: Vec<(String, PathBuf)>,
    emit_report: bool,
}

impl Default for Configuration {
    fn default() -> Self {
        Self::new()
    }
}

/// What one run of the generator produced.
pub(crate) struct Generated {
    /// The module's source.
    pub(crate) source: String,
    /// The report (`emit_report`).
    pub(crate) report: String,
    /// The files the build depends on: every schema document read, and the
    /// directories of local documents that could not be read.
    pub(crate) watch: Vec<PathBuf>,
    /// Warnings for the build's output.
    pub(crate) warnings: Vec<String>,
    /// The number of uncovered types, declarations and checks.
    pub(crate) uncovered: usize,
    /// What the module's fallback compiles: its documents, entries,
    /// absolute locations and version, as the module writes them.
    pub(crate) fallback: crate::plan::fallback::Documents,
    /// The tables.
    pub(crate) plan: PlanData,
}

impl Configuration {
    /// A configuration with no schema yet, for XSD 1.0, covering every
    /// global element.
    pub fn new() -> Self {
        Configuration {
            schemas: Vec::new(),
            module: None,
            roots: Vec::new(),
            version: XsdVersion::V1_0,
            maps: Vec::new(),
            emit_report: false,
        }
    }

    /// A schema document to compile, relative to the crate root (the
    /// directory of `Cargo.toml`). Several documents are compiled into one
    /// schema set; the documents they include and import are read too. Each
    /// document is embedded under this path, or under the location the
    /// documents name it by, resolved from here: its key.
    ///
    /// A key is relative to the crate root, with `/` between its parts,
    /// however the files are linked or placed; at run time the module's
    /// fallback finds the documents by their keys alone. A document outside
    /// the crate root is keyed with `..` from the crate root
    /// (`../shared/common.xsd`), so its key spells the directories on the way
    /// up, as far as the directory the crate root and the document share: a
    /// crate outside the home directory whose schemas are inside it writes the
    /// user's name into the module and the binary. Keep the schemas inside the
    /// crate, or link them in, to avoid that.
    pub fn schema(&mut self, path: impl AsRef<Path>) -> &mut Self {
        self.schemas.push(path.as_ref().to_path_buf());
        self
    }

    /// The module's name: the generator writes `$OUT_DIR/<name>.rs`, and
    /// `include_validator!(<name>)` declares it. Lower-case ASCII letters,
    /// digits and `_`, starting with a letter or `_`, not a Rust keyword and
    /// not a name Windows reserves for a device (`con`, `nul`, `com1` …): a
    /// file system that ignores case must not see two modules as one file.
    pub fn module(&mut self, name: impl Into<String>) -> &mut Self {
        self.module = Some(name.into());
        self
    }

    /// Limit the tables to documents whose root is this global element
    /// (`namespace` is `""` for no namespace); may be given several times.
    /// Without it, every global element is a possible root. A document with
    /// another root is left to the dynamic validator.
    pub fn root(&mut self, namespace: &str, local: &str) -> &mut Self {
        self.roots.push((namespace.to_string(), local.to_string()));
        self
    }

    /// The XSD version the schema is compiled as (default 1.0). An XSD 1.1
    /// module needs the `xsd11` feature on the dependency that includes it;
    /// an XSD 1.0 module compiles with or without it.
    pub fn xsd_version(&mut self, version: XsdVersion) -> &mut Self {
        self.version = version;
        self
    }

    /// Read the document at `from` (an absolute URI as a schema document
    /// writes it, such as an `http:` URL) from the file `to`, relative to the
    /// crate root, which must exist. The document is embedded under `from`,
    /// and a relative location it names is read relative to `to` and
    /// embedded relative to `from`.
    pub fn map_location(&mut self, from: &str, to: impl AsRef<Path>) -> &mut Self {
        self.maps
            .push((from.to_string(), to.as_ref().to_path_buf()));
        self
    }

    /// Also write `$OUT_DIR/<module>.report`: the types, declarations and
    /// value checks the tables do not cover, and why (a document that needs
    /// one of them is left to the dynamic validator), and the distinct
    /// pattern steps: how many have a table, and each one without, with the
    /// reason. The patterns of one restriction step, taken together, are one
    /// step, counted once however many types share it. The build prints a
    /// warning naming the file.
    pub fn emit_report(&mut self, on: bool) -> &mut Self {
        self.emit_report = on;
        self
    }

    /// Compile the schema and write the module, from a build script (it
    /// reads `CARGO_MANIFEST_DIR` and `OUT_DIR`). A schema that does not
    /// compile, a remote location that is not mapped, or a root that is no
    /// global element fails with a message that says which.
    pub fn process(&self) -> Result<(), Box<dyn Error>> {
        let manifest = std::env::var_os("CARGO_MANIFEST_DIR")
            .map(PathBuf::from)
            .ok_or("xsd-schema codegen: CARGO_MANIFEST_DIR is not set (run from a build script)")?;
        let out_dir = std::env::var_os("OUT_DIR")
            .map(PathBuf::from)
            .ok_or("xsd-schema codegen: OUT_DIR is not set (run from a build script)")?;
        let module = self.module_name()?;
        claim_module(module)?;
        let generated = self.generate(&manifest)?;

        if manifest.join("build.rs").is_file() {
            println!("cargo:rerun-if-changed=build.rs");
        }
        // A directive is one line: a path with a line break in it (from a
        // schema location) is not watched, but named in a warning. Nor is a
        // directory that holds the build's output: it changes with every
        // build.
        let mut warnings = generated.warnings.clone();
        let out_canonical = std::fs::canonicalize(&out_dir).unwrap_or_else(|_| out_dir.clone());
        for path in &generated.watch {
            let text = path.display().to_string();
            if path.is_dir() && out_canonical.starts_with(path) {
                warnings.push(format!(
                    "not watched for changes (it holds the build's output): {}",
                    one_line(&text)
                ));
            } else if text.chars().any(char::is_control) {
                warnings.push(format!("not watched for changes: {}", one_line(&text)));
            } else {
                println!("cargo:rerun-if-changed={text}");
            }
        }
        for warning in &warnings {
            println!(
                "cargo:warning=xsd-schema codegen ({module}): {}",
                one_line(warning)
            );
        }

        let target = out_dir.join(format!("{module}.rs"));
        // Written only when it changes, so its time stays that of the
        // tables it holds.
        if std::fs::read(&target).ok().as_deref() != Some(generated.source.as_bytes()) {
            std::fs::write(&target, &generated.source)
                .map_err(|e| format!("xsd-schema codegen: writing {}: {e}", target.display()))?;
        }
        if self.emit_report {
            let report = out_dir.join(format!("{module}.report"));
            std::fs::write(&report, &generated.report)
                .map_err(|e| format!("xsd-schema codegen: writing {}: {e}", report.display()))?;
            println!(
                "cargo:warning=xsd-schema codegen ({module}): {} uncovered; report in {}",
                generated.uncovered,
                one_line(&report.display().to_string())
            );
        }
        Ok(())
    }

    /// The module name, checked.
    fn module_name(&self) -> Result<&str, String> {
        let Some(name) = self.module.as_deref() else {
            return Err("xsd-schema codegen: no module name (`Configuration::module`)".into());
        };
        let ident = name
            .bytes()
            .enumerate()
            .all(|(i, b)| b == b'_' || b.is_ascii_lowercase() || (i > 0 && b.is_ascii_digit()));
        if name.is_empty() || name == "_" || !ident || KEYWORDS.contains(&name) {
            return Err(format!(
                "xsd-schema codegen: the module name {name:?} is not a lower-case Rust \
                 identifier (ASCII lower-case letters, digits and `_`, not a keyword)"
            ));
        }
        if is_device_name(name) {
            return Err(format!(
                "xsd-schema codegen: the module name {name:?} names a device on Windows: \
                 choose another"
            ));
        }
        Ok(name)
    }

    /// Compile, build and write the module's source, with the crate root at
    /// `manifest`.
    pub(crate) fn generate(&self, manifest: &Path) -> Result<Generated, String> {
        let module = self.module_name()?;
        if self.schemas.is_empty() {
            return Err("xsd-schema codegen: no schema (`Configuration::schema`)".into());
        }
        let root = std::fs::canonicalize(manifest).map_err(|e| {
            format!(
                "xsd-schema codegen: the crate root {}: {e}",
                manifest.display()
            )
        })?;

        for (from, _) in &self.maps {
            if crate::parser::uri::scheme(from).is_none() {
                return Err(format!(
                    "xsd-schema codegen: map_location({from:?}): a location to map is an \
                     absolute URI (`https:` …); a relative location names a file of the crate \
                     already"
                ));
            }
        }
        let compiled = self.compile(&root)?;
        let (set, read, maps_used) = (&compiled.set, &compiled.read, &compiled.maps_used);
        let mut warnings = Vec::new();
        for (from, to) in &self.maps {
            if !maps_used.contains(from) {
                warnings.push(format!("map_location({from:?}): no document names it"));
            } else if !root.join(to).is_file() {
                return Err(format!(
                    "xsd-schema codegen: map_location({from:?}, {:?}): no such file",
                    to.display()
                ));
            }
        }

        // Every directive that read nothing: a remote location the schema
        // names is an error (a build script does not fetch), a local one a
        // warning; so is a remote location the crate's own catalog supplied
        // for an import that names none (the schema-instance namespace's),
        // which the dynamic validator does not read either.
        let mut remote = BTreeSet::new();
        let mut watch_dirs = BTreeSet::new();
        for f in set.directive_failures() {
            let location = f
                .resolved_location()
                .or(f.schema_location())
                .unwrap_or_default()
                .to_string();
            // A remote location the schema does not write is the catalog's:
            // for an import that names none, or after the one it names could
            // not be read.
            let written_remote = f.schema_location().is_some_and(is_remote);
            if is_remote(&location) && !written_remote {
                let written = match f.schema_location() {
                    Some(w) if !w.is_empty() => format!("could not read {w}, and "),
                    _ => format!(
                        "the import of {} names no schemaLocation, and ",
                        f.namespace().unwrap_or("no namespace")
                    ),
                };
                warnings.push(format!(
                    "{written}the catalog's location for it, {location}, is remote: not read \
                     (`Configuration::map_location` from that location reads it from a file)"
                ));
            } else if is_remote(&location) {
                remote.insert(location);
            } else {
                // Watched by the nearest directory that exists, so that the
                // file appearing runs the build again (a missing file would
                // run it every time), but only one strictly inside the crate
                // root: the root itself holds `target`, which changes with
                // every build, and a directory above it may be the whole disk.
                let mut dir = Path::new(&location).parent();
                while let Some(d) = dir.filter(|d| !d.is_dir()) {
                    dir = d.parent();
                }
                let watched = dir
                    .map(|d| PathBuf::from(canonical_or_joined(d)))
                    .filter(|d| d.starts_with(&root) && d.as_path() != root.as_path());
                let note = if watched.is_some() {
                    ""
                } else {
                    " (not watched: change build.rs to run the build again once it is there)"
                };
                warnings.push(format!("could not read {location}: {}{note}", f.error()));
                watch_dirs.extend(watched);
            }
        }
        if !remote.is_empty() {
            let list: Vec<&str> = remote.iter().map(String::as_str).collect();
            return Err(format!(
                "xsd-schema codegen: a build script does not fetch schemas; map these locations \
                 to files of the crate with `Configuration::map_location`: {}",
                list.join(", ")
            ));
        }

        let (data, report) = plan::build_roots(set, &self.roots)
            .map_err(|e| format!("xsd-schema codegen: `Configuration::root`: {e}"))?;

        // The documents, keyed as the module embeds them: by the locations
        // the schema documents name them by (`document_keys`).
        let mapped: BTreeMap<String, String> = self.mapped_targets(&root, maps_used);
        let keys = self.document_keys(set, manifest, &root, &mapped);
        let mut documents: Vec<(String, Vec<u8>)> = Vec::new();
        let mut watch: BTreeSet<PathBuf> = watch_dirs;
        let mut identities = BTreeSet::new();
        for (location, bytes) in &read.documents {
            identities.insert(crate::parser::resolver::canonicalize_file_location(
                location.clone(),
            ));
            let key = if location.starts_with("embedded://") {
                location.clone()
            } else {
                let path = crate::parser::uri::file_uri_to_path(location)
                    .unwrap_or_else(|| PathBuf::from(location));
                let canonical = canonical_or_joined(&path);
                watch.insert(PathBuf::from(&canonical));
                match keys.get(location).or_else(|| keys.get(&canonical)) {
                    Some(key) => key.clone(),
                    None => relative_key(Path::new(&canonical), &root),
                }
            };
            documents.push((key, bytes.clone()));
        }
        documents.sort();
        // One document read under two locations (a path and a `file:` URI of
        // it, say) is one document.
        documents.dedup();
        // One key, one document.
        for pair in documents.windows(2) {
            if pair[0].0 == pair[1].0 {
                return Err(format!(
                    "xsd-schema codegen: two different schema documents are named {}: a link to a \
                     directory on the way, and `..` after it, lead the locations the documents \
                     write to two files; give them locations of their own",
                    pair[0].0
                ));
            }
        }
        // Every document of the set is one that was read (and so embedded).
        for location in set.loaded_schema_locations() {
            if !identities.contains(location) {
                return Err(format!(
                    "xsd-schema codegen: internal: {location} is in the set but was not read"
                ));
            }
        }

        // Every document's key, by its base URI in this set.
        let mut key_of_base = BTreeMap::new();
        for d in &set.documents {
            let key = if d.base_uri.starts_with("embedded://") {
                d.base_uri.clone()
            } else {
                match keys.get(&d.base_uri) {
                    Some(key) => key.clone(),
                    None => {
                        let path = crate::parser::uri::file_uri_to_path(&d.base_uri)
                            .unwrap_or_else(|| PathBuf::from(&d.base_uri));
                        let canonical = canonical_or_joined(&path);
                        keys.get(&canonical)
                            .cloned()
                            .unwrap_or_else(|| relative_key(Path::new(&canonical), &root))
                    }
                }
            };
            key_of_base.insert(d.base_uri.clone(), key);
        }
        let entries = self.entries(&root, &keys)?;
        let links = self.links(&root, &compiled, &key_of_base)?;
        let source = self.module_source(&data, &documents, &entries, &links);
        let report_text = report_text(module, &report, &documents);
        let fallback = crate::plan::fallback::Documents {
            schemas: documents
                .iter()
                .map(|(k, b)| (k.clone(), std::borrow::Cow::Owned(b.clone())))
                .collect(),
            entries,
            links,
            xsd11: self.version == XsdVersion::V1_1,
        };
        // The module's fallback compiles these documents from memory, by
        // their keys and the links: here first, in the build that compiled
        // the schema, and it must give this set (the same documents in the
        // same namespaces, composed by the same directives), or no module is
        // written. (A build of the program with `xsd11` compiles them with
        // this same code.)
        let (other, other_key) =
            crate::plan::fallback::compile_set_keyed(&fallback).map_err(|e| {
                let why = e
                    .schema_error()
                    .map_or_else(|| e.to_string(), |s| s.to_string());
                format!(
                    "xsd-schema codegen: the schema documents, read from memory by their keys, do \
                     not give this schema: {why}"
                )
            })?;
        let ours = shape(set, |b| key_of_base.get(b).cloned().unwrap_or_default());
        let theirs = shape(&other, |b| other_key.get(b).cloned().unwrap_or_default());
        if ours != theirs {
            return Err(format!(
                "xsd-schema codegen: the schema documents, read from memory by their keys, give \
                 another set than the files: {}",
                first_difference_of_shapes(&ours, &theirs)
            ));
        }
        Ok(Generated {
            source,
            report: report_text,
            watch: watch.into_iter().collect(),
            warnings,
            uncovered: report.uncovered.len(),
            fallback,
            plan: data,
        })
    }

    /// The key of every document of `set`, by its location (`base_uri`):
    /// the location it is named by, resolved against the key of the document
    /// that names it, from the documents given to [`schema`](Self::schema)
    /// (keyed by their paths relative to the crate root) along the
    /// directives, breadth first. So a document is keyed by the path the
    /// documents spell, not by where a link on the way leads, and the keys
    /// resolve against each other as the locations do. A mapped document is
    /// keyed by its `from` (and a relative location in it resolves against
    /// that), a document embedded in this crate by its `embedded:` location.
    fn document_keys(
        &self,
        set: &SchemaSet,
        manifest: &Path,
        root: &Path,
        mapped: &BTreeMap<String, String>,
    ) -> BTreeMap<String, String> {
        let docs = &set.documents;
        let mut key_of: Vec<Option<String>> = vec![None; docs.len()];
        let mut queue = std::collections::VecDeque::new();
        for schema in &self.schemas {
            let canonical = canonical_or_joined(&root.join(schema));
            let key = if schema.is_absolute() {
                lexical_key(schema, manifest, root)
            } else {
                normalize_key(&schema.to_string_lossy().replace('\\', "/"))
            };
            for d in docs.iter().filter(|d| d.base_uri == canonical) {
                let slot = &mut key_of[d.id as usize];
                if slot.is_none() {
                    *slot = Some(key.clone());
                    queue.push_back(d.id as usize);
                }
            }
        }
        while let Some(d) = queue.pop_front() {
            let base = key_of[d].clone().unwrap_or_default();
            for e in &set.composition_edges {
                let Some(t) = e.target_doc.map(|t| t as usize) else {
                    continue;
                };
                if e.source_doc as usize != d || t >= docs.len() || key_of[t].is_some() {
                    continue;
                }
                key_of[t] = Some(edge_key(
                    &docs[t].base_uri,
                    &e.schema_location,
                    &base,
                    manifest,
                    root,
                    mapped,
                ));
                queue.push_back(t);
            }
        }
        let mut out = BTreeMap::new();
        for d in docs {
            if let Some(key) = &key_of[d.id as usize] {
                out.entry(d.base_uri.clone()).or_insert_with(|| key.clone());
            }
        }
        out
    }

    /// The keys of the documents given to [`schema`](Self::schema), in
    /// order: the ones the module's fallback compiles.
    fn entries(&self, root: &Path, keys: &BTreeMap<String, String>) -> Result<Vec<String>, String> {
        let mut entries = Vec::new();
        for schema in &self.schemas {
            let canonical = canonical_or_joined(&root.join(schema));
            let key = keys.get(&canonical).ok_or_else(|| {
                format!(
                    "xsd-schema codegen: internal: {} has no key",
                    schema.display()
                )
            })?;
            entries.push(key.clone());
        }
        Ok(entries)
    }

    /// The absolute target of each used mapping, to the first `from` (in
    /// order) that names it.
    fn mapped_targets(&self, root: &Path, used: &BTreeSet<String>) -> BTreeMap<String, String> {
        let mut out = BTreeMap::new();
        let mut froms: Vec<&(String, PathBuf)> =
            self.maps.iter().filter(|(f, _)| used.contains(f)).collect();
        froms.sort();
        for (from, to) in froms {
            let target = canonical_or_joined(&root.join(to));
            out.entry(target)
                .or_insert_with(|| crate::parser::uri::normalize(without_fragment(from)));
        }
        out
    }

    /// The rewriter of `map_location`: a mapped location to its file.
    fn map_rewriter(&self, root: &Path) -> MapRewriter {
        MapRewriter {
            maps: self
                .maps
                .iter()
                .map(|(from, to)| {
                    (
                        from.clone(),
                        crate::parser::uri::normalize(without_fragment(from)),
                        canonical_or_joined(&root.join(to)),
                    )
                })
                .collect(),
            used: Mutex::new(BTreeSet::new()),
        }
    }

    /// Compile the schema set, reading through the recording loader, and
    /// recording every directive's request (its location as written and the
    /// base URI of the document that writes it).
    fn compile(&self, root: &Path) -> Result<Compiled, String> {
        let recorded = Arc::new(Mutex::new(Recorded::default()));
        let loader = RecordingLoader {
            recorded: Arc::clone(&recorded),
        };
        let mut resolver = SchemaResolver::with_loader(Box::new(loader));
        resolver.catalog_mut().add_xml_catalog();
        let maps = Arc::new(self.map_rewriter(root));
        let maps_in = Arc::clone(&maps);
        let requests = Arc::new(Mutex::new(std::collections::HashSet::new()));
        let requests_in = Arc::clone(&requests);
        resolver.set_location_rewriter(
            move |request: &LocationRequest<'_>, _: &SchemaResolver| -> Option<String> {
                if let Some(kind) = request.kind {
                    lock(&requests_in).insert(Request {
                        location: request.location.to_string(),
                        base_uri: request.base_uri.to_string(),
                        kind,
                        namespace: request.namespace.map(str::to_string),
                    });
                }
                maps_in.rewrite(request)
            },
        );
        let mut builder = SchemaSetBuilder::with_resolver(resolver, self.version);
        for schema in &self.schemas {
            let path = canonical_or_joined(&root.join(schema));
            builder
                .try_add(&path)
                .map_err(|e| format!("xsd-schema codegen: {}: {e}", schema.display()))?;
        }
        let compiled = builder
            .compile()
            .map_err(|e| format!("xsd-schema codegen: the schema does not compile: {e}"))?;
        let set = compiled.into_schema_set();
        let read = std::mem::take(&mut *lock(&recorded));
        let used = std::mem::take(&mut *lock(&maps.used));
        let requests = std::mem::take(&mut *lock(&requests));
        Ok(Compiled {
            set,
            read,
            maps_used: used,
            requests,
        })
    }

    /// Where each directive led this compile: (the key of the document that
    /// writes it, its location as written, the key of the document it read,
    /// or `""` when it read none). A module's fallback follows these, not its
    /// own resolution of the location: the generator reads files, the
    /// fallback reads keys, and the two resolve some spellings differently
    /// (`//`, `\` on Windows, case and links on a file system that folds
    /// them, `%XX`, a `#` in a file name, a file that is missing here).
    fn links(
        &self,
        root: &Path,
        compiled: &Compiled,
        key_of_base: &BTreeMap<String, String>,
    ) -> Result<Vec<(String, String, String)>, String> {
        // The generator's resolver, asked again: the same rewriter, the same
        // resolution, so each request resolves to what it resolved to.
        let mut resolver = SchemaResolver::with_loader(Box::new(EmbeddedLoader::new()));
        let maps = self.map_rewriter(root);
        resolver.set_location_rewriter(
            move |request: &LocationRequest<'_>, _: &SchemaResolver| -> Option<String> {
                maps.rewrite(request)
            },
        );
        // A document's identity (its canonical location), to its key.
        let mut key_of_identity = BTreeMap::new();
        for d in &compiled.set.documents {
            if let Some(key) = key_of_base.get(&d.base_uri) {
                key_of_identity.insert(
                    crate::parser::resolver::document_identity(&d.base_uri),
                    key.clone(),
                );
            }
        }
        let mut links = BTreeSet::new();
        for r in &compiled.requests {
            let Some(source) = key_of_base.get(&r.base_uri) else {
                return Err(format!(
                    "xsd-schema codegen: internal: no key for {}, which names {}",
                    r.base_uri, r.location
                ));
            };
            let target = resolver
                .directive_target(
                    &r.location,
                    &r.base_uri,
                    Some(r.kind),
                    r.namespace.as_deref(),
                )
                .ok()
                .map(|t| crate::parser::resolver::document_identity(&t))
                .and_then(|identity| key_of_identity.get(&identity).cloned())
                .unwrap_or_default();
            links.insert((source.clone(), r.location.clone(), target));
        }
        // One location in one document leads to one document.
        let all: Vec<(String, String, String)> = links.into_iter().collect();
        for pair in all.windows(2) {
            if pair[0].0 == pair[1].0 && pair[0].1 == pair[1].1 {
                return Err(format!(
                    "xsd-schema codegen: {} names {} twice, and it led to two documents ({} and {})",
                    pair[0].0, pair[0].1, pair[0].2, pair[1].2
                ));
            }
        }
        Ok(all)
    }

    /// The generated module's text.
    fn module_source(
        &self,
        data: &PlanData,
        documents: &[(String, Vec<u8>)],
        entries: &[String],
        links: &[(String, String, String)],
    ) -> String {
        let mut h = Fnv::new();
        for (key, bytes) in documents {
            h.eat(key.as_bytes());
            h.eat(&[0]);
            h.eat(&(bytes.len() as u64).to_le_bytes());
            h.eat(bytes);
        }
        let version = match self.version {
            XsdVersion::V1_0 => crate::plan::abi::XSD10,
            XsdVersion::V1_1 => crate::plan::abi::XSD11,
        };
        let mut out = String::new();
        let _ = writeln!(
            out,
            "// auto-generated: \"xsd-schema {}\" (validation tables; do not edit)",
            env!("CARGO_PKG_VERSION")
        );
        let _ = writeln!(out, "// schemas: {:016x}", h.finish());
        let _ = writeln!(
            out,
            "const _: () = __xsd_plan::abi_check({});",
            str_literal(&format!("{}{version}", crate::plan::abi::ABI))
        );
        emit_tables(data, "__xsd_plan", &mut out);
        out.push_str(
            "#[doc(hidden)]\n#[allow(dead_code, unreachable_pub)]\npub static SCHEMAS: &[(&str, &[u8])] = &[\n",
        );
        for (key, bytes) in documents {
            let _ = writeln!(out, "    ({}, {}),", str_literal(key), byte_string(bytes));
        }
        out.push_str("];\n");
        let entries: Vec<String> = entries.iter().map(|e| str_literal(e)).collect();
        let links: Vec<String> = links
            .iter()
            .map(|(source, location, target)| {
                format!(
                    "({}, {}, {})",
                    str_literal(source),
                    str_literal(location),
                    str_literal(target)
                )
            })
            .collect();
        let _ = write!(
            out,
            "{}",
            MODULE_ITEMS
                .replace("@ENTRIES@", &entries.join(", "))
                .replace("@LINKS@", &links.join(", "))
                .replace(
                    "@XSD11@",
                    if self.version == XsdVersion::V1_1 {
                        "true"
                    } else {
                        "false"
                    }
                )
        );
        out
    }
}

/// The module's functions and what they read, after the tables and the
/// documents. Thin wrappers: everything they do is the crate's code, so that
/// a fix there reaches a module without generating it again. Every path
/// starts at `::std` (the edition 2015 reads `::std` at the crate root, where
/// the prelude puts it) or at the module's `__xsd_plan`, so that a crate
/// without the implicit prelude can include a module too.
const MODULE_ITEMS: &str = r#"// Every thread reads the tables at once.
const _: () = __xsd_plan::assert_sync(&PLAN);
#[doc(hidden)]
#[allow(dead_code, unreachable_pub)]
pub static MODULE: __xsd_plan::Module =
    __xsd_plan::Module::new(&PLAN, SCHEMAS, &[@ENTRIES@], &[@LINKS@], @XSD11@);
::std::thread_local! {
    static FALLBACK: __xsd_plan::Fallback = const { __xsd_plan::Fallback::new() };
}
/// Checks `input` against this module's tables alone.
///
/// `Verdict::Valid` only for a document the dynamic validator accepts,
/// `Verdict::Unknown` for every other: it means "ask the dynamic validator",
/// not "invalid". Touches no `SchemaSet`. `scratch` holds buffers for the
/// next call: keep one per thread or task (any module's will do).
#[allow(dead_code, unreachable_pub)]
#[inline]
pub fn check(input: &[u8], scratch: &mut __xsd_plan::Scratch) -> __xsd_plan::Verdict {
    __xsd_plan::check(PLAN, input, scratch)
}
/// Validates `input`: `Ok` exactly when the dynamic validator accepts it.
///
/// Runs `check`, and for a document it does not answer `Valid`, the dynamic
/// validator over this thread's `SchemaSet`, compiled from the embedded
/// schema documents on its first use in the thread. The verdict is validity
/// as the module's XSD version defines it: the validator's default flags,
/// and for XSD 1.1 also the evaluation of assertions. For other flags, build
/// a validator over `with_schema_set`.
///
/// # Errors
///
/// `ValidateError::Invalid` with the dynamic validator's errors for a
/// document it refuses, `ValidateError::Drive` for one it could not read to
/// the end (not well-formed XML), `ValidateError::Schema` when this build
/// cannot compile the module's schema.
#[allow(dead_code, unreachable_pub)]
pub fn validate(input: &[u8]) -> ::std::result::Result<(), __xsd_plan::ValidateError> {
    __xsd_plan::validate(&FALLBACK, &MODULE, input)
}
/// Calls `f` with this thread's `SchemaSet`, the one `validate` falls back to.
///
/// The set is compiled from the embedded schema documents on its first use
/// in the thread, for a caller that wants more than a verdict (typed values,
/// other flags or limits).
///
/// # Errors
///
/// `SchemaUnavailable` when this build cannot compile the module's schema.
#[allow(dead_code, unreachable_pub)]
pub fn with_schema_set<R>(
    f: impl ::std::ops::FnOnce(&__xsd_plan::SchemaSet) -> R,
) -> ::std::result::Result<R, __xsd_plan::SchemaUnavailable> {
    __xsd_plan::with_schema_set(&FALLBACK, &MODULE, f)
}
"#;

/// The documents of a set, as (key, target namespace) with how many times
/// each is in it (a chameleon include adds one per namespace), and its
/// directives, as (key of the source, key of the target, kind) with their
/// counts: what two sets must share to be the same set as a module's fallback
/// sees it.
type Shape = (
    BTreeMap<(String, String), usize>,
    BTreeMap<(String, String, String), usize>,
);

fn shape(set: &SchemaSet, key: impl Fn(&str) -> String) -> Shape {
    let mut documents = BTreeMap::new();
    for d in &set.documents {
        let ns = d
            .target_namespace
            .map(|n| set.name_table.resolve(n))
            .unwrap_or_default();
        *documents.entry((key(&d.base_uri), ns)).or_default() += 1;
    }
    let mut edges = BTreeMap::new();
    for e in &set.composition_edges {
        let of = |id: Option<u32>| {
            id.and_then(|i| set.documents.get(i as usize))
                .map(|d| key(&d.base_uri))
                .unwrap_or_default()
        };
        *edges
            .entry((
                of(Some(e.source_doc)),
                of(e.target_doc),
                format!("{:?}", e.kind),
            ))
            .or_default() += 1;
    }
    (documents, edges)
}

/// What differs first between two shapes, in words.
fn first_difference_of_shapes(ours: &Shape, theirs: &Shape) -> String {
    for ((key, ns), n) in &ours.0 {
        let m = theirs
            .0
            .get(&(key.clone(), ns.clone()))
            .copied()
            .unwrap_or(0);
        if m != *n {
            return format!("{key} (namespace {ns:?}) is in it {m} times, not {n}");
        }
    }
    for ((key, ns), m) in &theirs.0 {
        if !ours.0.contains_key(&(key.clone(), ns.clone())) {
            return format!("{key} (namespace {ns:?}) is in it {m} times, not 0");
        }
    }
    for ((from, to, kind), n) in &ours.1 {
        let m = theirs
            .1
            .get(&(from.clone(), to.clone(), kind.clone()))
            .copied()
            .unwrap_or(0);
        if m != *n {
            return format!("the {kind} of {to} in {from} is in it {m} times, not {n}");
        }
    }
    for ((from, to, kind), m) in &theirs.1 {
        if !ours
            .1
            .contains_key(&(from.clone(), to.clone(), kind.clone()))
        {
            return format!("the {kind} of {to} in {from} is in it {m} times, not 0");
        }
    }
    "the directives differ".to_string()
}

/// Rust's keywords, strict and reserved: no module name.
const KEYWORDS: [&str; 52] = [
    "as", "break", "const", "continue", "crate", "else", "enum", "extern", "false", "fn", "for",
    "if", "impl", "in", "let", "loop", "match", "mod", "move", "mut", "pub", "ref", "return",
    "self", "Self", "static", "struct", "super", "trait", "true", "type", "unsafe", "use", "where",
    "while", "async", "await", "dyn", "abstract", "become", "box", "do", "final", "macro",
    "override", "priv", "typeof", "unsized", "virtual", "yield", "try", "gen",
];

/// The report text.
fn report_text(module: &str, report: &BuildReport, documents: &[(String, Vec<u8>)]) -> String {
    let mut out = String::new();
    let _ = writeln!(out, "xsd-schema codegen report: module {module}");
    let _ = writeln!(out, "\nschema documents ({}):", documents.len());
    for (key, bytes) in documents {
        let _ = writeln!(out, "  {key} ({} bytes)", bytes.len());
    }
    let _ = writeln!(
        out,
        "\nnot covered ({}): a document that needs one of these is left to the dynamic validator",
        report.uncovered.len()
    );
    for line in &report.uncovered {
        let _ = writeln!(out, "  {line}");
    }
    let _ = writeln!(
        out,
        "\npattern steps: {} with a table, {} without:",
        report.patterns_built,
        report.patterns_refused.len()
    );
    for line in &report.patterns_refused {
        let _ = writeln!(out, "  {line}");
    }
    out
}

/// A 64-bit FNV-1a hash: stable, not for security.
pub(crate) struct Fnv(u64);

impl Fnv {
    pub(crate) fn new() -> Self {
        Fnv(0xcbf2_9ce4_8422_2325)
    }

    pub(crate) fn eat(&mut self, bytes: &[u8]) {
        for &b in bytes {
            self.0 = (self.0 ^ u64::from(b)).wrapping_mul(0x0000_0100_0000_01b3);
        }
    }

    pub(crate) fn finish(&self) -> u64 {
        self.0
    }
}

/// Whether a location names a remote document (a scheme other than `file:`
/// and `embedded:`).
fn is_remote(location: &str) -> bool {
    match crate::parser::uri::scheme(location) {
        None => false,
        Some(s) => {
            !(s.eq_ignore_ascii_case("file") || s.eq_ignore_ascii_case("embedded"))
                // A drive letter is no scheme.
                && s.len() > 1
        }
    }
}

/// A path in its canonical form when it exists, else as given.
fn canonical_or_joined(path: &Path) -> String {
    std::fs::canonicalize(path)
        .unwrap_or_else(|_| path.to_path_buf())
        .to_string_lossy()
        .into_owned()
}

/// The key of a local document: its path relative to the crate root, with
/// `/` between the parts (`..` for a document outside the root).
fn relative_key(path: &Path, root: &Path) -> String {
    let parts = |p: &Path| -> Vec<String> {
        p.components()
            .filter(|c| !matches!(c, Component::CurDir))
            .map(|c| c.as_os_str().to_string_lossy().into_owned())
            .collect()
    };
    let (p, r) = (parts(path), parts(root));
    let common = p.iter().zip(&r).take_while(|(a, b)| a == b).count();
    let mut out: Vec<String> = std::iter::repeat_n("..".to_string(), r.len() - common).collect();
    out.extend(p[common..].iter().cloned());
    out.join("/")
}

/// The key of a document at `target` (its location in the set), named by
/// `written` (a directive's `schemaLocation` as written; empty for an import
/// the catalog supplied the location of) in the document keyed `base`.
fn edge_key(
    target: &str,
    written: &str,
    base: &str,
    manifest: &Path,
    root: &Path,
    mapped: &BTreeMap<String, String>,
) -> String {
    use crate::parser::uri;
    if target.starts_with("embedded://") {
        return target.to_string();
    }
    let target_path = uri::file_uri_to_path(target).unwrap_or_else(|| PathBuf::from(target));
    let canonical = canonical_or_joined(&target_path);
    if let Some(from) = mapped.get(&canonical) {
        return from.clone();
    }
    let written = written
        .split('#')
        .next()
        .unwrap_or_default()
        .replace('\\', "/");
    if written.is_empty() {
        return relative_key(Path::new(&canonical), root);
    }
    if uri::scheme(&written).is_some() {
        return match uri::file_uri_to_path(&written) {
            Some(path) => lexical_key(&path, manifest, root),
            None => uri::normalize(&written),
        };
    }
    if Path::new(&written).is_absolute() {
        return lexical_key(Path::new(&written), manifest, root);
    }
    if uri::scheme(base).is_some() {
        return uri::normalize(&uri::resolve(base, &written));
    }
    match base.rsplit_once('/') {
        Some((dir, _)) => normalize_key(&format!("{dir}/{written}")),
        None => normalize_key(&written),
    }
}

/// A relative key with `.` dropped and each `..` cancelling the part before
/// it; a leading `..` stays.
fn normalize_key(key: &str) -> String {
    let mut parts: Vec<&str> = Vec::new();
    for part in key.split('/') {
        match part {
            "" | "." => {}
            ".." if parts.last().is_some_and(|p| *p != "..") => {
                parts.pop();
            }
            _ => parts.push(part),
        }
    }
    parts.join("/")
}

/// The key of an absolute path: relative to the crate root as given, or as
/// its canonical form, whichever holds it; else relative to the root with
/// `..`.
fn lexical_key(path: &Path, manifest: &Path, root: &Path) -> String {
    let path = crate::parser::resolver::normalize_path(path);
    for base in [
        crate::parser::resolver::normalize_path(manifest),
        root.to_path_buf(),
    ] {
        if let Ok(rest) = path.strip_prefix(&base) {
            return relative_key(rest, Path::new(""));
        }
    }
    relative_key(&path, manifest)
}

/// `location` without its `#fragment`.
fn without_fragment(location: &str) -> &str {
    location.split('#').next().unwrap_or(location)
}

/// The modules this process (a build script) generated.
static WRITTEN: Mutex<BTreeSet<String>> = Mutex::new(BTreeSet::new());

/// One module per name and build script: a second would overwrite the first.
/// Names are lower case, so equal names are the only ones a file system that
/// ignores case takes for one file.
fn claim_module(module: &str) -> Result<(), String> {
    if lock(&WRITTEN).insert(module.to_ascii_lowercase()) {
        Ok(())
    } else {
        Err(format!(
            "xsd-schema codegen: the module {module} is generated twice by this build script"
        ))
    }
}

/// Whether `name` is a device name of Windows (`con`, `prn`, `aux`, `nul`,
/// `com0`–`com9`, `lpt0`–`lpt9`), which no file there may be called.
fn is_device_name(name: &str) -> bool {
    matches!(name, "con" | "prn" | "aux" | "nul")
        || (name.len() == 4
            && (name.starts_with("com") || name.starts_with("lpt"))
            && name.as_bytes()[3].is_ascii_digit())
}

/// `text` on one line: every control character (a line break would end a
/// Cargo directive and start another) as a space.
fn one_line(text: &str) -> String {
    text.chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect()
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// The locations `map_location` maps, each `(from, from normalized, the
/// file)`, and the `from`s a compile used.
struct MapRewriter {
    maps: Vec<(String, String, String)>,
    used: Mutex<BTreeSet<String>>,
}

impl MapRewriter {
    /// The file a mapped location is read from. A fragment names a part of
    /// a document, not another one: it takes no part in the comparison (nor
    /// in the key the document is embedded under).
    fn rewrite(&self, request: &LocationRequest<'_>) -> Option<String> {
        let location = without_fragment(request.location);
        let normalized =
            crate::parser::uri::scheme(location).map(|_| crate::parser::uri::normalize(location));
        let (from, _, to) = self.maps.iter().find(|(from, norm, _)| {
            location == without_fragment(from) || normalized.as_deref() == Some(norm.as_str())
        })?;
        lock(&self.used).insert(from.clone());
        Some(to.clone())
    }
}

/// One compile of the generator: the set, the documents read, the mapped
/// locations used, the directives' requests.
struct Compiled {
    set: SchemaSet,
    read: Recorded,
    maps_used: BTreeSet<String>,
    requests: std::collections::HashSet<Request>,
}

/// A directive's request to the location rewriter.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct Request {
    location: String,
    base_uri: String,
    kind: crate::schema::composition::CompositionEdgeKind,
    namespace: Option<String>,
}

/// What the loader read.
#[derive(Debug, Default)]
struct Recorded {
    /// Each document read, by the location it was read from: its bytes as
    /// they are in the file.
    documents: BTreeMap<String, Vec<u8>>,
}

/// The generator's loader: local files and the crate's embedded documents
/// only, each recorded with its bytes.
#[derive(Debug)]
struct RecordingLoader {
    recorded: Arc<Mutex<Recorded>>,
}

impl SchemaLoader for RecordingLoader {
    fn load(&self, location: &str) -> SchemaResult<String> {
        if location.starts_with("embedded://") {
            let text = EmbeddedLoader::new().load(location)?;
            lock(&self.recorded)
                .documents
                .insert(location.to_string(), text.clone().into_bytes());
            return Ok(text);
        }
        if is_remote(location) && crate::parser::uri::file_uri_to_path(location).is_none() {
            return Err(SchemaError::resolution(format!(
                "a build script does not fetch {location}: map it to a file with \
                 `Configuration::map_location`"
            )));
        }
        let path = crate::parser::uri::file_uri_to_path(location)
            .unwrap_or_else(|| PathBuf::from(location));
        let bytes = std::fs::read(&path).map_err(|e| {
            SchemaError::resolution(format!("Failed to read file '{location}': {e}"))
        })?;
        let text = decode_xml_bytes(bytes.clone())?;
        lock(&self.recorded)
            .documents
            .insert(location.to_string(), bytes);
        Ok(text)
    }

    fn can_load(&self, _location: &str) -> bool {
        true
    }
}

#[cfg(test)]
mod tests;
