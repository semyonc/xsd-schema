//! The evaluation session ([`XPathSession`]): what one evaluation leaves for
//! the next, and what it must not.

use std::cell::RefCell;
use std::cmp::Ordering;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::rc::Rc;
use std::sync::{Arc, Mutex};
use std::time::{Duration, UNIX_EPOCH};

use super::*;
use crate::namespace::context::NamespaceContextSnapshot;
use crate::namespace::table::NameTable;
use crate::types::sequence::SequenceType;
use crate::xpath::collation::{Collation, CollationResolver};
use crate::xpath::context::VarStore;
use crate::xpath::functions::{DynamicFunctionSignature, FunctionSet};
use crate::xpath::RoXmlNavigator;

type Nav = RoXmlNavigator<'static>;

const XS: &str = "http://www.w3.org/2001/XMLSchema";
const EXT: &str = "http://example.com/ext";

/// The prefixes `xs` and `ext`.
fn namespaces(names: &NameTable) -> NamespaceContextSnapshot {
    let mut namespaces = NamespaceContextSnapshot::default();
    namespaces.bindings.push((names.add("xs"), names.add(XS)));
    namespaces.bindings.push((names.add("ext"), names.add(EXT)));
    namespaces
}

/// A value as text, items separated by `|`, so that two results compare.
fn render<N: DomNavigator>(value: &XPathValue<N>) -> String {
    value
        .as_slice()
        .iter()
        .map(|item| match item {
            XmlItem::Atomic(v) => v.to_string_value(),
            XmlItem::Node(_) => "<node>".to_string(),
        })
        .collect::<Vec<_>>()
        .join("|")
}

/// A result as text, or its error as text.
fn outcome<N: DomNavigator>(result: &Result<XPathValue<N>, XPathError>) -> Result<String, String> {
    result.as_ref().map(render).map_err(ToString::to_string)
}

#[test]
fn expressions_with_different_variable_counts_alternate_in_one_session() {
    let names = NameTable::new();
    let ctx = XPathContext::new(&names);
    let three = XPathExpr::compile_with_vars("$a + $b * $c", &ctx, &["a", "b", "c"]).unwrap();
    let one = XPathExpr::compile_with_vars("$x * 10", &ctx, &["x"]).unwrap();
    let local = XPathExpr::compile("sum(for $i in 1 to 4 return $i)", &ctx).unwrap();

    let mut session = XPathSession::<Nav>::new();
    for i in 0..5i64 {
        let result = three
            .evaluator(&ctx)
            .with_variable("a", i)
            .unwrap()
            .with_variable("b", 2)
            .unwrap()
            .with_variable("c", 3)
            .unwrap()
            .run_in_session(&mut session, None);
        assert_eq!(outcome(&result), Ok((i + 6).to_string()));
        let result = one
            .evaluator(&ctx)
            .with_variable("x", i)
            .unwrap()
            .run_in_session(&mut session, None);
        assert_eq!(outcome(&result), Ok((i * 10).to_string()));
        let result = local.evaluator(&ctx).run_in_session(&mut session, None);
        assert_eq!(outcome(&result), Ok("10".to_string()));

        // The store is as long as the longest expression needs, and holds no
        // value between evaluations.
        let variables = session.state.variables();
        assert_eq!(variables.len(), 3);
        assert_eq!(variables.written(), Some(&[][..]));
        assert!((0..3).all(|slot| variables.get(slot).is_none()));
    }
}

