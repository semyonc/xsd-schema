//! The dynamic validator behind a generated module: the `SchemaSet` compiled
//! from the schema documents the module embeds, once per thread, on first
//! need, through a loader that reads those documents and nothing else.
//!
//! A generated module calls the functions here ([`validate`],
//! [`with_schema_set`]) with its own [`Module`] and its own thread-local
//! [`Fallback`]; everything they do is this crate's code, so that a fix here
//! reaches every module without generating it again.

use std::borrow::Cow;
use std::cell::{OnceCell, RefCell};
use std::collections::{BTreeSet, HashMap};
use std::sync::{Arc, Mutex, OnceLock};
use std::thread::LocalKey;

use crate::builder::SchemaSetBuilder;
use crate::compiler::substitution::SubstitutionGroupMap;
use crate::error::{SchemaError, SchemaResult};
use crate::parser::resolver::{
    decode_xml_bytes, LocationRequest, ResolverConfig, SchemaLoader, SchemaResolver,
};
use crate::schema::model::XsdVersion;
use crate::schema::SchemaSet;
use crate::validation::runtime::{PreparedContentModels, ValidationRuntime};
use crate::validation::{
    drive_quick_xml_bytes, CollectingValidationSink, DriveError, SchemaValidator, SchemaValidity,
    ValidationError, ValidationFlags, ValidationWarning,
};

use super::interp::{check, Scratch, Verdict};
use super::model::PlanRef;

/// What a generated module hands to this crate: its tables, the schema
/// documents it embeds (by key), the keys of the documents its build script
/// named, where each directive led the generator (the key of the document
/// that writes it, its location as written, the key of the document it read
/// or `""`), and its XSD version; and, once a thread of the
/// process has compiled them, whether they compile in this build. Written by
/// the generator; not for other code.
#[doc(hidden)]
#[derive(Debug)]
pub struct Module {
    plan: &'static PlanRef<'static>,
    schemas: &'static [(&'static str, &'static [u8])],
    entries: &'static [&'static str],
    links: &'static [(&'static str, &'static str, &'static str)],
    xsd11: bool,
    /// Whether the documents compile in this build: the same for every
    /// thread (the documents and the engine do not change while the program
    /// runs).
    outcome: OnceLock<Result<(), SchemaUnavailable>>,
}

impl Module {
    /// The module's description, as the generator writes it.
    pub const fn new(
        plan: &'static PlanRef<'static>,
        schemas: &'static [(&'static str, &'static [u8])],
        entries: &'static [&'static str],
        links: &'static [(&'static str, &'static str, &'static str)],
        xsd11: bool,
    ) -> Self {
        Module {
            plan,
            schemas,
            entries,
            links,
            xsd11,
            outcome: OnceLock::new(),
        }
    }

    /// The module's documents as [`Documents`].
    fn documents(&self) -> Documents {
        Documents {
            schemas: self
                .schemas
                .iter()
                .map(|&(key, bytes)| (key.to_string(), Cow::Borrowed(bytes)))
                .collect(),
            entries: self.entries.iter().map(|e| e.to_string()).collect(),
            links: self
                .links
                .iter()
                .map(|&(source, location, target)| {
                    (source.to_string(), location.to_string(), target.to_string())
                })
                .collect(),
            xsd11: self.xsd11,
        }
    }
}

/// A compile-time check that `T` is `Sync`: a generated module asserts it of
/// its tables, which every thread of a program reads at once.
#[doc(hidden)]
pub const fn assert_sync<T: ?Sized + Sync>(_: &T) {}

/// The schema documents of a module, owned or borrowed: what
/// [`Compiled::compile`] reads. The harness builds one from a schema set it
/// compiled itself; a generated module's [`Module`] gives one.
#[doc(hidden)]
#[derive(Clone, Debug, Default)]
pub struct Documents {
    /// Every document, by key: a path relative to the crate root (`/`
    /// between parts, `..` where it is outside), or an absolute URI.
    pub schemas: Vec<(String, Cow<'static, [u8]>)>,
    /// The keys of the documents to compile, in order.
    pub entries: Vec<String>,
    /// Where each directive led the generator: (the key of the document
    /// that writes it, its location as written, the key of the document it
    /// read, or `""` when it read none). The fallback follows these rather
    /// than resolve the locations itself, since a file system resolves some
    /// spellings otherwise than a URI does.
    pub links: Vec<(String, String, String)>,
    /// XSD 1.1 (else 1.0).
    pub xsd11: bool,
}

/// The URI scheme a relative key is read under: no loader of any other kind
/// knows it, and a relative location resolves against such a URI as a
/// relative key does against another, so the documents find each other
/// without the file system.
const SCHEME: &str = "xsd-schema-module";

/// The run-time locations of keys.
struct Locations {
    /// `_/` repeated: as many directories above every relative key as its
    /// leading `..` need, so that resolving one never climbs out of the
    /// path (where RFC 3986 would drop the `..`).
    above: String,
}

impl Locations {
    fn new<'a>(keys: impl Iterator<Item = &'a str>) -> Self {
        let depth = keys
            .filter(|k| crate::parser::uri::scheme(k).is_none())
            .map(|k| k.split('/').take_while(|p| *p == "..").count())
            .max()
            .unwrap_or(0);
        Locations {
            above: "_/".repeat(depth),
        }
    }

