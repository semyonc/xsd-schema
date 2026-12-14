//! XQTS XPath 2.0 Conformance Test Driver
//!
//! Runs W3C XQTS 1.0.2 test suite against the Rust XPath 2.0 implementation.
//!
//! Usage:
//!   cargo test --test xqts_xpath -- -s /path/to/XQTS_1_0_2 --all -v
//!
//! With `--session`, every expression is also evaluated twice through an
//! `XPathSession` (one per source document, kept for the whole run). Each of
//! those results is compared with the result of one more evaluation in a
//! context of its own over the same documents, by value (the items
//! serialized, an error by its code), and judged as that one is; a test whose
//! result or outcome differs is listed and fails the run. Every evaluation of
//! such a run reports one current dateTime, the instant the run started: the
//! sessions are given it, and the evaluations in a context of their own its
//! value.

#[path = "catalog.rs"]
mod catalog;
#[path = "compare.rs"]
mod compare;
#[path = "filter.rs"]
mod filter;
#[path = "prepare.rs"]
mod prepare;

use std::collections::HashMap;
use std::env;
use std::path::PathBuf;
use std::time::{Duration, Instant, SystemTime};

use catalog::{CatalogConfig, Scenario, XqtsTestCase};
use xsd_schema::document::{serialize, SerializeOptions};
use xsd_schema::namespace::context::NamespaceContextSnapshot;
use xsd_schema::namespace::table::NameTable;
use xsd_schema::types::value::{DateTimeValue, XmlAtomicValue, XmlValueKind};
use xsd_schema::xpath::api::{TypedEvaluator, XPathEvaluator, XPathExpr, XPathSession};
use xsd_schema::xpath::context::XPathContext;
use xsd_schema::xpath::functions::XPathValue;
use xsd_schema::xpath::iterator::XmlItem;
use xsd_schema::xpath::{DomNavigator, DomNodeType, XPathError};
use xsd_schema::RoXmlNavigator;

#[derive(Debug, Clone, PartialEq)]
enum TestOutcome {
    Pass,
    Fail,
    Skip,
    Error,
}

struct TestResult {
    name: String,
    outcome: TestOutcome,
    duration: Duration,
    message: Option<String>,
}

fn print_usage() {
    println!("XQTS XPath 2.0 Conformance Test Driver");
    println!();
    println!("Usage: xqts_xpath [OPTIONS]");
    println!();
    println!("Options:");
    println!("  -s, --suite PATH    Path to XQTS_1_0_2 directory");
    println!("  -g, --group NAME    Run tests from a specific group");
    println!("  -t, --test NAME     Run a specific test");
    println!("  -a, --all           Run all XPath 2.0 applicable tests");
    println!("  -v, --verbose       Print each test result");
    println!("  -f, --failed        Output only failed tests");
    println!("  -l, --list          List test groups and exit");
    println!("  --trace             Enable fn:trace() output to stderr");
    println!("  --session           Also evaluate each expression twice through a session");
    println!("  --early-exit        Compile and evaluate with the early-exit switch on");
    println!("  -h, --help          Show this help message");
}

/// Build XPath namespace context with standard XQTS bindings.
///
/// The C# XPath2Context automatically registers xs, xsi, fn, and local prefixes
/// (see XPath2Context.cs:35-44). We replicate that here plus the XQTS-specific
/// foo, FOO, and atomic prefixes from PrepareXPath (Form1.cs:674-677).
fn build_xpath_context(names: &NameTable) -> XPathContext<'_> {
    // XQTS-specific prefixes
    let foo_prefix = names.add("foo");
    let foo_upper_prefix = names.add("FOO");
    let atomic_prefix = names.add("atomic");
    let example_ns = names.add("http://example.org");
    let xquery_test_ns = names.add("http://www.w3.org/XQueryTest");

    // Standard XPath 2.0 prefixes (auto-registered by C# XPath2Context)
    let xs_prefix = names.add("xs");
    let xs_ns = names.add("http://www.w3.org/2001/XMLSchema");
    let xsi_prefix = names.add("xsi");
    let xsi_ns = names.add("http://www.w3.org/2001/XMLSchema-instance");
    let fn_prefix = names.add("fn");
    let fn_ns = names.add("http://www.w3.org/2005/xpath-functions");
    let local_prefix = names.add("local");
    let local_ns = names.add("http://www.w3.org/2005/xquery-local-functions");

    let namespaces = NamespaceContextSnapshot {
        default_ns: None,
        bindings: vec![
            (xs_prefix, xs_ns),
            (xsi_prefix, xsi_ns),
            (fn_prefix, fn_ns),
            (local_prefix, local_ns),
            (foo_prefix, example_ns),
            (foo_upper_prefix, example_ns),
            (atomic_prefix, xquery_test_ns),
        ],
    };

    XPathContext::new(names)
        .with_namespaces(namespaces)
        .with_early_exit(EARLY_EXIT.load(std::sync::atomic::Ordering::Relaxed))
}