#[test]
fn a_variable_bound_in_one_evaluation_is_unset_in_the_next() {
    let names = NameTable::new();
    let ctx = XPathContext::new(&names);
    let expr = XPathExpr::compile_with_vars("$a", &ctx, &["a"]).unwrap();
    let unset = outcome(&expr.evaluator(&ctx).run::<Nav>());
    assert!(
        unset.as_ref().is_err_and(|e| e.contains("XPDY0002")),
        "{unset:?}"
    );

    let mut session = XPathSession::<Nav>::new();
    for value in 1..4 {
        let bound = expr
            .evaluator(&ctx)
            .with_variable("a", value)
            .unwrap()
            .run_in_session(&mut session, None);
        assert_eq!(outcome(&bound), Ok(value.to_string()));
        // The same error, message included, as without a session.
        let again = expr.evaluator(&ctx).run_in_session(&mut session, None);
        assert_eq!(outcome(&again), unset);
    }
}

#[test]
fn a_local_variable_does_not_outlive_its_evaluation() {
    let names = NameTable::new();
    let ctx = XPathContext::new(&names);
    // `$i` and `$a` live in the same slot of their expressions.
    let local = XPathExpr::compile("sum(for $i in (1, 2) return $i)", &ctx).unwrap();
    let external = XPathExpr::compile_with_vars("$a", &ctx, &["a"]).unwrap();
    assert_eq!(external.external_vars()[0].slot, 0);
    let unset = outcome(&external.evaluator(&ctx).run::<Nav>());
    assert!(unset.is_err());

    let mut session = XPathSession::<Nav>::new();
    let sum = local.evaluator(&ctx).run_in_session(&mut session, None);
    assert_eq!(outcome(&sum), Ok("3".to_string()));
    let read = external.evaluator(&ctx).run_in_session(&mut session, None);
    assert_eq!(outcome(&read), unset);
}

#[test]
fn a_store_put_in_place_by_a_setup_callback_is_cleared_and_kept() {
    let names = NameTable::new();
    let ctx = XPathContext::new(&names);
    let expr = XPathExpr::compile_with_vars("$a", &ctx, &["a"]).unwrap();
    let slot = expr.external_vars()[0].slot;
    let unset = outcome(&expr.evaluator(&ctx).run::<Nav>());

    let mut session = XPathSession::<Nav>::new();
    let result = expr
        .evaluator(&ctx)
        .run_in_session_with(&mut session, None, |eval| {
            let mut own = VarStore::new(4);
            own.set(slot, XPathValue::integer(num_bigint::BigInt::from(5)));
            eval.context().variables = own;
        });
    assert_eq!(outcome(&result), Ok("5".to_string()));

    // The host's store is now the session's: cleared whole once, then kept
    // with a record of its writes like the session's own.
    let variables = session.state.variables();
    assert_eq!(variables.len(), 4);
    assert!(variables.get(slot).is_none());
    assert_eq!(variables.written(), Some(&[][..]));

    let read = expr.evaluator(&ctx).run_in_session(&mut session, None);
    assert_eq!(outcome(&read), unset);
    let bound = expr
        .evaluator(&ctx)
        .with_variable("a", 6)
        .unwrap()
        .run_in_session(&mut session, None);
    assert_eq!(outcome(&bound), Ok("6".to_string()));
    let variables = session.state.variables();
    assert_eq!((variables.len(), variables.written()), (4, Some(&[][..])));
}

#[test]
fn a_store_kept_across_evaluations_lists_each_written_slot_once() {
    let mut store: VarStore<i32> = VarStore::new(3);
    assert_eq!(store.written(), None);
    store.clear_written();
    assert_eq!(store.written(), Some(&[][..]));

    // A write and a clear in a loop: the slot is listed once.
    for i in 0..1000 {
        store.set(1, i);
        store.clear_slot(1);
    }
    store.set(2, 7);
    store.set(1, 8);
    store.set(2, 9);
    assert_eq!(store.written(), Some(&[1, 2][..]));

    let generations = [
        store.generation(0),
        store.generation(1),
        store.generation(2),
    ];
    store.clear_written();
    assert_eq!(store.written(), Some(&[][..]));
    assert!((0..3).all(|slot| store.get(slot).is_none()));
    // A slot cleared counts as written; a slot not written keeps its count.
    assert_eq!(store.generation(0), generations[0]);
    assert_eq!(store.generation(1), generations[1] + 1);
    assert_eq!(store.generation(2), generations[2] + 1);

    // Grown slots are recorded too, and a clone keeps its own record.
    store.ensure_len(5);
    assert_eq!(store.len(), 5);
    store.set(4, 1);
    assert_eq!(store.written(), Some(&[4][..]));
    let clone = store.clone();
    assert_eq!(clone.written(), Some(&[4][..]));
    assert_ne!(clone.serial(), store.serial());
    store.ensure_len(2);
    assert_eq!(store.len(), 5);
}