    /// The location a document with `key` is loaded under.
    fn of(&self, key: &str) -> String {
        if crate::parser::uri::scheme(key).is_some() {
            if key.starts_with("embedded://") {
                return key.to_string();
            }
            return crate::parser::uri::normalize(key);
        }
        crate::parser::uri::normalize(&format!("{SCHEME}:///{}{key}", self.above))
    }
}

/// The loader of a [`Compiled`] set: the module's documents by run-time
/// location, and nothing else. It records what it served.
#[derive(Debug)]
struct MemoryLoader {
    documents: HashMap<String, (usize, Cow<'static, [u8]>)>,
    served: Arc<Mutex<BTreeSet<usize>>>,
}

impl SchemaLoader for MemoryLoader {
    fn load(&self, location: &str) -> SchemaResult<String> {
        let Some((index, bytes)) = self.documents.get(location) else {
            return Err(SchemaError::resolution(format!(
                "{location} is not one of the schema documents the validation module embeds"
            )));
        };
        let text = decode_xml_bytes(bytes.to_vec())?;
        lock(&self.served).insert(*index);
        Ok(text)
    }

    fn can_load(&self, _location: &str) -> bool {
        true
    }
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// The flags of a module's dynamic validator, and so the verdict its
/// `validate` gives and its `check`'s `Valid` implies: validity as the
/// module's XSD version defines it. The defaults, and for an XSD 1.1 module
/// the evaluation of assertions (`xs:assert`), which the defaults leave out.
/// (The harness judges plans by it too.)
#[doc(hidden)]
pub fn module_flags(xsd11: bool) -> ValidationFlags {
    #[cfg(feature = "xsd11")]
    if xsd11 {
        return ValidationFlags::default() | ValidationFlags::PROCESS_ASSERTIONS;
    }
    let _ = xsd11;
    ValidationFlags::default()
}

/// A module's dynamic validator: the set compiled from its documents and
/// what a [`SchemaValidator`] prepares for it once (substitution groups,
/// content models), kept apart from the set so that both can live in one
/// thread-local value.
#[doc(hidden)]
pub struct Compiled {
    set: SchemaSet,
    subst_groups: Option<SubstitutionGroupMap>,
    content_models: PreparedContentModels,
    flags: ValidationFlags,
    #[cfg(feature = "xsd11")]
    assertion_source: crate::validation::validator::AssertionSource,
    #[cfg(feature = "xsd11")]
    facts: crate::validation::runtime::PreparedSchemaFacts,
}

impl std::fmt::Debug for Compiled {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Compiled")
            .field("documents", &self.set.documents.len())
            .field("flags", &self.flags)
            .finish_non_exhaustive()
    }
}

impl Compiled {
    /// Compile `documents` as the generator compiled them: the same loader
    /// rules (the documents and nothing else, the crate's catalog for the
    /// XML namespace), the entries in their order, the XSD version. Fails
    /// when the set does not compile in this build, or when it reads other
    /// documents than those given (so it would not be the generator's set).
    pub fn compile(documents: &Documents) -> Result<Self, SchemaUnavailable> {
        let set = compile_set(documents)?;
        let validator = SchemaValidator::new(&set, module_flags(documents.xsd11));
        // Every field by name: a field added to the validator does not
        // compile here until the run below passes it on.
        let SchemaValidator {
            schema_set: _,
            subst_groups,
            content_models,
            flags,
            #[cfg(feature = "xsd11")]
            assertion_source,
            #[cfg(feature = "xsd11")]
            facts,
        } = validator;
        Ok(Compiled {
            set,
            subst_groups,
            content_models,
            flags,
            #[cfg(feature = "xsd11")]
            assertion_source,
            #[cfg(feature = "xsd11")]
            facts,
        })
    }

    /// The compiled set.
    pub fn schema_set(&self) -> &SchemaSet {
        &self.set
    }