/// `--early-exit`: every context the driver builds has the switch on.
static EARLY_EXIT: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Execute a single XQTS test case.
fn execute_test(
    tc: &XqtsTestCase,
    config: &CatalogConfig,
    sources: &HashMap<String, PathBuf>,
    names: &NameTable,
    verbose: bool,
    trace_enabled: bool,
    session_run: Option<&mut SessionRun>,
) -> TestResult {
    let start = Instant::now();

    // Build query file path
    let query_path = config.base_path.join(
        format!(
            "{}{}{}{}",
            config.query_offset_path, tc.file_path, tc.query_name, config.query_file_extension
        )
        .replace('\\', "/"),
    );

    // Read and prepare query
    let query_text = match std::fs::read_to_string(&query_path) {
        Ok(text) => text,
        Err(e) => {
            return TestResult {
                name: tc.name.clone(),
                outcome: TestOutcome::Skip,
                duration: start.elapsed(),
                message: Some(format!("Cannot read query file: {}", e)),
            };
        }
    };

    let xpath_text = prepare::prepare_query_text(&query_text);
    if xpath_text.is_empty() {
        return TestResult {
            name: tc.name.clone(),
            outcome: TestOutcome::Skip,
            duration: start.elapsed(),
            message: Some("Empty query after preprocessing".to_string()),
        };
    }

    let ctx = build_xpath_context(names).with_trace_enabled(trace_enabled);

    // Collect variable names
    let mut var_names: Vec<String> = Vec::new();
    for input in &tc.input_files {
        if !input.variable.is_empty() {
            var_names.push(input.variable.clone());
        }
    }
    for uri in &tc.input_uris {
        if !uri.variable.is_empty() {
            var_names.push(uri.variable.clone());
        }
    }
    let var_refs: Vec<&str> = var_names.iter().map(|s| s.as_str()).collect();

    // Compile
    let compiled = match XPathExpr::compile_with_vars(&xpath_text, &ctx, &var_refs) {
        Ok(expr) => expr,
        Err(e) => {
            if tc.scenario == Scenario::ParseError
                || tc.scenario == Scenario::RuntimeError
                || !tc.expected_errors.is_empty()
            {
                return TestResult {
                    name: tc.name.clone(),
                    outcome: TestOutcome::Pass,
                    duration: start.elapsed(),
                    message: Some(format!("Expected compile error: {}", e)),
                };
            }
            return TestResult {
                name: tc.name.clone(),
                outcome: TestOutcome::Fail,
                duration: start.elapsed(),
                message: Some(format!("Compile error: {}", e)),
            };
        }
    };

    // Load source documents. We need to keep the String contents and
    // parsed Documents alive for the RoXmlNavigators to reference.
    let mut doc_contents: Vec<String> = Vec::new();
    let mut doc_source_ids: Vec<String> = Vec::new();
    let mut doc_paths: Vec<String> = Vec::new();

    // Collect all source IDs we need
    let mut needed_sources: Vec<String> = Vec::new();
    if let Some(ref ctx_item) = tc.context_item {
        needed_sources.push(ctx_item.clone());
    }
    for input in &tc.input_files {
        needed_sources.push(input.source_id.clone());
    }

    for source_id in &needed_sources {
        let source_path = match sources.get(source_id.as_str()) {
            Some(p) => p,
            None => {
                return TestResult {
                    name: tc.name.clone(),
                    outcome: TestOutcome::Skip,
                    duration: start.elapsed(),
                    message: Some(format!("Source ID '{}' not found in catalog", source_id)),
                };
            }
        };
        match std::fs::read_to_string(source_path) {
            Ok(content) => {
                doc_contents.push(content);
                doc_source_ids.push(source_id.clone());
                doc_paths.push(source_path.to_string_lossy().to_string());
            }
            Err(e) => {
                return TestResult {
                    name: tc.name.clone(),
                    outcome: TestOutcome::Skip,
                    duration: start.elapsed(),
                    message: Some(format!("Cannot read source {}: {}", source_id, e)),
                };
            }
        }
    }

    // Parse all documents
    let mut parsed_docs: Vec<roxmltree::Document> = Vec::new();
    for (i, content) in doc_contents.iter().enumerate() {
        match roxmltree::Document::parse(content) {
            Ok(doc) => parsed_docs.push(doc),
            Err(e) => {
                return TestResult {
                    name: tc.name.clone(),
                    outcome: TestOutcome::Skip,
                    duration: start.elapsed(),
                    message: Some(format!("Cannot parse source {}: {}", doc_source_ids[i], e)),
                };
            }
        }
    }

    // Build a map from source_id -> index into parsed_docs
    let mut source_doc_index: HashMap<&str, usize> = HashMap::new();
    for (i, id) in doc_source_ids.iter().enumerate() {
        source_doc_index.insert(id.as_str(), i);
    }

    // Set up context node
    let context_nav: Option<RoXmlNavigator> = tc.context_item.as_ref().and_then(|ctx_id| {
        source_doc_index
            .get(ctx_id.as_str())
            .map(|&idx| RoXmlNavigator::with_base_uri(&parsed_docs[idx], &doc_paths[idx]))
    });

    // Evaluate
    let evaluator: XPathEvaluator = compiled.evaluator(&ctx);

    let nav_for = |source_id: &str| {
        source_doc_index
            .get(source_id)
            .map(|&idx| RoXmlNavigator::with_base_uri(&parsed_docs[idx], &doc_paths[idx]))
    };
    let run_datetime = session_run.as_ref().map(|run| run.datetime.clone());
    let eval_result = evaluator.run_with_node_and_setup(context_nav, |typed_eval| {
        if let Some(now) = &run_datetime {
            typed_eval.context().current_datetime = Some(now.clone());
        }
        bind_inputs(typed_eval, tc, sources, &nav_for, verbose)
    });
    let outcome = judge(tc, config, start, eval_result, verbose);
    if let Some(run) = session_run {
        run.check(tc, config, sources, &compiled, &ctx);
    }
    outcome
}

