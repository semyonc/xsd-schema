//! The functions of the generated modules (`check`, `validate`,
//! `with_schema_set`) against the dynamic validator over the set compiled
//! here the ordinary way, and the tables read by many threads at once.

use xsd_schema::plan::emit::first_difference;
use xsd_schema::plan::{self, PlanData, PlanRef, Scratch, ValidateError, Verdict};
use xsd_schema::validation::{
    drive_quick_xml_bytes, CollectingValidationSink, SchemaValidator, SchemaValidity,
    ValidationFlags,
};
use xsd_schema::SchemaSet;
use xsd_schema_codegen_fixture as fx;

#[allow(dead_code)]
#[path = "../modules.rs"]
mod modules;
#[allow(dead_code)]
#[path = "../support.rs"]
mod support;

use modules::{Module, MODULES};
use support::{built, in_process, mutants, root};

/// A module's functions, and its tables.
struct Functions {
    check: fn(&[u8], &mut Scratch) -> Verdict,
    validate: fn(&[u8]) -> Result<(), ValidateError>,
    /// The plan of the set `with_schema_set` lends, for these roots.
    plan_of_its_set: fn(&[(String, String)]) -> PlanData,
    plan: PlanRef<'static>,
}

macro_rules! functions {
    ($m:ident) => {
        Functions {
            check: fx::$m::check,
            validate: fx::$m::validate,
            plan_of_its_set: |roots| {
                fx::$m::with_schema_set(|set| plan::build_roots(set, roots).expect("plan").0)
                    .expect("the module's set")
            },
            plan: fx::$m::PLAN,
        }
    };
}

/// The functions of a module this crate exports.
fn functions(name: &str) -> Option<Functions> {
    match name {
        "order" => Some(functions!(order)),
        "wide" => Some(functions!(wide)),
        "utf16" => Some(functions!(utf16)),
        #[cfg(feature = "v11-module")]
        "v11" => Some(functions!(v11)),
        _ => None,
    }
}

/// The flags of a module's `validate`: the defaults, and the evaluation of
/// assertions for an XSD 1.1 module.
fn flags(m: &Module) -> ValidationFlags {
    plan::fallback::module_flags(m.xsd11)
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

fn as_text(r: Result<(), ValidateError>) -> Result<(), Vec<String>> {
    match r {
        Ok(()) => Ok(()),
        Err(ValidateError::Invalid(i)) => Err(i.errors().iter().map(|e| e.to_string()).collect()),
        Err(ValidateError::Drive(e)) => Err(vec![e.to_string()]),
        Err(e) => panic!("no dynamic validator: {e}"),
    }
}

/// A message that cites a schema document names it by its location: the
/// file here, `xsd-schema-module:///<key>` in the module's set (the key is the
/// path under the crate root). Both as keys.
fn at_keys(r: Result<(), Vec<String>>) -> Result<(), Vec<String>> {
    let mut roots = vec![format!("{}/", root().display())];
    if let Ok(c) = root().canonicalize() {
        roots.push(format!("{}/", c.display()));
    }
    r.map_err(|v| {
        v.into_iter()
            .map(|m| {
                let mut m = m.replace("xsd-schema-module:///", "");
                for r in &roots {
                    m = m.replace(r.as_str(), "");
                }
                m
            })
            .collect()
    })
}

/// The fixture's documents of `m` and their mutants.
fn inputs(m: &Module) -> Vec<String> {
    let mut out = Vec::new();
    for doc in m.documents {
        let text = std::fs::read_to_string(root().join(doc)).expect("document");
        out.extend(mutants(&text));
        out.push(text);
    }
    out
}

#[test]
fn validate_is_the_dynamic_validators_verdict() {
    let mut compared = 0;
    for m in MODULES.iter().filter(|m| built(m)) {
        let Some(f) = functions(m.name) else {
            continue;
        };
        let (set, _) = in_process(m);
        let mut scratch = Scratch::new();
        let (mut ok, mut refused, mut fast) = (0, 0, 0);
        for input in inputs(m) {
            let bytes = input.as_bytes();
            let expected = dynamic(&set, flags(m), bytes);
            assert_eq!(
                at_keys(as_text((f.validate)(bytes))),
                at_keys(expected.clone()),
                "{}: {input}",
                m.name
            );
            if (f.check)(bytes, &mut scratch) == Verdict::Valid {
                assert!(expected.is_ok(), "false Valid: {input}");
                fast += 1;
            }
            if expected.is_ok() {
                ok += 1;
            } else {
                refused += 1;
            }
            compared += 1;
        }
        if !m.documents.is_empty() {
            assert!(
                ok > 0 && refused > 0 && fast > 0,
                "{}: {ok} {refused} {fast}",
                m.name
            );
        }
    }
    assert!(compared > 1000, "{compared}");
}

#[test]
fn with_schema_set_lends_the_generators_set() {
    for m in MODULES.iter().filter(|m| built(m)) {
        let Some(f) = functions(m.name) else {
            continue;
        };
        let roots: Vec<(String, String)> = m
            .roots
            .iter()
            .map(|(ns, local)| (ns.to_string(), local.to_string()))
            .collect();
        let data = (f.plan_of_its_set)(&roots);
        assert_eq!(
            first_difference(&data.as_ref(), &f.plan),
            None,
            "{}",
            m.name
        );
    }
}

#[test]
fn calls_inside_with_schema_set_reach_the_same_set() {
    let doc = std::fs::read(root().join("documents/order-invalid-1.xml")).expect("document");
    let (same, refused, other) = fx::order::with_schema_set(|outer| {
        let same = fx::order::with_schema_set(|inner| std::ptr::eq(outer, inner)).expect("inner");
        let refused = fx::order::validate(&doc).is_err();
        // Another module's set, inside this one's.
        let other = fx::wide::with_schema_set(|w| !std::ptr::eq(outer, w)).expect("wide");
        (same, refused, other)
    })
    .expect("outer");
    assert!(same && refused && other);
}

/// Many threads share the one static plan: each with a scratch of its own,
/// in its own order, and every thread gets the answers of one thread alone.
#[test]
fn many_threads_share_one_static_plan() {
    fn shared<T: Sync + 'static>(_: &'static T) {}
    shared(&fx::order::PLAN);
    shared(&fx::wide::PLAN);

    let m = MODULES.iter().find(|m| m.name == "order").expect("order");
    let inputs = inputs(m);
    let mut scratch = Scratch::new();
    let expected: Vec<(Verdict, bool)> = inputs
        .iter()
        .map(|i| {
            let b = i.as_bytes();
            (
                fx::order::check(b, &mut scratch),
                fx::order::validate(b).is_ok(),
            )
        })
        .collect();
    let plan_at = &fx::order::PLAN as *const PlanRef<'static> as usize;
    const THREADS: usize = 16;
    std::thread::scope(|s| {
        for t in 0..THREADS {
            let (inputs, expected) = (&inputs, &expected);
            s.spawn(move || {
                // One static: the same address in every thread.
                assert_eq!(
                    &fx::order::PLAN as *const PlanRef<'static> as usize,
                    plan_at
                );
                let mut scratch = Scratch::new();
                let n = inputs.len();
                for k in 0..n {
                    let i = (k * 7 + t * 131) % n;
                    let b = inputs[i].as_bytes();
                    let got = (
                        fx::order::check(b, &mut scratch),
                        // Every fourth thread validates too, so that some
                        // threads compile a set of their own and some never do.
                        if t % 4 == 0 {
                            fx::order::validate(b).is_ok()
                        } else {
                            expected[i].1
                        },
                    );
                    assert_eq!(got, expected[i], "thread {t}, input {i}");
                }
            });
        }
    });
}