    /// The dynamic validator's verdict on `input`, as
    /// [`SchemaValidator::start_run`] and `drive_quick_xml_bytes` give it,
    /// with the module's flags.
    pub fn dynamic(&self, input: &[u8]) -> Result<(), ValidateError> {
        let (mut errors, mut warnings) = (Vec::new(), Vec::new());
        let sink = CollectingValidationSink {
            errors: &mut errors,
            warnings: &mut warnings,
        };
        // What `SchemaValidator::start_run` does, over the parts kept here.
        let mut runtime = ValidationRuntime::new(
            &self.set,
            &self.subst_groups,
            &self.content_models,
            self.flags,
            sink,
            #[cfg(feature = "xsd11")]
            self.assertion_source,
            #[cfg(feature = "xsd11")]
            self.facts,
        );
        let outcome = drive_quick_xml_bytes(input, &mut runtime, &self.set);
        drop(runtime);
        match outcome {
            Ok(o) if errors.is_empty() && o.root_validity == Some(SchemaValidity::Valid) => Ok(()),
            Ok(o) => Err(ValidateError::Invalid(Invalid {
                errors,
                warnings,
                root_validity: o.root_validity,
            })),
            Err(e) => Err(ValidateError::Drive(e)),
        }
    }

    /// `check` over `plan`, then, unless it answers `Valid`, the dynamic
    /// validator.
    pub fn validate(
        &self,
        plan: PlanRef<'_>,
        input: &[u8],
        scratch: &mut Scratch,
    ) -> Result<(), ValidateError> {
        if check(plan, input, scratch) == Verdict::Valid {
            return Ok(());
        }
        self.dynamic(input)
    }
}

/// Compile the set of `documents` (see [`Compiled::compile`]).
pub(crate) fn compile_set(documents: &Documents) -> Result<SchemaSet, SchemaUnavailable> {
    compile_set_keyed(documents).map(|(set, _)| set)
}

/// [`compile_set`], with the key of each location the set's documents are
/// loaded under.
pub(crate) fn compile_set_keyed(
    documents: &Documents,
) -> Result<(SchemaSet, HashMap<String, String>), SchemaUnavailable> {
    let at = Locations::new(documents.schemas.iter().map(|(k, _)| k.as_str()));
    let served = Arc::new(Mutex::new(BTreeSet::new()));
    let mut by_location = HashMap::new();
    for (i, (key, bytes)) in documents.schemas.iter().enumerate() {
        if by_location.insert(at.of(key), (i, bytes.clone())).is_some() {
            return Err(SchemaUnavailable::documents(format!(
                "two schema documents are read from one location ({key})"
            )));
        }
    }
    let loader = MemoryLoader {
        documents: by_location,
        served: Arc::clone(&served),
    };
    // The loader fetches nothing: an `http:` or `https:` location is one of
    // the documents (a mapped one, or one it names) or is refused, so the
    // resolver may hand such locations to it.
    let config = ResolverConfig {
        allow_network: true,
        ..ResolverConfig::default()
    };
    let mut resolver = SchemaResolver::with_config_and_loader(config, Box::new(loader));
    resolver.catalog_mut().add_xml_catalog();
    // Each directive leads where it led the generator: to the location of
    // the key it read, or, when it read nothing, to a location no document
    // has. A directive the links do not name (none, for a module the
    // generator wrote) is resolved as a URI.
    let key_of_location: HashMap<String, String> = documents
        .schemas
        .iter()
        .map(|(k, _)| (at.of(k), k.clone()))
        .collect();
    let links: HashMap<(String, String), String> = documents
        .links
        .iter()
        .map(|(source, location, target)| {
            let to = if target.is_empty() {
                format!("{SCHEME}:unread")
            } else {
                at.of(target)
            };
            ((source.clone(), location.clone()), to)
        })
        .collect();
    resolver.set_location_rewriter(
        move |request: &LocationRequest<'_>, _: &SchemaResolver| -> Option<String> {
            request.kind?;
            let source = key_of_location.get(request.base_uri)?;
            links
                .get(&(source.clone(), request.location.to_string()))
                .cloned()
        },
    );
    let version = if documents.xsd11 {
        XsdVersion::V1_1
    } else {
        XsdVersion::V1_0
    };
    let mut builder = SchemaSetBuilder::with_resolver(resolver, version);
    for entry in &documents.entries {
        builder
            .try_add(&at.of(entry))
            .map_err(SchemaUnavailable::schema)?;
    }
    let set = builder
        .compile()
        .map_err(SchemaUnavailable::schema)?
        .into_schema_set();
    // The generator's set read every embedded document (they are what it
    // read), so this one must too: otherwise it is another set.
    let served = std::mem::take(&mut *lock(&served));
    if let Some((key, _)) = documents
        .schemas
        .iter()
        .enumerate()
        .find(|(i, _)| !served.contains(i))
        .map(|(_, d)| d)
    {
        return Err(SchemaUnavailable::documents(format!(
            "the schema documents compile to another set than the generator's: {key} is not read"
        )));
    }
    let keys = documents
        .schemas
        .iter()
        .map(|(k, _)| (at.of(k), k.clone()))
        .collect();
    Ok((set, keys))
}