/// The result of an evaluation, for comparing two evaluations of one
/// expression.
#[derive(Debug, PartialEq)]
enum ResultValue {
    /// Each item on a line: a node serialized (an attribute or a namespace
    /// node as its name and value), an atomic value as its type and its string
    /// value.
    Items(String),
    /// The error's code.
    Error(String),
}

impl ResultValue {
    /// The value for a message, at most `max` characters of the items.
    fn shortened(&self, max: usize) -> String {
        match self {
            ResultValue::Items(items) => match items.char_indices().nth(max) {
                Some((at, _)) => format!("{:?}…", &items[..at]),
                None => format!("{items:?}"),
            },
            ResultValue::Error(code) => format!("error {code}"),
        }
    }
}

/// The result of an evaluation, as it is compared.
fn result_value<N: DomNavigator>(result: &Result<XPathValue<N>, XPathError>) -> ResultValue {
    let value = match result {
        Ok(value) => value,
        Err(e) => {
            return ResultValue::Error(e.error_code().unwrap_or("without a code").to_string())
        }
    };
    let compact = SerializeOptions {
        indent: None,
        ..SerializeOptions::default()
    };
    let lines: Vec<String> = value
        .clone()
        .into_vec()
        .iter()
        .map(|item| match item {
            XmlItem::Node(node) => match node.node_type() {
                kind @ (DomNodeType::Attribute | DomNodeType::Namespace) => {
                    format!("{kind:?} {}=\"{}\"", node.name(), node.value())
                }
                kind => serialize::to_string(node, &compact)
                    .unwrap_or_else(|e| format!("{kind:?} not serialized ({e}): {}", node.value())),
            },
            XmlItem::Atomic(atomic) => {
                format!("{:?} {}", atomic.type_code, atomic.to_string_value())
            }
        })
        .collect();
    ResultValue::Items(lines.join("\n"))
}