#[test]
fn a_store_that_keeps_no_record_is_cleared_whole() {
    let mut store: VarStore<i32> = VarStore::new(3);
    store.set(0, 1);
    store.set(2, 3);
    let untouched = store.generation(1);
    store.clear_written();
    assert!((0..3).all(|slot| store.get(slot).is_none()));
    assert_eq!(store.generation(1), untouched + 1);
    assert_eq!(store.written(), Some(&[][..]));
}

#[test]
fn a_nested_evaluation_uses_a_second_session() {
    // The host's stack of sessions, one per level of nesting below the outer
    // evaluation's.
    let stack: Arc<Mutex<Vec<XPathSession<Nav>>>> = Arc::default();
    let inner_stack = Arc::clone(&stack);
    let mut functions: FunctionSet<Nav> = FunctionSet::with_builtins();
    functions.register(
        DynamicFunctionSignature::new(
            EXT,
            "inner",
            vec![SequenceType::string()],
            SequenceType::string(),
        ),
        move |ctx, args| {
            // The same slot as the outer expression's `$a`.
            let inner =
                XPathExpr::compile_with_vars("concat('[', $a, ']')", ctx.static_context, &["a"])?;
            let a = args.into_iter().next().unwrap_or_else(XPathValue::empty);
            let mut session = inner_stack.lock().unwrap().pop().unwrap_or_default();
            let in_session = inner.evaluator(ctx.static_context).run_in_session_with(
                &mut session,
                None,
                |eval| {
                    eval.set_variable_by_name("a", a.clone()).unwrap();
                },
            );
            inner_stack.lock().unwrap().push(session);
            let alone = inner
                .evaluator(ctx.static_context)
                .run_with::<Nav, _>(|eval| eval.set_variable_by_name("a", a).unwrap());
            assert_eq!(outcome(&in_session), outcome(&alone));
            in_session
        },
    );

    let names = NameTable::new();
    let ctx = XPathContext::new(&names)
        .with_namespaces(namespaces(&names))
        .with_function_catalog(&functions);
    let outer =
        XPathExpr::compile_with_vars("concat($a, ext:inner(string($a + 1)), $a)", &ctx, &["a"])
            .unwrap();
    assert_eq!(outer.external_vars()[0].slot, 0);

    let mut session = XPathSession::new();
    for i in 0..3 {
        let result = outer
            .evaluator(&ctx)
            .with_variable("a", i)
            .unwrap()
            .run_in_session_with(&mut session, None, |eval| {
                eval.context().set_function_evaluator(Some(&functions));
            });
        // The outer `$a` is intact after the inner evaluation.
        assert_eq!(outcome(&result), Ok(format!("{i}[{}]{i}", i + 1)));
    }
    // One level of nesting, one session for it.
    assert_eq!(stack.lock().unwrap().len(), 1);
}