/// The per-thread state of one generated module: its compiled set, built on
/// first need, and the scratch `validate` checks with. One per module and
/// thread (a `thread_local!` of the module); not for other code.
#[doc(hidden)]
#[derive(Debug)]
pub struct Fallback {
    compiled: OnceCell<Result<Compiled, SchemaUnavailable>>,
    scratch: RefCell<Option<Scratch>>,
}

impl Default for Fallback {
    fn default() -> Self {
        Self::new()
    }
}

impl Fallback {
    /// Nothing compiled yet.
    pub const fn new() -> Self {
        Fallback {
            compiled: OnceCell::new(),
            scratch: RefCell::new(None),
        }
    }

    /// This thread's set, compiled now if this is its first need, unless
    /// the process already knows that the documents do not compile in this
    /// build. (Nothing inside runs the caller's code, so no call of this
    /// thread reaches here again before the cell is set; the process-wide
    /// outcome is not touched here, so this may run inside its
    /// initialization.)
    fn compile_here(&self, module: &Module) -> &Result<Compiled, SchemaUnavailable> {
        self.compiled.get_or_init(|| match module.outcome.get() {
            Some(Err(e)) => Err(e.clone()),
            _ => Compiled::compile(&module.documents()),
        })
    }

    /// This thread's set, for a document the dynamic validator must see; the
    /// process-wide outcome is set from it if no thread has set it yet.
    fn compiled(&self, module: &Module) -> Result<&Compiled, SchemaUnavailable> {
        let here = self.compile_here(module);
        let _ = module
            .outcome
            .get_or_init(|| here.as_ref().map(|_| ()).map_err(Clone::clone));
        here.as_ref().map_err(Clone::clone)
    }

    /// Whether the documents compile in this build, known once for the
    /// process: the first thread to ask compiles its set (and keeps it), the
    /// others wait for its answer and compile nothing.
    fn outcome(&self, module: &Module) -> Result<(), SchemaUnavailable> {
        module
            .outcome
            .get_or_init(|| {
                self.compile_here(module)
                    .as_ref()
                    .map(|_| ())
                    .map_err(Clone::clone)
            })
            .clone()
    }

    fn validate(&self, module: &Module, input: &[u8]) -> Result<(), ValidateError> {
        // The scratch is lent for the check only, which runs none of the
        // caller's code; should it be lent already, a fresh one does.
        let verdict = match self.scratch.try_borrow_mut() {
            Ok(mut slot) => check(*module.plan, input, slot.get_or_insert_with(Scratch::new)),
            Err(_) => check(*module.plan, input, &mut Scratch::new()),
        };
        if verdict == Verdict::Valid {
            // `Ok` says that this build's dynamic validator accepts the
            // document, so this build must have one. With `xsd11` it has: the
            // generator is that build, and it compiled these documents from
            // memory before it wrote the module. Without `xsd11` the
            // documents are compiled by another engine, so the first such
            // answer of the process waits until one thread has compiled them.
            if cfg!(feature = "xsd11") {
                return Ok(());
            }
            return self.outcome(module).map_err(ValidateError::Schema);
        }
        self.compiled(module)
            .map_err(ValidateError::Schema)?
            .dynamic(input)
    }

    fn with_schema_set<R>(
        &self,
        module: &Module,
        f: impl FnOnce(&SchemaSet) -> R,
    ) -> Result<R, SchemaUnavailable> {
        Ok(f(&self.compiled(module)?.set))
    }
}

/// A generated module's `validate`: the module's `check`, and for a document
/// it does not answer `Valid`, this thread's dynamic validator.
///
/// Called from the thread-local of a thread that is being torn down (from
/// the destructor of another thread-local), it compiles a set for this call
/// alone rather than fail.
#[doc(hidden)]
pub fn validate(
    fallback: &'static LocalKey<Fallback>,
    module: &'static Module,
    input: &[u8],
) -> Result<(), ValidateError> {
    if fallback.try_with(|_| ()).is_ok() {
        fallback.with(|f| f.validate(module, input))
    } else {
        Fallback::new().validate(module, input)
    }
}

