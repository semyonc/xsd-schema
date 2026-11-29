//! The simple type of a complex type's simple content, read to the end of
//! the type's derivation chain and through the `<simpleType>` child of a
//! `<simpleContent>` restriction.
//!
//! Structures 1.1 §3.4.2.2 (XSD 1.0 §3.4.2 alike), the {simple type
//! definition} of the content type of a restriction: "let B be 1.1 the simple
//! type definition corresponding to the <simpleType> among the [children] of
//! <restriction> if there is one; 1.2 otherwise (<restriction> has no
//! <simpleType> among its [children]), the simple type definition which is
//! the {simple type definition} of the {content type} of the {base type
//! definition}", and the content type restricts B with the facets of the
//! `<restriction>`.
//!
//! Four rules read that type:
//!
//! - XSD 1.0 Element Declaration Properties Correct: "5 If the {type
//!   definition} or {type definition}'s {content type} is or is derived from
//!   ID then there must not be a {value constraint}." Structures 1.1 has no
//!   such clause.
//! - Element Default Valid (Immediate): a `default` or `fixed` value is valid
//!   "(if T is complex) to T.{content type}.{simple type definition}".
//! - Derivation Valid (Restriction, Complex), Structures 1.1 §3.4.6.3 clause
//!   2.2.2.1: "Let SB be B.{content type}.{simple type definition}, and ST be
//!   T.{content type}.{simple type definition}. Then ST is validly derived
//!   from SB as defined in Type Derivation OK (Simple) (§3.16.6.3)." XSD 1.0
//!   clause 5.2.2.1: "The {content type} of the {base type definition} must
//!   be a simple type definition from which the {content type} is validly
//!   derived given the empty set as defined in Type Derivation OK (Simple)
//!   (§3.14.6)."
//! - Applicable facets: the facets of a `<simpleContent>` restriction restrict
//!   the base's content type, and none applies to `xs:anySimpleType`.
//!
//! Every expected verdict below is the Recommendations', written down per row:
//! `A` the schema is accepted, then one letter per document (`V` valid, `I`
//! invalid); `REFUSED:x` a schema error whose message names `x`. No row
//! depends on the `xsd11` feature.

use xsd_schema::validation::{
    drive_quick_xml, CollectingValidationSink, SchemaValidator, SchemaValidity, ValidationFlags,
};
use xsd_schema::{ResolverConfig, SchemaResolver, SchemaSet, SchemaSetBuilder, XsdVersion};

const XS: &str = r#"xmlns:xs="http://www.w3.org/2001/XMLSchema""#;

fn compile(version: XsdVersion, max_depth: Option<usize>, text: &str) -> Result<SchemaSet, String> {
    let builder = match max_depth {
        None => SchemaSetBuilder::with_version(version),
        Some(depth) => {
            let mut config = ResolverConfig::default();
            config.parser_config.max_depth = depth;
            SchemaSetBuilder::with_resolver(SchemaResolver::with_config(config), version)
        }
    };
    builder
        .add_source(text, "file:///simple_content_restriction_type.xsd")
        .and_then(|b| b.compile())
        .map(|c| c.into_schema_set())
        .map_err(|e| e.to_string())
}

fn verdict(ss: &SchemaSet, xml: &str) -> char {
    let v = SchemaValidator::new(ss, ValidationFlags::default());
    let (mut errors, mut warnings) = (Vec::new(), Vec::new());
    let mut rt = v.start_run(CollectingValidationSink {
        errors: &mut errors,
        warnings: &mut warnings,
    });
    let root = drive_quick_xml(xml.as_bytes(), &mut rt, ss)
        .expect("drive")
        .root_validity;
    drop(rt);
    match (root, errors.is_empty()) {
        (Some(SchemaValidity::Valid), true) => 'V',
        (Some(SchemaValidity::Invalid), false) => 'I',
        _ => '?',
    }
}

/// `name`: simple content, an extension of `base` by an attribute.
fn ext(name: &str, base: &str) -> String {
    format!(
        r#"<xs:complexType name="{name}"><xs:simpleContent><xs:extension base="{base}"><xs:attribute name="a{name}"/></xs:extension></xs:simpleContent></xs:complexType>"#
    )
}