#[test]
fn each_evaluation_hands_over_its_own_warnings() {
    let names = NameTable::new();
    let ctx = XPathContext::new(&names).with_namespaces(namespaces(&names));
    let expr = XPathExpr::compile(
        "xs:dayTimeDuration('PT0.1234567890123456789012345678S') + xs:dayTimeDuration('PT59S')",
        &ctx,
    )
    .unwrap();

    let quiet = XPathExpr::compile("1 + 1", &ctx).unwrap();
    let uncollected = |session: &mut XPathSession<Nav>| {
        for _ in 0..3 {
            expr.evaluator(&ctx).run_in_session(session, None).unwrap();
        }
    };
    let collected = |expr: &XPathExpr, session: &mut XPathSession<Nav>| {
        let warnings = RefCell::new(Vec::new());
        expr.evaluator(&ctx)
            .with_warnings(&warnings)
            .run_in_session(session, None)
            .unwrap();
        let codes: Vec<_> = warnings.borrow().iter().map(|w| w.code()).collect();
        codes
    };

    let mut session = XPathSession::<Nav>::new();
    // Without a collector, the warnings of an evaluation are dropped, and its
    // sites warn again in the next one.
    uncollected(&mut session);
    assert_eq!(collected(&expr, &mut session), ["xs-seconds-capacity"]);
    uncollected(&mut session);
    assert!(collected(&quiet, &mut session).is_empty());
    // One per evaluation.
    assert_eq!(collected(&expr, &mut session), ["xs-seconds-capacity"]);
    assert_eq!(collected(&expr, &mut session), ["xs-seconds-capacity"]);
}

#[test]
fn the_current_date_time_is_read_once_per_session() {
    let names = NameTable::new();
    let ctx = XPathContext::new(&names);
    let expr = XPathExpr::compile("string(current-dateTime())", &ctx).unwrap();
    let now = |session: &mut XPathSession<Nav>| {
        render(&expr.evaluator(&ctx).run_in_session(session, None).unwrap())
    };

    let mut session = XPathSession::new();
    let first = now(&mut session);
    std::thread::sleep(Duration::from_millis(2));
    assert_eq!(now(&mut session), first);

    // A set instant, in each evaluation's implicit timezone.
    session.set_current_time(UNIX_EPOCH + Duration::from_secs(1_000_000_000));
    assert_eq!(now(&mut session), "2001-09-09T01:46:40Z");
    session.set_implicit_timezone(Some(TimezoneOffset::from_hm(5, 30)));
    assert_eq!(now(&mut session), "2001-09-09T07:16:40+05:30");
    let other = expr
        .evaluator(&ctx)
        .run_in_session_with(&mut session, None, |eval| {
            eval.context().implicit_timezone = Some(TimezoneOffset(-120));
        });
    assert_eq!(outcome(&other), Ok("2001-09-08T23:46:40-02:00".to_string()));
    assert_eq!(now(&mut session), "2001-09-09T07:16:40+05:30");
    session.set_implicit_timezone(None);
    assert_eq!(now(&mut session), "2001-09-09T01:46:40Z");
}

#[test]
fn the_implicit_timezone_is_the_sessions_or_the_static_contexts() {
    let names = NameTable::new();
    let ctx = XPathContext::new(&names).with_implicit_timezone(TimezoneOffset::from_hm(1, 0));
    let expr = XPathExpr::compile("string(implicit-timezone())", &ctx).unwrap();
    let mut session = XPathSession::<Nav>::new();
    let zone = |session: &mut XPathSession<Nav>| {
        render(&expr.evaluator(&ctx).run_in_session(session, None).unwrap())
    };
    assert_eq!(zone(&mut session), "PT1H");
    session.set_implicit_timezone(Some(TimezoneOffset::from_hm(5, 30)));
    assert_eq!(zone(&mut session), "PT5H30M");
    session.set_implicit_timezone(None);
    assert_eq!(zone(&mut session), "PT1H");
}