/// A generated module's `with_schema_set` (see [`validate`] for a thread
/// that is being torn down).
#[doc(hidden)]
pub fn with_schema_set<R>(
    fallback: &'static LocalKey<Fallback>,
    module: &'static Module,
    f: impl FnOnce(&SchemaSet) -> R,
) -> Result<R, SchemaUnavailable> {
    if fallback.try_with(|_| ()).is_ok() {
        fallback.with(|fb| fb.with_schema_set(module, f))
    } else {
        Fallback::new().with_schema_set(module, f)
    }
}

/// Why a generated module's `validate` did not accept a document.
#[derive(Debug)]
#[non_exhaustive]
pub enum ValidateError {
    /// The document is well-formed and not valid: what the dynamic
    /// validator reported.
    Invalid(Invalid),
    /// The dynamic driver stopped: the document is not well-formed XML 1.0
    /// or 1.1 with namespaces (bytes that are not UTF-8 included), it broke
    /// one of the default [`ParseLimits`](crate::xml::ParseLimits), or the
    /// validator could not run ([`DriveError::Validation`]).
    Drive(DriveError),
    /// This build cannot compile the module's schema, so there is no
    /// dynamic validator to ask: the document is neither accepted nor
    /// refused.
    Schema(SchemaUnavailable),
}

impl std::fmt::Display for ValidateError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ValidateError::Invalid(i) => i.fmt(f),
            ValidateError::Drive(e) => e.fmt(f),
            ValidateError::Schema(e) => e.fmt(f),
        }
    }
}

impl std::error::Error for ValidateError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            ValidateError::Invalid(_) => None,
            ValidateError::Drive(e) => Some(e),
            ValidateError::Schema(e) => Some(e),
        }
    }
}

/// The dynamic validator's report on a well-formed document it did not
/// accept: its errors in the order it found them, its warnings, and the
/// validity of the root.
#[derive(Clone, Debug)]
pub struct Invalid {
    errors: Vec<ValidationError>,
    warnings: Vec<ValidationWarning>,
    root_validity: Option<SchemaValidity>,
}

impl Invalid {
    /// The errors, in the order the validator found them. Empty only when
    /// the validator reported none and still did not find the root valid
    /// (see [`root_validity`](Self::root_validity)).
    pub fn errors(&self) -> &[ValidationError] {
        &self.errors
    }

    /// The warnings of the same run.
    pub fn warnings(&self) -> &[ValidationWarning] {
        &self.warnings
    }

    /// The `[validity]` of the root element (`None` without one).
    pub fn root_validity(&self) -> Option<SchemaValidity> {
        self.root_validity
    }

    /// The errors, by value.
    pub fn into_errors(self) -> Vec<ValidationError> {
        self.errors
    }
}

impl std::fmt::Display for Invalid {
    /// The first error; with more, how many.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self.errors.as_slice() {
            [] => write!(
                f,
                "the document is not valid (root validity {:?}, no error reported)",
                self.root_validity
            ),
            [only] => only.fmt(f),
            [first, rest @ ..] => write!(f, "{first} (and {} more errors)", rest.len()),
        }
    }
}

impl std::error::Error for Invalid {}

/// The schema of a generated module does not compile in this build, so it
/// has no dynamic validator here.
///
/// The build script compiled the schema as the `xsd11` build of this crate
/// does; a program built without `xsd11` compiles the embedded documents
/// with its own engine, which may refuse what the other accepted. The
/// outcome is the same on every call of the thread (the documents do not
/// change), and `check` is not affected.
#[derive(Clone, Debug)]
pub struct SchemaUnavailable(Arc<Unavailable>);

#[derive(Debug)]
enum Unavailable {
    Schema(SchemaError),
    Documents(String),
}

impl SchemaUnavailable {
    fn schema(e: SchemaError) -> Self {
        SchemaUnavailable(Arc::new(Unavailable::Schema(e)))
    }

    fn documents(message: String) -> Self {
        SchemaUnavailable(Arc::new(Unavailable::Documents(message)))
    }

    /// The schema error, when the schema does not compile (`None` when it
    /// compiles but reads other documents than the generator's set did).
    pub fn schema_error(&self) -> Option<&SchemaError> {
        match &*self.0 {
            Unavailable::Schema(e) => Some(e),
            Unavailable::Documents(_) => None,
        }
    }
}

impl std::fmt::Display for SchemaUnavailable {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("the validation module's schema does not compile in this build: ")?;
        match &*self.0 {
            Unavailable::Schema(e) => e.fmt(f),
            Unavailable::Documents(m) => f.write_str(m),
        }
    }
}

impl std::error::Error for SchemaUnavailable {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match &*self.0 {
            Unavailable::Schema(e) => Some(e),
            Unavailable::Documents(_) => None,
        }
    }
}

