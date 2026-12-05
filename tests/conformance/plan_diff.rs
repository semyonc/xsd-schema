//! T1, the plan differential (`--plan-differential`, feature `plan-build`).
//!
//! For each instance test whose schema compiles, the plan is built in process
//! from the test's schema set and run on the instance twice: as shipped, and
//! with the delegating value tier. A `Valid` is checked against the dynamic
//! verdict the plan's `Valid` is defined by (`drive_quick_xml_bytes` with a
//! module's flags, the defaults and for XSD 1.1 the evaluation of assertions:
//! `Ok`, no error, root valid). A `Valid` the dynamic verdict
//! refuses is printed as `PLAN-UNSOUND` and makes the run exit with code 3.
//! Coverage is the share of dynamically valid instances answered `Valid`.
//!
//! The lines printed here start with `PLAN`, so the `FAIL` / `ERROR` lines the
//! gate compares are the same with the mode on and off.

use std::collections::BTreeMap;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;
use std::time::Instant;

use xsd_schema::plan::{self, Verdict};
use xsd_schema::validation::SchemaValidator;
use xsd_schema::SchemaSet;

/// Whether the mode is on.
pub static ENABLED: AtomicBool = AtomicBool::new(false);
/// Whether each plan goes through the generator's text first
/// (`--plan-emitted`): the differential then runs on the plan a generated
/// module holds.
pub static EMITTED: AtomicBool = AtomicBool::new(false);

#[derive(Default)]
struct Stats {
    instances: usize,
    plan_panics: usize,
    build_ms: f64,
    dynamic_valid: usize,
    shipped_valid: usize,
    delegating_valid: usize,
    unsound_shipped: usize,
    unsound_delegating: usize,
    driver_disagrees: usize,
    reasons_shipped: BTreeMap<String, usize>,
    reasons_delegating: BTreeMap<String, usize>,
    /// Dynamically valid, not `Valid` delegating, by a rough cause.
    lost_by: BTreeMap<String, usize>,
    /// Dynamically valid, not `Valid` as shipped, by a rough cause.
    lost_by_shipped: BTreeMap<String, usize>,
    /// Dynamically valid, not `Valid` as shipped, by the construct the
    /// tables stopped on.
    lost_by_construct: BTreeMap<String, usize>,
    /// Per test group of interest: (instances, dynamically valid, shipped
    /// `Valid`, delegating `Valid`, false `Valid`).
    groups: BTreeMap<&'static str, [usize; 5]>,
}

/// The datatype-heavy groups the report shows apart, by instance path.
fn group_of(instance: &Path) -> &'static str {
    let p = instance.to_string_lossy();
    if p.contains("nistData") {
        "nistData"
    } else if p.contains("msData/datatypes") {
        "msData/datatypes"
    } else {
        "other"
    }
}

static STATS: Mutex<Option<Stats>> = Mutex::new(None);

fn verdict_label(v: Verdict) -> String {
    match v {
        Verdict::Valid => "Valid".into(),
        Verdict::Unknown(r) => format!("{r:?}"),
    }
}

