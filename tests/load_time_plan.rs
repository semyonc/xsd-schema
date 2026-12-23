//! A plan built in a running program (`plan::Plan`, feature `plan-build`):
//! the public API alone. Its tables are the builder's (a unit test in
//! `plan/load.rs` compares them), so these tests check the wrapper: the two
//! constructors and their errors, `check`, the report, and that one plan
//! serves many threads.
#![cfg(feature = "plan-build")]

use std::error::Error;
use std::sync::Arc;

use xsd_schema::plan::{Plan, PlanError, PlanReport, Scratch, Verdict};
use xsd_schema::validation::{
    drive_quick_xml_bytes, CollectingValidationSink, SchemaValidator, SchemaValidity,
    ValidationFlags,
};
use xsd_schema::{SchemaSet, SchemaSetBuilder};

/// Three global elements; `catalog` has an `xs:key`, which the tables do not
/// cover; `Code` is one pattern step shared by three uses.
const SHOP: &str = r#"<xs:schema xmlns:xs="http://www.w3.org/2001/XMLSchema"
    xmlns:s="urn:shop" targetNamespace="urn:shop" elementFormDefault="qualified">
  <xs:element name="order">
    <xs:complexType>
      <xs:sequence>
        <xs:element name="id" type="s:Code"/>
        <xs:element name="qty" type="xs:positiveInteger"/>
      </xs:sequence>
    </xs:complexType>
  </xs:element>
  <xs:element name="invoice">
    <xs:complexType>
      <xs:sequence>
        <xs:element name="id" type="s:Code"/>
        <xs:element name="total" type="xs:decimal"/>
      </xs:sequence>
    </xs:complexType>
  </xs:element>
  <xs:element name="catalog">
    <xs:complexType>
      <xs:sequence>
        <xs:element name="item" maxOccurs="unbounded">
          <xs:complexType>
            <xs:attribute name="id" type="s:Code" use="required"/>
          </xs:complexType>
        </xs:element>
      </xs:sequence>
    </xs:complexType>
    <xs:key name="itemId">
      <xs:selector xpath="s:item"/>
      <xs:field xpath="@id"/>
    </xs:key>
  </xs:element>
  <xs:simpleType name="Code">
    <xs:restriction base="xs:string">
      <xs:pattern value="[A-Z]{2}\d{3}"/>
    </xs:restriction>
  </xs:simpleType>
</xs:schema>"#;

/// No target namespace.
const PLAIN: &str = r#"<xs:schema xmlns:xs="http://www.w3.org/2001/XMLSchema">
  <xs:element name="a" type="xs:int"/>
  <xs:element name="b" type="xs:boolean"/>
</xs:schema>"#;

const ORDER: &str = r#"<order xmlns="urn:shop"><id>AB123</id><qty>2</qty></order>"#;
const ORDER_ZERO: &str = r#"<order xmlns="urn:shop"><id>AB123</id><qty>0</qty></order>"#;
const ORDER_CUT: &str = r#"<order xmlns="urn:shop"><id>AB123</id>"#;
const INVOICE: &str = r#"<invoice xmlns="urn:shop"><id>CD456</id><total>9.50</total></invoice>"#;
const CATALOG: &str = r#"<catalog xmlns="urn:shop"><item id="AB123"/></catalog>"#;

fn compile(builder: SchemaSetBuilder, xsd: &str) -> SchemaSet {
    builder
        .add_source(xsd, "file:///load-time-plan/schema.xsd")
        .expect("schema document accepted")
        .compile()
        .expect("schema compiles")
        .into_schema_set()
}

fn shop() -> SchemaSet {
    compile(SchemaSetBuilder::new(), SHOP)
}

fn plain() -> SchemaSet {
    compile(SchemaSetBuilder::new(), PLAIN)
}

/// The dynamic verdict `Valid` is defined against: default flags and parse
/// limits, `Ok`, no error, the root valid.
fn dynamic_valid(set: &SchemaSet, document: &str) -> bool {
    let validator = SchemaValidator::new(set, ValidationFlags::default());
    let (mut errors, mut warnings) = (Vec::new(), Vec::new());
    let mut runtime = validator.start_run(CollectingValidationSink {
        errors: &mut errors,
        warnings: &mut warnings,
    });
    let outcome = drive_quick_xml_bytes(document.as_bytes(), &mut runtime, set);
    drop(runtime);
    matches!(outcome, Ok(o) if o.root_validity == Some(SchemaValidity::Valid)) && errors.is_empty()
}

fn verdict(plan: &Plan, document: &str) -> Verdict {
    plan.check(document.as_bytes(), &mut Scratch::new())
}