/// `name`: a `<simpleContent>` restriction of `base` holding `inner` (an
/// inline simple type, facets).
fn restr(name: &str, base: &str, inner: &str) -> String {
    format!(
        r#"<xs:complexType name="{name}"><xs:simpleContent><xs:restriction base="{base}">{inner}</xs:restriction></xs:simpleContent></xs:complexType>"#
    )
}

/// An inline simple type that restricts `base` with `facets`.
fn inline(base: &str, facets: &str) -> String {
    format!(
        r#"<xs:simpleType><xs:restriction base="{base}">{facets}</xs:restriction></xs:simpleType>"#
    )
}

const LIST_OF_INT: &str = r#"<xs:simpleType><xs:list itemType="xs:int"/></xs:simpleType>"#;
const INT_OR_BOOLEAN: &str =
    r#"<xs:simpleType><xs:union memberTypes="xs:int xs:boolean"/></xs:simpleType>"#;

/// `C0` extends `root` by an attribute, `C1` … `Cn` extend one another by
/// nothing, and `T` extends `Cn`: `n + 2` complex types in a chain.
fn chain(n: usize, root: &str) -> String {
    let mut s = ext("C0", root);
    for i in 1..=n {
        s.push_str(&format!(
            r#"<xs:complexType name="C{i}"><xs:simpleContent><xs:extension base="C{}"/></xs:simpleContent></xs:complexType>"#,
            i - 1
        ));
    }
    s.push_str(&format!(
        r#"<xs:complexType name="T"><xs:simpleContent><xs:extension base="C{n}"/></xs:simpleContent></xs:complexType>"#
    ));
    s
}

struct Row {
    label: &'static str,
    /// The type definitions; the element `doc` has the type `T`.
    types: String,
    /// Attributes of the declaration of `doc` (a value constraint).
    attrs: &'static str,
    docs: &'static [&'static str],
    v10: &'static str,
    v11: &'static str,
    /// A nesting limit above the default, for the long chains.
    max_depth: Option<usize>,
}

fn row(
    label: &'static str,
    types: String,
    attrs: &'static str,
    docs: &'static [&'static str],
    want: &'static str,
) -> Row {
    Row {
        label,
        types,
        attrs,
        docs,
        v10: want,
        v11: want,
        max_depth: None,
    }
}

fn check(version: XsdVersion, r: &Row, want: &str, wrong: &mut Vec<String>) {
    let label = r.label;
    let text = format!(
        r#"<xs:schema {XS}>{}<xs:element name="doc" type="T"{}/></xs:schema>"#,
        r.types, r.attrs
    );
    let refused = want.strip_prefix("REFUSED:");
    let ss = match (compile(version, r.max_depth, &text), refused) {
        (Ok(ss), None) => ss,
        (Err(e), Some(reason)) => {
            if !e.contains(reason) {
                wrong.push(format!(
                    "{version:?} {label}: refused, but not for {reason}: {e}"
                ));
            }
            return;
        }
        (Ok(_), Some(_)) => {
            wrong.push(format!("{version:?} {label}: accepted"));
            return;
        }
        (Err(e), None) => {
            wrong.push(format!("{version:?} {label}: refused: {e}"));
            return;
        }
    };
    let want = want.strip_prefix('A').expect("A, then the documents");
    assert_eq!(want.len(), r.docs.len(), "{label}: one letter per document");
    for (doc, want) in r.docs.iter().zip(want.chars()) {
        let got = verdict(&ss, doc);
        if got != want {
            wrong.push(format!("{version:?} {label} {doc}: {got}, want {want}"));
        }
    }
}

fn check_rows(rows: Vec<Row>) {
    let mut wrong = Vec::new();
    for r in &rows {
        check(XsdVersion::V1_0, r, r.v10, &mut wrong);
        check(XsdVersion::V1_1, r, r.v11, &mut wrong);
    }
    assert!(
        wrong.is_empty(),
        "{} wrong:\n{}",
        wrong.len(),
        wrong.join("\n")
    );
}