/// Run the plan on one instance test. `driver_valid` is the conformance
/// driver's own verdict (with its hints, entities and second pass), when it
/// produced one.
pub fn observe(set: &SchemaSet, instance: &Path, name: &str, driver_valid: Option<bool>) {
    if !ENABLED.load(Ordering::Relaxed) {
        return;
    }
    let Ok(raw) = std::fs::read(instance) else {
        return;
    };
    let Ok(content) = xsd_schema::decode_xml_to_utf8_bytes(raw) else {
        return;
    };
    let t = Instant::now();
    let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let (data, report) = plan::build(set);
        let data = if EMITTED.load(Ordering::Relaxed) {
            if std::env::var_os("PLAN_EMITTED_HASHES").is_some() {
                // To compare the text between builds (with and without
                // `xsd11`): one line per instance test.
                println!(
                    "PLAN-EMITTED-HASH {name} {:016x}",
                    crate::emitted_plan::text_hash(&data)
                );
            }
            crate::emitted_plan::through_emitted(&data)
        } else {
            data
        };
        if std::env::var_os("PLAN_DEBUG").is_some() {
            eprintln!(
                "PLAN-DEBUG {name}: roots {} types {} names {} uncovered {:?} refused {:?}",
                data.roots.len(),
                data.types.len(),
                data.names.len(),
                report.uncovered,
                report.patterns_refused
            );
        }
        let build_ms = t.elapsed().as_secs_f64() * 1000.0;
        let validator = SchemaValidator::new(set, plan::fallback::module_flags(set.is_xsd11()));
        let dynamic = plan::dynamic_valid(&validator, &content);
        let mut scratch = plan::Scratch::new();
        let shipped = plan::check(data.as_ref(), &content, &mut scratch);
        let mut rec = Recording::default();
        let recorded = plan::check_with(data.as_ref(), &content, &mut scratch, &mut rec);
        assert_eq!(recorded, shipped, "the recording tier changed the verdict");
        let construct = describe_stop(&rec, shipped, &data, &report);
        let mut tier = plan::Delegating::new(set, &data);
        let delegating = plan::check_with(data.as_ref(), &content, &mut scratch, &mut tier);
        (build_ms, dynamic, shipped, delegating, construct)
    }));
    let mut guard = STATS.lock().unwrap_or_else(|e| e.into_inner());
    let stats = guard.get_or_insert_with(Stats::default);
    stats.instances += 1;
    let Ok((build_ms, dynamic, shipped, delegating, construct)) = outcome else {
        stats.plan_panics += 1;
        println!("  PLAN-PANIC - {name}");
        return;
    };
    stats.build_ms += build_ms;
    let g = stats.groups.entry(group_of(instance)).or_default();
    g[0] += 1;
    g[1] += usize::from(dynamic);
    g[2] += usize::from(shipped == Verdict::Valid);
    g[3] += usize::from(delegating == Verdict::Valid);
    g[4] += usize::from((shipped == Verdict::Valid || delegating == Verdict::Valid) && !dynamic);
    if dynamic {
        stats.dynamic_valid += 1;
        *stats
            .reasons_shipped
            .entry(verdict_label(shipped))
            .or_default() += 1;
        *stats
            .reasons_delegating
            .entry(verdict_label(delegating))
            .or_default() += 1;
        if delegating != Verdict::Valid {
            *stats
                .lost_by
                .entry(rough_cause(&content, delegating))
                .or_default() += 1;
        }
        if shipped != Verdict::Valid {
            *stats
                .lost_by_shipped
                .entry(rough_cause(&content, shipped))
                .or_default() += 1;
            if std::env::var_os("PLAN_STOPS").is_some() {
                // One line per dynamically valid instance the shipped tables
                // do not answer `Valid`, with where they stopped.
                println!("  PLAN-STOP {name}: {construct}");
            }
            *stats.lost_by_construct.entry(construct).or_default() += 1;
        }
    }
    for (run, v, counter) in [
        ("shipped", shipped, &mut stats.unsound_shipped),
        ("delegating", delegating, &mut stats.unsound_delegating),
    ] {
        if v == Verdict::Valid && !dynamic {
            *counter += 1;
            println!("  PLAN-UNSOUND [{run}] - {name}");
        }
    }
    if shipped == Verdict::Valid {
        stats.shipped_valid += 1;
    }
    if delegating == Verdict::Valid {
        stats.delegating_valid += 1;
    }
    if (shipped == Verdict::Valid || delegating == Verdict::Valid) && driver_valid == Some(false) {
        stats.driver_disagrees += 1;
        println!("  PLAN-DRIVER - {name}: Valid, but the conformance run did not accept it");
    }
}

/// The shipped tier, recording the first place the tables stopped.
#[derive(Default)]
struct Recording {
    stop: Option<String>,
}

impl plan::ValueTier for Recording {
    fn delegating(&self) -> bool {
        false
    }
    fn value(&mut self, _: u32, _: &str) -> bool {
        false
    }
    fn stopped(&mut self, at: plan::Stop<'_>) {
        if self.stop.is_none() {
            self.stop = Some(format!("{at:?}"));
        }
    }
}