#[test]
fn build_takes_every_global_element() {
    let set = shop();
    let (plan, _) = Plan::build(&set).expect("plan");
    assert_eq!(verdict(&plan, ORDER), Verdict::Valid);
    assert_eq!(verdict(&plan, INVOICE), Verdict::Valid);
    assert!(matches!(verdict(&plan, ORDER_ZERO), Verdict::Unknown(_)));
    assert!(matches!(verdict(&plan, ORDER_CUT), Verdict::Unknown(_)));
    // `Valid` only where the dynamic validator accepts.
    for document in [ORDER, ORDER_ZERO, ORDER_CUT, INVOICE, CATALOG] {
        if verdict(&plan, document) == Verdict::Valid {
            assert!(dynamic_valid(&set, document), "false Valid: {document}");
        }
    }
    assert!(dynamic_valid(&set, ORDER));
    assert!(!dynamic_valid(&set, ORDER_ZERO));
}

#[test]
fn build_for_roots_takes_the_roots_given() {
    let set = shop();
    let (plan, _) = Plan::build_for_roots(&set, &[("urn:shop", "order")]).expect("plan");
    assert_eq!(verdict(&plan, ORDER), Verdict::Valid);
    // Another global element at the root: left to the dynamic validator.
    assert!(matches!(verdict(&plan, INVOICE), Verdict::Unknown(_)));
    assert!(dynamic_valid(&set, INVOICE));

    // No namespace is `""`.
    let set = plain();
    let (plan, _) = Plan::build_for_roots(&set, &[("", "a")]).expect("plan");
    assert_eq!(verdict(&plan, "<a>5</a>"), Verdict::Valid);
    assert!(matches!(verdict(&plan, "<b>true</b>"), Verdict::Unknown(_)));
    // A root given twice is one root.
    let (plan, _) = Plan::build_for_roots(&set, &[("", "a"), ("", "a")]).expect("plan");
    assert_eq!(verdict(&plan, "<a>5</a>"), Verdict::Valid);
}

#[test]
fn a_root_given_twice_is_taken_once() {
    let set = shop();
    let documents = [ORDER, ORDER_ZERO, ORDER_CUT, INVOICE, CATALOG];
    for (repeated, once) in [
        (
            &[("urn:shop", "order"), ("urn:shop", "order")][..],
            &[("urn:shop", "order")][..],
        ),
        (
            &[
                ("urn:shop", "order"),
                ("urn:shop", "invoice"),
                ("urn:shop", "order"),
            ][..],
            &[("urn:shop", "invoice"), ("urn:shop", "order")][..],
        ),
    ] {
        let (twice, _) = Plan::build_for_roots(&set, repeated).expect("a repeated root");
        let (single, _) = Plan::build_for_roots(&set, once).expect("plan");
        for document in documents {
            assert_eq!(
                verdict(&twice, document),
                verdict(&single, document),
                "{repeated:?}: {document}"
            );
        }
    }
}

#[test]
fn a_root_that_is_no_global_element_is_named_in_the_error() {
    let set = shop();
    let roots = [
        ("urn:shop", "order"),
        // The right namespace, a local name no global element has.
        ("urn:shop", "nosuch"),
        // A local element's name.
        ("urn:shop", "id"),
        // A global element's local name in no namespace, and in another one.
        ("", "order"),
        ("urn:other", "invoice"),
        ("urn:shop", "invoice"),
    ];
    let error = Plan::build_for_roots(&set, &roots).expect_err("roots that are not global");
    match &error {
        PlanError::RootNotFound { names, .. } => assert_eq!(
            names,
            &[
                ("urn:shop".to_string(), "nosuch".to_string()),
                ("urn:shop".to_string(), "id".to_string()),
                (String::new(), "order".to_string()),
                ("urn:other".to_string(), "invoice".to_string()),
            ]
        ),
        other => panic!("expected RootNotFound, got {other:?}"),
    }
    assert_eq!(
        error.to_string(),
        "no global element declaration for {urn:shop}nosuch, {urn:shop}id, {}order, \
         {urn:other}invoice"
    );
}

#[test]
fn an_empty_root_list_is_an_error() {
    let set = shop();
    let error = Plan::build_for_roots(&set, &[]).expect_err("no root");
    assert!(matches!(error, PlanError::NoRoots), "{error:?}");
    assert!(!error.to_string().is_empty());
}

