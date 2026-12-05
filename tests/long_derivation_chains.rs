//! A derivation chain is read to its end, however long it is.
//!
//! The facets of a simple type are its own and those of every type it is
//! derived from (Datatypes 1.1 §4.1.1: a type derived by restriction has the
//! {facets} of its {base type definition} unless it overrides them), its
//! values are those of the built-in datatype at the root of the chain, and a
//! complex type's simple content is the simple type its chain of
//! `<simpleContent>` extensions and restrictions leads to. None of that
//! depends on how many types the chain holds: every row below has the same
//! verdicts for a chain of 3 links and for one of 100, 124 or (with the
//! nesting limit raised) 300.
//!
//! Each row builds a chain of `n` links and asks for verdicts whose answer is
//! written down per row: `A` the schema is accepted, then one letter per
//! document (`V` valid, `I` invalid); `REFUSED:x` a schema error whose
//! message names `x`. With `plan-build`, a plan answers `Valid` for none of the
//! invalid documents.

use xsd_schema::validation::{
    drive_quick_xml, CollectingValidationSink, SchemaValidator, SchemaValidity, ValidationFlags,
};
use xsd_schema::{ResolverConfig, SchemaResolver, SchemaSet, SchemaSetBuilder, XsdVersion};

const XS: &str = r#"xmlns:xs="http://www.w3.org/2001/XMLSchema""#;
const XSI: &str = r#"xmlns:xsi="http://www.w3.org/2001/XMLSchema-instance""#;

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
        .add_source(text, "file:///long_derivation_chains.xsd")
        .and_then(|b| b.compile())
        .map(|c| c.into_schema_set())
        .map_err(|e| e.to_string())
}