#[cfg(all(test, feature = "plan-build"))]
mod tests {
    use super::*;
    use crate::plan::{build, Verdict};
    use crate::SchemaSetBuilder;

    const SCHEMA: &str = r#"<xs:schema xmlns:xs="http://www.w3.org/2001/XMLSchema">
      <xs:element name="r">
        <xs:complexType>
          <xs:sequence><xs:element name="n" type="xs:positiveInteger" maxOccurs="3"/></xs:sequence>
        </xs:complexType>
      </xs:element>
    </xs:schema>"#;

    /// A schema document both builds refuse: a pattern that is not a
    /// regular expression.
    const BROKEN: &str = r#"<xs:schema xmlns:xs="http://www.w3.org/2001/XMLSchema">
      <xs:element name="r">
        <xs:simpleType><xs:restriction base="xs:string"><xs:pattern value="[a-"/></xs:restriction></xs:simpleType>
      </xs:element>
    </xs:schema>"#;

    fn leak<T: ?Sized>(b: Box<T>) -> &'static T {
        Box::leak(b)
    }

    /// A module whose tables are the plan of `tables` and whose embedded
    /// documents are `documents` (the first one the entry), as a generator
    /// would write it.
    fn module(tables: &str, documents: &[(&str, &str)], xsd11: bool) -> &'static Module {
        let set = SchemaSetBuilder::new()
            .add_source(tables, "tables.xsd")
            .expect("add")
            .compile()
            .expect("compile")
            .into_schema_set();
        let data = leak(Box::new(build(&set).0));
        let plan = leak(Box::new(data.as_ref()));
        let schemas: Vec<(&'static str, &'static [u8])> = documents
            .iter()
            .map(|&(k, t)| {
                let k: &'static str = leak(k.to_string().into_boxed_str());
                let t: &'static [u8] = leak(t.as_bytes().to_vec().into_boxed_slice());
                (k, t)
            })
            .collect();
        let entries: Vec<&'static str> = vec![schemas[0].0];
        leak(Box::new(Module::new(
            plan,
            leak(schemas.into_boxed_slice()),
            leak(entries.into_boxed_slice()),
            &[],
            xsd11,
        )))
    }

    /// The dynamic validator over `schema`, compiled the ordinary way, with
    /// the default flags: `Ok`, or the errors as `[code] message`.
    fn dynamic(schema: &str, input: &[u8]) -> Result<(), Vec<String>> {
        use crate::validation::{drive_quick_xml_bytes, CollectingValidationSink};
        let set = SchemaSetBuilder::new()
            .add_source(schema, "main.xsd")
            .expect("add")
            .compile()
            .expect("compile")
            .into_schema_set();
        let validator = SchemaValidator::new(&set, ValidationFlags::default());
        let (mut errors, mut warnings) = (Vec::new(), Vec::new());
        let mut runtime = validator.start_run(CollectingValidationSink {
            errors: &mut errors,
            warnings: &mut warnings,
        });
        let outcome = drive_quick_xml_bytes(input, &mut runtime, &set);
        drop(runtime);
        match outcome {
            Ok(o) if errors.is_empty() && o.root_validity == Some(SchemaValidity::Valid) => Ok(()),
            Ok(_) => Err(errors.iter().map(|e| e.to_string()).collect()),
            Err(e) => Err(vec![e.to_string()]),
        }
    }

    fn as_strings(r: Result<(), ValidateError>) -> Result<(), Vec<String>> {
        match r {
            Ok(()) => Ok(()),
            Err(ValidateError::Invalid(i)) => {
                Err(i.errors().iter().map(|e| e.to_string()).collect())
            }
            Err(ValidateError::Drive(e)) => Err(vec![e.to_string()]),
            Err(ValidateError::Schema(e)) => panic!("no set: {e}"),
        }
    }

    const INPUTS: [&str; 9] = [
        "<r><n>1</n></r>",
        "<r><n>1</n><n>2</n><n>3</n></r>",
        "<r><n>0</n></r>",
        "<r><n>1</n><n>2</n><n>3</n><n>4</n></r>",
        "<r/>",
        "<r><n>1</n></r",
        "<s/>",
        "<r><n> 7 </n><!-- c --></r>",
        "\u{feff}<r><n>x</n><n>-1</n></r>",
    ];

    #[test]
    fn validate_is_the_dynamic_validators_verdict() {
        let m = module(SCHEMA, &[("main.xsd", SCHEMA)], false);
        let f = Fallback::new();
        for input in INPUTS {
            assert_eq!(
                as_strings(f.validate(m, input.as_bytes())),
                dynamic(SCHEMA, input.as_bytes()),
                "{input}"
            );
        }
    }

    #[test]
    fn a_thread_whose_documents_check_valid_compiles_no_set() {
        let m = module(SCHEMA, &[("main.xsd", SCHEMA)], false);
        let f = Fallback::new();
        let valid = INPUTS[0].as_bytes();
        assert_eq!(check(*m.plan, valid, &mut Scratch::new()), Verdict::Valid);
        assert!(f.validate(m, valid).is_ok());
        // Without `xsd11`, the first `Ok` of the process waits for the set
        // to compile once (in this thread); with it, nothing is compiled.
        assert_eq!(f.compiled.get().is_some(), !cfg!(feature = "xsd11"));
        assert!(f.validate(m, valid).is_ok());
        // Another thread of the same process: no set for a valid document,
        // in either build.
        std::thread::scope(|s| {
            s.spawn(|| {
                let g = Fallback::new();
                assert!(g.validate(m, valid).is_ok());
                assert!(g.compiled.get().is_none());
            });
        });
        assert!(f.validate(m, b"<r/>").is_err());
        assert!(f.compiled.get().is_some());
    }

    /// Without `xsd11`, threads that answer valid documents before the
    /// process knows whether the documents compile wait for one of them to
    /// compile its set: one compile, not one per thread. With `xsd11` none
    /// compiles.
    #[test]
    fn valid_documents_compile_at_most_one_set_in_the_process() {
        let m = module(SCHEMA, &[("main.xsd", SCHEMA)], false);
        let valid = INPUTS[0].as_bytes();
        let barrier = std::sync::Barrier::new(8);
        let compiled = std::sync::atomic::AtomicUsize::new(0);
        std::thread::scope(|s| {
            for _ in 0..8 {
                s.spawn(|| {
                    let f = Fallback::new();
                    barrier.wait();
                    assert!(f.validate(m, valid).is_ok());
                    if f.compiled.get().is_some() {
                        compiled.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                    }
                });
            }
        });
        let expected = if cfg!(feature = "xsd11") { 0 } else { 1 };
        assert_eq!(compiled.into_inner(), expected);
    }

    #[test]
    fn a_schema_that_does_not_compile_here_is_an_error_on_every_call() {
        // Tables that answer `Valid`, documents this build refuses: the case
        // of a schema the generator's build accepts and this one does not.
        let m = module(SCHEMA, &[("main.xsd", BROKEN)], false);
        let f = Fallback::new();
        let valid = INPUTS[0].as_bytes();
        let invalid = INPUTS[2].as_bytes();
        for _ in 0..2 {
            match f.validate(m, invalid) {
                Err(ValidateError::Schema(e)) => {
                    assert!(e.schema_error().is_some());
                    assert!(
                        e.to_string().contains("does not compile in this build"),
                        "{e}"
                    );
                }
                other => panic!("{other:?}"),
            }
            assert!(f.with_schema_set(m, |_| ()).is_err());
            // Without `xsd11` no document is accepted either: there is no
            // validator to accept it. (With `xsd11` the generator has
            // compiled these documents itself, so this cannot happen.)
            let r = f.validate(m, valid);
            if cfg!(feature = "xsd11") {
                assert!(r.is_ok());
            } else {
                assert!(matches!(r, Err(ValidateError::Schema(_))), "{r:?}");
            }
            // `check` is the tables alone.
            assert_eq!(check(*m.plan, valid, &mut Scratch::new()), Verdict::Valid);
        }
        // Another thread takes the process's outcome: no compile of its own.
        std::thread::scope(|s| {
            s.spawn(|| {
                let g = Fallback::new();
                assert!(matches!(
                    g.validate(m, invalid),
                    Err(ValidateError::Schema(_))
                ));
            });
        });
    }

    #[test]
    fn documents_that_do_not_all_take_part_are_another_set() {
        // `other.xsd` is embedded but nothing names it.
        let m = module(
            SCHEMA,
            &[("main.xsd", SCHEMA), ("other.xsd", SCHEMA)],
            false,
        );
        match Fallback::new().validate(m, b"<r/>") {
            Err(ValidateError::Schema(e)) => {
                assert!(e.schema_error().is_none());
                assert!(e.to_string().contains("other.xsd is not read"), "{e}");
            }
            other => panic!("{other:?}"),
        }
    }

    thread_local! {
        static FB: Fallback = const { Fallback::new() };
    }

    #[test]
    fn calls_inside_with_schema_set_reach_the_same_set() {
        let m = module(SCHEMA, &[("main.xsd", SCHEMA)], false);
        let outer = with_schema_set(&FB, m, |set| {
            let inner = with_schema_set(&FB, m, |inner| std::ptr::eq(set, inner)).expect("inner");
            let v = validate(&FB, m, b"<r><n>0</n></r>");
            (
                inner,
                v.is_err(),
                validate(&FB, m, INPUTS[1].as_bytes()).is_ok(),
            )
        })
        .expect("outer");
        assert_eq!(outer, (true, true, true));
    }

    #[test]
    fn validate_from_a_thread_local_destructor_still_answers() {
        static ANSWERS: Mutex<Vec<bool>> = Mutex::new(Vec::new());
        static MODULE: OnceLock<&'static Module> = OnceLock::new();
        struct Late;
        impl Drop for Late {
            fn drop(&mut self) {
                let m = MODULE.get().expect("module");
                let a = validate(&FB, m, b"<r><n>0</n></r>").is_err();
                let b = validate(&FB, m, INPUTS[0].as_bytes()).is_ok();
                lock(&ANSWERS).extend([a, b]);
            }
        }
        thread_local! {
            static LATE: Late = const { Late };
        }
        MODULE.get_or_init(|| module(SCHEMA, &[("main.xsd", SCHEMA)], false));
        std::thread::spawn(|| {
            // The fallback first, then the value whose destructor uses it.
            let _ = validate(&FB, MODULE.get().expect("m"), b"<r/>");
            LATE.with(|_| ());
        })
        .join()
        .expect("thread");
        assert_eq!(*lock(&ANSWERS), [true, true]);
    }

    #[test]
    fn keys_above_the_crate_root_keep_their_dot_dots() {
        let at = Locations::new(
            [
                "a/b.xsd",
                "../../c/d.xsd",
                "../e.xsd",
                "https://x.org/s.xsd",
            ]
            .into_iter(),
        );
        assert_eq!(at.of("a/b.xsd"), "xsd-schema-module:///_/_/a/b.xsd");
        assert_eq!(at.of("../../c/d.xsd"), "xsd-schema-module:///c/d.xsd");
        assert_eq!(at.of("../e.xsd"), "xsd-schema-module:///_/e.xsd");
        assert_eq!(at.of("https://X.org/s.xsd"), "https://x.org/s.xsd");
        assert_eq!(at.of("embedded://xml.xsd"), "embedded://xml.xsd");
        // A relative location resolves against one key as against another.
        let resolve = |base: &str, l: &str| {
            crate::parser::uri::normalize(&crate::parser::uri::resolve(&at.of(base), l))
        };
        assert_eq!(resolve("a/b.xsd", "../../c/d.xsd"), at.of("../c/d.xsd"));
        assert_eq!(resolve("../../c/d.xsd", "../e.xsd"), at.of("../../e.xsd"));
        assert_eq!(resolve("a/b.xsd", "x y%20z.xsd"), at.of("a/x y%20z.xsd"));
    }

    #[test]
    fn the_error_types_cross_threads() {
        fn shared<T: Send + Sync + 'static>() {}
        shared::<ValidateError>();
        shared::<SchemaUnavailable>();
        shared::<Invalid>();
        shared::<Module>();
    }

    /// XSD 1.1: `validate` evaluates assertions, which the default flags
    /// leave out.
    #[cfg(feature = "xsd11")]
    #[test]
    fn an_xsd11_modules_validate_evaluates_assertions() {
        const V11: &str = r#"<xs:schema xmlns:xs="http://www.w3.org/2001/XMLSchema">
          <xs:element name="r">
            <xs:complexType>
              <xs:sequence>
                <xs:element name="low" type="xs:int"/><xs:element name="high" type="xs:int"/>
              </xs:sequence>
              <xs:assert test="low le high"/>
            </xs:complexType>
          </xs:element>
        </xs:schema>"#;
        let set = SchemaSetBuilder::xsd11()
            .add_source(V11, "v11.xsd")
            .expect("add")
            .compile()
            .expect("compile")
            .into_schema_set();
        let data = leak(Box::new(build(&set).0));
        let plan = leak(Box::new(data.as_ref()));
        let schemas: &'static [(&'static str, &'static [u8])] =
            leak(vec![("v11.xsd", V11.as_bytes())].into_boxed_slice());
        let m = leak(Box::new(Module::new(
            plan,
            schemas,
            &["v11.xsd"],
            &[],
            true,
        )));
        let f = Fallback::new();
        assert!(f.validate(m, b"<r><low>1</low><high>2</high></r>").is_ok());
        match f.validate(m, b"<r><low>5</low><high>3</high></r>") {
            Err(ValidateError::Invalid(i)) => {
                assert!(i.errors()[0].constraint.starts_with("cvc-assertion"), "{i}")
            }
            other => panic!("{other:?}"),
        }
    }
}