#[test]
fn one_scratch_serves_two_plans() {
    let (shop_plan, _) = Plan::build(&shop()).expect("plan");
    let (plain_plan, _) = Plan::build(&plain()).expect("plan");
    let runs: [(&Plan, &str); 8] = [
        (&shop_plan, ORDER_CUT),
        (&plain_plan, "<a>5</a>"),
        (&shop_plan, ORDER),
        (&plain_plan, "<a>x</a>"),
        (&shop_plan, ORDER_ZERO),
        (&plain_plan, "<b>true</b>"),
        (&shop_plan, INVOICE),
        (&plain_plan, "<b>"),
    ];
    let mut scratch = Scratch::new();
    for (plan, document) in runs {
        assert_eq!(
            plan.check(document.as_bytes(), &mut scratch),
            verdict(plan, document),
            "{document}"
        );
    }
}

#[test]
fn a_plan_is_shared_by_threads() {
    fn send_sync<T: Send + Sync>() {}
    send_sync::<Plan>();
    send_sync::<PlanReport>();
    send_sync::<PlanError>();

    let (plan, _) = Plan::build(&shop()).expect("plan");
    std::thread::scope(|s| {
        for _ in 0..4 {
            s.spawn(|| {
                let mut scratch = Scratch::new();
                for _ in 0..50 {
                    assert_eq!(plan.check(ORDER.as_bytes(), &mut scratch), Verdict::Valid);
                }
            });
        }
    });

    let plan = Arc::new(plan);
    let handles: Vec<_> = (0..4)
        .map(|_| {
            let plan = Arc::clone(&plan);
            std::thread::spawn(move || plan.check(INVOICE.as_bytes(), &mut Scratch::new()))
        })
        .collect();
    for handle in handles {
        assert_eq!(handle.join().expect("thread"), Verdict::Valid);
    }
}

#[test]
fn the_report_says_what_is_left_to_the_dynamic_validator() {
    let set = shop();
    let (plan, report) = Plan::build(&set).expect("plan");
    // One distinct pattern step, however many uses share it.
    assert_eq!(report.patterns_built(), 1, "{report}");
    assert!(report.patterns_refused().is_empty(), "{report}");
    assert!(
        report
            .uncovered()
            .iter()
            .any(|line| line.contains("identity constraint")),
        "{report}"
    );
    assert!(matches!(verdict(&plan, CATALOG), Verdict::Unknown(_)));
    assert!(dynamic_valid(&set, CATALOG));

    let text = report.to_string();
    assert!(
        text.contains(&format!("not covered ({})", report.uncovered().len())),
        "{text}"
    );
    assert!(
        text.contains("pattern steps: 1 with a table, 0 without"),
        "{text}"
    );
    for line in report.uncovered() {
        assert!(text.contains(line.as_str()), "{text}");
    }
}

#[cfg(not(feature = "xsd11"))]
#[test]
fn an_xsd11_set_needs_the_xsd11_feature() {
    let set = compile(SchemaSetBuilder::xsd11(), PLAIN);
    let error = Plan::build(&set).expect_err("XSD 1.1 without the feature");
    assert!(matches!(error, PlanError::NeedsXsd11), "{error:?}");
    let error = Plan::build_for_roots(&set, &[("", "a")]).expect_err("XSD 1.1");
    assert!(matches!(error, PlanError::NeedsXsd11), "{error:?}");
    // An XSD 1.0 set builds in this build.
    assert!(Plan::build(&plain()).is_ok());
}

#[cfg(feature = "xsd11")]
#[test]
fn an_xsd11_set_builds_with_the_xsd11_feature() {
    let set = compile(SchemaSetBuilder::xsd11(), PLAIN);
    let (plan, _) = Plan::build(&set).expect("plan");
    assert_eq!(verdict(&plan, "<a>5</a>"), Verdict::Valid);
    let (plan, _) = Plan::build_for_roots(&set, &[("", "b")]).expect("plan");
    assert_eq!(verdict(&plan, "<b>true</b>"), Verdict::Valid);
}

#[test]
fn debug_shows_no_tables_and_the_error_is_a_std_error() {
    let (plan, report) = Plan::build(&shop()).expect("plan");
    assert_eq!(format!("{plan:?}"), "Plan { .. }");
    assert!(format!("{report:?}").starts_with("PlanReport"));

    fn first_root(set: &SchemaSet) -> Result<Plan, Box<dyn Error + Send + Sync>> {
        Ok(Plan::build_for_roots(set, &[("urn:shop", "nosuch")])?.0)
    }
    let error = first_root(&shop()).expect_err("no such root");
    assert!(error.to_string().contains("{urn:shop}nosuch"));
    assert!(error.downcast_ref::<PlanError>().is_some());
}