#[test]
fn the_instant_survives_an_error_a_caught_panic_and_a_replaced_context() {
    // `ext:record($t)` keeps what it is given and panics.
    let recorded: Arc<Mutex<Option<String>>> = Arc::default();
    let record = Arc::clone(&recorded);
    let mut functions: FunctionSet<Nav> = FunctionSet::with_builtins();
    functions.register(
        DynamicFunctionSignature::new(
            EXT,
            "record",
            vec![SequenceType::string()],
            SequenceType::string(),
        ),
        move |_ctx, args| {
            *record.lock().unwrap() = Some(render(&args[0]));
            panic!("ext:record panics on purpose");
        },
    );
    let names = NameTable::new();
    let ctx = XPathContext::new(&names)
        .with_namespaces(namespaces(&names))
        .with_function_catalog(&functions);
    let read_then_panic =
        XPathExpr::compile("ext:record(string(current-dateTime()))", &ctx).unwrap();
    let now = XPathExpr::compile("string(current-dateTime())", &ctx).unwrap();
    let fails = XPathExpr::compile("xs:date('not a date')", &ctx).unwrap();
    let current = |session: &mut XPathSession<Nav>| {
        render(&now.evaluator(&ctx).run_in_session(session, None).unwrap())
    };

    let mut session = XPathSession::<Nav>::new();
    // The session's first reading of the clock, in an evaluation that panics.
    let panicked = catch_unwind(AssertUnwindSafe(|| {
        read_then_panic
            .evaluator(&ctx)
            .run_in_session_with(&mut session, None, |eval| {
                eval.context().set_function_evaluator(Some(&functions));
            })
    }));
    assert!(panicked.is_err());
    let instant = recorded
        .lock()
        .unwrap()
        .clone()
        .expect("read before the panic");
    std::thread::sleep(Duration::from_millis(2));
    assert_eq!(current(&mut session), instant);

    // An evaluation that fails.
    assert!(fails
        .evaluator(&ctx)
        .run_in_session(&mut session, None)
        .is_err());
    assert_eq!(current(&mut session), instant);

    // A setup callback that panics.
    let panicked = catch_unwind(AssertUnwindSafe(|| {
        now.evaluator(&ctx)
            .run_in_session_with(&mut session, None, |_| {
                panic!("the setup panics on purpose")
            })
    }));
    assert!(panicked.is_err());
    assert_eq!(current(&mut session), instant);

    // A setup callback that replaces the context: that evaluation reads a
    // clock of its own; the session keeps its instant.
    let replaced = now
        .evaluator(&ctx)
        .run_in_session_with(&mut session, None, |eval| {
            *eval.context() = DynamicContext::new(&ctx, 0);
        });
    assert!(replaced.is_ok());
    assert_eq!(current(&mut session), instant);

    // A set instant replaces the one read.
    session.set_current_time(UNIX_EPOCH);
    assert_eq!(current(&mut session), "1970-01-01T00:00:00Z");
}

#[test]
fn a_panic_in_a_setup_callback_leaves_the_session_usable() {
    let names = NameTable::new();
    let ctx = XPathContext::new(&names);
    let expr = XPathExpr::compile_with_vars("$a", &ctx, &["a"]).unwrap();
    let unset = outcome(&expr.evaluator(&ctx).run::<Nav>());

    let mut session = XPathSession::<Nav>::new();
    let one = expr
        .evaluator(&ctx)
        .with_variable("a", 1)
        .unwrap()
        .run_in_session(&mut session, None);
    assert_eq!(outcome(&one), Ok("1".to_string()));
    let panicked = catch_unwind(AssertUnwindSafe(|| {
        expr.evaluator(&ctx)
            .with_variable("a", 2)
            .unwrap()
            .run_in_session_with(&mut session, None, |_| {
                panic!("the setup panics on purpose")
            })
    }));
    assert!(panicked.is_err());
    // The storage went with the panic; the next evaluation starts anew.
    assert!(session.lent);
    assert_eq!(
        outcome(&expr.evaluator(&ctx).run_in_session(&mut session, None)),
        unset
    );
    // New storage, with an identity of its own: not the empty values the
    // session held while its storage was out.
    assert_ne!(session.state.variables().serial(), 0);
    let three = expr
        .evaluator(&ctx)
        .with_variable("a", 3)
        .unwrap()
        .run_in_session(&mut session, None);
    assert_eq!(outcome(&three), Ok("3".to_string()));
}