/// Bind the test case's input-file variables (to the root of their source
/// document, given by `nav_for`) and its input-URI variables (to strings).
fn bind_inputs<'d>(
    typed_eval: &mut TypedEvaluator<'_, '_, '_, RoXmlNavigator<'d>>,
    tc: &XqtsTestCase,
    sources: &HashMap<String, PathBuf>,
    nav_for: &dyn Fn(&str) -> Option<RoXmlNavigator<'d>>,
    verbose: bool,
) {
    // Bind input-file variables as node values
    for input in &tc.input_files {
        if input.variable.is_empty() {
            continue;
        }
        if let Some(nav) = nav_for(input.source_id.as_str()) {
            let val = XPathValue::from_node(nav);
            if let Err(e) = typed_eval.set_variable_by_name(&input.variable, val) {
                if verbose {
                    eprintln!("  Warning: failed to bind var '{}': {}", input.variable, e);
                }
            }
        }
    }

    // Bind input-URI variables as string values
    for uri_input in &tc.input_uris {
        if uri_input.variable.is_empty() {
            continue;
        }
        // Try to expand source reference to file path
        let value = if let Some(path) = sources.get(uri_input.value.as_str()) {
            path.to_string_lossy().to_string()
        } else {
            uri_input.value.clone()
        };
        let val = XPathValue::string(value);
        if let Err(e) = typed_eval.set_variable_by_name(&uri_input.variable, val) {
            if verbose {
                eprintln!(
                    "  Warning: failed to bind URI var '{}': {}",
                    uri_input.variable, e
                );
            }
        }
    }
}