/// XSD 1.0 Element Declaration Properties Correct clause 5: no value
/// constraint where the simple content is or derives from `xs:ID`, through an
/// inline `<simpleType>` of a restriction and at the end of a long chain.
/// Structures 1.1 has no such clause.
#[test]
fn an_id_simple_content_takes_no_value_constraint_under_xsd_1_0() {
    let refused = "REFUSED:e-props-correct.5";
    let id_rule = |label, types, attrs| Row {
        v10: refused,
        ..row(label, types, attrs, &[], "A")
    };
    let string_base = ext("B", "xs:string");
    let id_over_string = format!("{string_base}{}", restr("T", "B", &inline("xs:ID", "")));
    let my_id = r#"<xs:simpleType name="MyId"><xs:restriction base="xs:ID"><xs:maxLength value="5"/></xs:restriction></xs:simpleType>"#;
    let mixed_base = r#"<xs:complexType name="MB" mixed="true"><xs:sequence><xs:element name="e" minOccurs="0"/></xs:sequence></xs:complexType>"#;
    check_rows(vec![
        id_rule(
            "an inline restriction of xs:ID over xs:string content, default",
            id_over_string.clone(),
            r#" default="a""#,
        ),
        id_rule("the same, fixed", id_over_string.clone(), r#" fixed="a""#),
        id_rule(
            "an inline restriction of a type derived from xs:ID",
            format!(
                "{my_id}{string_base}{}",
                restr("T", "B", &inline("MyId", ""))
            ),
            r#" default="a""#,
        ),
        id_rule(
            "an extension of the type with the inline restriction",
            format!(
                "{string_base}{}{}",
                restr("M", "B", &inline("xs:ID", "")),
                ext("T", "M")
            ),
            r#" default="a""#,
        ),
        id_rule(
            "a facet restriction of the type with the inline restriction",
            format!(
                "{string_base}{}{}",
                restr("M", "B", &inline("xs:ID", "")),
                restr("T", "M", r#"<xs:maxLength value="3"/>"#)
            ),
            r#" default="a""#,
        ),
        id_rule(
            "an inline restriction of xs:ID over a mixed base",
            format!("{mixed_base}{}", restr("T", "MB", &inline("xs:ID", ""))),
            r#" default="a""#,
        ),
        id_rule(
            "a facet restriction of xs:ID content",
            format!(
                "{}{}",
                ext("B", "xs:ID"),
                restr("T", "B", r#"<xs:maxLength value="3"/>"#)
            ),
            r#" default="a""#,
        ),
        id_rule(
            "a chain of 5 types from xs:ID",
            chain(3, "xs:ID"),
            r#" fixed="a""#,
        ),
        id_rule(
            "a chain of 54 types from xs:ID",
            chain(52, "xs:ID"),
            r#" fixed="a""#,
        ),
        id_rule(
            "a chain of 102 types from xs:ID",
            chain(100, "xs:ID"),
            r#" fixed="a""#,
        ),
        id_rule(
            "a chain of 127 types from xs:ID",
            chain(125, "xs:ID"),
            r#" fixed="a""#,
        ),
        // Controls: not derived from xs:ID, or no value constraint.
        row(
            "control: an inline restriction of xs:NCName",
            format!("{string_base}{}", restr("T", "B", &inline("xs:NCName", ""))),
            r#" default="a""#,
            &["<doc/>"],
            "AV",
        ),
        row(
            "control: an inline list of xs:ID (a list is not derived from its item type)",
            format!(
                "{}{}",
                ext("B", "xs:anySimpleType"),
                restr(
                    "T",
                    "B",
                    r#"<xs:simpleType><xs:list itemType="xs:ID"/></xs:simpleType>"#
                )
            ),
            r#" default="a b""#,
            &["<doc/>"],
            "AV",
        ),
        row(
            "control: a chain of 54 types from xs:NCName",
            chain(52, "xs:NCName"),
            r#" fixed="a""#,
            &["<doc/>", "<doc>b</doc>"],
            "AVI",
        ),
        row(
            "control: the inline restriction of xs:ID, no value constraint",
            id_over_string,
            "",
            &["<doc>a</doc>", "<doc>1</doc>"],
            "AVI",
        ),
    ]);
}

/// The same rule at the end of a chain longer than the default nesting limit
/// allows, with the limit raised (the deeper passes need a larger stack).
#[test]
fn the_id_rule_reads_a_chain_of_300_types_under_a_raised_limit() {
    std::thread::Builder::new()
        .stack_size(256 << 20)
        .spawn(|| {
            check_rows(vec![
                Row {
                    v10: "REFUSED:e-props-correct.5",
                    max_depth: Some(400),
                    ..row(
                        "a chain of 302 types from xs:ID",
                        chain(300, "xs:ID"),
                        r#" fixed="a""#,
                        &[],
                        "A",
                    )
                },
                Row {
                    max_depth: Some(400),
                    ..row(
                        "control: a chain of 302 types from xs:int, a value that is no xs:int",
                        chain(300, "xs:int"),
                        r#" default="x""#,
                        &[],
                        "REFUSED:e-props-correct.2",
                    )
                },
                // Without the raised limit the chain itself is refused.
                row(
                    "control: the chain under the default limit",
                    chain(300, "xs:ID"),
                    "",
                    &[],
                    "REFUSED:max_depth",
                ),
            ]);
        })
        .expect("spawn")
        .join()
        .expect("the rows");
}

/// A `default` or `fixed` value is checked against the simple content's own
/// type: the inline `<simpleType>` of a restriction with its facets, also
/// where another type has that content from its base.
#[test]
fn a_value_constraint_is_checked_against_the_inline_simple_type() {
    let ten = inline("xs:int", r#"<xs:maxInclusive value="10"/>"#);
    let int_base = ext("B", "xs:int");
    let direct = format!("{int_base}{}", restr("T", "B", &ten));
    let through_mixed = format!(
        r#"{int_base}{}<xs:complexType name="T"><xs:complexContent mixed="true"><xs:extension base="M"/></xs:complexContent></xs:complexType>"#,
        restr("M", "B", &ten)
    );
    // Structures 1.1 refuses a `<complexContent>` extension of simple content.
    let no_such_extension = "REFUSED:cos-ct-extends";
    check_rows(vec![
        row(
            "a default above the inline type's maxInclusive",
            direct.clone(),
            r#" default="11""#,
            &[],
            "REFUSED:e-props-correct.2",
        ),
        row(
            "a default within it",
            direct,
            r#" default="5""#,
            &["<doc/>", "<doc>11</doc>"],
            "AVI",
        ),
        // The value is checked against the content the type has from its
        // base, the inline type and not the xs:int under it.
        Row {
            v11: no_such_extension,
            ..row(
                "a mixed <complexContent> extension of that type, a default above the maximum",
                through_mixed.clone(),
                r#" default="11""#,
                &[],
                "REFUSED:e-props-correct.2",
            )
        },
        Row {
            v11: no_such_extension,
            ..row(
                "the same, a default within it",
                through_mixed,
                r#" default="5""#,
                &["<doc/>"],
                "AV",
            )
        },
        row(
            "a chain of 54 types from xs:int, a default that is no xs:int",
            chain(52, "xs:int"),
            r#" default="x""#,
            &[],
            "REFUSED:e-props-correct.2",
        ),
        row(
            "control: the same chain, a default that is one",
            chain(52, "xs:int"),
            r#" default="5""#,
            &["<doc/>", "<doc>x</doc>"],
            "AVI",
        ),
    ]);
}

/// The facets of a `<simpleContent>` restriction restrict the base's content
/// type: the base's own inline `<simpleType>` where it has one, not the
/// `xs:anySimpleType` further down its chain.
#[test]
fn facets_restrict_the_inline_simple_type_of_the_base() {
    let any_root = ext("B0", "xs:anySimpleType");
    let min_two = r#"<xs:minLength value="2"/>"#;
    let docs: &[&str] = &["<doc>ab</doc>", "<doc>a</doc>"];
    check_rows(vec![
        row(
            "a base whose inline type restricts xs:string over xs:anySimpleType content",
            format!(
                "{any_root}{}{}",
                restr("B", "B0", &inline("xs:string", "")),
                restr("T", "B", min_two)
            ),
            "",
            docs,
            "AVI",
        ),
        row(
            "an extension of that base",
            format!(
                "{any_root}{}{}{}",
                restr("B1", "B0", &inline("xs:string", "")),
                ext("B", "B1"),
                restr("T", "B", min_two)
            ),
            "",
            docs,
            "AVI",
        ),
        row(
            "control: facets over xs:anySimpleType content itself",
            format!(
                "{}{}",
                ext("B", "xs:anySimpleType"),
                restr("T", "B", min_two)
            ),
            "",
            &[],
            "REFUSED:cos-applicable-facets",
        ),
        row(
            "control: the inline type over xs:string content",
            format!(
                "{}{}{}",
                ext("B0", "xs:string"),
                restr("B", "B0", &inline("xs:string", "")),
                restr("T", "B", min_two)
            ),
            "",
            docs,
            "AVI",
        ),
    ]);
}

/// Derivation Valid (Restriction, Complex): the inline `<simpleType>` of a
/// `<simpleContent>` restriction is derived from the simple type of the
/// base's content, which is the base's own inline `<simpleType>` where it has
/// one.
#[test]
fn the_inline_simple_type_derives_from_the_content_type_of_the_base() {
    let refused = "REFUSED:derivation-ok-restriction";
    let any_root = ext("B0", "xs:anySimpleType");
    check_rows(vec![
        row(
            "the base's inline type a list, the new one a restriction of xs:string",
            format!(
                "{any_root}{}{}",
                restr("B", "B0", LIST_OF_INT),
                restr("T", "B", &inline("xs:string", ""))
            ),
            "",
            &[],
            refused,
        ),
        row(
            "the base's inline type a restriction of xs:string, the new one a list",
            format!(
                "{any_root}{}{}",
                restr("B", "B0", &inline("xs:string", "")),
                restr("T", "B", LIST_OF_INT)
            ),
            "",
            &[],
            refused,
        ),
        row(
            "the base's inline type a union, the new one a restriction of no member",
            format!(
                "{any_root}{}{}",
                restr("B", "B0", INT_OR_BOOLEAN),
                restr("T", "B", &inline("xs:string", ""))
            ),
            "",
            &[],
            refused,
        ),
        row(
            "the base's inline type a list, reached through an extension",
            format!(
                "{any_root}{}{}{}",
                restr("B1", "B0", LIST_OF_INT),
                ext("B", "B1"),
                restr("T", "B", &inline("xs:string", ""))
            ),
            "",
            &[],
            refused,
        ),
        // Derived from the root of the base's chain (xs:string), not from the
        // base's own inline type (xs:token).
        row(
            "the base's inline type restricts xs:token, the new one xs:normalizedString",
            format!(
                "{}{}{}",
                ext("B0", "xs:string"),
                restr("B", "B0", &inline("xs:token", "")),
                restr("T", "B", &inline("xs:normalizedString", ""))
            ),
            "",
            &[],
            refused,
        ),
        // xs:NCName is derived from xs:token, but the base's content type
        // restricts its own anonymous inline type, from which no other type
        // can be derived.
        row(
            "the base's inline type restricts xs:token, the new one xs:NCName",
            format!(
                "{}{}{}",
                ext("B0", "xs:string"),
                restr("B", "B0", &inline("xs:token", "")),
                restr("T", "B", &inline("xs:NCName", ""))
            ),
            "",
            &[],
            refused,
        ),
        row(
            "xs:int content, the new inline type restricts xs:string",
            format!(
                "{}{}",
                ext("B", "xs:int"),
                restr("T", "B", &inline("xs:string", ""))
            ),
            "",
            &[],
            refused,
        ),
        row(
            "xs:string content, the new inline type a list",
            format!("{}{}", ext("B", "xs:string"), restr("T", "B", LIST_OF_INT)),
            "",
            &[],
            refused,
        ),
        // Controls: derived from the base's content type (reached by an
        // extension), a member of the base's union, or over xs:anySimpleType,
        // from which every simple type is derived.
        row(
            "control: xs:string content, the new inline type restricts xs:token",
            format!(
                "{}{}",
                ext("B", "xs:string"),
                restr("T", "B", &inline("xs:token", ""))
            ),
            "",
            &["<doc>x</doc>"],
            "AV",
        ),
        row(
            "control: the base's inline type a union, the new one a restriction of a member",
            format!(
                "{any_root}{}{}",
                restr("B", "B0", INT_OR_BOOLEAN),
                restr("T", "B", &inline("xs:int", ""))
            ),
            "",
            &["<doc>1</doc>", "<doc>true</doc>"],
            "AVI",
        ),
        row(
            "control: xs:anySimpleType content, the new inline type a list",
            format!(
                "{}{}",
                ext("B", "xs:anySimpleType"),
                restr("T", "B", LIST_OF_INT)
            ),
            "",
            &["<doc>1 2</doc>", "<doc>x</doc>"],
            "AVI",
        ),
    ]);
}