#[test]
fn a_comparison_index_is_not_reused_under_another_timezone() {
    let names = NameTable::new();
    let ctx = XPathContext::new(&names).with_namespaces(namespaces(&names));
    // Untimezoned dates on the right take the implicit timezone; the index is
    // built on that operand on the second item and probed on the others.
    let expr = XPathExpr::compile(
        "string-join(for $d in (xs:date('2020-01-01Z'), xs:date('2020-01-02Z'), \
         xs:date('2020-01-01+05:00'), xs:date('2020-01-02+05:00'))\
         [. = (xs:date('2020-01-01'), xs:date('2020-01-02'))] return string($d), ' ')",
        &ctx,
    )
    .unwrap();
    let utc = (TimezoneOffset::UTC, "2020-01-01Z 2020-01-02Z");
    let east = (
        TimezoneOffset::from_hm(5, 0),
        "2020-01-01+05:00 2020-01-02+05:00",
    );

    let mut session = XPathSession::<Nav>::new();
    for (zone, expected) in [utc, east, utc, east] {
        session.set_implicit_timezone(Some(zone));
        let in_session = expr.evaluator(&ctx).run_in_session(&mut session, None);
        let alone = expr.evaluator(&ctx).run_with::<Nav, _>(|eval| {
            eval.context().implicit_timezone = Some(zone);
        });
        assert_eq!(outcome(&in_session), Ok(expected.to_string()));
        assert_eq!(outcome(&in_session), outcome(&alone));
    }
    // The index was used, and is gone after each evaluation.
    let cache = session.state.compare_cache();
    assert!(cache.answered() > 0);
    assert!(cache.is_empty());
}

/// Compares ASCII letters without regard to case, with a sort key so that the
/// engine indexes comparisons under it.
struct AsciiCaseless;

impl Collation for AsciiCaseless {
    fn compare(&self, a: &str, b: &str) -> Ordering {
        a.bytes()
            .map(|b| b.to_ascii_lowercase())
            .cmp(b.bytes().map(|b| b.to_ascii_lowercase()))
    }

    fn sort_key(&self, s: &str) -> Option<Vec<u8>> {
        Some(s.bytes().map(|b| b.to_ascii_lowercase()).collect())
    }
}

const CASELESS: &str = "http://example.com/collation/ascii-caseless";

#[derive(Debug)]
struct Caseless;

impl CollationResolver for Caseless {
    fn resolve(&self, uri: &str) -> Option<Rc<dyn Collation>> {
        (uri == CASELESS).then(|| Rc::new(AsciiCaseless) as Rc<dyn Collation>)
    }
}

#[test]
fn a_comparison_follows_the_default_collation_of_each_evaluation() {
    let names = NameTable::new();
    let resolver = Caseless;
    let plain = XPathContext::new(&names).with_collation_resolver(&resolver);
    let caseless = XPathContext::new(&names)
        .with_collation_resolver(&resolver)
        .with_default_collation(CASELESS);
    // One compiled expression, evaluated under either static context.
    let expr =
        XPathExpr::compile("count(('A', 'b', 'C', 'd', 'a')[. = ('a', 'B')])", &plain).unwrap();

    let mut session = XPathSession::<Nav>::new();
    for (ctx, expected) in [
        (&plain, "1"),
        (&caseless, "3"),
        (&plain, "1"),
        (&caseless, "3"),
    ] {
        let in_session = expr.evaluator(ctx).run_in_session(&mut session, None);
        let alone = expr.evaluator(ctx).run::<Nav>();
        assert_eq!(outcome(&in_session), Ok(expected.to_string()));
        assert_eq!(outcome(&in_session), outcome(&alone));
    }
}