/// Judge the result of evaluating the test case's expression (`start` is
/// when the test started) against its expected outputs or errors.
fn judge<'d>(
    tc: &XqtsTestCase,
    config: &CatalogConfig,
    start: Instant,
    eval_result: Result<XPathValue<RoXmlNavigator<'d>>, XPathError>,
    verbose: bool,
) -> TestResult {
    let result = match eval_result {
        Ok(val) => val,
        Err(e) => {
            if tc.scenario == Scenario::ParseError
                || tc.scenario == Scenario::RuntimeError
                || !tc.expected_errors.is_empty()
            {
                return TestResult {
                    name: tc.name.clone(),
                    outcome: TestOutcome::Pass,
                    duration: start.elapsed(),
                    message: Some(format!("Expected eval error: {}", e)),
                };
            }
            return TestResult {
                name: tc.name.clone(),
                outcome: TestOutcome::Fail,
                duration: start.elapsed(),
                message: Some(format!("Eval error: {}", e)),
            };
        }
    };

    // Handle scenarios
    match tc.scenario {
        Scenario::Standard => {
            // Compare against each output file; pass if any match.
            // First pass: try all variants without debug output, so we don't
            // print "not accepted" noise for variants when the test passes overall.
            let mut last_error: Option<String> = None;
            let mut any_passed = false;
            for output in &tc.output_files {
                let result_path = config.base_path.join(
                    format!(
                        "{}{}{}",
                        config.result_offset_path, tc.file_path, output.file_name
                    )
                    .replace('\\', "/"),
                );

                let xml_compare = output.compare == "XML";
                let text_or_fragment = output.compare == "Text" || output.compare == "Fragment";

                if output.compare == "Inspect" {
                    return TestResult {
                        name: tc.name.clone(),
                        outcome: TestOutcome::Pass,
                        duration: start.elapsed(),
                        message: Some("Inspection needed".to_string()),
                    };
                }
                if output.compare == "Ignore" {
                    continue;
                }

                if !xml_compare && !text_or_fragment {
                    return TestResult {
                        name: tc.name.clone(),
                        outcome: TestOutcome::Error,
                        duration: start.elapsed(),
                        message: Some(format!("Unknown compare mode: {}", output.compare)),
                    };
                }

                let cmp_result = compare::compare_result(
                    &tc.name,
                    result.clone(),
                    &result_path.to_string_lossy(),
                    xml_compare,
                );
                match cmp_result {
                    Ok(true) => {
                        any_passed = true;
                        break;
                    }
                    Ok(false) => {
                        last_error = Some("Result did not match expected output".to_string());
                    }
                    Err(e) => {
                        last_error = Some(format!("Compare error: {}", e));
                    }
                }
            }

            if any_passed {
                return TestResult {
                    name: tc.name.clone(),
                    outcome: TestOutcome::Pass,
                    duration: start.elapsed(),
                    message: None,
                };
            }

            // If no output files were specified, pass
            if tc.output_files.is_empty() {
                return TestResult {
                    name: tc.name.clone(),
                    outcome: TestOutcome::Pass,
                    duration: start.elapsed(),
                    message: None,
                };
            }

            // Test failed — re-run with debug output if verbose, to show
            // ACTUAL vs EXPECTED for the first non-Inspect/Ignore variant.
            if verbose {
                for output in &tc.output_files {
                    if output.compare == "Inspect" || output.compare == "Ignore" {
                        continue;
                    }
                    let result_path = config.base_path.join(
                        format!(
                            "{}{}{}",
                            config.result_offset_path, tc.file_path, output.file_name
                        )
                        .replace('\\', "/"),
                    );
                    let xml_compare = output.compare == "XML";
                    let _ = compare::compare_result_debug(
                        &tc.name,
                        result.clone(),
                        &result_path.to_string_lossy(),
                        xml_compare,
                    );
                    break;
                }
            }

            TestResult {
                name: tc.name.clone(),
                outcome: TestOutcome::Fail,
                duration: start.elapsed(),
                message: last_error.or(Some("No output file matched".to_string())),
            }
        }
        Scenario::RuntimeError => {
            // For runtime-error scenario: force materialization, expecting error
            // (the C# code iterates through the result to trigger lazy eval errors)
            let _items = result.clone().into_vec();

            // Some runtime-error tests also have output files as acceptable alternatives.
            // Try comparing against them before declaring failure.
            if !tc.output_files.is_empty() {
                for output in &tc.output_files {
                    let result_path = config.base_path.join(
                        format!(
                            "{}{}{}",
                            config.result_offset_path, tc.file_path, output.file_name
                        )
                        .replace('\\', "/"),
                    );
                    let xml_compare = output.compare == "XML";
                    if output.compare == "Inspect" || output.compare == "Ignore" {
                        continue;
                    }
                    let cmp_result = compare::compare_result(
                        &tc.name,
                        result.clone(),
                        &result_path.to_string_lossy(),
                        xml_compare,
                    );
                    if let Ok(true) = cmp_result {
                        return TestResult {
                            name: tc.name.clone(),
                            outcome: TestOutcome::Pass,
                            duration: start.elapsed(),
                            message: None,
                        };
                    }
                }
            }

            TestResult {
                name: tc.name.clone(),
                outcome: TestOutcome::Fail,
                duration: start.elapsed(),
                message: Some("Expected runtime error but evaluation succeeded".to_string()),
            }
        }
        Scenario::ParseError => {
            // If we got here, compilation succeeded but we expected a parse error
            TestResult {
                name: tc.name.clone(),
                outcome: TestOutcome::Fail,
                duration: start.elapsed(),
                message: Some("Expected parse error but compilation succeeded".to_string()),
            }
        }
    }
}