/// The construct an `Unknown` stopped on, with the builder's reason for
/// it, digits collapsed so that reasons group.
fn describe_stop(
    rec: &Recording,
    v: Verdict,
    data: &plan::PlanData,
    report: &plan::BuildReport,
) -> String {
    let reason = match v {
        Verdict::Valid => return "Valid".into(),
        Verdict::Unknown(r) => format!("{r:?}"),
    };
    let find = |list: &[(u32, String)], id: &str| -> String {
        let id: u32 = id.parse().unwrap_or(u32::MAX);
        list.iter()
            .find(|(i, _)| *i == id)
            .map(|(_, s)| s.clone())
            .unwrap_or_else(|| "?".into())
    };
    let Some(stop) = &rec.stop else {
        return format!("{reason} / -");
    };
    // `Child(3)`, `Type(7)`, `Check(2)`, `Xsi([…])`, `Attribute(…)`, …
    let (kind, arg) = match stop.find('(') {
        Some(i) => (&stop[..i], stop[i + 1..].trim_end_matches(')')),
        None => (stop.as_str(), ""),
    };
    let what = match kind {
        "Child" => format!("declaration: {}", find(&report.child_reasons, arg)),
        "Type" => format!("type: {}", find(&report.type_reasons, arg)),
        "Check" if reason == "Construct" => format!("value: {}", find(&report.check_reasons, arg)),
        "Check" => {
            let lex = arg
                .parse::<usize>()
                .ok()
                .and_then(|i| data.checks.get(i))
                .map_or("?".to_string(), |c| format!("{:?}", c.lex));
            format!("value not accepted: {lex}")
        }
        "Xsi" => {
            let bytes: Vec<u8> = arg
                .trim_matches(['[', ']'])
                .split(", ")
                .filter_map(|b| b.parse().ok())
                .collect();
            format!("xsi:{}", String::from_utf8_lossy(&bytes))
        }
        "Attribute" => "attribute without a use (wildcard or undeclared)".into(),
        other => other.to_string(),
    };
    let mut out = String::new();
    let mut digit = false;
    for ch in format!("{reason} / {what}").chars() {
        if ch.is_ascii_digit() {
            if !digit {
                out.push('N');
            }
            digit = true;
        } else {
            out.push(ch);
            digit = false;
        }
    }
    out
}

/// A rough cause of a lost instance, for the coverage report.
fn rough_cause(content: &[u8], v: Verdict) -> String {
    let has = |needle: &[u8]| content.windows(needle.len()).any(|w| w == needle);
    let cause = if has(b"XMLSchema-instance") {
        "xsi attributes"
    } else if has(b"<!DOCTYPE") {
        "doctype"
    } else if has(b"xml:") {
        "xml: attributes"
    } else {
        "other"
    };
    format!("{} / {cause}", verdict_label(v))
}

/// Print the summary; `true` when a false `Valid` was found.
pub fn print_summary() -> bool {
    if !ENABLED.load(Ordering::Relaxed) {
        return false;
    }
    let guard = STATS.lock().unwrap_or_else(|e| e.into_inner());
    let Some(s) = guard.as_ref() else {
        println!("PLAN differential: no instance test ran");
        return false;
    };
    let pct = |n: usize| {
        if s.dynamic_valid == 0 {
            0.0
        } else {
            100.0 * n as f64 / s.dynamic_valid as f64
        }
    };
    println!();
    if EMITTED.load(Ordering::Relaxed) {
        println!("PLAN differential (T1), every plan through the generated tables' text");
    } else {
        println!("PLAN differential (T1)");
    }
    println!(
        "PLAN instances {}, dynamically valid {}, plan panics {}, plan build {:.0} ms in all",
        s.instances, s.dynamic_valid, s.plan_panics, s.build_ms
    );
    println!(
        "PLAN as shipped: Valid {} ({:.1} % of the dynamically valid), false Valid {}",
        s.shipped_valid,
        pct(s.shipped_valid),
        s.unsound_shipped
    );
    println!(
        "PLAN delegating: Valid {} ({:.1} % of the dynamically valid), false Valid {}",
        s.delegating_valid,
        pct(s.delegating_valid),
        s.unsound_delegating
    );
    println!(
        "PLAN valid instances by answer, as shipped: {:?}",
        s.reasons_shipped
    );
    println!(
        "PLAN valid instances by answer, delegating: {:?}",
        s.reasons_delegating
    );
    println!(
        "PLAN Valid where the conformance run did not accept: {}",
        s.driver_disagrees
    );
    println!(
        "PLAN valid instances not Valid delegating, by rough cause: {:?}",
        s.lost_by
    );
    println!(
        "PLAN valid instances not Valid as shipped, by rough cause: {:?}",
        s.lost_by_shipped
    );
    let mut by: Vec<_> = s.lost_by_construct.iter().collect();
    by.sort_by(|a, b| b.1.cmp(a.1).then(a.0.cmp(b.0)));
    println!(
        "PLAN valid instances not Valid as shipped, by construct: {}",
        by.iter()
            .map(|(k, n)| format!("{k}: {n}"))
            .collect::<Vec<_>>()
            .join(" | ")
    );
    for (g, [n, dv, sv, delv, unsound]) in &s.groups {
        let pct = |k: usize| {
            if *dv == 0 {
                0.0
            } else {
                100.0 * k as f64 / *dv as f64
            }
        };
        println!(
            "PLAN group {g}: instances {n}, dynamically valid {dv}, shipped Valid {sv} ({:.1} %), delegating Valid {delv} ({:.1} %), false Valid {unsound}",
            pct(*sv),
            pct(*delv)
        );
    }
    s.unsound_shipped + s.unsound_delegating + s.plan_panics > 0
}