#[test]
fn the_base_uri_is_the_static_contexts_in_every_evaluation() {
    let names = NameTable::new();
    let a = XPathContext::new(&names).with_base_uri("http://example.com/a/");
    let b = XPathContext::new(&names).with_base_uri("http://example.com/b/");
    let none = XPathContext::new(&names);
    let expr = XPathExpr::compile("string(static-base-uri())", &a).unwrap();

    let mut session = XPathSession::<Nav>::new();
    let base = |ctx: &XPathContext<'_>, session: &mut XPathSession<Nav>| {
        render(&expr.evaluator(ctx).run_in_session(session, None).unwrap())
    };
    assert_eq!(base(&a, &mut session), "http://example.com/a/");
    let overridden = expr
        .evaluator(&a)
        .run_in_session_with(&mut session, None, |eval| {
            eval.context().base_uri = Some("http://example.com/override/".to_string());
        });
    assert_eq!(
        outcome(&overridden),
        Ok("http://example.com/override/".to_string())
    );
    assert_eq!(base(&b, &mut session), "http://example.com/b/");
    assert_eq!(base(&none, &mut session), "");
    assert_eq!(base(&a, &mut session), "http://example.com/a/");
}

#[test]
fn a_session_shows_what_it_keeps_as_counts() {
    let names = NameTable::new();
    let ctx = XPathContext::new(&names);
    let mut session = XPathSession::<Nav>::new();
    assert_eq!(
        format!("{session:?}"),
        "XPathSession { variable_slots: 0, compiled_regexes: 0, \
         current_time: not read yet, implicit_timezone: None, .. }"
    );

    let expr = XPathExpr::compile_with_vars(
        "matches($a, '^x') or matches($b, 'y$') or $c",
        &ctx,
        &["a", "b", "c"],
    )
    .unwrap();
    let long = "a value the output leaves out ".repeat(10);
    session.set_current_time(UNIX_EPOCH + Duration::from_millis(1_000_000_000_250));
    session.set_implicit_timezone(Some(TimezoneOffset::from_hm(5, 30)));
    let result = expr
        .evaluator(&ctx)
        .with_variable("a", long.as_str())
        .unwrap()
        .with_variable("b", "y")
        .unwrap()
        .with_variable("c", false)
        .unwrap()
        .run_in_session(&mut session, None)
        .unwrap();
    assert_eq!(result.as_bool(), Some(true));
    let shown = format!("{session:?}");
    assert_eq!(
        shown,
        "XPathSession { variable_slots: 3, compiled_regexes: 2, \
         current_time: 2001-09-09T01:46:40.25Z, implicit_timezone: Some(TimezoneOffset(330)), .. }"
    );
    assert!(!shown.contains("leaves out"));

    // An evaluation that panics takes the storage with it.
    let panicked = catch_unwind(AssertUnwindSafe(|| {
        expr.evaluator(&ctx)
            .run_in_session_with(&mut session, None, |_| {
                panic!("the setup panics on purpose")
            })
    }));
    assert!(panicked.is_err());
    assert!(format!("{session:?}").starts_with(
        "XPathSession { variable_slots: 0, compiled_regexes: 0, \
         current_time: 2001-09-09T01:46:40.25Z,"
    ));
}

#[test]
fn a_session_compiles_each_regular_expression_once() {
    let names = NameTable::new();
    let ctx = XPathContext::new(&names);
    let expr = XPathExpr::compile_with_vars(r"matches($s, '^\p{Lu}')", &ctx, &["s"]).unwrap();
    let mut session = XPathSession::<Nav>::new();
    for i in 0..100 {
        let word = if i % 2 == 0 { "Upper" } else { "lower" };
        let result = expr
            .evaluator(&ctx)
            .with_variable("s", word)
            .unwrap()
            .run_in_session(&mut session, None)
            .unwrap();
        assert_eq!(result.as_bool(), Some(i % 2 == 0));
    }
    let regexes = session.state.regex_cache();
    assert_eq!(regexes.compiles(), 1);
    assert_eq!(regexes.hits(), 99);
}