fn verdict(ss: &SchemaSet, xml: &str) -> char {
    // The fragment-buffer mode evaluates `xs:assert` (XSD 1.1).
    #[cfg(feature = "xsd11")]
    let v = SchemaValidator::new_fragment_buffer(ss, ValidationFlags::default());
    #[cfg(not(feature = "xsd11"))]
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

/// With `plan-build`: whether a plan answers `Valid` for the document.
#[cfg(feature = "plan-build")]
fn plan_valid(ss: &SchemaSet, xml: &str) -> bool {
    use xsd_schema::plan;
    let (data, _) = plan::build(ss);
    let mut scratch = plan::Scratch::new();
    plan::check(data.as_ref(), xml.as_bytes(), &mut scratch) == plan::Verdict::Valid
}

/// `<xs:restriction base="{base}">{facets}</xs:restriction>`.
fn restriction(base: &str, facets: &str) -> String {
    format!(r#"<xs:restriction base="{base}">{facets}</xs:restriction>"#)
}

/// `S0` holds `root` (the content of an `<xs:simpleType>`), `S1` … `Sn` are
/// empty restrictions of one another, and `T` is an empty restriction of
/// `Sn`: `T` is `n + 1` links from `S0`.
fn simple_chain(n: usize, root: &str) -> String {
    let mut s = format!(r#"<xs:simpleType name="S0">{root}</xs:simpleType>"#);
    for i in 1..=n {
        s.push_str(&format!(
            r#"<xs:simpleType name="S{i}"><xs:restriction base="S{}"/></xs:simpleType>"#,
            i - 1
        ));
    }
    s.push_str(&format!(
        r#"<xs:simpleType name="T"><xs:restriction base="S{n}"/></xs:simpleType>"#
    ));
    s
}

/// `C0` has simple content, an extension of `root` by an attribute; `C1` is
/// `first` when given (the content of its `<xs:simpleContent>`), else an
/// extension of `C0` by nothing; `C2` … `Cn` extend one another by nothing,
/// and `CT` extends `Cn`.
fn complex_chain(n: usize, root: &str, first: Option<&str>) -> String {
    let mut s = format!(
        r#"<xs:complexType name="C0"><xs:simpleContent><xs:extension base="{root}"><xs:attribute name="a"/></xs:extension></xs:simpleContent></xs:complexType>"#
    );
    for i in 1..=n {
        match (i, first) {
            (1, Some(first)) => s.push_str(&format!(
                r#"<xs:complexType name="C1"><xs:simpleContent>{first}</xs:simpleContent></xs:complexType>"#
            )),
            _ => s.push_str(&format!(
                r#"<xs:complexType name="C{i}"><xs:simpleContent><xs:extension base="C{}"/></xs:simpleContent></xs:complexType>"#,
                i - 1
            )),
        }
    }
    s.push_str(&format!(
        r#"<xs:complexType name="CT"><xs:simpleContent><xs:extension base="C{n}"/></xs:simpleContent></xs:complexType>"#
    ));
    s
}

/// `X0` holds an element `c` of type `xs:int`; `X1` … `Xn` extend one
/// another by an attribute each.
fn extension_chain(n: usize) -> String {
    let mut s = String::from(
        r#"<xs:complexType name="X0"><xs:sequence><xs:element name="c" type="xs:int"/></xs:sequence></xs:complexType>"#,
    );
    for i in 1..=n {
        s.push_str(&format!(
            r#"<xs:complexType name="X{i}"><xs:complexContent><xs:extension base="X{}"><xs:attribute name="a{i}"/></xs:extension></xs:complexContent></xs:complexType>"#,
            i - 1
        ));
    }
    s
}

struct Row {
    label: &'static str,
    /// The top-level components.
    body: String,
    docs: Vec<String>,
    want: &'static str,
    /// The row needs `xs:assert` / `xs:assertion`: XSD 1.1 with the `xsd11`
    /// feature only.
    assertions: bool,
}

fn row(label: &'static str, body: String, docs: &[&str], want: &'static str) -> Row {
    Row {
        label,
        body,
        docs: docs.iter().map(|d| d.to_string()).collect(),
        want,
        assertions: false,
    }
}

/// The rows for a chain of `n` links. No verdict depends on `n`.
fn rows(n: usize) -> Vec<Row> {
    let int_max_10 = restriction("xs:int", r#"<xs:maxInclusive value="10"/>"#);
    let int_chain = simple_chain(n, &int_max_10);
    let doc_t = r#"<xs:element name="doc" type="T"/>"#;
    let list_max_2 = r#"<xs:restriction><xs:simpleType><xs:list itemType="xs:int"/></xs:simpleType><xs:maxLength value="2"/></xs:restriction>"#;
    // root / g* / e: an element of an ID type identifies its parent (XSD
    // 1.1), so each `e` has a parent of its own.
    let grouped = |ty: &str| {
        format!(
            r#"<xs:element name="root"><xs:complexType><xs:sequence><xs:element name="g" maxOccurs="unbounded"><xs:complexType><xs:sequence><xs:element name="e" type="{ty}"/></xs:sequence></xs:complexType></xs:element></xs:sequence></xs:complexType></xs:element>"#
        )
    };
    let two_ids: &[&str] = &[
        "<root><g><e>a</e></g><g><e>b</e></g></root>",
        "<root><g><e>a</e></g><g><e>a</e></g></root>",
    ];
    let widened = |facet: &str| {
        format!(
            r#"{int_chain}<xs:simpleType name="W"><xs:restriction base="T">{facet}</xs:restriction></xs:simpleType>{doc_t}"#
        )
    };
    let complex_max_10 = complex_chain(
        n,
        "xs:int",
        Some(r#"<xs:restriction base="C0"><xs:maxInclusive value="10"/></xs:restriction>"#),
    );
    let last_of_extension_chain = |ty: &str| {
        format!(
            r#"{}<xs:complexType name="XT"><xs:complexContent><xs:extension base="X{n}"><xs:sequence><xs:element name="c" type="{ty}"/></xs:sequence></xs:extension></xs:complexContent></xs:complexType><xs:element name="doc" type="XT"/>"#,
            extension_chain(n)
        )
    };
    let asserted = |test: &str| {
        format!(
            r#"{int_chain}<xs:element name="doc"><xs:complexType><xs:simpleContent><xs:extension base="T"><xs:assert test="{test}"/></xs:extension></xs:simpleContent></xs:complexType></xs:element>"#
        )
    };
    let assertion = |label, body, docs: &[&str], want| Row {
        assertions: true,
        ..row(label, body, docs, want)
    };
    vec![
        // ---- a simple type at the end of a chain of restrictions ----
        row(
            "xs:int with maxInclusive 10 at the root",
            format!("{int_chain}{doc_t}"),
            &["<doc>5</doc>", "<doc>x</doc>", "<doc>11</doc>", "<doc/>"],
            "AVIII",
        ),
        row(
            "the same, a default outside the root's bound",
            format!(r#"{int_chain}<xs:element name="doc" type="T" default="11"/>"#),
            &[],
            "REFUSED:e-props-correct.2",
        ),
        row(
            "the same, the type of an attribute",
            format!(
                r#"{int_chain}<xs:element name="doc"><xs:complexType><xs:attribute name="a" type="T"/></xs:complexType></xs:element>"#
            ),
            &[r#"<doc a="5"/>"#, r#"<doc a="11"/>"#, r#"<doc a="x"/>"#],
            "AVII",
        ),
        row(
            "a pattern at the root",
            format!(
                "{}{doc_t}",
                simple_chain(
                    n,
                    &restriction("xs:string", r#"<xs:pattern value="[a-z]+"/>"#)
                )
            ),
            &["<doc>abc</doc>", "<doc>ABC</doc>"],
            "AVI",
        ),
        row(
            "an enumeration and the whiteSpace of xs:token at the root",
            format!(
                "{}{doc_t}",
                simple_chain(
                    n,
                    &restriction("xs:token", r#"<xs:enumeration value="a b"/>"#)
                )
            ),
            &["<doc> a  b </doc>", "<doc>c</doc>"],
            "AVI",
        ),
        row(
            "a length at the root",
            format!(
                "{}{doc_t}",
                simple_chain(n, &restriction("xs:token", r#"<xs:length value="3"/>"#))
            ),
            &["<doc> abc </doc>", "<doc>abcd</doc>"],
            "AVI",
        ),
        row(
            "xs:date with a bound at the root",
            format!(
                "{}{doc_t}",
                simple_chain(
                    n,
                    &restriction("xs:date", r#"<xs:minInclusive value="2000-01-01"/>"#)
                )
            ),
            &[
                "<doc>2001-01-01</doc>",
                "<doc>1999-01-01</doc>",
                "<doc>x</doc>",
            ],
            "AVII",
        ),
        // ---- lists and unions ----
        row(
            "a list of xs:int with maxLength 2 at the root",
            format!("{}{doc_t}", simple_chain(n, list_max_2)),
            &["<doc>1 2</doc>", "<doc>1 x</doc>", "<doc>1 2 3</doc>"],
            "AVII",
        ),
        row(
            "a list whose item type ends the chain",
            format!(
                r#"{int_chain}<xs:simpleType name="L"><xs:list itemType="T"/></xs:simpleType><xs:element name="doc" type="L"/>"#
            ),
            &["<doc>5 6</doc>", "<doc>5 11</doc>", "<doc>5 x</doc>"],
            "AVII",
        ),
        row(
            "a union at the root",
            format!(
                "{}{doc_t}",
                simple_chain(n, r#"<xs:union memberTypes="xs:int xs:boolean"/>"#)
            ),
            &["<doc>true</doc>", "<doc>7</doc>", "<doc>x</doc>"],
            "AVVI",
        ),
        row(
            "a union whose member type ends the chain",
            format!(
                r#"{int_chain}<xs:simpleType name="U"><xs:union memberTypes="T xs:boolean"/></xs:simpleType><xs:element name="doc" type="U"/>"#
            ),
            &[
                "<doc>5</doc>",
                "<doc>true</doc>",
                "<doc>11</doc>",
                "<doc>x</doc>",
            ],
            "AVVII",
        ),
        // ---- what the kind of the root's datatype decides ----
        row(
            "xs:ID at the root: one ID twice",
            format!(
                "{}{}",
                simple_chain(n, &restriction("xs:ID", "")),
                grouped("T")
            ),
            two_ids,
            "AVI",
        ),
        row(
            "xs:IDREF at the root: a reference to no ID",
            format!(
                "{}{}",
                simple_chain(n, &restriction("xs:IDREF", "")),
                grouped("T")
            ),
            &["<root><g><e>zz</e></g></root>"],
            "AI",
        ),
        row(
            "a list of xs:IDREF at the root: references to no ID",
            format!(
                "{}{}",
                simple_chain(n, r#"<xs:list itemType="xs:IDREF"/>"#),
                grouped("T")
            ),
            &["<root><g><e>zz yy</e></g></root>"],
            "AI",
        ),
        row(
            "xs:IDREF at the root: a defaulted attribute refers to no ID",
            format!(
                r#"{}<xs:element name="doc"><xs:complexType><xs:attribute name="r" type="T" default="zz"/></xs:complexType></xs:element>"#,
                simple_chain(n, &restriction("xs:IDREF", ""))
            ),
            &["<doc/>", r#"<doc r="zz"/>"#],
            "AII",
        ),
        row(
            "xs:QName at the root: a prefix that is not bound",
            format!("{}{doc_t}", simple_chain(n, &restriction("xs:QName", ""))),
            &[r#"<doc xmlns:p="urn:u">p:x</doc>"#, "<doc>p:x</doc>"],
            "AVI",
        ),
        row(
            "xs:QName at the root: a fixed value is compared as a QName",
            format!(
                r#"{}<xs:element name="doc" type="T" fixed="p:x" xmlns:p="urn:u"/>"#,
                simple_chain(n, &restriction("xs:QName", ""))
            ),
            &[
                r#"<doc xmlns:q="urn:u">q:x</doc>"#,
                r#"<doc xmlns:p="urn:other">p:x</doc>"#,
            ],
            "AVI",
        ),
        row(
            "xs:int at the root: a fixed value is compared as a number",
            format!(r#"{int_chain}<xs:element name="doc" type="T" fixed="1"/>"#),
            &["<doc>01</doc>", "<doc>2</doc>"],
            "AVI",
        ),
        row(
            "xs:int at the root: the fields of xs:unique are compared as numbers",
            format!(
                r#"{int_chain}<xs:element name="root"><xs:complexType><xs:sequence><xs:element name="e" type="T" maxOccurs="unbounded"/></xs:sequence></xs:complexType><xs:unique name="u"><xs:selector xpath="e"/><xs:field xpath="."/></xs:unique></xs:element>"#
            ),
            &[
                "<root><e>1</e><e>2</e></root>",
                "<root><e>1</e><e>01</e></root>",
            ],
            "AVI",
        ),
        // ---- derivation along the chain ----
        row(
            "xsi:type names the end of the chain, the declared type is its root",
            format!(r#"{int_chain}<xs:element name="doc" type="S0"/>"#),
            &[
                &format!(r#"<doc {XSI} xsi:type="T">5</doc>"#),
                &format!(r#"<doc {XSI} xsi:type="T">11</doc>"#),
            ],
            "AVI",
        ),
        row(
            "xsi:type names the end of the chain, the declared type is unrelated",
            format!(r#"{int_chain}<xs:element name="doc" type="xs:boolean"/>"#),
            &[&format!(r#"<doc {XSI} xsi:type="T">5</doc>"#)],
            "AI",
        ),
        row(
            "a substitution group member of the type at the end, the head of its root",
            format!(
                r#"{int_chain}<xs:element name="head" type="S0"/><xs:element name="m" type="T" substitutionGroup="head"/><xs:element name="root"><xs:complexType><xs:sequence><xs:element ref="head"/></xs:sequence></xs:complexType></xs:element>"#
            ),
            &["<root><m>5</m></root>", "<root><m>11</m></root>"],
            "AVI",
        ),
        // ---- a restriction of the end of the chain is checked against the
        // facets of its root ----
        row(
            "a restriction of the end that widens the root's bound",
            widened(r#"<xs:maxInclusive value="20"/>"#),
            &[],
            "REFUSED:maxInclusive",
        ),
        row(
            "an enumeration value outside the root's bound",
            widened(r#"<xs:enumeration value="11"/>"#),
            &[],
            "REFUSED:enumeration",
        ),
        row(
            "a facet that does not apply to the root's datatype",
            widened(r#"<xs:length value="2"/>"#),
            &[],
            "REFUSED:cos-applicable-facets",
        ),
        row(
            "a lower bound above the root's upper bound",
            widened(r#"<xs:minInclusive value="50"/>"#),
            &[],
            "REFUSED:minInclusive",
        ),
        row(
            "a restriction of a list type that widens the root's maxLength",
            format!(
                r#"{}<xs:simpleType name="W"><xs:restriction base="T"><xs:maxLength value="5"/></xs:restriction></xs:simpleType>{doc_t}"#,
                simple_chain(n, list_max_2)
            ),
            &[],
            "REFUSED:maxLength",
        ),
        row(
            "control: a restriction of the end that narrows the bound",
            format!(
                r#"{int_chain}<xs:simpleType name="W"><xs:restriction base="T"><xs:maxInclusive value="7"/></xs:restriction></xs:simpleType><xs:element name="doc" type="W"/>"#
            ),
            &["<doc>7</doc>", "<doc>8</doc>"],
            "AVI",
        ),
        // ---- a complex type's simple content at the end of a chain ----
        row(
            "simple content: a chain of extensions over a type with a bound",
            format!(
                r#"<xs:simpleType name="Z">{int_max_10}</xs:simpleType>{}<xs:element name="doc" type="CT"/>"#,
                complex_chain(n, "Z", None)
            ),
            &["<doc>5</doc>", "<doc>x</doc>", "<doc>11</doc>", "<doc/>"],
            "AVIII",
        ),
        row(
            "simple content: the bound on a restriction at the root of the chain",
            format!(r#"{complex_max_10}<xs:element name="doc" type="CT"/>"#),
            &["<doc>5</doc>", "<doc>x</doc>", "<doc>11</doc>"],
            "AVII",
        ),
        row(
            "simple content: a default outside that bound",
            format!(r#"{complex_max_10}<xs:element name="doc" type="CT" default="11"/>"#),
            &[],
            "REFUSED:e-props-correct.2",
        ),
        row(
            "simple content: a facet restriction of the end that widens that bound",
            format!(
                r#"{complex_max_10}<xs:complexType name="W"><xs:simpleContent><xs:restriction base="CT"><xs:maxInclusive value="20"/></xs:restriction></xs:simpleContent></xs:complexType><xs:element name="doc" type="W"/>"#
            ),
            &[],
            "REFUSED:maxInclusive",
        ),
        row(
            "simple content over xs:ID: one ID twice",
            format!("{}{}", complex_chain(n, "xs:ID", None), grouped("CT")),
            two_ids,
            "AVI",
        ),
        row(
            "simple content over xs:QName: a fixed value is compared as a QName",
            format!(
                r#"{}<xs:element name="doc" type="CT" fixed="p:x" xmlns:p="urn:u"/>"#,
                complex_chain(n, "xs:QName", None)
            ),
            &[
                r#"<doc xmlns:q="urn:u">q:x</doc>"#,
                r#"<doc xmlns:p="urn:other">p:x</doc>"#,
            ],
            "AVI",
        ),
        row(
            "simple content over xs:int: a fixed value is compared as a number",
            format!(
                r#"{}<xs:element name="doc" type="CT" fixed="1"/>"#,
                complex_chain(n, "xs:int", None)
            ),
            &["<doc>01</doc>", "<doc>2</doc>"],
            "AVI",
        ),
        row(
            "simple content: whiteSpace and an enumeration at the root of the chain",
            format!(
                r#"{}<xs:element name="doc" type="CT"/>"#,
                complex_chain(
                    n,
                    "xs:token",
                    Some(
                        r#"<xs:restriction base="C0"><xs:enumeration value="a b"/></xs:restriction>"#
                    )
                )
            ),
            &["<doc> a  b </doc>", "<doc>c</doc>"],
            "AVI",
        ),
        row(
            "simple content: an enumeration written with white space on a restriction of the end",
            format!(
                r#"{}<xs:complexType name="W"><xs:simpleContent><xs:restriction base="CT"><xs:enumeration value=" a  b "/></xs:restriction></xs:simpleContent></xs:complexType><xs:element name="doc" type="W"/>"#,
                complex_chain(n, "xs:token", None)
            ),
            &["<doc>a b</doc>", "<doc> a  b </doc>", "<doc>c</doc>"],
            "AVVI",
        ),
        row(
            "simple content: xsi:type names the end of the chain",
            format!(r#"{complex_max_10}<xs:element name="doc" type="C0"/>"#),
            &[
                &format!(r#"<doc {XSI} xsi:type="CT">5</doc>"#),
                &format!(r#"<doc {XSI} xsi:type="CT">11</doc>"#),
            ],
            "AVI",
        ),
        // ---- a chain of complex-content extensions ----
        // Element Declarations Consistent holds over the whole content
        // model, the root's particle included.
        row(
            "extensions: the last type declares the root's element with another type",
            last_of_extension_chain("xs:date"),
            &[],
            "REFUSED:cos-element-consistent",
        ),
        row(
            "control: the last type declares it with the same type",
            last_of_extension_chain("xs:int"),
            &[
                "<doc><c>1</c><c>2</c></doc>",
                "<doc><c>1</c></doc>",
                "<doc><c>1</c><c>x</c></doc>",
            ],
            "AVII",
        ),
        // ---- XSD 1.1 assertions over the chain's typed value ----
        assertion(
            "an assertion that the value is an xs:int",
            asserted("$value instance of xs:int"),
            &["<doc>5</doc>"],
            "AV",
        ),
        assertion(
            "an assertion that it is not",
            asserted("not($value instance of xs:int)"),
            &["<doc>5</doc>"],
            "AI",
        ),
        assertion(
            "an assertion that compares the value as a number",
            asserted("$value gt 7"),
            &["<doc>9</doc>", "<doc>10</doc>", "<doc>5</doc>"],
            "AVVI",
        ),
        assertion(
            "an assertion facet at the root of the chain",
            format!(
                "{}{doc_t}",
                simple_chain(
                    n,
                    &restriction("xs:int", r#"<xs:assertion test="$value lt 4"/>"#)
                )
            ),
            &["<doc>3</doc>", "<doc>5</doc>"],
            "AVI",
        ),
    ]
}

fn check(
    version: XsdVersion,
    n: usize,
    max_depth: Option<usize>,
    r: &Row,
    wrong: &mut Vec<String>,
) {
    if r.assertions && (version == XsdVersion::V1_0 || !cfg!(feature = "xsd11")) {
        return;
    }
    let label = r.label;
    let text = format!(r#"<xs:schema {XS}>{}</xs:schema>"#, r.body);
    let refused = r.want.strip_prefix("REFUSED:");
    let ss = match (compile(version, max_depth, &text), refused) {
        (Ok(ss), None) => ss,
        (Err(e), Some(reason)) => {
            if !e.contains(reason) {
                wrong.push(format!(
                    "n={n} {version:?} {label}: refused, but not for {reason}: {e}"
                ));
            }
            return;
        }
        (Ok(_), Some(_)) => {
            wrong.push(format!("n={n} {version:?} {label}: accepted"));
            return;
        }
        (Err(e), None) => {
            wrong.push(format!("n={n} {version:?} {label}: refused: {e}"));
            return;
        }
    };
    let want = r.want.strip_prefix('A').expect("A, then the documents");
    assert_eq!(want.len(), r.docs.len(), "{label}: one letter per document");
    for (doc, want) in r.docs.iter().zip(want.chars()) {
        let got = verdict(&ss, doc);
        if got != want {
            wrong.push(format!(
                "n={n} {version:?} {label} {doc}: {got}, want {want}"
            ));
        }
        #[cfg(feature = "plan-build")]
        if want == 'I' && plan_valid(&ss, doc) {
            wrong.push(format!("n={n} {version:?} {label} {doc}: plan Valid"));
        }
    }
}

fn check_chains(lengths: &[usize], max_depth: Option<usize>) {
    let mut wrong = Vec::new();
    for &n in lengths {
        for r in rows(n) {
            for version in [XsdVersion::V1_0, XsdVersion::V1_1] {
                check(version, n, max_depth, &r, &mut wrong);
            }
        }
    }
    assert!(
        wrong.is_empty(),
        "{} wrong:\n{}",
        wrong.len(),
        wrong.join("\n")
    );
}

/// Control: the rows' verdicts for a short chain.
#[test]
fn a_chain_of_3_links() {
    check_chains(&[3], None);
}

/// Chains inside the default nesting limit (`SchemaSet::max_depth`, 128):
/// about 100 links, and 124, the longest every row fits under the limit
/// (some rows nest a few components more than the chain itself).
#[test]
fn chains_of_100_and_124_links_under_the_default_limit() {
    check_chains(&[100, 124], None);
}

/// A chain longer than the default limit allows, with the limit raised: the
/// passes over it are deeper, so the test runs on a larger stack.
#[test]
fn a_chain_of_300_links_under_a_raised_limit() {
    std::thread::Builder::new()
        .stack_size(1 << 30)
        .spawn(|| check_chains(&[300], Some(400)))
        .expect("spawn")
        .join()
        .expect("the rows");
}

/// Without a raised limit a chain past the default one is refused as too
/// deep, not read short.
#[test]
fn a_chain_past_the_default_limit_is_refused() {
    let text = format!(
        r#"<xs:schema {XS}>{}<xs:element name="doc" type="T"/></xs:schema>"#,
        simple_chain(
            300,
            &restriction("xs:int", r#"<xs:maxInclusive value="10"/>"#)
        )
    );
    for version in [XsdVersion::V1_0, XsdVersion::V1_1] {
        let e = compile(version, None, &text).expect_err("too deep");
        assert!(e.contains("max_depth"), "{version:?}: {e}");
    }
}