#[test]
fn one_scratch_serves_every_module() {
    let mut shared = Scratch::new();
    let mut answers = 0;
    for m in MODULES.iter().filter(|m| built(m)) {
        let Some(f) = functions(m.name) else {
            continue;
        };
        for input in inputs(m).iter().take(200) {
            let b = input.as_bytes();
            let alone = (f.check)(b, &mut Scratch::new());
            assert_eq!((f.check)(b, &mut shared), alone, "{}", m.name);
            // The scratch now holds this module's state: another module next.
            let _ = fx::wide::check(b, &mut shared);
            answers += 1;
        }
    }
    assert!(answers > 0);
}

/// An XSD 1.1 module's `validate` evaluates assertions, which the default
/// validation flags leave out: each document that breaks one (of its type,
/// inherited from a base type, an assertion facet) is refused, though `check`
/// leaves it to the dynamic validator, and the document whose assertions all
/// hold is accepted.
#[cfg(feature = "v11-module")]
#[test]
fn an_xsd11_modules_validate_evaluates_assertions() {
    for name in [
        "v11-invalid-assert.xml",
        "v11-invalid-inherited-assert.xml",
        "v11-invalid-assertion-facet.xml",
    ] {
        let doc = std::fs::read(root().join("documents").join(name)).expect("document");
        assert!(
            matches!(
                fx::v11::check(&doc, &mut Scratch::new()),
                Verdict::Unknown(_)
            ),
            "{name}"
        );
        match fx::v11::validate(&doc) {
            Err(ValidateError::Invalid(i)) => {
                assert!(
                    i.errors()
                        .iter()
                        .any(|e| e.constraint.starts_with("cvc-assertion")),
                    "{name}: {i}"
                );
            }
            other => panic!("{name}: {other:?}"),
        }
    }
    let doc = std::fs::read(root().join("documents/v11-valid-assert.xml")).expect("document");
    assert!(matches!(
        fx::v11::check(&doc, &mut Scratch::new()),
        Verdict::Unknown(_)
    ));
    assert!(fx::v11::validate(&doc).is_ok());
}