/// The `--session` check: the source documents parsed once for the whole
/// run, a session per source document (the test's context document, else its
/// first input document, else none: `""`), and the tests whose result or
/// outcome through a session differs.
struct SessionRun {
    /// The instant every session of the run reports, and its value as
    /// `fn:current-dateTime` gives it, for the evaluations in a context of
    /// their own.
    instant: SystemTime,
    datetime: DateTimeValue,
    /// By source id: the parsed document and its path, or `None` if it could
    /// not be read or parsed. Leaked: they live as long as the run.
    docs: HashMap<String, Option<(&'static roxmltree::Document<'static>, String)>>,
    sessions: HashMap<String, XPathSession<RoXmlNavigator<'static>>>,
    /// How many tests were evaluated through a session (twice each).
    checked: usize,
    /// How many of them gave an error in a context of their own (compared by
    /// error code), and how many a value (compared serialized).
    errors: usize,
    values: usize,
    /// One line per evaluation through a session whose result or outcome
    /// differs from the evaluation in a context of its own.
    differences: Vec<String>,
    /// How many of those differ in outcome too.
    outcome_differences: usize,
}

impl SessionRun {
    /// A run whose evaluations all report the current instant. Its value is
    /// what a session given that instant answers for `fn:current-dateTime`.
    fn new(names: &NameTable) -> Self {
        let instant = SystemTime::now();
        let ctx = build_xpath_context(names);
        let mut session = XPathSession::<RoXmlNavigator<'static>>::new();
        session.set_current_time(instant);
        let now = XPathExpr::compile("current-dateTime()", &ctx)
            .and_then(|expr| expr.evaluator(&ctx).run_in_session(&mut session, None))
            .expect("current-dateTime() evaluates")
            .into_vec();
        let datetime = match now.as_slice() {
            [XmlItem::Atomic(value)] => match &value.value {
                XmlValueKind::Atomic(XmlAtomicValue::DateTime(datetime)) => datetime.clone(),
                other => panic!("current-dateTime() gave {other:?}"),
            },
            _ => panic!("current-dateTime() gave {} items", now.len()),
        };
        SessionRun {
            instant,
            datetime,
            docs: HashMap::new(),
            sessions: HashMap::new(),
            checked: 0,
            errors: 0,
            values: 0,
            differences: Vec::new(),
            outcome_differences: 0,
        }
    }

    /// The root of the source document `source_id`, parsed on first use.
    fn nav(
        &mut self,
        source_id: &str,
        sources: &HashMap<String, PathBuf>,
    ) -> Option<RoXmlNavigator<'static>> {
        let entry = self.docs.entry(source_id.to_string()).or_insert_with(|| {
            let path = sources.get(source_id)?;
            let text: &'static str =
                Box::leak(std::fs::read_to_string(path).ok()?.into_boxed_str());
            let doc = roxmltree::Document::parse(text).ok()?;
            Some((
                &*Box::leak(Box::new(doc)),
                path.to_string_lossy().to_string(),
            ))
        });
        entry
            .as_ref()
            .map(|(doc, path)| RoXmlNavigator::with_base_uri(doc, path.as_str()))
    }

    /// Evaluate the test case's expression in a context of its own and twice
    /// in the session of its document, all three over this run's documents,
    /// and compare the result of each evaluation in the session with the one
    /// in a context of its own (see [`result_value`]), and its outcome.
    ///
    /// The three evaluations see one parse of each document. `RoXmlNavigator`
    /// orders two documents by their addresses (XPath 2.0 §2.4.1 leaves that
    /// order to the implementation), so over two parses of the same documents
    /// an expression that compares nodes of two documents can answer two
    /// ways, whatever the engine does.
    fn check(
        &mut self,
        tc: &XqtsTestCase,
        config: &CatalogConfig,
        sources: &HashMap<String, PathBuf>,
        compiled: &XPathExpr,
        ctx: &XPathContext<'_>,
    ) {
        let mut navs: HashMap<String, RoXmlNavigator<'static>> = HashMap::new();
        for source_id in tc
            .context_item
            .iter()
            .chain(tc.input_files.iter().map(|input| &input.source_id))
        {
            if let Some(nav) = self.nav(source_id, sources) {
                navs.insert(source_id.clone(), nav);
            }
        }
        let context_nav = tc
            .context_item
            .as_ref()
            .and_then(|id| navs.get(id).cloned());
        let nav_for = |source_id: &str| navs.get(source_id).cloned();
        let datetime = self.datetime.clone();
        let alone_result =
            compiled
                .evaluator(ctx)
                .run_with_node_and_setup(context_nav.clone(), |typed_eval| {
                    typed_eval.context().current_datetime = Some(datetime);
                    bind_inputs(typed_eval, tc, sources, &nav_for, false)
                });
        let alone_value = result_value(&alone_result);
        let alone = judge(tc, config, Instant::now(), alone_result, false);
        let key = tc
            .context_item
            .clone()
            .or_else(|| tc.input_files.first().map(|input| input.source_id.clone()))
            .unwrap_or_default();
        let instant = self.instant;
        let session = self.sessions.entry(key.clone()).or_insert_with(|| {
            let mut session = XPathSession::new();
            session.set_current_time(instant);
            session
        });
        self.checked += 1;
        match alone_value {
            ResultValue::Error(_) => self.errors += 1,
            ResultValue::Items(_) => self.values += 1,
        }
        for evaluation in 1..=2 {
            let result = compiled.evaluator(ctx).run_in_session_with(
                session,
                context_nav.clone(),
                |typed_eval| bind_inputs(typed_eval, tc, sources, &nav_for, false),
            );
            let value = result_value(&result);
            let outcome = judge(tc, config, Instant::now(), result, false);
            if value == alone_value && outcome.outcome == alone.outcome {
                continue;
            }
            if outcome.outcome != alone.outcome {
                self.outcome_differences += 1;
            }
            self.differences.push(format!(
                "{} (evaluation {} in the session of '{}'): {:?} through the session \
                 ({}): {}; {:?} in a context of its own ({}): {}",
                tc.name,
                evaluation,
                key,
                outcome.outcome,
                outcome.message.as_deref().unwrap_or("-"),
                value.shortened(200),
                alone.outcome,
                alone.message.as_deref().unwrap_or("-"),
                alone_value.shortened(200),
            ));
        }
    }
}