#[test]
fn a_regex_cache_lent_to_an_evaluation_is_used_instead_of_the_sessions() {
    let names = NameTable::new();
    let ctx = XPathContext::new(&names);
    let expr = XPathExpr::compile_with_vars(r"matches($s, '^\p{Lu}')", &ctx, &["s"]).unwrap();
    let lent = RegexCache::new();
    let mut session = XPathSession::<Nav>::new();
    for i in 0..10 {
        let word = if i % 2 == 0 { "Upper" } else { "lower" };
        let result = expr
            .evaluator(&ctx)
            .with_regex_cache(&lent)
            .with_variable("s", word)
            .unwrap()
            .run_in_session(&mut session, None)
            .unwrap();
        assert_eq!(result.as_bool(), Some(i % 2 == 0));
    }
    assert_eq!((lent.compiles(), lent.hits()), (1, 9));
    let own = session.state.regex_cache();
    assert_eq!((own.compiles(), own.hits()), (0, 0));

    // Without one, the session's own table is used again.
    let result = expr
        .evaluator(&ctx)
        .with_variable("s", "Upper")
        .unwrap()
        .run_in_session(&mut session, None)
        .unwrap();
    assert_eq!(result.as_bool(), Some(true));
    let own = session.state.regex_cache();
    assert_eq!((own.compiles(), own.hits()), (1, 0));
    assert_eq!((lent.compiles(), lent.hits()), (1, 9));
}

#[test]
fn a_comparison_is_still_indexed_within_a_session_evaluation() {
    let names = NameTable::new();
    let ctx = XPathContext::new(&names);
    let expr =
        XPathExpr::compile_with_vars("count($big[not(. = $c)])", &ctx, &["big", "c"]).unwrap();
    let integers = |range: std::ops::RangeInclusive<i64>| {
        XPathValue::<Nav>::from_sequence(
            range
                .map(|i| XmlItem::Atomic(crate::types::XmlValue::integer(i.into())))
                .collect(),
        )
    };
    let setup = |eval: &mut TypedEvaluator<'_, '_, '_, Nav>| {
        eval.set_variable_by_name("big", integers(1..=1000))
            .unwrap();
        eval.set_variable_by_name("c", integers(1..=10)).unwrap();
    };

    let mut session = XPathSession::<Nav>::new();
    let mut answered = 0;
    for _ in 0..2 {
        let result = expr
            .evaluator(&ctx)
            .run_in_session_with(&mut session, None, setup);
        assert_eq!(outcome(&result), Ok("990".to_string()));
        let cache = session.state.compare_cache();
        assert!(cache.answered() > answered);
        answered = cache.answered();
    }
}

#[test]
fn a_session_is_send_and_sync_when_its_navigator_is() {
    fn send<T: Send>() {}
    fn sync<T: Sync>() {}
    send::<XPathSession<RoXmlNavigator<'static>>>();
    sync::<XPathSession<RoXmlNavigator<'static>>>();

    // And neither when the navigator is neither: these lines stop compiling if
    // the type implements the trait (both impls apply and the call is
    // ambiguous).
    trait AmbiguousIfSend<A> {
        fn some_item() {}
    }
    impl<T: ?Sized> AmbiguousIfSend<()> for T {}
    impl<T: ?Sized + Send> AmbiguousIfSend<u8> for T {}
    trait AmbiguousIfSync<A> {
        fn some_item() {}
    }
    impl<T: ?Sized> AmbiguousIfSync<()> for T {}
    impl<T: ?Sized + Sync> AmbiguousIfSync<u8> for T {}
    type OverBuffer = XPathSession<crate::document::BufferDocNavigator<'static>>;
    <OverBuffer as AmbiguousIfSend<_>>::some_item();
    <OverBuffer as AmbiguousIfSync<_>>::some_item();
}