fn main() {
    let args: Vec<String> = env::args().collect();

    let mut suite_path: Option<PathBuf> = None;
    let mut group_name: Option<String> = None;
    let mut test_name: Option<String> = None;
    let mut run_all = false;
    let mut verbose = false;
    let mut failed_only = false;
    let mut list_mode = false;
    let mut trace_enabled = false;
    let mut session_mode = false;

    let mut i = 1;
    while i < args.len() {
        match args[i].as_str() {
            "--suite" | "-s" => {
                if i + 1 < args.len() {
                    suite_path = Some(PathBuf::from(&args[i + 1]));
                    i += 1;
                }
            }
            "--group" | "-g" => {
                if i + 1 < args.len() {
                    group_name = Some(args[i + 1].clone());
                    i += 1;
                }
            }
            "--test" | "-t" => {
                if i + 1 < args.len() {
                    test_name = Some(args[i + 1].clone());
                    i += 1;
                }
            }
            "--all" | "-a" => {
                run_all = true;
            }
            "--verbose" | "-v" => {
                verbose = true;
            }
            "--failed" | "-f" => {
                failed_only = true;
            }
            "--list" | "-l" => {
                list_mode = true;
            }
            "--trace" => {
                trace_enabled = true;
            }
            "--early-exit" => {
                EARLY_EXIT.store(true, std::sync::atomic::Ordering::Relaxed);
            }
            "--session" => {
                session_mode = true;
            }
            "--help" | "-h" => {
                print_usage();
                return;
            }
            _ => {}
        }
        i += 1;
    }

    let suite_path = match suite_path {
        Some(p) => p,
        None => {
            println!("XQTS XPath 2.0 Conformance Test Driver\n");
            println!("No suite path specified. Use --suite /path/to/XQTS_1_0_2\n");
            println!("To run XQTS tests, you need the W3C XQTS 1.0.2 test suite.");
            println!("Download from: http://www.w3.org/XML/Query/test-suite/");
            return;
        }
    };

    let catalog_path = suite_path.join("XQTSCatalog.xml");
    if !catalog_path.exists() {
        eprintln!(
            "Error: XQTSCatalog.xml not found at {}",
            catalog_path.display()
        );
        std::process::exit(1);
    }

    println!("Loading XQTS catalog from {}...", catalog_path.display());
    let (config, sources, root_group) = match catalog::parse_catalog(&catalog_path) {
        Ok(result) => result,
        Err(e) => {
            eprintln!("Error parsing catalog: {}", e);
            std::process::exit(1);
        }
    };
    println!("Loaded {} source files.", sources.len());

    // List mode
    if list_mode {
        println!("\nTest Groups:");
        filter::list_groups(&root_group, 0);
        return;
    }

    // Determine which tests to run
    let tests: Vec<&XqtsTestCase> = if let Some(ref name) = test_name {
        match filter::find_test(&root_group, name) {
            Some(tc) => vec![tc],
            None => {
                eprintln!("Error: test '{}' not found", name);
                std::process::exit(1);
            }
        }
    } else if let Some(ref name) = group_name {
        let tests = filter::collect_group_tests(&root_group, name);
        if tests.is_empty() {
            eprintln!("Error: group '{}' not found or has no tests", name);
            std::process::exit(1);
        }
        tests
    } else if run_all {
        filter::collect_xpath2_tests(&root_group)
    } else {
        eprintln!("Error: specify --all, --group, or --test. Use --help for usage.");
        std::process::exit(1);
    };

    println!("Running {} tests...\n", tests.len());

    let names = NameTable::new();
    let mut results: Vec<TestResult> = Vec::new();
    let mut session_run = session_mode.then(|| SessionRun::new(&names));
    let overall_start = Instant::now();

    for tc in &tests {
        let tr = execute_test(
            tc,
            &config,
            &sources,
            &names,
            verbose,
            trace_enabled,
            session_run.as_mut(),
        );
        let show = if failed_only {
            tr.outcome == TestOutcome::Fail
        } else {
            verbose
        };
        if show {
            let status = match tr.outcome {
                TestOutcome::Pass => "PASS",
                TestOutcome::Fail => "FAIL",
                TestOutcome::Skip => "SKIP",
                TestOutcome::Error => "ERR ",
            };
            print!(
                "[{}] {} ({:.1}ms)",
                status,
                tr.name,
                tr.duration.as_secs_f64() * 1000.0
            );
            if let Some(ref msg) = tr.message {
                print!(" - {}", msg);
            }
            println!();
        }
        results.push(tr);
    }

    let total_duration = overall_start.elapsed();

    // Summary
    let passed = results
        .iter()
        .filter(|r| r.outcome == TestOutcome::Pass)
        .count();
    let failed = results
        .iter()
        .filter(|r| r.outcome == TestOutcome::Fail)
        .count();
    let skipped = results
        .iter()
        .filter(|r| r.outcome == TestOutcome::Skip)
        .count();
    let errors = results
        .iter()
        .filter(|r| r.outcome == TestOutcome::Error)
        .count();
    let total = results.len();

    println!("\n{}", "=".repeat(60));
    println!("XQTS XPath 2.0 Test Results");
    println!("{}", "=".repeat(60));
    println!("Total:   {}", total);
    println!(
        "Passed:  {} ({:.1}%)",
        passed,
        if total > 0 {
            passed as f64 / total as f64 * 100.0
        } else {
            0.0
        }
    );
    println!("Failed:  {}", failed);
    println!("Skipped: {}", skipped);
    println!("Errors:  {}", errors);
    println!("Time:    {:.2}s", total_duration.as_secs_f64());
    println!("{}", "=".repeat(60));

    // Print failed tests if not already shown (verbose or --failed already showed them)
    if !verbose && !failed_only && failed > 0 {
        println!("\nFailed tests:");
        for r in &results {
            if r.outcome == TestOutcome::Fail {
                print!("  {}", r.name);
                if let Some(ref msg) = r.message {
                    print!(" - {}", msg);
                }
                println!();
            }
        }
    }

    let mut session_differences = 0;
    if let Some(run) = &session_run {
        session_differences = run.differences.len();
        println!(
            "\nThrough a session: {} tests evaluated twice each, in {} sessions ({} values \
             compared serialized, {} errors by code); {} results differ, {} of them in outcome.",
            run.checked,
            run.sessions.len(),
            run.values,
            run.errors,
            session_differences,
            run.outcome_differences
        );
        for difference in &run.differences {
            println!("  {}", difference);
        }
    }

    if failed > 0 || session_differences > 0 {
        std::process::exit(1);
    }
}
