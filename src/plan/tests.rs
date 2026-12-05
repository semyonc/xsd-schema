//! Unit tests of the plan: small schemas, the plan's verdict against the
//! dynamic validator's, and the tripwires.

use super::*;
use crate::pipeline::load_and_process_schema;
use crate::schema::SchemaSet;
use crate::validation::{SchemaValidator, ValidationFlags};

fn load(xsd: &str) -> SchemaSet {
    let mut set = SchemaSet::new();
    load_and_process_schema(xsd.as_bytes(), "test.xsd", &mut set, None).expect("schema");
    set
}

/// The two verdicts of a document: (shipped, delegating), each `true` for
/// `Valid`. Asserts the one property: `Valid` only where the dynamic
/// validator accepts.
fn verdicts(set: &SchemaSet, plan: &PlanData, doc: &str) -> (bool, bool) {
    let validator = SchemaValidator::new(set, ValidationFlags::default());
    let dynamic = dynamic_valid(&validator, doc.as_bytes());
    let mut scratch = Scratch::new();
    let shipped = check(plan.as_ref(), doc.as_bytes(), &mut scratch) == Verdict::Valid;
    let mut tier = Delegating::new(set, plan);
    let delegating =
        check_with(plan.as_ref(), doc.as_bytes(), &mut scratch, &mut tier) == Verdict::Valid;
    assert!(!shipped || dynamic, "false Valid (shipped): {doc}");
    assert!(!delegating || dynamic, "false Valid (delegating): {doc}");
    (shipped, delegating)
}

/// The shipped verdict of a document and the first place the tables
/// stopped, for an assertion's message.
fn why(plan: &PlanData, doc: &str) -> String {
    struct First(Option<String>);
    impl ValueTier for First {
        fn delegating(&self) -> bool {
            false
        }
        fn value(&mut self, _: u32, _: &str) -> bool {
            false
        }
        fn stopped(&mut self, at: Stop<'_>) {
            if self.0.is_none() {
                self.0 = Some(format!("{at:?}"));
            }
        }
    }
    let mut first = First(None);
    let v = check_with(
        plan.as_ref(),
        doc.as_bytes(),
        &mut Scratch::new(),
        &mut first,
    );
    format!("{v:?}, stopped at {:?}", first.0)
}

const ORDER: &str = r#"<xs:schema xmlns:xs="http://www.w3.org/2001/XMLSchema"
    xmlns:o="urn:order" targetNamespace="urn:order" elementFormDefault="qualified">
  <xs:element name="order">
    <xs:complexType>
      <xs:sequence>
        <xs:element name="id" type="o:Code"/>
        <xs:choice>
          <xs:element name="person" type="xs:string"/>
          <xs:element name="company" type="o:Name"/>
        </xs:choice>
        <xs:element name="line" type="o:Line" minOccurs="1" maxOccurs="3"/>
        <xs:element name="note" type="xs:token" minOccurs="0"/>
      </xs:sequence>
      <xs:attribute name="kind" type="o:Kind" use="required"/>
      <xs:attribute name="ref" type="xs:string"/>
    </xs:complexType>
  </xs:element>
  <xs:complexType name="Line">
    <xs:sequence>
      <xs:element name="sku" type="o:Code"/>
      <xs:element name="qty" type="xs:positiveInteger"/>
    </xs:sequence>
  </xs:complexType>
  <xs:simpleType name="Code">
    <xs:restriction base="xs:string">
      <xs:pattern value="[A-Z]{2}\d{3}"/>
    </xs:restriction>
  </xs:simpleType>
  <xs:simpleType name="Name">
    <xs:restriction base="xs:token">
      <xs:minLength value="2"/>
      <xs:maxLength value="5"/>
    </xs:restriction>
  </xs:simpleType>
  <xs:simpleType name="Kind">
    <xs:restriction base="xs:token">
      <xs:enumeration value="retail"/>
      <xs:enumeration value="trade"/>
    </xs:restriction>
  </xs:simpleType>
</xs:schema>"#;

fn order(body: &str, kind: &str) -> String {
    format!(r#"<order xmlns="urn:order" kind="{kind}">{body}</order>"#)
}

const LINE: &str = "<line><sku>AB123</sku><qty>2</qty></line>";

#[test]
fn structure_names_and_string_values() {
    let set = load(ORDER);
    let (plan, report) = build(&set);
    assert!(
        report.patterns_refused.is_empty(),
        "{:?}",
        report.patterns_refused
    );
    let doc = order(
        &format!("<id>XY001</id><person>Ann</person>{LINE}"),
        "retail",
    );
    assert_eq!(verdicts(&set, &plan, &doc), (true, true));
    for doc in [
        order(
            &format!("<id>XY001</id><company> ACME </company>{LINE}{LINE}<note>n</note>"),
            "trade",
        ),
        format!(
            r#"<o:order xmlns:o="urn:order" kind=" trade "><o:id>XY001</o:id><o:person/>{}</o:order>"#,
            LINE.replace("<", "<o:").replace("<o:/", "</o:")
        ),
    ] {
        assert_eq!(verdicts(&set, &plan, &doc), (true, true), "{doc}");
    }
    // Not valid: every one must stay Unknown.
    for doc in [
        order(
            &format!("<id>XY01</id><person>Ann</person>{LINE}"),
            "retail",
        ),
        order(
            &format!("<id>XY001</id><person>Ann</person>{LINE}"),
            "other",
        ),
        order(
            &format!("<id>XY001</id><company>A</company>{LINE}"),
            "retail",
        ),
        order(
            &format!("<id>XY001</id><company>ABCDEF</company>{LINE}"),
            "retail",
        ),
        order(
            &format!("<id>XY001</id><person>Ann</person><company>AC</company>{LINE}"),
            "retail",
        ),
        order(
            &format!("<id>XY001</id><person>Ann</person>{LINE}{LINE}{LINE}{LINE}"),
            "retail",
        ),
        order("<id>XY001</id><person>Ann</person>", "retail"),
        format!(r#"<order xmlns="urn:order"><id>XY001</id><person>A</person>{LINE}</order>"#),
        format!(
            r#"<order xmlns="urn:order" kind="retail" x="1"><id>XY001</id><person>A</person>{LINE}</order>"#
        ),
        format!(
            r#"<order xmlns="urn:other" kind="retail"><id>XY001</id><person>A</person>{LINE}</order>"#
        ),
        order(
            &format!(
                "<id>XY001</id><person>Ann</person>{}",
                LINE.replace(">2<", ">0<")
            ),
            "retail",
        ),
        order(
            &format!("<id>XY001</id>x<person>Ann</person>{LINE}"),
            "retail",
        ),
    ] {
        assert!(!verdicts(&set, &plan, &doc).1, "{doc}");
    }
}

const STRINGS: &str = r#"<xs:schema xmlns:xs="http://www.w3.org/2001/XMLSchema">
  <xs:element name="r">
    <xs:complexType>
      <xs:sequence>
        <xs:element name="s" type="xs:string" maxOccurs="unbounded"/>
      </xs:sequence>
      <xs:attribute name="a" type="xs:string"/>
    </xs:complexType>
  </xs:element>
</xs:schema>"#;

#[test]
fn string_family_as_shipped() {
    let set = load(STRINGS);
    let (plan, _) = build(&set);
    for doc in [
        "<r><s>x</s></r>",
        "<?xml version=\"1.0\" encoding=\"utf-8\"?><r a='1'>\n  <s>a &amp; b</s><s/><!-- c --><?pi x?></r>",
        "<r><s>&#x1F600;é</s></r>",
        "\u{FEFF}<r><s>x</s></r>",
    ] {
        assert_eq!(verdicts(&set, &plan, doc), (true, true), "{doc}");
    }
    // Unknown, though valid: constructs the plan leaves to the dynamic path.
    for doc in [
        "<!DOCTYPE r><r><s>x</s></r>",
        "<?xml version=\"1.0\" encoding=\"ISO-8859-1\"?><r><s>x</s></r>",
        "<?xml version=\"1.1\"?><r><s>x</s></r>",
        "<r><s><![CDATA[x]]></s></r>",
        "<r><s>a<!--c-->b</s></r>",
        "<r xmlns:xsi='http://www.w3.org/2001/XMLSchema-instance'><s xsi:noNamespaceSchemaLocation='x.xsd'>x</s></r>",
        "<r xmlns:xsi='http://www.w3.org/2001/XMLSchema-instance' xsi:schemaLocation='urn:a'><s>x</s></r>",
        "<r xmlns:xsi='http://www.w3.org/2001/XMLSchema-instance' xsi:type='xs:string'><s>x</s></r>",
        "<r xml:lang='en'><s>x</s></r>",
    ] {
        assert_eq!(verdicts(&set, &plan, doc), (false, false), "{doc}");
    }
    // A schema-location hint on the root, checked as the runtime checks it.
    for doc in [
        "<r xmlns:xsi='http://www.w3.org/2001/XMLSchema-instance' xsi:noNamespaceSchemaLocation='x.xsd'><s>x</s></r>",
        "<r xmlns:xsi='http://www.w3.org/2001/XMLSchema-instance' xsi:schemaLocation='urn:a a.xsd urn:b b.xsd'><s>x</s></r>",
        "<r xmlns:xsi='http://www.w3.org/2001/XMLSchema-instance' xsi:schemaLocation=' urn:a\n\ta.xsd '><s>x</s></r>",
    ] {
        assert_eq!(verdicts(&set, &plan, doc), (true, true), "{doc}");
    }
    for doc in [
        "<r></r>",
        "<r><s>x</s><t/></r>",
        "<r><s><t/></s></r>",
        "<r><s>x</s>",
        "<r><s>x</s></r><r/>",
    ] {
        assert!(!verdicts(&set, &plan, doc).1, "{doc}");
    }
}

#[test]
fn scratch_reuse_leaves_no_state() {
    let set = load(STRINGS);
    let (plan, _) = build(&set);
    let mut scratch = Scratch::new();
    assert!(matches!(
        check(plan.as_ref(), b"<r><s>x</s><s><t/></s></r>", &mut scratch),
        Verdict::Unknown(_)
    ));
    assert_eq!(
        check(plan.as_ref(), b"<r><s>x</s></r>", &mut scratch),
        Verdict::Valid
    );
    assert!(matches!(
        check(plan.as_ref(), b"<r><s>x", &mut scratch),
        Verdict::Unknown(_)
    ));
    assert_eq!(
        check(plan.as_ref(), b"<r><s>y</s></r>", &mut scratch),
        Verdict::Valid
    );
}

const IDS: &str = r#"<xs:schema xmlns:xs="http://www.w3.org/2001/XMLSchema">
  <xs:element name="r">
    <xs:complexType>
      <xs:sequence>
        <xs:element name="i" maxOccurs="unbounded">
          <xs:complexType>
            <xs:attribute name="id" type="xs:ID"/>
            <xs:attribute name="n" type="xs:string"/>
            <xs:attribute name="d" type="xs:decimal"/>
          </xs:complexType>
        </xs:element>
        <xs:element name="v" type="xs:string" default="dflt" minOccurs="0"/>
      </xs:sequence>
    </xs:complexType>
    <xs:unique name="u"><xs:selector xpath="./*"/><xs:field xpath="@n"/></xs:unique>
  </xs:element>
</xs:schema>"#;

#[test]
fn identity_and_defaults() {
    let set = load(IDS);
    let (plan, report) = build(&set);
    assert!(report.uncovered.is_empty(), "{:?}", report.uncovered);
    for doc in [
        "<r><i id='a' n='1'/><i id='b' n='2' d='1.50'/><v>x</v></r>",
        "<r><i id=' a '/><i id='b'/><v/></r>",
        "<r><i/><v></v></r>",
    ] {
        assert_eq!(verdicts(&set, &plan, doc), (true, true), "{doc}");
    }
    for doc in [
        "<r><i id='a'/><i id='a'/></r>",
        "<r><i id='a'/><i id=' a'/></r>",
        "<r><i n='1'/><i n='1'/></r>",
        "<r><i id='1a'/></r>",
        "<r><i d='x'/></r>",
    ] {
        assert!(!verdicts(&set, &plan, doc).1, "{doc}");
    }
}

#[test]
fn unique_compares_normalized_values() {
    // A token field: "a b" and "a  b" are one value.
    let xsd = IDS.replace(
        r#"name="n" type="xs:string""#,
        r#"name="n" type="xs:token""#,
    );
    let set = load(&xsd);
    let (plan, report) = build(&set);
    assert!(report.uncovered.is_empty(), "{:?}", report.uncovered);
    assert_eq!(
        verdicts(&set, &plan, "<r><i n='a b'/><i n='a  c'/></r>"),
        (true, true)
    );
    assert_eq!(
        verdicts(&set, &plan, "<r><i n='a b'/><i n='a  b'/></r>"),
        (false, false)
    );
    assert_eq!(
        verdicts(&set, &plan, "<r><i n=' a'/><i n='a'/></r>"),
        (false, false)
    );
}

#[test]
fn unique_over_a_decimal_attribute_is_uncovered() {
    // 1.0 and 1.00 are one decimal: literal equality is not value equality.
    let xsd = IDS.replace(
        r#"name="n" type="xs:string""#,
        r#"name="n" type="xs:decimal""#,
    );
    let set = load(&xsd);
    let (plan, report) = build(&set);
    assert!(
        report.uncovered.iter().any(|u| u.contains("xs:unique")),
        "{:?}",
        report.uncovered
    );
    assert_eq!(
        verdicts(&set, &plan, "<r><i n='1.0'/><i n='1.00'/></r>"),
        (false, false)
    );
}

#[test]
fn patterns_against_their_alphabet() {
    let xsd = r#"<xs:schema xmlns:xs="http://www.w3.org/2001/XMLSchema">
      <xs:element name="r">
        <xs:complexType><xs:sequence>
          <xs:element name="w" maxOccurs="unbounded">
            <xs:simpleType><xs:restriction base="xs:string"><xs:pattern value="\S+\s\i\c*"/></xs:restriction></xs:simpleType>
          </xs:element>
        </xs:sequence></xs:complexType>
      </xs:element></xs:schema>"#;
    let set = load(xsd);
    let (plan, _) = build(&set);
    assert_eq!(verdicts(&set, &plan, "<r><w>ab x1</w></r>"), (true, true));
    // The step's alphabet is the intersection over its atoms: `\s` and `\S`
    // are trusted everywhere (the translation writes XSD's `\s`), `\i` and
    // `\c` on ASCII only, so a value with a character past ASCII — U+00A0
    // and U+2003 (`\S` for XSD), `é` and U+B7 (name characters) — is left to
    // the validator.
    for doc in [
        "<r><w>a\u{A0}b x</w></r>",
        "<r><w>ab é</w></r>",
        "<r><w>ab x\u{B7}</w></r>",
        "<r><w>ab\u{2003}x</w></r>",
        "<r><w>ab \u{B7}</w></r>",
    ] {
        let (shipped, _) = verdicts(&set, &plan, doc);
        assert!(!shipped, "{doc}");
    }
}

/// The tables write `\i`, `\I`, `\c` and `\C` as their ASCII members: a
/// value with a character past ASCII gets `Unknown` from the tables for each
/// escape, negated and inside a class or a class subtraction too (the tables
/// answer `Valid` or `Unknown`, never refuse), and ASCII values are answered as
/// the validator answers them, in both versions and both builds. Counted
/// repetitions of `\c` have a table. (The step's alphabet, ASCII for these
/// escapes, is checked by `alphabet::tests::atoms_intersect` and
/// `patterns_against_their_alphabet`; here the tables' text alone keeps such
/// values from `Valid`.)
#[test]
fn name_escapes_are_trusted_on_ascii_only() {
    let patterns = [
        "\\i+",
        "\\I+",
        "\\c+",
        "\\C+",
        "[^\\c]+",
        "[^\\i]+",
        "[\\c-[a]]+",
        "[\\i-[:]]+",
        "[^a-[\\C]]+",
        "[^1-[\\i]]+",
        "\\c{3,6}://(\\c{1,10}\\.){1,3}\\c{3}",
    ];
    let mut xsd = String::from(
        r#"<xs:schema xmlns:xs="http://www.w3.org/2001/XMLSchema"><xs:element name="r"><xs:complexType><xs:choice maxOccurs="unbounded">"#,
    );
    for (i, p) in patterns.iter().enumerate() {
        xsd.push_str(&format!(
            r#"<xs:element name="e{i}"><xs:simpleType><xs:restriction base="xs:string"><xs:pattern value="{p}"/></xs:restriction></xs:simpleType></xs:element>"#
        ));
    }
    xsd.push_str("</xs:choice></xs:complexType></xs:element></xs:schema>");
    // Name characters past ASCII (a start character, U+B7 and U+0300 that
    // are name characters but no start characters, a supplementary one) and
    // characters past ASCII that are none (U+A0, U+2003, U+3000).
    let wide = [
        'é',
        '\u{B7}',
        '\u{300}',
        '\u{10000}',
        '\u{A0}',
        '\u{2003}',
        '\u{3000}',
    ];
    // An ASCII value each element takes, and one it does not.
    let ascii: [(&str, &str); 11] = [
        ("ab", "1"),
        ("1 ", "a"),
        ("a1-.", "a b"),
        (" /", "a"),
        (" /", "a"),
        ("1 ", "a"),
        ("bc", "a"),
        ("ab", ":"),
        ("bc", "a"),
        ("- ", "a"),
        ("ftp://a.bc.def", "ftp://a.bc"),
    ];
    for v11 in [false, true] {
        let set = if v11 { load11(&xsd) } else { load(&xsd) };
        let (plan, _) = build(&set);
        for (i, (yes, no)) in ascii.iter().enumerate() {
            let doc = format!("<r><e{i}>{yes}</e{i}></r>");
            assert_eq!(verdicts(&set, &plan, &doc), (true, true), "v11 {v11} {doc}");
            let doc = format!("<r><e{i}>{no}</e{i}></r>");
            assert_eq!(
                verdicts(&set, &plan, &doc),
                (false, false),
                "v11 {v11} {doc}"
            );
            for c in wide {
                for value in [format!("{c}"), format!("{yes}{c}"), format!("{c}{yes}")] {
                    let doc = format!("<r><e{i}>{value}</e{i}></r>");
                    let (shipped, _) = verdicts(&set, &plan, &doc);
                    assert!(!shipped, "v11 {v11} {doc}: {}", why(&plan, &doc));
                }
            }
        }
    }
}

/// A name escape that ends a range (`[!-\C]`) is no XSD regular expression
/// (Datatypes §G.4.2: the hyphen "must be immediately followed by some
/// singleChar"). The build without `xsd11` reads such a pattern as the
/// `regex` crate reads its translation, which takes the escape's class apart;
/// the tables write the escape differently from the facet, so such a step
/// gets no table. Where the schema is refused (XSD 1.0's syntax check,
/// regexml), there is nothing to check.
#[test]
fn a_name_escape_ending_a_range_gets_no_table() {
    let cases: [(&str, &[&str]); 5] = [
        ("[!-\\C]", &[" ]", "\\]", "!]", "a]"]),
        ("[!-\\I]", &[" ]", "\\]", "!]", "1]"]),
        ("[ -\\C]", &["\\]", " ]"]),
        ("[\\[-\\c]", &["[]", "a]", "^]", " ]"]),
        ("[a\\--\\i]", &["a", "-]", " ]", "\\]"]),
    ];
    for (p, values) in cases {
        let xsd = format!(
            r#"<xs:schema xmlns:xs="http://www.w3.org/2001/XMLSchema"><xs:element name="r"><xs:simpleType><xs:restriction base="xs:string"><xs:pattern value="{p}"/></xs:restriction></xs:simpleType></xs:element></xs:schema>"#
        );
        for v11 in [false, true] {
            let mut set = if v11 {
                SchemaSet::xsd11()
            } else {
                SchemaSet::new()
            };
            if load_and_process_schema(xsd.as_bytes(), "test.xsd", &mut set, None).is_err() {
                continue;
            }
            let (plan, _) = build(&set);
            for value in values {
                let doc = format!("<r>{value}</r>");
                let (shipped, _) = verdicts(&set, &plan, &doc);
                assert!(!shipped, "v11 {v11} {p} {doc}: {}", why(&plan, &doc));
            }
        }
    }
}

#[test]
fn plan_data_is_send_and_sync() {
    fn sync<T: Send + Sync>() {}
    sync::<PlanData>();
    sync::<PlanRef<'static>>();
}

/// A name with two declarations, one of them still being built when the
/// other content model is determinized: its placeholder must not pass as
/// equal to the other (uncovered) declaration.
#[test]
fn a_child_plan_being_built_is_equal_to_nothing() {
    let xsd = r#"<xs:schema xmlns:xs="http://www.w3.org/2001/XMLSchema">
      <xs:group name="G"><xs:sequence><xs:element name="a" type="T"/></xs:sequence></xs:group>
      <xs:element name="r"><xs:complexType><xs:group ref="G"/></xs:complexType></xs:element>
      <xs:element name="a" type="Missing"/>
      <xs:complexType name="T">
        <xs:sequence minOccurs="0"><xs:group ref="G"/><xs:element ref="a"/></xs:sequence>
      </xs:complexType>
    </xs:schema>"#;
    let set = load(xsd);
    let (plan, _) = build(&set);
    for doc in ["<r><a><a/><a/></a></r>", "<r><a/></r>"] {
        verdicts(&set, &plan, doc);
    }
}

/// Simple content whose values the runtime also checks at document level or
/// against namespace bindings (IDs, references, QNames, unions that may hold
/// them) is not delegated whole.
#[test]
fn simple_content_of_ids_references_and_qnames_is_uncovered() {
    for (base, docs) in [
        (
            "xs:ID",
            &["<r><e>a</e><e>a</e></r>", "<r><e>a</e><e>b</e></r>"][..],
        ),
        ("xs:IDREF", &["<r><e>nowhere</e></r>"][..]),
        ("xs:IDREFS", &["<r><e>a b</e></r>"][..]),
        ("xs:QName", &["<r><e>p:x</e></r>", "<r><e>x</e></r>"][..]),
        ("U", &["<r><e>q:x</e></r>"][..]),
    ] {
        let xsd = format!(
            r#"<xs:schema xmlns:xs="http://www.w3.org/2001/XMLSchema">
              <xs:simpleType name="U"><xs:union memberTypes="xs:QName xs:int"/></xs:simpleType>
              <xs:complexType name="C"><xs:simpleContent><xs:extension base="{base}">
                <xs:attribute name="x" type="xs:string"/>
              </xs:extension></xs:simpleContent></xs:complexType>
              <xs:complexType name="R"><xs:simpleContent><xs:restriction base="C"/></xs:simpleContent></xs:complexType>
              <xs:element name="r"><xs:complexType><xs:sequence>
                <xs:element name="e" type="R" maxOccurs="unbounded"/>
              </xs:sequence></xs:complexType></xs:element>
            </xs:schema>"#
        );
        let set = load(&xsd);
        let (plan, _) = build(&set);
        for doc in docs {
            assert_eq!(verdicts(&set, &plan, doc), (false, false), "{base}: {doc}");
        }
    }
}

/// A subtrahend written like an ASCII class (`[:^alpha:]`)
/// was read as one by the `regex` crate, so the table accepted `a`, which
/// XSD (and regexml, the dynamic path with `xsd11`) refuses. In an `xsd11`
/// build this asserts against regexml.
#[test]
fn a_subtrahend_that_looks_like_an_ascii_class_is_its_characters() {
    let xsd = r#"<xs:schema xmlns:xs="http://www.w3.org/2001/XMLSchema">
      <xs:simpleType name="T"><xs:restriction base="xs:string">
        <xs:pattern value="[a-z-[:^alpha:]]"/>
      </xs:restriction></xs:simpleType>
      <xs:element name="r"><xs:complexType><xs:sequence>
        <xs:element name="v" type="T" minOccurs="0"/>
      </xs:sequence><xs:attribute name="a" type="T"/></xs:complexType></xs:element>
    </xs:schema>"#;
    for set in [load(xsd), {
        let mut set = SchemaSet::xsd11();
        load_and_process_schema(xsd.as_bytes(), "test.xsd", &mut set, None).expect("schema");
        set
    }] {
        let (plan, _) = build(&set);
        for c in ["a", "l", "p", "h", ":", "^"] {
            assert_eq!(
                verdicts(&set, &plan, &format!("<r><v>{c}</v></r>")),
                (false, false),
                "{c}"
            );
            assert_eq!(
                verdicts(&set, &plan, &format!("<r a='{c}'/>")),
                (false, false),
                "{c}"
            );
        }
        assert_eq!(verdicts(&set, &plan, "<r><v>b</v></r>"), (true, true));
        assert_eq!(verdicts(&set, &plan, "<r a='z'/>"), (true, true));
    }
}

/// XSD 1.0 lets an `<attribute use="prohibited">` carry a fixed value, and
/// the runtime validates a present attribute of that name against that use
/// (type and fixed value), while the attribute-use walk skips it and takes a
/// base type's or a group's use instead. The plan must follow what a present
/// attribute is validated against, so such a type is not covered. Each case:
/// the types, the root's type, documents; `verdicts` asserts that no `Valid`
/// contradicts the runtime.
fn prohibited_fixed_case(types: &str, root: &str, docs: &[&str]) {
    let xsd = format!(
        r#"<xs:schema xmlns:xs="http://www.w3.org/2001/XMLSchema"><xs:element name="r" type="{root}"/>{types}</xs:schema>"#
    );
    let set = load(&xsd);
    let (plan, _) = build(&set);
    for doc in docs {
        verdicts(&set, &plan, doc);
    }
}

const PF_BASE: &str =
    r#"<xs:complexType name="B"><xs:attribute name="a" type="xs:string"/></xs:complexType>"#;

fn pf_extension(ty: &str, fixed: &str) -> String {
    format!(
        r#"<xs:complexType name="D"><xs:complexContent><xs:extension base="B">
             <xs:attribute name="a" type="{ty}" use="prohibited" fixed="{fixed}"/>
           </xs:extension></xs:complexContent></xs:complexType>"#
    )
}

const PF_DOCS: &[&str] = &["<r/>", "<r a='x'/>", "<r a='wrong'/>"];

#[test]
fn prohibited_fixed_in_an_extension() {
    prohibited_fixed_case(
        &format!("{PF_BASE}{}", pf_extension("xs:string", "x")),
        "D",
        PF_DOCS,
    );
}

#[test]
fn prohibited_fixed_beside_a_group_use() {
    prohibited_fixed_case(
        r#"<xs:attributeGroup name="G"><xs:attribute name="a" type="xs:string"/></xs:attributeGroup>
           <xs:complexType name="D"><xs:attribute name="a" type="xs:string" use="prohibited" fixed="x"/>
             <xs:attributeGroup ref="G"/></xs:complexType>"#,
        "D",
        PF_DOCS,
    );
}

#[test]
fn prohibited_fixed_two_extensions_down() {
    prohibited_fixed_case(
        &format!(
            r#"{PF_BASE}{}<xs:complexType name="E"><xs:complexContent><xs:extension base="D">
                 <xs:attribute name="b" type="xs:string"/></xs:extension></xs:complexContent></xs:complexType>"#,
            pf_extension("xs:string", "x")
        ),
        "E",
        PF_DOCS,
    );
}

#[test]
fn prohibited_fixed_of_another_type() {
    prohibited_fixed_case(
        &format!("{PF_BASE}{}", pf_extension("xs:int", "5")),
        "D",
        &["<r a='5'/>", "<r a='abc'/>"],
    );
}

#[test]
fn prohibited_fixed_over_a_base_default() {
    prohibited_fixed_case(
        &format!(
            r#"<xs:complexType name="B"><xs:attribute name="a" type="xs:string" default="d"/></xs:complexType>{}"#,
            pf_extension("xs:string", "x")
        ),
        "D",
        &["<r/>", "<r a='d'/>", "<r a='x'/>", "<r a='wrong'/>"],
    );
}

#[test]
fn prohibited_fixed_in_a_restriction_or_without_a_base() {
    prohibited_fixed_case(
        &format!(
            r#"{PF_BASE}<xs:complexType name="D"><xs:complexContent><xs:restriction base="B">
                 <xs:attribute name="a" type="xs:string" use="prohibited" fixed="x"/>
               </xs:restriction></xs:complexContent></xs:complexType>"#
        ),
        "D",
        PF_DOCS,
    );
    prohibited_fixed_case(
        r#"<xs:complexType name="D"><xs:attribute name="a" type="xs:string" use="prohibited" fixed="x"/></xs:complexType>"#,
        "D",
        PF_DOCS,
    );
}

// ---------------------------------------------------------------------------
// Value checks
// ---------------------------------------------------------------------------

/// A small xorshift generator for the lexical differentials.
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }
    fn pick<'a>(&mut self, v: &[&'a str]) -> &'a str {
        v[(self.next() % v.len() as u64) as usize]
    }
}

/// Whether the dynamic path's validator for `code` accepts `v` (with the XSD
/// 1.0 rules of `validate_atomic_type`: no year 0000, no `+INF`).
fn runtime_accepts(code: crate::types::XmlTypeCode, v: &str, xsd10: bool) -> bool {
    use crate::types::validators::VALIDATOR_REGISTRY;
    use crate::types::value::{XmlAtomicValue as A, XmlValueKind as K};
    let Ok(val) = VALIDATOR_REGISTRY.validate(code, v) else {
        return false;
    };
    if xsd10 {
        let year_zero = match &val.value {
            K::Atomic(A::DateTime(d)) => d.year == 0,
            K::Atomic(A::Date(d)) => d.year == 0,
            K::Atomic(A::GYear(d)) => d.year == 0,
            K::Atomic(A::GYearMonth(d)) => d.year == 0,
            _ => false,
        };
        let collapsed = crate::types::facets::normalize_whitespace(
            v,
            crate::types::facets::WhitespaceMode::Collapse,
        );
        if year_zero
            || (matches!(
                code,
                crate::types::XmlTypeCode::Float | crate::types::XmlTypeCode::Double
            ) && collapsed == "+INF")
        {
            return false;
        }
    }
    true
}

/// A `Value` check of one lexical family with no facets.
fn bare_check(lex: model::Lex, xsd10: bool) -> (PlanData, model::CheckPlan) {
    let mut plan = PlanData::default();
    plan.bounds.push(model::Bounds {
        min_incl: model::Bound::NONE,
        min_excl: model::Bound::NONE,
        max_incl: model::Bound::NONE,
        max_excl: model::Bound::NONE,
        int_lo: i128::MIN,
        int_hi: i128::MAX,
        total_digits: model::NONE,
        fraction_digits: model::NONE,
        zoned: false,
    });
    let c = model::CheckPlan {
        kind: model::CheckKind::Value,
        lex,
        ws: model::Ws::Collapse,
        flags: if xsd10 { model::CHECK_XSD10 } else { 0 },
        min_len: 0,
        max_len: model::NONE,
        enum_start: model::NONE,
        enum_end: model::NONE,
        pat_start: 0,
        pat_end: 0,
        bounds: if lex == model::Lex::Integer {
            0
        } else {
            model::NONE
        },
        next: model::NONE,
        delegate: model::NONE,
    };
    (plan, c)
}

/// Every string the plan reads in a family's lexical space, the runtime's
/// validator reads too (in both XSD versions).
#[test]
fn plan_lexical_forms_lie_inside_the_runtimes() {
    use crate::types::XmlTypeCode as C;
    use model::Lex as L;
    let mut r = Rng(0x2545_F491_4F6C_DD1D);
    let years = [
        "0000", "0001", "1900", "1970", "2000", "2004", "2100", "9999", "10000", "-0001", "200",
        "02000", "+2000",
    ];
    let months = ["00", "01", "02", "04", "12", "13", "1", "001"];
    let days = ["00", "01", "28", "29", "30", "31", "32", "1"];
    let hours = ["00", "09", "23", "24", "25", "1", "000"];
    let minutes = ["00", "01", "59", "60", "5"];
    let seconds = [
        "00",
        "01",
        "59",
        "60",
        "00.5",
        "00.000",
        "59.999999999999999999999999999999",
        "00.",
        "1",
        "00.1.2",
        "0.5",
        ".5",
    ];
    let zones = [
        "", "Z", "+00:00", "-00:00", "+14:00", "-14:00", "+14:01", "+13:59", "+15:00", "+05", "z",
        "+05:60", "-1:00", "Z Z",
    ];
    let mut cases: Vec<(L, C, String)> = Vec::new();
    for _ in 0..40_000 {
        let (y, m, d) = (r.pick(&years), r.pick(&months), r.pick(&days));
        let (h, mi, s, z) = (
            r.pick(&hours),
            r.pick(&minutes),
            r.pick(&seconds),
            r.pick(&zones),
        );
        cases.push((
            L::DateTime,
            C::DateTime,
            format!("{y}-{m}-{d}T{h}:{mi}:{s}{z}"),
        ));
        cases.push((L::Date, C::Date, format!("{y}-{m}-{d}{z}")));
        cases.push((L::Time, C::Time, format!("{h}:{mi}:{s}{z}")));
        cases.push((L::GYearMonth, C::GYearMonth, format!("{y}-{m}{z}")));
        cases.push((L::GYear, C::GYear, format!("{y}{z}")));
        cases.push((L::GMonthDay, C::GMonthDay, format!("--{m}-{d}{z}")));
        cases.push((L::GDay, C::GDay, format!("---{d}{z}")));
        cases.push((L::GMonth, C::GMonth, format!("--{m}{z}")));
    }
    let num = [
        "",
        "0",
        "1",
        "00",
        "999999999",
        "4294967296",
        "0000000001",
        "1.5",
        ".5",
        "5.",
        "99999999999999999999",
        "999999999999999999",
    ];
    let des = ["Y", "M", "D", "H", "S", "W", ""];
    for _ in 0..40_000 {
        let mut s = String::from(r.pick(&["P", "-P", "+P", "", "PT", "-PT", "pT"]));
        for _ in 0..(r.next() % 5) {
            if r.next().is_multiple_of(5) {
                s.push('T');
            }
            s.push_str(r.pick(&num));
            s.push_str(r.pick(&des));
        }
        cases.push((L::Duration, C::Duration, s.clone()));
        cases.push((L::YearMonthDuration, C::YearMonthDuration, s.clone()));
        cases.push((L::DayTimeDuration, C::DayTimeDuration, s));
    }
    let digits = [
        "", "0", "1", "9", "00", "12", "007", "1e3", "1E-2", "e", ".", "INF", "NaN", "_", " ", "x",
    ];
    for _ in 0..40_000 {
        let s = format!(
            "{}{}{}{}",
            r.pick(&["", "+", "-", "--"]),
            r.pick(&digits),
            r.pick(&["", ".", ".0", ".5", "..", "e5", "E+1", "e-1"]),
            r.pick(&digits)
        );
        for (lex, code) in [
            (L::Decimal, C::Decimal),
            (L::Integer, C::Integer),
            (L::Float, C::Float),
            (L::Double, C::Double),
            (L::Boolean, C::Boolean),
        ] {
            cases.push((lex, code, s.clone()));
        }
    }
    for s in [
        "true", "false", "1", "0", " true ", "TRUE", "", "+INF", "INF", "-INF", "NaN", "1e999",
        "-0",
    ] {
        for (lex, code) in [
            (L::Boolean, C::Boolean),
            (L::Float, C::Float),
            (L::Double, C::Double),
        ] {
            cases.push((lex, code, s.to_string()));
        }
    }
    let b64 = [
        "A", "Q", "g", "w", "+", "/", "=", " ", "a", "Z", "9", "-", "_",
    ];
    let hex = ["0", "a", "F", "g", " ", "x", "00"];
    for _ in 0..40_000 {
        let n = r.next() % 14;
        let s: String = (0..n).map(|_| r.pick(&b64)).collect();
        cases.push((L::Base64Binary, C::Base64Binary, s));
        let n = r.next() % 7;
        let s: String = (0..n).map(|_| r.pick(&hex)).collect();
        cases.push((L::HexBinary, C::HexBinary, s));
    }
    let names = [
        "a", "1", "-", ".", ":", "_", "ä", "\u{b7}", "\u{300}", " ", "x",
    ];
    for _ in 0..20_000 {
        let n = r.next() % 4;
        let s: String = (0..n).map(|_| r.pick(&names)).collect();
        for (lex, code) in [
            (L::Name, C::Name),
            (L::NCName, C::NCName),
            (L::NmToken, C::NmToken),
            (L::Language, C::Language),
        ] {
            cases.push((lex, code, s.clone()));
        }
    }
    let mut accepted = 0;
    for xsd10 in [false, true] {
        for (lex, code, v) in &cases {
            let (plan, c) = bare_check(*lex, xsd10);
            let mut buf = String::new();
            let plan_ok = values::check_value(&plan.as_ref(), &c, v, false, &mut buf).is_ok();
            if plan_ok {
                accepted += 1;
                assert!(
                    runtime_accepts(*code, v, xsd10),
                    "the plan reads {v:?} as {lex:?} (XSD 1.0: {xsd10}), the runtime does not"
                );
            }
        }
    }
    assert!(accepted > 50_000, "too few accepted forms: {accepted}");
}

/// The plan's binary readers count the octets the validators decode.
#[test]
fn binary_octets_are_the_decoders() {
    use base64::Engine;
    let mut r = Rng(0x9E37_79B9_7F4A_7C15);
    let b64 = ["A", "Q", "g", "w", "B", "+", "/", "=", " ", "z", "9"];
    for _ in 0..200_000 {
        let n = r.next() % 13;
        let s: String = (0..n).map(|_| r.pick(&b64)).collect();
        // The plan reads the collapsed form; a form without a space is the
        // decoder's own.
        let collapsed = crate::types::facets::normalize_whitespace(
            &s,
            crate::types::facets::WhitespaceMode::Collapse,
        );
        let plan = values::base64_octets(&collapsed);
        let octets = |value: crate::types::value::XmlValue| match value.value {
            crate::types::value::XmlValueKind::Atomic(
                crate::types::value::XmlAtomicValue::Base64Binary(octets),
            ) => octets.len(),
            other => panic!("{other:?}"),
        };
        let validator = crate::types::validators::Base64BinaryValidator;
        let runtime = crate::types::validators::TypeValidator::validate(&validator, &s).map(octets);
        assert_eq!(plan, runtime.ok(), "{s:?}");
        if !s.contains(' ') {
            let decoded = base64::engine::general_purpose::STANDARD.decode(s.as_bytes());
            assert_eq!(plan, decoded.ok().map(|o| o.len()), "{s:?}");
        }
    }
    // Longer than one chunk, padding only at the end.
    let long = "QUJD".repeat(700) + "QQ==";
    assert_eq!(values::base64_octets(&long), Some(2101));
    let padded_inside = "QQ==".repeat(400);
    assert_eq!(values::base64_octets(&padded_inside), None);
    // The same two wrapped in lines of 76 and of 4 characters (collapsed: one
    // space between the lines), across the chunk boundary.
    let wrapped = |text: &str, width: usize| {
        text.as_bytes()
            .chunks(width)
            .map(|line| std::str::from_utf8(line).unwrap())
            .collect::<Vec<_>>()
            .join(" ")
    };
    for width in [76, 4, 1] {
        assert_eq!(
            values::base64_octets(&wrapped(&long, width)),
            Some(2101),
            "{width}"
        );
        assert_eq!(
            values::base64_octets(&wrapped(&padded_inside, width)),
            None,
            "{width}"
        );
    }
    // The end of the data on either side of a chunk boundary, with the
    // spaces the grammar allows around the padding: the plan counts what the
    // validator decodes.
    let validated = |s: &str| {
        let validator = crate::types::validators::Base64BinaryValidator;
        match crate::types::validators::TypeValidator::validate(&validator, s) {
            Ok(value) => match value.value {
                crate::types::value::XmlValueKind::Atomic(
                    crate::types::value::XmlAtomicValue::Base64Binary(octets),
                ) => Some(octets.len()),
                other => panic!("{other:?}"),
            },
            Err(_) => None,
        }
    };
    for quanta in 252..=258 {
        for tail in [
            "",
            "QUJD",
            "QQ==",
            "QQ= =",
            "QQ ==",
            "Q Q==",
            "Q Q = =",
            "QUI=",
            "QUI =",
            "QU I=",
            "Q UI =",
            "QQ==QUJD",
            "QQ= = QUJD",
            "QQ=",
            "QR==",
            "QUJ=",
        ] {
            for lead in ["", "QUJD ", "Q UJD"] {
                let form = format!("{lead}{}{tail}", "QUJD".repeat(quanta));
                assert_eq!(
                    values::base64_octets(&form),
                    validated(&form),
                    "{quanta} {lead:?} {tail:?}"
                );
            }
        }
    }
    let hex = ["0", "a", "F", "g", " ", "9"];
    for _ in 0..100_000 {
        let n = r.next() % 7;
        let s: String = (0..n).map(|_| r.pick(&hex)).collect();
        assert_eq!(
            values::hex_octets(&s),
            hex::decode(&s).ok().map(|o| o.len()),
            "{s:?}"
        );
    }
    assert_eq!(values::hex_octets(&"0a".repeat(1000)), Some(1000));
}

/// The plan's integer reader gives what the dynamic path's gate gives, for
/// every literal: the short ones it reads itself and those it leaves to it.
#[test]
fn integer_values_are_the_gates() {
    use crate::validation::simple::integer_lexical_value;
    let mut r = Rng(0x2545_F491_4F6C_DD1D);
    let pieces = ["0", "1", "7", "9", "+", "-", "_", " ", ".", "a", "\u{661}"];
    for _ in 0..300_000 {
        // Mostly digits, of every length around the 18 the reader takes.
        let sign = r.pick(&["", "", "+", "-"]);
        let n = r.next() % 42;
        let mut s: String = sign.to_string();
        for _ in 0..n {
            s.push_str(if r.next().is_multiple_of(16) {
                r.pick(&pieces)
            } else {
                r.pick(&["0", "1", "2", "3", "4", "5", "6", "7", "8", "9"])
            });
        }
        assert_eq!(
            values::integer_value(&s),
            integer_lexical_value(&s),
            "{s:?}"
        );
    }
    for s in [
        "",
        "+",
        "-",
        "-0",
        "+0",
        "000000000000000000",
        "999999999999999999",
        "-999999999999999999",
        "1000000000000000000",
        "0000000000000000001",
        "170141183460469231731687303715884105727",
        "170141183460469231731687303715884105728",
        "-170141183460469231731687303715884105728",
        "-170141183460469231731687303715884105729",
    ] {
        assert_eq!(values::integer_value(s), integer_lexical_value(s), "{s:?}");
    }
}

/// The plan's white-space normalization is the dynamic path's, byte for byte.
#[test]
fn normalization_is_the_runtimes() {
    use crate::types::facets::{normalize_whitespace, WhitespaceMode};
    let mut r = Rng(0x1234_5678_9ABC_DEF1);
    let parts = [" ", "\t", "\n", "\r", "a", "b", "\u{a0}", "é", "  "];
    for _ in 0..100_000 {
        let n = r.next() % 7;
        let s: String = (0..n).map(|_| r.pick(&parts)).collect();
        for (ws, mode) in [
            (model::Ws::Preserve, WhitespaceMode::Preserve),
            (model::Ws::Replace, WhitespaceMode::Replace),
            (model::Ws::Collapse, WhitespaceMode::Collapse),
        ] {
            let mut buf = String::new();
            assert_eq!(
                values::normalize(&s, ws, &mut buf),
                normalize_whitespace(&s, mode).as_ref(),
                "{s:?} {ws:?}"
            );
        }
    }
}

const NUMBERS: &str = r#"<xs:schema xmlns:xs="http://www.w3.org/2001/XMLSchema">
  <xs:element name="r">
    <xs:complexType>
      <xs:sequence>
        <xs:element name="q" type="Q" minOccurs="0"/>
        <xs:element name="b" type="xs:unsignedByte" minOccurs="0"/>
        <xs:element name="p" type="P" minOccurs="0"/>
        <xs:element name="d" type="xs:date" minOccurs="0"/>
        <xs:element name="t" type="T" minOccurs="0"/>
      </xs:sequence>
      <xs:attribute name="rate" type="P"/>
    </xs:complexType>
  </xs:element>
  <xs:simpleType name="Q">
    <xs:restriction base="xs:integer">
      <xs:minInclusive value="1"/>
      <xs:maxExclusive value="1000"/>
      <xs:totalDigits value="3"/>
    </xs:restriction>
  </xs:simpleType>
  <xs:simpleType name="P">
    <xs:restriction base="xs:decimal">
      <xs:maxInclusive value="100.00"/>
      <xs:fractionDigits value="2"/>
      <xs:pattern value="-?\d{1,3}\.\d{2}"/>
    </xs:restriction>
  </xs:simpleType>
  <xs:simpleType name="T">
    <xs:restriction base="xs:time">
      <xs:maxInclusive value="24:00:00"/>
    </xs:restriction>
  </xs:simpleType>
</xs:schema>"#;

#[test]
fn numbers_dates_and_times_as_shipped() {
    let set = load(NUMBERS);
    let (plan, report) = build(&set);
    assert!(report.uncovered.is_empty(), "{:?}", report.uncovered);
    for doc in [
        "<r><q>1</q><b>255</b><p>100.00</p><d>2000-02-29</d><t>00:00:00</t></r>",
        "<r rate=' 0.50 '><q> 999 </q><b>-0</b><p>-5.00</p><d>1970-01-01Z</d></r>",
        "<r><q>+007</q><b>+0</b></r>",
    ] {
        assert_eq!(verdicts(&set, &plan, doc), (true, true), "{doc}");
    }
    for doc in [
        "<r><q>0</q></r>",
        "<r><q>1000</q></r>",
        "<r><q>1.0</q></r>",
        "<r><b>256</b></r>",
        "<r><b>-1</b></r>",
        "<r><p>100.01</p></r>",
        "<r><p>1.5</p></r>",
        "<r><p>1.500</p></r>",
        "<r><d>1900-02-29</d></r>",
        "<r><d>0000-01-01</d></r>",
        // `24:00:00` of a time is `00:00:00`: anything later is out of range.
        "<r><t>12:00:00</t></r>",
        "<r><t>24:00:00</t><t/></r>",
    ] {
        assert!(!verdicts(&set, &plan, doc).0, "{doc}");
    }
}

const CONSTRAINTS: &str = r#"<xs:schema xmlns:xs="http://www.w3.org/2001/XMLSchema">
  <xs:element name="r">
    <xs:complexType>
      <xs:sequence>
        <xs:element name="f" type="xs:decimal" fixed="1.50" minOccurs="0"/>
        <xs:element name="d" type="xs:date" default="2000-01-01" minOccurs="0"/>
        <xs:element name="s" minOccurs="0">
          <xs:complexType>
            <xs:simpleContent>
              <xs:extension base="xs:base64Binary">
                <xs:attribute name="Id" type="xs:ID"/>
                <xs:attribute name="Algorithm" type="xs:anyURI" fixed="urn:a"/>
              </xs:extension>
            </xs:simpleContent>
          </xs:complexType>
        </xs:element>
      </xs:sequence>
      <xs:attribute name="Id" type="xs:ID"/>
    </xs:complexType>
  </xs:element>
</xs:schema>"#;

#[test]
fn value_constraints_and_ids_as_shipped() {
    let set = load(CONSTRAINTS);
    let (plan, report) = build(&set);
    assert!(report.uncovered.is_empty(), "{:?}", report.uncovered);
    for doc in [
        "<r><f/><d/></r>",
        "<r><f>1.50</f><d>2001-12-31</d></r>",
        "<r Id='a'><s Id='b'>QUJD</s></r>",
        "<r Id='a'><s Id='b' Algorithm='urn:a'>QUJDRA==</s></r>",
        // Base64 with a space after a character (Datatypes §3.3.16.2 [33]).
        "<r><s>QUJD RA==</s></r>",
        "<r><s>\n  QUJD\n  RA= =\n</s></r>",
    ] {
        assert_eq!(verdicts(&set, &plan, doc), (true, true), "{doc}");
    }
    for doc in [
        // Equal values, other lexical forms: the dynamic path accepts them,
        // the plan compares literals.
        "<r><f>1.5</f></r>",
        "<r><f> 1.50 </f></r>",
        "<r Id='a'><s Id='a'>QUJD</s></r>",
        "<r><s Algorithm='urn:b'>QUJD</s></r>",
        // Not Base64: `=` before the end, a character outside the alphabet.
        "<r><s>QQ== QUJD</s></r>",
        "<r><s>QUJD*A==</s></r>",
    ] {
        assert!(!verdicts(&set, &plan, doc).0, "{doc}");
    }
}

/// The facets a simple-content restriction declares are compiled with the
/// schema, as the patterns of the schema's version: in an XSD 1.0 schema
/// `[^\w]` reads `\w` pinned to Unicode 3.0, so U+0221 (a letter since
/// Unicode 4.0) matches it, in an XSD 1.1 schema it does not. The tables read
/// them the same way.
#[cfg(feature = "xsd11")]
#[test]
fn simple_content_restriction_patterns_are_read_in_the_schemas_version() {
    let xsd = r#"<xs:schema xmlns:xs="http://www.w3.org/2001/XMLSchema">
      <xs:complexType name="C"><xs:simpleContent><xs:extension base="xs:string">
        <xs:attribute name="a" type="xs:string"/></xs:extension></xs:simpleContent></xs:complexType>
      <xs:complexType name="R"><xs:simpleContent><xs:restriction base="C">
        <xs:pattern value="[^\w]"/></xs:restriction></xs:simpleContent></xs:complexType>
      <xs:element name="r" type="R"/>
    </xs:schema>"#;
    let set = load(xsd);
    let (plan, _) = build(&set);
    assert!(verdicts(&set, &plan, "<r>\u{221}</r>").0);
    assert_eq!(verdicts(&set, &plan, "<r>-</r>"), (true, true));
    assert!(!verdicts(&set, &plan, "<r>a</r>").0);
    let set = load11(xsd);
    let (plan, _) = build(&set);
    assert!(!verdicts(&set, &plan, "<r>\u{221}</r>").0);
    assert_eq!(verdicts(&set, &plan, "<r>-</r>"), (true, true));
}

fn load11(xsd: &str) -> SchemaSet {
    let mut set = SchemaSet::xsd11();
    load_and_process_schema(xsd.as_bytes(), "test.xsd", &mut set, None).expect("schema");
    set
}

/// An `xs:ID` type stays an ID type when the plan cannot check its facets
/// (a `maxLength` past what the plan holds, an assertion): it is uncovered,
/// never handed to the delegating tier as a plain value. Otherwise an ID
/// attribute's `default` (XSD 1.1) would be counted by the runtime and not by
/// the plan, and the delegating tier would not keep such IDs.
#[test]
fn an_id_type_the_plan_cannot_check_stays_an_id() {
    let big = r#"<xs:simpleType name="BigId"><xs:restriction base="xs:ID"><xs:maxLength value="4294967295"/></xs:restriction></xs:simpleType>"#;
    let defaulted = format!(
        r#"<xs:schema xmlns:xs="http://www.w3.org/2001/XMLSchema">{big}
      <xs:element name="r"><xs:complexType><xs:sequence>
        <xs:element name="f" minOccurs="0" maxOccurs="unbounded"><xs:complexType>
          <xs:attribute name="id" type="BigId" default="a"/></xs:complexType></xs:element>
        <xs:element name="g" minOccurs="0" maxOccurs="unbounded"><xs:complexType>
          <xs:attribute name="id" type="xs:ID"/></xs:complexType></xs:element>
        <xs:element name="h" type="xs:ID" minOccurs="0" maxOccurs="unbounded"/>
      </xs:sequence></xs:complexType></xs:element></xs:schema>"#
    );
    let set = load11(&defaulted);
    let (plan, _) = build(&set);
    for doc in [
        "<r><f/><f/></r>",
        "<r><f/><g id='a'/></r>",
        "<r><f/><h>a</h></r>",
    ] {
        // `verdicts` asserts that neither tier answers `Valid`.
        let _ = verdicts(&set, &plan, doc);
    }
    let fixed = defaulted.replace(r#"default="a""#, r#"fixed="a""#);
    let set = load11(&fixed);
    let (plan, _) = build(&set);
    let _ = verdicts(&set, &plan, "<r><f/><f/></r>");

    // The delegating tier keeps such IDs too, both versions.
    let plain = format!(
        r#"<xs:schema xmlns:xs="http://www.w3.org/2001/XMLSchema">{big}
      <xs:complexType name="C"><xs:simpleContent><xs:extension base="BigId"/></xs:simpleContent></xs:complexType>
      <xs:element name="r"><xs:complexType><xs:sequence>
        <xs:element name="e" type="BigId" minOccurs="0" maxOccurs="unbounded"/>
        <xs:element name="f" minOccurs="0" maxOccurs="unbounded"><xs:complexType><xs:attribute name="id" type="BigId"/></xs:complexType></xs:element>
        <xs:element name="g" minOccurs="0" maxOccurs="unbounded"><xs:complexType><xs:attribute name="id" type="xs:ID"/></xs:complexType></xs:element>
        <xs:element name="c" type="C" minOccurs="0" maxOccurs="unbounded"/>
      </xs:sequence></xs:complexType></xs:element></xs:schema>"#
    );
    for set in [load(&plain), load11(&plain)] {
        let (plan, _) = build(&set);
        for doc in [
            "<r><e>a</e><e>a</e></r>",
            "<r><f id='a'/><f id='a'/></r>",
            "<r><e>a</e><f id='a'/></r>",
            "<r><f id='a'/><g id='a'/></r>",
            "<r><c>a</c><c>a</c></r>",
        ] {
            let _ = verdicts(&set, &plan, doc);
        }
    }
}

/// The same with an assertion on the ID type (XSD 1.1, the `xsd11` build).
#[cfg(feature = "xsd11")]
#[test]
fn an_id_type_with_an_assertion_stays_an_id() {
    let xsd = r#"<xs:schema xmlns:xs="http://www.w3.org/2001/XMLSchema">
      <xs:simpleType name="AId"><xs:restriction base="xs:ID"><xs:assertion test="string-length($value) lt 10"/></xs:restriction></xs:simpleType>
      <xs:element name="r"><xs:complexType><xs:sequence>
        <xs:element name="f" minOccurs="0" maxOccurs="unbounded"><xs:complexType>
          <xs:attribute name="id" type="AId" default="a"/></xs:complexType></xs:element>
      </xs:sequence></xs:complexType></xs:element></xs:schema>"#;
    let set = load11(xsd);
    let (plan, _) = build(&set);
    let _ = verdicts(&set, &plan, "<r><f/><f/></r>");
}

/// A schema document may define types in the XML Schema namespace itself. A
/// restriction of `xs:IDREF` (or `xs:QName`, …) named there is no built-in:
/// the families the plan leaves out are told by the built-in type code the
/// type derives from, not by the name of its nearest ancestor in that
/// namespace.
#[test]
fn types_defined_in_the_xsd_namespace_are_told_by_their_built_in() {
    let main = r#"<xs:schema xmlns:xs="http://www.w3.org/2001/XMLSchema" xmlns:t="urn:t" targetNamespace="urn:t">
      <xs:import namespace="http://www.w3.org/2001/XMLSchema"/>
      <xs:element name="r"><xs:complexType><xs:sequence>
        <xs:element name="f" minOccurs="0"><xs:complexType>
          <xs:attribute name="x" type="xs:myRef" default="q"/></xs:complexType></xs:element>
        <xs:element name="e" type="xs:myRef" minOccurs="0" form="unqualified"/>
        <xs:element name="q" type="xs:myQName" minOccurs="0" form="unqualified"/>
      </xs:sequence></xs:complexType></xs:element>
    </xs:schema>"#;
    let xs = r#"<xs:schema xmlns:xs="http://www.w3.org/2001/XMLSchema" targetNamespace="http://www.w3.org/2001/XMLSchema">
      <xs:simpleType name="myRef"><xs:restriction base="xs:IDREF"/></xs:simpleType>
      <xs:simpleType name="myQName"><xs:restriction base="xs:QName"/></xs:simpleType>
    </xs:schema>"#;
    for v11 in [false, true] {
        let builder = if v11 {
            crate::SchemaSetBuilder::xsd11()
        } else {
            crate::SchemaSetBuilder::new()
        };
        let set = builder
            .add_bytes(xs.as_bytes(), "xs.xsd")
            .and_then(|b| b.add_bytes(main.as_bytes(), "main.xsd"))
            .and_then(|b| b.compile())
            .expect("schema")
            .into_schema_set();
        let (plan, _) = build(&set);
        for doc in [
            r#"<t:r xmlns:t="urn:t"><f/></t:r>"#,
            r#"<t:r xmlns:t="urn:t"><e>q</e></t:r>"#,
            r#"<t:r xmlns:t="urn:t"><q>zz:a</q></t:r>"#,
        ] {
            // `verdicts` asserts that neither tier answers `Valid`.
            let _ = verdicts(&set, &plan, doc);
        }
    }
}

// ---------------------------------------------------------------------------
// Wildcards (element and attribute), xs:anyType.
// ---------------------------------------------------------------------------

const WILD: &str = r###"<xs:schema xmlns:xs="http://www.w3.org/2001/XMLSchema"
    xmlns:w="urn:w" targetNamespace="urn:w" elementFormDefault="qualified">
  <xs:element name="root">
    <xs:complexType>
      <xs:sequence>
        <xs:element name="a" type="xs:int"/>
        <xs:any namespace="##other" processContents="skip" minOccurs="0" maxOccurs="2"/>
        <xs:element name="b" type="xs:string"/>
        <xs:any namespace="##targetNamespace" processContents="lax" minOccurs="0" maxOccurs="unbounded"/>
      </xs:sequence>
      <xs:anyAttribute namespace="##other" processContents="lax"/>
    </xs:complexType>
  </xs:element>
  <xs:element name="g" type="xs:int"/>
  <xs:element name="strict">
    <xs:complexType>
      <xs:sequence>
        <xs:any namespace="##targetNamespace urn:x ##local" processContents="strict" minOccurs="0" maxOccurs="unbounded"/>
      </xs:sequence>
    </xs:complexType>
  </xs:element>
  <xs:element name="free" type="xs:anyType"/>
  <xs:element name="k">
    <xs:complexType>
      <xs:sequence>
        <xs:element ref="w:k" minOccurs="0" maxOccurs="unbounded"/>
      </xs:sequence>
      <xs:attribute name="id" type="xs:ID"/>
      <xs:anyAttribute processContents="lax"/>
    </xs:complexType>
  </xs:element>
  <xs:element name="s">
    <xs:complexType>
      <xs:attribute name="n" type="xs:int"/>
      <xs:anyAttribute namespace="##local urn:x" processContents="strict"/>
    </xs:complexType>
  </xs:element>
  <xs:attribute name="ga" type="xs:int"/>
  <xs:attribute name="gid" type="xs:ID"/>
  <xs:attribute name="gf" type="xs:string" fixed="F"/>
</xs:schema>"###;

/// Element wildcards by namespace and process contents, xs:anyType, and
/// attribute wildcards: what the plan answers `Valid`, and what it leaves
/// to the dynamic validator.
#[test]
fn wildcards_take_what_the_runtime_takes() {
    for v11 in [false, true] {
        let set = if v11 { load11(WILD) } else { load(WILD) };
        let (plan, report) = build(&set);
        let types_left: Vec<&String> = report
            .uncovered
            .iter()
            .filter(|l| l.starts_with("type"))
            .collect();
        assert!(types_left.is_empty(), "{types_left:?}");
        let root = |body: &str, attrs: &str| {
            format!(r#"<root xmlns="urn:w" xmlns:o="urn:o" {attrs}><a>1</a>{body}</root>"#)
        };
        for doc in [
            root("<b>x</b>", ""),
            // skip: anything well-formed, other namespaces only.
            root(
                r#"<o:x z="1"><o:y>t<![CDATA[<c>]]>&amp;<!-- c --><n/></o:y></o:x><o:x/><b/>"#,
                "",
            ),
            root(r#"<o:x xml:lang="en" o:q="1"/><b/>"#, ""),
            // lax: a global element is validated, an undeclared one is
            // xs:anyType's.
            root("<b/><g>5</g><g> 6 </g>", ""),
            root(
                r#"<b/><u any="1" o:a="2">text<v><g>7</g></v><o:z/><![CDATA[x]]></u>"#,
                "",
            ),
            root("<b/>", r#"o:x="1" o:y="anything""#),
            r#"<strict xmlns="urn:w"><g>1</g><g>2</g></strict>"#.to_string(),
            r#"<free xmlns="urn:w" p="1" xmlns:q="urn:q" q:r="2">t<g>1</g><q:x><y/></q:x>&lt;</free>"#
                .to_string(),
            r#"<k xmlns="urn:w" xmlns:w="urn:w" id="a" w:ga="3"><k id="b" w:gf="F" o:x="1" xmlns:o="urn:o"/></k>"#
                .to_string(),
            r#"<s xmlns="urn:w" n="1"/>"#.to_string(),
        ] {
            assert_eq!(
                verdicts(&set, &plan, &doc),
                (true, true),
                "{doc}: {}",
                why(&plan, &doc)
            );
        }
        // Each of these is invalid, or uses what the plan leaves out: no
        // tier may answer `Valid` (asserted by `verdicts`).
        for doc in [
            // skip takes other namespaces only, and no more than two.
            root("<x/><b/>", ""),
            root("<a>2</a><b/>", ""),
            root(r#"<o:x/><o:x/><o:x/><b/>"#, ""),
            // xsi: inside skipped content is still validated.
            root(
                r#"<o:x xmlns:xsi="http://www.w3.org/2001/XMLSchema-instance" xsi:type="xs:nope"/><b/>"#,
                "",
            ),
            root(
                r#"<o:x><o:y xmlns:xsi="http://www.w3.org/2001/XMLSchema-instance" xsi:nil="maybe"/></o:x><b/>"#,
                "",
            ),
            // lax: a global element must be valid, also deep in anyType.
            root("<b/><g>x</g>", ""),
            root("<b/><u><v><g>no</g></v></u>", ""),
            root("<b/><o:u/>", ""),
            // ##other attributes: not the target namespace, not absent.
            root("<b/>", r#"x="1""#),
            root("<b/>", r#"xmlns:w="urn:w" w:ga="1""#),
            // strict: a declaration is needed, in a namespace it lists.
            r#"<strict xmlns="urn:w"><zz/></strict>"#.to_string(),
            r#"<strict xmlns="urn:w"><y xmlns=""/></strict>"#.to_string(),
            r#"<strict xmlns="urn:w"><y xmlns="urn:y"/></strict>"#.to_string(),
            r#"<strict xmlns="urn:w"><g>z</g></strict>"#.to_string(),
            // xs:anyType: children and attributes laxly, globals strictly.
            r#"<free xmlns="urn:w"><g>no</g></free>"#.to_string(),
            r#"<free xmlns="urn:w" xmlns:w="urn:w" w:ga="x"/>"#.to_string(),
            r#"<free xmlns="urn:w" xmlns:w="urn:w" w:gf="G"/>"#.to_string(),
            r#"<free xmlns="urn:w" xmlns:xsi="http://www.w3.org/2001/XMLSchema-instance"><xsi:x/></free>"#
                .to_string(),
            // IDs through a lax attribute wildcard count with the others.
            r#"<k xmlns="urn:w" xmlns:w="urn:w" w:gid="a"><k w:gid="a"/></k>"#.to_string(),
            r#"<k xmlns="urn:w" xmlns:w="urn:w" id="a"><k w:gid="a"/></k>"#.to_string(),
            r#"<k xmlns="urn:w" xmlns:w="urn:w" id="a" w:gid="b"/>"#.to_string(),
            r#"<k xmlns="urn:w" xmlns:w="urn:w" w:gid="1a"/>"#.to_string(),
            // strict attribute wildcard: no declaration, or not allowed.
            r#"<s xmlns="urn:w" m="1"/>"#.to_string(),
            r#"<s xmlns="urn:w" xmlns:x="urn:x" x:m="1"/>"#.to_string(),
            r#"<s xmlns="urn:w" xmlns:w="urn:w" w:ga="1"/>"#.to_string(),
        ] {
            let _ = verdicts(&set, &plan, &doc);
        }
        // An ID through the wildcard, once: XSD 1.1 counts it with the plan;
        // XSD 1.0's one-ID rule leaves it to the dynamic validator.
        let doc = r#"<k xmlns="urn:w" xmlns:w="urn:w" w:gid="a"><k w:gid="b"/></k>"#;
        assert_eq!(verdicts(&set, &plan, doc), (v11, v11), "{doc}");
    }
}

/// A name the content model also declares, at a place where only a
/// wildcard takes it: its global declaration governs it (XSD 1.0), and XSD
/// 1.1 checks it against the local one (dynamic EDC).
#[test]
fn a_declared_name_a_wildcard_takes() {
    let xsd = r###"<xs:schema xmlns:xs="http://www.w3.org/2001/XMLSchema"
        xmlns:w="urn:w" targetNamespace="urn:w" elementFormDefault="qualified">
      <xs:element name="r">
        <xs:complexType><xs:sequence>
          <xs:element name="e" type="xs:int"/>
          <xs:any namespace="##targetNamespace" processContents="lax" minOccurs="0" maxOccurs="unbounded"/>
        </xs:sequence></xs:complexType>
      </xs:element>
      <xs:element name="e" type="xs:string"/>
    </xs:schema>"###;
    for v11 in [false, true] {
        let set = if v11 { load11(xsd) } else { load(xsd) };
        let (plan, _) = build(&set);
        // XSD 1.0: the second `e` is the global's (a string). XSD 1.1
        // refuses it whatever its value: xs:string is not derived from the
        // local declaration's xs:int (Structures §3.4.4.2 clause 5). A build
        // without `xsd11` does not check that clause, and neither do its
        // tables.
        let refused = v11 && cfg!(feature = "xsd11");
        let validator = SchemaValidator::new(&set, ValidationFlags::default());
        for doc in [
            r#"<r xmlns="urn:w"><e>1</e><e>1</e></r>"#,
            r#"<r xmlns="urn:w"><e>1</e><e>x</e></r>"#,
        ] {
            assert_eq!(dynamic_valid(&validator, doc.as_bytes()), !refused, "{doc}");
            assert_eq!(
                verdicts(&set, &plan, doc),
                (!refused, !refused),
                "v11 {v11} {doc}: {}",
                why(&plan, doc)
            );
        }
        let _ = verdicts(&set, &plan, r#"<r xmlns="urn:w"><e>x</e></r>"#);
    }
}

/// XSD 1.1 wildcards that exclude names (`notQName`, `##defined`,
/// `##definedSibling`): an excluded name never reaches the wildcard. Without
/// the `xsd11` feature such a schema is refused
/// (`tests/wildcard_exclusions_need_xsd11.rs`).
#[cfg(feature = "xsd11")]
#[test]
fn excluded_names_never_reach_the_wildcard() {
    let xsd = r###"<xs:schema xmlns:xs="http://www.w3.org/2001/XMLSchema"
        xmlns:w="urn:w" targetNamespace="urn:w" elementFormDefault="qualified">
      <xs:element name="r">
        <xs:complexType><xs:sequence>
          <xs:element name="a" type="xs:int" minOccurs="0"/>
          <xs:any namespace="##targetNamespace" notQName="w:a" processContents="lax" minOccurs="0" maxOccurs="unbounded"/>
        </xs:sequence></xs:complexType>
      </xs:element>
      <xs:element name="d">
        <xs:complexType><xs:sequence>
          <xs:any notQName="##defined" processContents="lax" minOccurs="0" maxOccurs="unbounded"/>
        </xs:sequence></xs:complexType>
      </xs:element>
      <xs:element name="s">
        <xs:complexType><xs:sequence>
          <xs:element name="t" type="xs:int" minOccurs="0"/>
          <xs:any notQName="##definedSibling" processContents="skip" minOccurs="0" maxOccurs="unbounded"/>
        </xs:sequence></xs:complexType>
      </xs:element>
    </xs:schema>"###;
    let set = load11(xsd);
    let (plan, _) = build(&set);
    for doc in [
        r#"<r xmlns="urn:w"><a>1</a><b/><c>x</c></r>"#,
        r#"<d xmlns="urn:w"><x/><o xmlns="urn:o"/></d>"#,
        r#"<s xmlns="urn:w"><t>1</t><u/></s>"#,
    ] {
        assert_eq!(verdicts(&set, &plan, doc), (true, true), "{doc}");
    }
    for doc in [
        r#"<r xmlns="urn:w"><a>1</a><a>2</a></r>"#,
        r#"<r xmlns="urn:w"><b/><a>2</a></r>"#,
        r#"<d xmlns="urn:w"><r/></d>"#,
        r#"<d xmlns="urn:w"><d/></d>"#,
        r#"<s xmlns="urn:w"><t>1</t><t>2</t></s>"#,
    ] {
        let _ = verdicts(&set, &plan, doc);
    }
}

/// A narrow `xs:unique` whose children a wildcard may take, or whose
/// children's types have an attribute wildcard, is not covered: the field's
/// attribute may come through the wildcard.
#[test]
fn a_unique_over_wildcard_children_is_uncovered() {
    let xsd = r#"<xs:schema xmlns:xs="http://www.w3.org/2001/XMLSchema">
      <xs:element name="r">
        <xs:complexType><xs:sequence>
          <xs:any processContents="lax" minOccurs="0" maxOccurs="unbounded"/>
        </xs:sequence></xs:complexType>
        <xs:unique name="u"><xs:selector xpath="./*"/><xs:field xpath="@k"/></xs:unique>
      </xs:element>
      <xs:element name="q">
        <xs:complexType><xs:sequence>
          <xs:element name="c" minOccurs="0" maxOccurs="unbounded">
            <xs:complexType><xs:anyAttribute processContents="lax"/></xs:complexType>
          </xs:element>
        </xs:sequence></xs:complexType>
        <xs:unique name="v"><xs:selector xpath="./*"/><xs:field xpath="@k"/></xs:unique>
      </xs:element>
      <xs:attribute name="k" type="xs:string"/>
    </xs:schema>"#;
    let set = load(xsd);
    let (plan, _) = build(&set);
    for doc in [
        r#"<r><x k="1"/><y k="1"/></r>"#,
        r#"<r><x k="1"/><y k="2"/></r>"#,
        r#"<q><c k="1"/><c k="1"/></q>"#,
        r#"<q><c k="1"/><c k="2"/></q>"#,
    ] {
        assert!(!verdicts(&set, &plan, doc).0, "{doc}");
    }
}

/// A narrow `xs:unique` on an element of type `xs:anyType` (declared, or a
/// declaration without a type): its children are a `lax` wildcard's, so the
/// element is uncovered (a regression: the plan once answered `Valid` for
/// duplicate keys there, the dynamic validator `cvc-identity-constraint.4.2.2`).
#[test]
fn a_unique_on_any_type_content_is_uncovered() {
    let xsd = r#"<xs:schema xmlns:xs="http://www.w3.org/2001/XMLSchema">
      <xs:element name="r">
        <xs:unique name="u"><xs:selector xpath="./*"/><xs:field xpath="@k"/></xs:unique>
      </xs:element>
      <xs:element name="t" type="xs:anyType">
        <xs:unique name="v"><xs:selector xpath="./*"/><xs:field xpath="@k"/></xs:unique>
      </xs:element>
      <xs:element name="s" type="xs:anyType"/>
    </xs:schema>"#;
    for v11 in [false, true] {
        let set = if v11 { load11(xsd) } else { load(xsd) };
        let (plan, _) = build(&set);
        for doc in [
            r#"<r><x k="1"/><x k="1"/></r>"#,
            r#"<r><x k="1"/><y k="1"/></r>"#,
            r#"<r><r k="1"/><r k="1"/></r>"#,
            r#"<t><x k="1"/><x k="1"/></t>"#,
            r#"<r><x k="1"/><y k="2"/></r>"#,
        ] {
            assert!(!verdicts(&set, &plan, doc).0, "v11 {v11}: {doc}");
        }
        // anyType without a constraint stays covered.
        assert!(verdicts(&set, &plan, r#"<s><x k="1"/><x k="1"/></s>"#).0);
    }
}

/// XSD 1.1: an element a wildcard takes, with no global declaration of its
/// name, whose name the type declares locally is governed by that
/// ·locally declared type· (Structures §3.3.4.6, governing type definition,
/// clauses 6 and 7) and strictly assessed, by the dynamic validator and by
/// the tables alike; an `xsi:type` on it answers `Unknown`. XSD 1.0 has no
/// such rule: there the lax wildcard's element is laxly assessed and the
/// strict wildcard's is undeclared. (Before the validator assessed such an
/// element against its locally declared type, the tables left it `Unknown`.)
#[test]
fn a_wildcard_element_with_a_locally_declared_type() {
    for pc in ["lax", "strict"] {
        let xsd = format!(
            r###"<xs:schema xmlns:xs="http://www.w3.org/2001/XMLSchema">
          <xs:complexType name="P"><xs:sequence>
            <xs:element name="x" type="xs:int"/><xs:element name="y" type="xs:string" minOccurs="0"/>
          </xs:sequence></xs:complexType>
          <xs:element name="r"><xs:complexType><xs:sequence>
            <xs:element name="a" type="xs:int"/>
            <xs:any namespace="##any" processContents="{pc}" minOccurs="0" maxOccurs="unbounded"/>
          </xs:sequence></xs:complexType></xs:element>
          <xs:element name="q"><xs:complexType><xs:sequence>
            <xs:element name="p" type="P"/>
            <xs:any namespace="##any" processContents="{pc}" minOccurs="0" maxOccurs="unbounded"/>
          </xs:sequence></xs:complexType></xs:element>
        </xs:schema>"###
        );
        // (document, valid in XSD 1.1, the 1.1 tables answer `Valid`).
        let cases: &[(&str, bool, bool)] = &[
            (r#"<r><a>1</a><a>x</a></r>"#, false, false),
            (r#"<r><a>1</a><a>2</a><a>3</a></r>"#, true, true),
            (
                r#"<q><p><x>1</x></p><p><x>2</x><y>s</y></p></q>"#,
                true,
                true,
            ),
            (r#"<q><p><x>1</x></p><p><y>s</y></p></q>"#, false, false),
            (
                r#"<r xmlns:xsi="http://www.w3.org/2001/XMLSchema-instance" xmlns:xs="http://www.w3.org/2001/XMLSchema"><a>1</a><a xsi:type="xs:short">2</a></r>"#,
                true,
                false,
            ),
        ];
        if cfg!(feature = "xsd11") {
            let set = load11(&xsd);
            let (plan, _) = build(&set);
            let validator = SchemaValidator::new(&set, ValidationFlags::default());
            for &(doc, dynamic, valid) in cases {
                assert_eq!(
                    (
                        dynamic_valid(&validator, doc.as_bytes()),
                        verdicts(&set, &plan, doc).0
                    ),
                    (dynamic, valid),
                    "{pc}: {doc}: {}",
                    why(&plan, doc)
                );
            }
            // A name the type does not declare is still the wildcard's.
            assert_eq!(
                verdicts(&set, &plan, r#"<r><a>1</a><b>x</b></r>"#).0,
                pc == "lax"
            );
        }
        let set = load(&xsd);
        let (plan, _) = build(&set);
        for doc in [r#"<r><a>1</a><a>x</a></r>"#, r#"<r><a>1</a><a>2</a></r>"#] {
            assert_eq!(verdicts(&set, &plan, doc).0, pc == "lax", "1.0 {pc}: {doc}");
        }
    }
}

/// A declaration without a type is xs:anyType's (Structures §3.3.2, the
/// mapping of {type definition}, clause 4), a local one in a named model
/// group as one directly in a complex type, and the plan covers both. (Before
/// the dynamic validator gave the group's declaration `xs:anyType`, it left
/// it without a type and refused element children in it; the plan left that
/// declaration `Unknown`.)
#[test]
fn a_declaration_without_a_type_is_any_type() {
    let xsd = r#"<xs:schema xmlns:xs="http://www.w3.org/2001/XMLSchema">
      <xs:group name="g"><xs:sequence><xs:element name="r1"/></xs:sequence></xs:group>
      <xs:element name="doc"><xs:complexType><xs:sequence>
        <xs:group ref="g"/><xs:element name="r2"/>
      </xs:sequence></xs:complexType></xs:element>
      <xs:element name="top"/>
    </xs:schema>"#;
    for v11 in [false, true] {
        let set = if v11 { load11(xsd) } else { load(xsd) };
        let (plan, _) = build(&set);
        for doc in [
            "<top><y a='1'>t<z/></y></top>",
            "<top/>",
            "<doc><r1>t</r1><r2>u</r2></doc>",
            "<doc><r1/><r2><y/></r2></doc>",
            "<doc><r1><x/></r1><r2/></doc>",
            "<doc><r1 b='2'>t<x a='1'><y/></x>u</r1><r2/></doc>",
        ] {
            assert_eq!(
                verdicts(&set, &plan, doc),
                (true, true),
                "v11 {v11}: {doc}: {}",
                why(&plan, doc)
            );
        }
        assert_eq!(verdicts(&set, &plan, "<doc><r2/></doc>"), (false, false));
    }
}

// ---------------------------------------------------------------------------
// xsi:type, abstract types, xsi:nil.
// ---------------------------------------------------------------------------

const XSI_TYPES: &str = r#"<xs:schema xmlns:xs="http://www.w3.org/2001/XMLSchema"
    xmlns:t="urn:t" targetNamespace="urn:t" elementFormDefault="qualified">
  <xs:complexType name="Base" abstract="true">
    <xs:sequence><xs:element name="a" type="xs:int"/></xs:sequence>
  </xs:complexType>
  <xs:complexType name="Ext">
    <xs:complexContent><xs:extension base="t:Base">
      <xs:sequence><xs:element name="b" type="xs:string"/></xs:sequence>
      <xs:attribute name="k" type="xs:int" use="required"/>
    </xs:extension></xs:complexContent>
  </xs:complexType>
  <xs:complexType name="Res">
    <xs:complexContent><xs:restriction base="t:Base">
      <xs:sequence><xs:element name="a" type="xs:int"/></xs:sequence>
    </xs:restriction></xs:complexContent>
  </xs:complexType>
  <xs:complexType name="Other">
    <xs:sequence><xs:element name="a" type="xs:int"/></xs:sequence>
  </xs:complexType>
  <xs:simpleType name="Small">
    <xs:restriction base="xs:int"><xs:maxInclusive value="9"/></xs:restriction>
  </xs:simpleType>
  <xs:simpleType name="U"><xs:union memberTypes="xs:int xs:date"/></xs:simpleType>
  <xs:element name="r"><xs:complexType><xs:sequence>
    <xs:element name="p" type="t:Base" minOccurs="0" maxOccurs="unbounded"/>
    <xs:element name="q" type="t:Base" block="extension" minOccurs="0"/>
    <xs:element name="n" type="xs:int" nillable="true" minOccurs="0" maxOccurs="unbounded"/>
    <xs:element name="f" type="xs:int" nillable="true" fixed="5" minOccurs="0"/>
    <xs:element name="s" type="xs:int" minOccurs="0" maxOccurs="unbounded"/>
    <xs:element name="u" type="t:U" minOccurs="0"/>
    <xs:element name="w" minOccurs="0"/>
    <xs:element name="c" nillable="true" minOccurs="0">
      <xs:complexType><xs:sequence><xs:element name="a" type="xs:int"/></xs:sequence>
        <xs:attribute name="k" type="xs:int" use="required"/></xs:complexType>
    </xs:element>
  </xs:sequence></xs:complexType></xs:element>
</xs:schema>"#;

/// (dynamic, shipped) of `<r>` with `body`, the namespaces bound.
fn xsi_verdict(set: &SchemaSet, plan: &PlanData, body: &str) -> (bool, bool) {
    let doc = format!(
        r#"<t:r xmlns:t="urn:t" xmlns:xs="http://www.w3.org/2001/XMLSchema" xmlns:xsi="http://www.w3.org/2001/XMLSchema-instance">{body}</t:r>"#
    );
    let validator = SchemaValidator::new(set, ValidationFlags::default());
    let dynamic = dynamic_valid(&validator, doc.as_bytes());
    let (shipped, _) = verdicts(set, plan, &doc);
    (dynamic, shipped)
}

/// `xsi:type` (Structures §3.3.4.3 clause 4, §3.4.4 cvc-type.2): a type
/// derived from the declared one, not by a method the declaration or the
/// declared type blocks, governs the element; an abstract type governs
/// none. Each case: (body, the dynamic verdict, whether the tables answer
/// `Valid`).
#[test]
fn xsi_type_takes_the_types_the_runtime_takes() {
    let cases: &[(&str, bool, bool)] = &[
        (
            r#"<t:p xsi:type="t:Ext" k="1"><t:a>1</t:a><t:b>x</t:b></t:p>"#,
            true,
            true,
        ),
        (r#"<t:p><t:a>1</t:a></t:p>"#, false, false),
        (r#"<t:p xsi:type="t:Base"><t:a>1</t:a></t:p>"#, false, false),
        (
            r#"<t:p xsi:type="t:Other"><t:a>1</t:a></t:p>"#,
            false,
            false,
        ),
        (
            r#"<t:p xsi:type="t:Ext"><t:a>1</t:a><t:b>x</t:b></t:p>"#,
            false,
            false,
        ),
        (
            r#"<t:p xsi:type="t:Ext" k="1"><t:a>1</t:a></t:p>"#,
            false,
            false,
        ),
        (
            r#"<t:q xsi:type="t:Ext" k="1"><t:a>1</t:a><t:b>x</t:b></t:q>"#,
            false,
            false,
        ),
        (r#"<t:q xsi:type="t:Res"><t:a>1</t:a></t:q>"#, true, true),
        (
            r#"<t:p xsi:type="  t:Res&#9;"><t:a>1</t:a></t:p>"#,
            true,
            true,
        ),
        (r#"<t:p xsi:type="Res"><t:a>1</t:a></t:p>"#, false, false),
        (
            r#"<t:p xsi:type="t:Res" xmlns="urn:t"><t:a>1</t:a></t:p>"#,
            true,
            true,
        ),
        (
            r#"<p xsi:type="Res" xmlns="urn:t"><a>1</a></p>"#,
            true,
            true,
        ),
        (r#"<t:p xsi:type="t:Nope"><t:a>1</t:a></t:p>"#, false, false),
        (
            r#"<t:p xsi:type="z:Res" xmlns:z="urn:z"><t:a>1</t:a></t:p>"#,
            false,
            false,
        ),
        (
            r#"<t:p xsi:type="t:Res t:Res"><t:a>1</t:a></t:p>"#,
            false,
            false,
        ),
        (r#"<t:p xsi:type=":Res"><t:a>1</t:a></t:p>"#, false, false),
        (r#"<t:s xsi:type="t:Small">5</t:s>"#, true, true),
        (r#"<t:s xsi:type="t:Small">12</t:s>"#, false, false),
        (r#"<t:s xsi:type="xs:short">5</t:s>"#, true, true),
        (r#"<t:s xsi:type="xs:string">x</t:s>"#, false, false),
        (r#"<t:s xsi:type="xs:integer">5</t:s>"#, false, false),
        (r#"<t:s xsi:type="xs:anyType">5</t:s>"#, false, false),
        (r#"<t:u xsi:type="xs:int">5</t:u>"#, true, true),
        (r#"<t:u xsi:type="xs:int">2020-01-01</t:u>"#, false, false),
        (
            r#"<t:w xsi:type="t:Ext" k="1"><t:a>1</t:a><t:b>x</t:b></t:w>"#,
            true,
            true,
        ),
        (r#"<t:w xsi:type="xs:int">5</t:w>"#, true, true),
        (r#"<t:w xsi:type="xs:int">x</t:w>"#, false, false),
        (r#"<t:w xsi:type="t:Base"><t:a>1</t:a></t:w>"#, false, false),
        (r#"<t:w><t:x xsi:type="xs:int">5</t:x></t:w>"#, true, false),
        (
            r#"<t:p xsi:type="t:Res" xmlns:i="http://www.w3.org/2001/XMLSchema-instance" i:type="t:Res"><t:a>1</t:a></t:p>"#,
            false,
            false,
        ),
    ];
    for v11 in [false, true] {
        let set = if v11 {
            load11(XSI_TYPES)
        } else {
            load(XSI_TYPES)
        };
        let (plan, _) = build(&set);
        for &(body, dynamic, valid) in cases {
            assert_eq!(
                xsi_verdict(&set, &plan, body),
                (dynamic, valid),
                "v11 {v11}: {body}: {}",
                why(&plan, body)
            );
        }
    }
}

/// `xsi:nil` (Structures §3.3.4.3 clause 3): only on a nillable
/// declaration (its mere presence elsewhere is cvc-elt.3.1); a ·nilled·
/// element has no character or element children (cvc-elt.3.2.1, white
/// space included) and no fixed value (cvc-elt.3.2.2); its attributes are
/// still validated. The value is an xs:boolean.
#[test]
fn xsi_nil_nils_what_the_runtime_nils() {
    let cases: &[(&str, bool, bool)] = &[
        (r#"<t:n xsi:nil="true"/>"#, true, true),
        (r#"<t:n xsi:nil="true"></t:n>"#, true, true),
        (r#"<t:n xsi:nil="1"/>"#, true, true),
        (r#"<t:n xsi:nil=" true "/>"#, true, true),
        (r#"<t:n xsi:nil="true"><!-- c --><?p x?></t:n>"#, true, true),
        (r#"<t:n xsi:nil="true"> </t:n>"#, false, false),
        (r#"<t:n xsi:nil="true">5</t:n>"#, false, false),
        (r#"<t:n xsi:nil="true"><t:a/></t:n>"#, false, false),
        (r#"<t:n xsi:nil="false">5</t:n>"#, true, true),
        (r#"<t:n xsi:nil="0">5</t:n>"#, true, true),
        (r#"<t:n xsi:nil="false"/>"#, false, false),
        (r#"<t:n xsi:nil="TRUE"/>"#, false, false),
        (r#"<t:n xsi:nil="yes"/>"#, false, false),
        (r#"<t:s xsi:nil="false">5</t:s>"#, false, false),
        (r#"<t:s xsi:nil="true"/>"#, false, false),
        (r#"<t:f xsi:nil="true"/>"#, false, false),
        (r#"<t:f xsi:nil="false">5</t:f>"#, true, true),
        (r#"<t:n xsi:nil="true" xsi:type="t:Small"/>"#, true, true),
        (
            r#"<t:n xsi:nil="false" xsi:type="t:Small">12</t:n>"#,
            false,
            false,
        ),
        (r#"<t:c xsi:nil="true" k="1"/>"#, true, true),
        (r#"<t:c xsi:nil="true"/>"#, false, false),
        (r#"<t:c xsi:nil="true" k="x"/>"#, false, false),
        (
            r#"<t:c xsi:nil="true" k="1"><t:a>1</t:a></t:c>"#,
            false,
            false,
        ),
        (
            r#"<t:c xsi:nil="false" k="1"><t:a>1</t:a></t:c>"#,
            true,
            true,
        ),
        (r#"<t:w xsi:nil="true"/>"#, false, false),
        (r#"<t:w><t:x xsi:nil="true"/></t:w>"#, true, false),
        (
            r#"<t:n xsi:nil="true"/><t:n xsi:nil="true"/><t:n>3</t:n>"#,
            true,
            true,
        ),
    ];
    for v11 in [false, true] {
        let set = if v11 {
            load11(XSI_TYPES)
        } else {
            load(XSI_TYPES)
        };
        let (plan, _) = build(&set);
        for &(body, dynamic, valid) in cases {
            assert_eq!(
                xsi_verdict(&set, &plan, body),
                (dynamic, valid),
                "v11 {v11}: {body}: {}",
                why(&plan, body)
            );
        }
    }
}

/// XSD 1.1: an `xsi:type` on an element a wildcard takes whose name the
/// type also declares locally must give a type validly substitutable for
/// the local declaration's (§3.4.4.2 clause 5): the plan leaves it
/// `Unknown` there; without `xsi:type` the element is covered, and in XSD
/// 1.0 the `xsi:type` too.
#[test]
fn xsi_type_beside_a_local_declaration_is_unknown_in_1_1() {
    let xsd = r#"<xs:schema xmlns:xs="http://www.w3.org/2001/XMLSchema">
      <xs:complexType name="T"><xs:sequence>
        <xs:element name="x" type="xs:int" minOccurs="0"/>
      </xs:sequence></xs:complexType>
      <xs:complexType name="D"><xs:complexContent><xs:extension base="T"><xs:sequence>
        <xs:element name="y" type="xs:int" minOccurs="0"/>
      </xs:sequence></xs:extension></xs:complexContent></xs:complexType>
      <xs:element name="a" type="T"/>
      <xs:element name="r"><xs:complexType><xs:sequence>
        <xs:element name="a" type="T"/>
        <xs:any processContents="lax" minOccurs="0" maxOccurs="unbounded"/>
      </xs:sequence></xs:complexType></xs:element>
    </xs:schema>"#;
    let xsi = r#"xmlns:xsi="http://www.w3.org/2001/XMLSchema-instance""#;
    let plain = format!("<r {xsi}><a/><a><x>1</x></a></r>");
    let typed = format!(r#"<r {xsi}><a/><a xsi:type="D"><y>1</y></a></r>"#);
    let set = load(xsd);
    let (plan, _) = build(&set);
    assert!(verdicts(&set, &plan, &plain).0);
    assert!(verdicts(&set, &plan, &typed).0, "{}", why(&plan, &typed));
    if cfg!(feature = "xsd11") {
        let set = load11(xsd);
        let (plan, _) = build(&set);
        assert!(verdicts(&set, &plan, &plain).0);
        assert!(!verdicts(&set, &plan, &typed).0);
        assert!(why(&plan, &typed).contains("Xsi"), "{}", why(&plan, &typed));
    }
}

/// An `xsi:type` value read as the runtime reads it (`parse_qname_with_snapshot`):
/// trimmed of XML white space, a local part that is an NCName. A type name
/// the schema loader stores otherwise is never taken, and a value with other
/// Unicode white space at either end (U+1680 is a name character) answers
/// `Unknown`. Each case: (body, the dynamic verdict, whether the tables
/// answer `Valid`).
#[test]
fn an_xsi_type_value_is_read_as_the_runtime_reads_a_qname() {
    let xsd = "<xs:schema xmlns:xs=\"http://www.w3.org/2001/XMLSchema\"
    xmlns:t=\"urn:t\" targetNamespace=\"urn:t\" elementFormDefault=\"qualified\">
  <xs:simpleType name=\" Small\"><xs:restriction base=\"xs:int\"/></xs:simpleType>
  <xs:simpleType name=\"Small\u{1680}\"><xs:restriction base=\"xs:int\"/></xs:simpleType>
  <xs:simpleType name=\"Ok\"><xs:restriction base=\"xs:int\"/></xs:simpleType>
  <xs:complexType name=\"&#9;Tab\"><xs:simpleContent><xs:extension base=\"xs:int\"/></xs:simpleContent></xs:complexType>
  <xs:element name=\"r\"><xs:complexType><xs:sequence>
    <xs:element name=\"s\" type=\"xs:int\" maxOccurs=\"unbounded\"/>
  </xs:sequence></xs:complexType></xs:element>
</xs:schema>";
    let cases: &[(&str, bool, bool)] = &[
        ("<t:s xsi:type=\"t:Ok\">5</t:s>", true, true),
        ("<t:s xsi:type=\"t: Small\">5</t:s>", false, false),
        ("<t:s xsi:type=\"t:&#9;Tab\">5</t:s>", false, false),
        // The type whose name ends in U+1680.
        ("<t:s xsi:type=\"t:Small\u{1680}\">5</t:s>", true, false),
        // No type is named "Ok\u{1680}".
        ("<t:s xsi:type=\"t:Ok\u{1680}\">5</t:s>", false, false),
        // The prefix "\u{1680}t", bound here to the target namespace (the
        // prefix "t" is bound to another).
        (
            "<e:s xmlns:e=\"urn:t\" xmlns:t=\"urn:o\" xmlns:\u{1680}t=\"urn:t\" xsi:type=\"\u{1680}t:Ok\">5</e:s>",
            true,
            false,
        ),
    ];
    for v11 in [false, true] {
        let set = if v11 { load11(xsd) } else { load(xsd) };
        let (plan, _) = build(&set);
        for &(body, dynamic, valid) in cases {
            assert_eq!(
                xsi_verdict(&set, &plan, body),
                (dynamic, valid),
                "v11 {v11}: {body}: {}",
                why(&plan, body)
            );
        }
    }
}

const MIXED: &str = r###"<xs:schema xmlns:xs="http://www.w3.org/2001/XMLSchema"
    xmlns:m="urn:m" targetNamespace="urn:m" elementFormDefault="qualified">
  <xs:complexType name="P" mixed="true">
    <xs:sequence>
      <xs:element name="a" type="xs:int"/>
      <xs:element name="b" type="xs:string" minOccurs="0"/>
    </xs:sequence>
    <xs:attribute name="k" type="xs:int"/>
  </xs:complexType>
  <xs:complexType name="X" mixed="true">
    <xs:complexContent><xs:extension base="m:P">
      <xs:sequence><xs:element name="c" type="xs:int"/></xs:sequence>
    </xs:extension></xs:complexContent>
  </xs:complexType>
  <xs:complexType name="T" mixed="true"/>
  <xs:complexType name="W" mixed="true">
    <xs:sequence>
      <xs:any namespace="##other" processContents="lax" minOccurs="0" maxOccurs="unbounded"/>
    </xs:sequence>
  </xs:complexType>
  <xs:complexType name="O" mixed="true">
    <xs:sequence><xs:element name="a" type="xs:int" minOccurs="0"/></xs:sequence>
  </xs:complexType>
  <xs:complexType name="R">
    <xs:complexContent><xs:restriction base="m:O">
      <xs:sequence><xs:element name="a" type="xs:int" minOccurs="0"/></xs:sequence>
    </xs:restriction></xs:complexContent>
  </xs:complexType>
  <xs:element name="r"><xs:complexType><xs:sequence>
    <xs:element name="p" type="m:P" minOccurs="0" maxOccurs="unbounded"/>
    <xs:element name="t" type="m:T" minOccurs="0" maxOccurs="unbounded"/>
    <xs:element name="w" type="m:W" minOccurs="0"/>
    <xs:element name="f" type="m:O" fixed="hi" minOccurs="0"/>
    <xs:element name="d" type="m:O" default="x" minOccurs="0"/>
    <xs:element name="o" type="m:O" minOccurs="0" maxOccurs="unbounded"/>
    <xs:element name="n" type="m:O" nillable="true" minOccurs="0" maxOccurs="unbounded"/>
    <xs:element name="q" minOccurs="0" maxOccurs="unbounded">
      <xs:complexType mixed="true"><xs:sequence>
        <xs:element name="i" minOccurs="0" maxOccurs="unbounded">
          <xs:complexType><xs:attribute name="id" type="xs:string"/></xs:complexType>
        </xs:element>
      </xs:sequence></xs:complexType>
      <xs:unique name="u"><xs:selector xpath="./*"/><xs:field xpath="@id"/></xs:unique>
    </xs:element>
  </xs:sequence></xs:complexType></xs:element>
</xs:schema>"###;

/// Mixed content (Structures §3.4.4.2 clause 1.4): the element children as
/// the content model has them, any character content between them. Each
/// case: (body, the dynamic verdict, whether the tables answer `Valid`).
#[test]
fn mixed_content_takes_what_the_runtime_takes() {
    let cases: &[(&str, bool, bool)] = &[
        (
            r#"<m:p>hello<m:a>1</m:a>world<m:b>x</m:b>!</m:p>"#,
            true,
            true,
        ),
        (r#"<m:p><m:a>1</m:a>   tail</m:p>"#, true, true),
        (r#"<m:p>hello</m:p>"#, false, false),
        (r#"<m:p>x<m:a>y</m:a></m:p>"#, false, false),
        (r#"<m:p>x<m:b>y</m:b><m:a>1</m:a></m:p>"#, false, false),
        (
            r#"<m:p>&amp;&#65;&#x42;<m:a>1</m:a><![CDATA[<x>&]]></m:p>"#,
            true,
            true,
        ),
        (r#"<m:p>&nope;<m:a>1</m:a></m:p>"#, false, false),
        (r#"<m:p><!-- c --><?pi x?><m:a>1</m:a></m:p>"#, true, true),
        (r#"<m:p k="1">t<m:a>1</m:a></m:p>"#, true, true),
        (r#"<m:p k="x">t<m:a>1</m:a></m:p>"#, false, false),
        (
            r#"<m:t>any text &lt; at all</m:t><m:t/><m:t></m:t>"#,
            true,
            true,
        ),
        (r#"<m:t><m:a>1</m:a></m:t>"#, false, false),
        (
            r#"<m:w>t<o:x xmlns:o="urn:o">1<o:y/></o:x>u</m:w>"#,
            true,
            true,
        ),
        (r#"<m:w><m:a>1</m:a></m:w>"#, false, false),
        (r#"<m:f>hi</m:f>"#, true, false),
        (r#"<m:f>ho</m:f>"#, false, false),
        (r#"<m:f/>"#, true, false),
        (r#"<m:d/>"#, true, false),
        (
            r#"<m:p xsi:type="m:X">t<m:a>1</m:a>u<m:c>2</m:c>v</m:p>"#,
            true,
            true,
        ),
        (r#"<m:p xsi:type="m:X">t<m:a>1</m:a></m:p>"#, false, false),
        (r#"<m:o>text<m:a>1</m:a></m:o>"#, true, true),
        (r#"<m:o xsi:type="m:R"><m:a>1</m:a></m:o>"#, true, true),
        (r#"<m:o xsi:type="m:R">text</m:o>"#, false, false),
        (
            r#"<m:o xsi:type="m:R"><m:a>1</m:a>text</m:o>"#,
            false,
            false,
        ),
        (r#"<m:n xsi:nil="true"/>"#, true, true),
        (r#"<m:n xsi:nil="true">t</m:n>"#, false, false),
        (r#"<m:n xsi:nil="false">t</m:n>"#, true, true),
        (r#"<m:q>t<m:i id="1"/>u<m:i id="2"/>v</m:q>"#, true, true),
        (r#"<m:q>t<m:i id="1"/>u<m:i id="1"/></m:q>"#, false, false),
    ];
    for v11 in [false, true] {
        let set = if v11 { load11(MIXED) } else { load(MIXED) };
        let (plan, _) = build(&set);
        for &(body, dynamic, valid) in cases {
            let doc = format!(
                r#"<m:r xmlns:m="urn:m" xmlns:xsi="http://www.w3.org/2001/XMLSchema-instance">{body}</m:r>"#
            );
            let validator = SchemaValidator::new(&set, ValidationFlags::default());
            let (shipped, _) = verdicts(&set, &plan, &doc);
            assert_eq!(
                (dynamic_valid(&validator, doc.as_bytes()), shipped),
                (dynamic, valid),
                "v11 {v11}: {body}: {}",
                why(&plan, &doc)
            );
        }
    }
}

const LISTS: &str = r###"<xs:schema xmlns:xs="http://www.w3.org/2001/XMLSchema"
    xmlns:l="urn:l" targetNamespace="urn:l" elementFormDefault="qualified">
  <xs:simpleType name="Ints"><xs:list itemType="xs:int"/></xs:simpleType>
  <xs:simpleType name="Ints2to3">
    <xs:restriction base="l:Ints"><xs:minLength value="2"/><xs:maxLength value="3"/></xs:restriction>
  </xs:simpleType>
  <xs:simpleType name="IntsLen2">
    <xs:restriction base="l:Ints"><xs:length value="2"/></xs:restriction>
  </xs:simpleType>
  <xs:simpleType name="Small">
    <xs:restriction base="xs:int"><xs:maxInclusive value="9"/></xs:restriction>
  </xs:simpleType>
  <xs:simpleType name="Smalls"><xs:list itemType="l:Small"/></xs:simpleType>
  <xs:simpleType name="Dates"><xs:list itemType="xs:date"/></xs:simpleType>
  <xs:simpleType name="Words"><xs:list itemType="xs:string"/></xs:simpleType>
  <xs:simpleType name="PatList">
    <xs:restriction base="l:Ints"><xs:pattern value="[0-9]+( [0-9]+)*"/></xs:restriction>
  </xs:simpleType>
  <xs:simpleType name="EnumList">
    <xs:restriction base="l:Ints"><xs:enumeration value="1 2"/><xs:enumeration value="3"/></xs:restriction>
  </xs:simpleType>
  <xs:simpleType name="Anon">
    <xs:list><xs:simpleType><xs:restriction base="xs:token">
      <xs:enumeration value="a"/><xs:enumeration value="b"/>
    </xs:restriction></xs:simpleType></xs:list>
  </xs:simpleType>
  <xs:simpleType name="Unions">
    <xs:list><xs:simpleType><xs:union memberTypes="xs:int xs:date"/></xs:simpleType></xs:list>
  </xs:simpleType>
  <xs:simpleType name="IdList"><xs:list itemType="xs:ID"/></xs:simpleType>
  <xs:complexType name="SC">
    <xs:simpleContent><xs:extension base="l:Ints">
      <xs:attribute name="a" type="l:Smalls"/>
    </xs:extension></xs:simpleContent>
  </xs:complexType>
  <xs:complexType name="SCR">
    <xs:simpleContent><xs:restriction base="l:SC"><xs:maxLength value="1"/></xs:restriction></xs:simpleContent>
  </xs:complexType>
  <xs:element name="r"><xs:complexType><xs:choice minOccurs="0" maxOccurs="unbounded">
    <xs:element name="i" type="l:Ints"/>
    <xs:element name="i23" type="l:Ints2to3"/>
    <xs:element name="i2" type="l:IntsLen2"/>
    <xs:element name="s" type="l:Smalls"/>
    <xs:element name="d" type="l:Dates"/>
    <xs:element name="w" type="l:Words"/>
    <xs:element name="p" type="l:PatList"/>
    <xs:element name="e" type="l:EnumList"/>
    <xs:element name="a" type="l:Anon"/>
    <xs:element name="u" type="l:Unions"/>
    <xs:element name="id" type="l:IdList"/>
    <xs:element name="n" type="xs:NMTOKENS"/>
    <xs:element name="ir" type="xs:IDREFS"/>
    <xs:element name="sc" type="l:SC"/>
    <xs:element name="scr" type="l:SCR"/>
    <xs:element name="f" type="l:Ints" fixed="1 2"/>
    <xs:element name="df" type="l:Ints" default="3 4"/>
    <xs:element name="at"><xs:complexType>
      <xs:attribute name="v" type="l:Ints2to3"/>
    </xs:complexType></xs:element>
  </xs:choice></xs:complexType></xs:element>
</xs:schema>"###;

/// List values: (body, the dynamic validator accepts, the plan answers
/// `Valid`), under XSD 1.0 and 1.1.
#[test]
fn list_values_take_what_the_runtime_takes() {
    let cases: &[(&str, bool, bool)] = &[
        ("<l:i>1 2 3</l:i>", true, true),
        ("<l:i>  1\t2\n3  </l:i>", true, true),
        ("<l:i></l:i><l:i/><l:i>   </l:i>", true, true),
        ("<l:i>1&#32;2&#x9;3</l:i>", true, true),
        ("<l:i>1 x</l:i>", false, false),
        ("<l:i>1 99999999999</l:i>", false, false),
        ("<l:i>1<!-- c -->2</l:i>", true, false),
        ("<l:i23>1</l:i23>", false, false),
        ("<l:i23>1 2</l:i23>", true, true),
        ("<l:i23>1 2 3 4</l:i23>", false, false),
        ("<l:i2>1 2</l:i2>", true, true),
        ("<l:i2>1</l:i2>", false, false),
        ("<l:s>1 9</l:s>", true, true),
        ("<l:s>1 10</l:s>", false, false),
        ("<l:d>2024-01-31 2024-02-29</l:d>", true, true),
        ("<l:d>2023-02-29</l:d>", false, false),
        ("<l:w>a &amp; b</l:w>", true, true),
        ("<l:p>1 2</l:p>", true, true),
        ("<l:p> 1   2 </l:p>", true, true),
        ("<l:p>-1 2</l:p>", false, false),
        ("<l:e>1 2</l:e>", true, true),
        ("<l:e> 1  2 </l:e>", true, true),
        ("<l:e>3</l:e>", true, true),
        ("<l:e>01 2</l:e>", true, false),
        ("<l:e>2 1</l:e>", false, false),
        ("<l:a>a b a</l:a>", true, true),
        ("<l:a>a c</l:a>", false, false),
        ("<l:u>1 2024-01-01</l:u>", true, true),
        ("<l:u>1 x</l:u>", false, false),
        ("<l:id>x1 x2</l:id>", true, false),
        ("<l:n>a b:c d.e</l:n>", true, true),
        ("<l:n>a ,</l:n>", false, false),
        ("<l:n></l:n>", false, false),
        ("<l:ir>a</l:ir>", false, false),
        (r#"<l:sc a="1 2">3 4</l:sc>"#, true, true),
        (r#"<l:sc a="1 22">3</l:sc>"#, false, false),
        ("<l:scr>1</l:scr>", true, false),
        ("<l:scr>1 2</l:scr>", false, false),
        ("<l:f>1 2</l:f><l:f/>", true, true),
        ("<l:f> 1 2</l:f>", true, false),
        ("<l:f>1 3</l:f>", false, false),
        ("<l:df/><l:df>5</l:df>", true, true),
        (r#"<l:at v="1 2"/>"#, true, true),
        (r#"<l:at v=" 1&#9;2 "/>"#, true, true),
        (r#"<l:at v="1"/>"#, false, false),
    ];
    for v11 in [false, true] {
        let set = if v11 { load11(LISTS) } else { load(LISTS) };
        let (plan, report) = build(&set);
        // The report says what keeps each list out: its item type, or the
        // restriction over list content.
        for why in [
            "(list of ID)",
            "(list of IDREF)",
            "(a restriction of list content)",
        ] {
            assert!(
                report.uncovered.iter().any(|u| u.ends_with(why)),
                "v11 {v11}: {why}: {:?}",
                report.uncovered
            );
        }
        for &(body, dynamic, valid) in cases {
            let doc = format!(r#"<l:r xmlns:l="urn:l">{body}</l:r>"#);
            let validator = SchemaValidator::new(&set, ValidationFlags::default());
            let (shipped, _) = verdicts(&set, &plan, &doc);
            assert_eq!(
                (dynamic_valid(&validator, doc.as_bytes()), shipped),
                (dynamic, valid),
                "v11 {v11}: {body}: {}",
                why(&plan, &doc)
            );
        }
    }
}

const UNIONS: &str = r###"<xs:schema xmlns:xs="http://www.w3.org/2001/XMLSchema"
    xmlns:u="urn:u" targetNamespace="urn:u" elementFormDefault="qualified">
  <xs:simpleType name="IntOrDate"><xs:union memberTypes="xs:int xs:date"/></xs:simpleType>
  <xs:simpleType name="Lang">
    <xs:union memberTypes="xs:language">
      <xs:simpleType><xs:restriction base="xs:string"><xs:enumeration value=""/></xs:restriction></xs:simpleType>
    </xs:union>
  </xs:simpleType>
  <xs:simpleType name="Pat">
    <xs:restriction base="u:IntOrDate"><xs:pattern value="\d+"/></xs:restriction>
  </xs:simpleType>
  <xs:simpleType name="Enum">
    <xs:restriction base="u:IntOrDate"><xs:enumeration value="1"/></xs:restriction>
  </xs:simpleType>
  <xs:simpleType name="WithId"><xs:union memberTypes="xs:ID xs:int"/></xs:simpleType>
  <xs:simpleType name="WithQName"><xs:union memberTypes="xs:QName xs:int"/></xs:simpleType>
  <xs:simpleType name="WithIdref"><xs:union memberTypes="xs:IDREF xs:int"/></xs:simpleType>
  <xs:simpleType name="Nested"><xs:union memberTypes="u:IntOrDate xs:boolean"/></xs:simpleType>
  <xs:simpleType name="NestedPat"><xs:union memberTypes="u:Pat xs:boolean"/></xs:simpleType>
  <xs:simpleType name="Digit">
    <xs:restriction base="xs:string"><xs:pattern value="\d"/></xs:restriction>
  </xs:simpleType>
  <xs:simpleType name="StrFirst"><xs:union memberTypes="u:Digit xs:int"/></xs:simpleType>
  <xs:simpleType name="Small">
    <xs:restriction base="xs:int"><xs:maxInclusive value="9"/></xs:restriction>
  </xs:simpleType>
  <xs:simpleType name="Ints"><xs:list itemType="xs:int"/></xs:simpleType>
  <xs:simpleType name="ListMember"><xs:union memberTypes="u:Ints xs:boolean"/></xs:simpleType>
  <xs:simpleType name="ListOfUnion"><xs:list itemType="u:IntOrDate"/></xs:simpleType>
  <xs:simpleType name="AnyMember"><xs:union memberTypes="u:Small xs:string"/></xs:simpleType>
  <xs:complexType name="SC">
    <xs:simpleContent><xs:extension base="u:IntOrDate">
      <xs:attribute name="a" type="u:Lang"/>
    </xs:extension></xs:simpleContent>
  </xs:complexType>
  <xs:complexType name="SCR">
    <xs:simpleContent><xs:restriction base="u:SC"><xs:pattern value="\d+"/></xs:restriction></xs:simpleContent>
  </xs:complexType>
  <xs:element name="r"><xs:complexType><xs:choice minOccurs="0" maxOccurs="unbounded">
    <xs:element name="i" type="u:IntOrDate"/>
    <xs:element name="l" type="u:Lang"/>
    <xs:element name="p" type="u:Pat"/>
    <xs:element name="e" type="u:Enum"/>
    <xs:element name="id" type="u:WithId"/>
    <xs:element name="q" type="u:WithQName"/>
    <xs:element name="ir" type="u:WithIdref"/>
    <xs:element name="n" type="u:Nested"/>
    <xs:element name="np" type="u:NestedPat"/>
    <xs:element name="sf" type="u:StrFirst"/>
    <xs:element name="lm" type="u:ListMember"/>
    <xs:element name="lu" type="u:ListOfUnion"/>
    <xs:element name="am" type="u:AnyMember"/>
    <xs:element name="sc" type="u:SC"/>
    <xs:element name="scr" type="u:SCR"/>
    <xs:element name="f" type="u:IntOrDate" fixed="1"/>
    <xs:element name="df" type="u:IntOrDate" default="2024-01-01"/>
    <xs:element name="at"><xs:complexType>
      <xs:attribute name="v" type="u:Lang"/>
    </xs:complexType></xs:element>
  </xs:choice></xs:complexType></xs:element>
</xs:schema>"###;

/// Union values: (body, the dynamic validator accepts, the plan answers
/// `Valid`), under XSD 1.0 and 1.1.
#[test]
fn union_values_take_what_the_runtime_takes() {
    let cases: &[(&str, bool, bool)] = &[
        ("<u:i>1</u:i>", true, true),
        ("<u:i> 2024-01-31 </u:i>", true, true),
        ("<u:i>2023-02-29</u:i>", false, false),
        ("<u:i>x</u:i>", false, false),
        ("<u:i>99999999999</u:i>", false, false),
        ("<u:i></u:i>", false, false),
        ("<u:l>en-GB</u:l>", true, true),
        ("<u:l></u:l><u:l/>", true, true),
        ("<u:l> </u:l>", false, false),
        ("<u:l>en_GB</u:l>", false, false),
        ("<u:p>12</u:p>", true, true),
        ("<u:p> 12 </u:p>", true, true),
        ("<u:p>-1</u:p>", false, false),
        ("<u:p>2024-01-01</u:p>", false, false),
        ("<u:e>1</u:e>", true, false),
        ("<u:e>2</u:e>", false, false),
        ("<u:id>x1</u:id>", true, false),
        ("<u:q>1</u:q>", true, false),
        ("<u:ir>1</u:ir>", true, false),
        (
            "<u:n>true</u:n><u:n>2024-01-01</u:n><u:n>3</u:n>",
            true,
            true,
        ),
        ("<u:n>yes</u:n>", false, false),
        ("<u:np>true</u:np>", true, true),
        ("<u:np>12</u:np>", true, false),
        ("<u:sf>1</u:sf>", true, true),
        ("<u:sf> 1 </u:sf>", true, true),
        ("<u:sf>12</u:sf>", true, true),
        ("<u:sf>x</u:sf>", false, false),
        ("<u:lm>1 2 3</u:lm>", true, true),
        ("<u:lm>true</u:lm>", true, true),
        ("<u:lm>1 true</u:lm>", false, false),
        ("<u:lu>1 2024-01-01 3</u:lu>", true, true),
        ("<u:lu>1 x</u:lu>", false, false),
        ("<u:am>anything at all</u:am>", true, true),
        (r#"<u:sc a="fr">1</u:sc>"#, true, true),
        (r#"<u:sc a="f r">1</u:sc>"#, false, false),
        ("<u:scr>1</u:scr>", true, false),
        ("<u:f>1</u:f><u:f/>", true, true),
        ("<u:f>01</u:f>", true, false),
        ("<u:f>2</u:f>", false, false),
        ("<u:df/><u:df>4</u:df>", true, true),
        (r#"<u:at v=""/><u:at v="de"/>"#, true, true),
        (r#"<u:at v="d e"/>"#, false, false),
    ];
    for v11 in [false, true] {
        let set = if v11 { load11(UNIONS) } else { load(UNIONS) };
        let (plan, report) = build(&set);
        for why in [
            "(union of ID)",
            "(union of QName)",
            "(union of IDREF)",
            "(union with an enumeration)",
            "(a restriction of union content)",
        ] {
            assert!(
                report.uncovered.iter().any(|u| u.ends_with(why)),
                "v11 {v11}: {why}: {:?}",
                report.uncovered
            );
        }
        for &(body, dynamic, valid) in cases {
            let doc = format!(r#"<u:r xmlns:u="urn:u">{body}</u:r>"#);
            let validator = SchemaValidator::new(&set, ValidationFlags::default());
            let (shipped, _) = verdicts(&set, &plan, &doc);
            assert_eq!(
                (dynamic_valid(&validator, doc.as_bytes()), shipped),
                (dynamic, valid),
                "v11 {v11}: {body}: {}",
                why(&plan, &doc)
            );
        }
    }
}

/// An `xs:unique` over attributes of union types whose member takes every
/// value: the union's value is the value of the member that takes the
/// literal first (`1` and `01` are the int 1), so the tables do not compare
/// such fields as bytes: the constraint stays with the dynamic validator.
/// (Review of step 15: these unions were `Any` checks, read as literals.)
#[test]
fn unique_over_a_union_compares_member_values() {
    const SCHEMA: &str = r#"<xs:schema xmlns:xs="http://www.w3.org/2001/XMLSchema">
  <xs:simpleType name="U"><xs:union memberTypes="xs:int xs:string"/></xs:simpleType>
  <xs:simpleType name="S"><xs:union memberTypes="xs:int xs:anySimpleType"/></xs:simpleType>
  <xs:simpleType name="ID"><xs:union memberTypes="xs:int xs:date"/></xs:simpleType>
  <xs:simpleType name="N"><xs:union memberTypes="ID xs:string"/></xs:simpleType>
  <xs:simpleType name="Ints"><xs:list itemType="xs:int"/></xs:simpleType>
  <xs:simpleType name="L"><xs:union memberTypes="Ints xs:string"/></xs:simpleType>
  <xs:simpleType name="R"><xs:restriction base="U"/></xs:simpleType>
  <xs:element name="r"><xs:complexType><xs:choice maxOccurs="unbounded">
    <xs:element name="u"><xs:complexType><xs:attribute name="n" type="U"/></xs:complexType></xs:element>
    <xs:element name="s"><xs:complexType><xs:attribute name="n" type="S"/></xs:complexType></xs:element>
    <xs:element name="d"><xs:complexType><xs:attribute name="n" type="N"/></xs:complexType></xs:element>
    <xs:element name="l"><xs:complexType><xs:attribute name="n" type="L"/></xs:complexType></xs:element>
    <xs:element name="e"><xs:complexType><xs:attribute name="n" type="R"/></xs:complexType></xs:element>
  </xs:choice></xs:complexType>
  <xs:unique name="k"><xs:selector xpath="./*"/><xs:field xpath="@n"/></xs:unique>
  </xs:element></xs:schema>"#;
    let cases: &[(&str, bool)] = &[
        (r#"<u n="1"/><u n="01"/>"#, false),
        (r#"<u n="1"/><u n=" 1"/>"#, false),
        (r#"<u n="1"/><u n="+1"/>"#, false),
        (r#"<s n="1"/><s n="01"/>"#, false),
        (r#"<d n="2024-01-01Z"/><d n="2024-01-01+00:00"/>"#, false),
        (r#"<l n="1 2"/><l n="01 2"/>"#, false),
        (r#"<e n="7"/><e n="07"/>"#, false),
        (r#"<u n="1"/><u n="2"/><u n="x"/>"#, true),
        (r#"<u n="a"/><u n="a "/>"#, true),
    ];
    for v11 in [false, true] {
        // XSD 1.1 takes no special type as a union member (Structures 1.1
        // §3.16.6.2 clause 3.1): `S` has `xs:string` there instead.
        let set = if v11 {
            load11(&SCHEMA.replace("xs:int xs:anySimpleType", "xs:int xs:string"))
        } else {
            load(SCHEMA)
        };
        let (plan, report) = build(&set);
        assert!(
            report.uncovered.iter().any(|u| u.contains("unique")),
            "v11 {v11}: the unique is reported: {:?}",
            report.uncovered
        );
        for &(body, dynamic) in cases {
            let doc = format!("<r>{body}</r>");
            let validator = SchemaValidator::new(&set, ValidationFlags::default());
            let (shipped, delegating) = verdicts(&set, &plan, &doc);
            assert_eq!(
                dynamic_valid(&validator, doc.as_bytes()),
                dynamic,
                "v11 {v11}: {body}"
            );
            // Never `Valid` while the constraint is the dynamic validator's.
            assert!(
                !shipped && !delegating,
                "v11 {v11}: {body}: {}",
                why(&plan, &doc)
            );
        }
    }
}

const LONG: &str = r#"<xs:schema xmlns:xs="http://www.w3.org/2001/XMLSchema"
    targetNamespace="urn:n" xmlns:n="urn:n" elementFormDefault="qualified">
  <xs:simpleType name="Digits50"><xs:restriction base="xs:integer"><xs:totalDigits value="50"/></xs:restriction></xs:simpleType>
  <xs:simpleType name="Digits49"><xs:restriction base="xs:integer"><xs:totalDigits value="49"/></xs:restriction></xs:simpleType>
  <xs:simpleType name="Max100"><xs:restriction base="xs:integer"><xs:maxInclusive value="100"/></xs:restriction></xs:simpleType>
  <xs:simpleType name="MinNeg5"><xs:restriction base="xs:integer"><xs:minExclusive value="-5"/></xs:restriction></xs:simpleType>
  <xs:simpleType name="Big"><xs:restriction base="xs:integer"><xs:enumeration value="1000000000000000000000000000000000000000000000000000"/></xs:restriction></xs:simpleType>
  <xs:simpleType name="DecDigits"><xs:restriction base="xs:decimal"><xs:totalDigits value="60"/></xs:restriction></xs:simpleType>
  <xs:simpleType name="FromY10000"><xs:restriction base="xs:date"><xs:minInclusive value="10000-01-01"/></xs:restriction></xs:simpleType>
  <xs:simpleType name="ToY10000"><xs:restriction base="xs:dateTime"><xs:maxExclusive value="10000-01-01T00:00:00"/></xs:restriction></xs:simpleType>
  <xs:element name="r"><xs:complexType><xs:choice maxOccurs="unbounded">
    <xs:element name="i" type="xs:integer"/>
    <xs:element name="nn" type="xs:nonNegativeInteger"/>
    <xs:element name="np" type="xs:nonPositiveInteger"/>
    <xs:element name="pos" type="xs:positiveInteger"/>
    <xs:element name="lg" type="xs:long"/>
    <xs:element name="ul" type="xs:unsignedLong"/>
    <xs:element name="d50" type="n:Digits50"/>
    <xs:element name="d49" type="n:Digits49"/>
    <xs:element name="m100" type="n:Max100"/>
    <xs:element name="mn5" type="n:MinNeg5"/>
    <xs:element name="big" type="n:Big"/>
    <xs:element name="dec" type="xs:decimal"/>
    <xs:element name="dd" type="n:DecDigits"/>
    <xs:element name="da" type="xs:date"/>
    <xs:element name="dt" type="xs:dateTime"/>
    <xs:element name="gy" type="xs:gYear"/>
    <xs:element name="gym" type="xs:gYearMonth"/>
    <xs:element name="from" type="n:FromY10000"/>
    <xs:element name="to" type="n:ToY10000"/>
    <xs:element name="fx" type="xs:integer" fixed="100000000000000000000000000000000000000000"/>
    <xs:element name="w"><xs:complexType><xs:attribute name="i" type="xs:integer"/><xs:attribute name="y" type="xs:gYear"/></xs:complexType></xs:element>
  </xs:choice></xs:complexType></xs:element>
</xs:schema>"#;

/// Values beyond the tables' fixed-width reading (integers outside `i128`,
/// decimals of more than 36 digits, years of more than four digits): (body,
/// the dynamic validator accepts, the plan answers `Valid`), under XSD 1.0 and
/// 1.1.
#[test]
fn long_values_take_what_the_runtime_takes() {
    const N50: &str = "45345384593849583945843453454293405930495309450394503";
    let neg = format!("-{N50}");
    let cases: Vec<(String, bool, bool)> = vec![
        (format!("<n:i>{N50}</n:i>"), true, true),
        (format!("<n:i>{neg}</n:i>"), true, true),
        (format!("<n:i> +{N50}\n</n:i>"), true, true),
        (
            "<n:i>170141183460469231731687303715884105728</n:i>".into(),
            true,
            true,
        ),
        (
            "<n:i>-170141183460469231731687303715884105729</n:i>".into(),
            true,
            true,
        ),
        (
            "<n:i>0000000000000000000000000000000000000000000000001</n:i>".into(),
            true,
            true,
        ),
        (format!("<n:i>{N50}.0</n:i>"), false, false),
        (format!("<n:i>{N50}x</n:i>"), false, false),
        (format!("<n:nn>{N50}</n:nn>"), true, true),
        (format!("<n:nn>{neg}</n:nn>"), false, false),
        (format!("<n:pos>{N50}</n:pos>"), true, true),
        (format!("<n:np>{neg}</n:np>"), true, true),
        (format!("<n:np>{N50}</n:np>"), false, false),
        (format!("<n:lg>{N50}</n:lg>"), false, false),
        (format!("<n:ul>{N50}</n:ul>"), false, false),
        (
            format!("<n:d50>{N50}</n:d50>"),
            N50.len() <= 50,
            N50.len() <= 50,
        ),
        (
            "<n:d49>10000000000000000000000000000000000000000000000000</n:d49>".into(),
            false,
            false,
        ),
        (
            "<n:d49>9999999999999999999999999999999999999999999999999</n:d49>".into(),
            true,
            true,
        ),
        (
            "<n:d49>0009999999999999999999999999999999999999999999999999</n:d49>".into(),
            true,
            true,
        ),
        (format!("<n:m100>{N50}</n:m100>"), false, false),
        (format!("<n:m100>{neg}</n:m100>"), true, true),
        (format!("<n:mn5>{neg}</n:mn5>"), false, false),
        (format!("<n:mn5>{N50}</n:mn5>"), true, true),
        (
            "<n:big>1000000000000000000000000000000000000000000000000000</n:big>".into(),
            true,
            true,
        ),
        (
            "<n:big>+1000000000000000000000000000000000000000000000000000</n:big>".into(),
            true,
            false,
        ),
        (
            "<n:big>1000000000000000000000000000000000000000000000000001</n:big>".into(),
            false,
            false,
        ),
        (
            "<n:fx>100000000000000000000000000000000000000000</n:fx><n:fx/>".into(),
            true,
            true,
        ),
        (
            "<n:fx>+100000000000000000000000000000000000000000</n:fx>".into(),
            true,
            false,
        ),
        (
            "<n:dec>+10000000999829292922093443563.32423442</n:dec>".into(),
            true,
            true,
        ),
        (
            "<n:dec>-123456789012345678901234567890123456789012345.6789</n:dec>".into(),
            true,
            true,
        ),
        (
            "<n:dec>.0000000000000000000000000000000000000000000001</n:dec>".into(),
            true,
            true,
        ),
        (
            "<n:dec>123456789012345678901234567890123456789012345.6.7</n:dec>".into(),
            false,
            false,
        ),
        (
            "<n:dd>123456789012345678901234567890123456789012345.6789</n:dd>".into(),
            true,
            false,
        ),
        (
            "<n:da>10739-05-31</n:da><n:da>99999-12-31Z</n:da>".into(),
            true,
            true,
        ),
        ("<n:da>123456788-02-29</n:da>".into(), true, true),
        ("<n:da>123456789-02-29</n:da>".into(), false, false),
        ("<n:da>10000-02-29</n:da>".into(), true, true),
        ("<n:da>10100-02-29</n:da>".into(), false, false),
        ("<n:da>010739-05-31</n:da>".into(), false, false),
        ("<n:da>+10739-05-31</n:da>".into(), false, false),
        ("<n:da>1234567890-01-01</n:da>".into(), true, false),
        ("<n:da>2147483648-01-01</n:da>".into(), false, false),
        ("<n:da>-10739-05-31</n:da>".into(), true, false),
        (
            "<n:dt>10739-03-04T23:00:00</n:dt><n:dt>999999999-12-31T24:00:00Z</n:dt>".into(),
            true,
            true,
        ),
        ("<n:dt>10739-03-04T25:00:00</n:dt>".into(), false, false),
        // The end of the last day of the largest year the validator holds:
        // its value's year is past that range, refused as a larger year is
        // (never wrapped to the smallest year, which `to` would take).
        (
            "<n:dt>2147483647-12-31T24:00:00</n:dt>".into(),
            false,
            false,
        ),
        (
            "<n:to>2147483647-12-31T24:00:00</n:to>".into(),
            false,
            false,
        ),
        (
            "<n:dt>2147483647-12-30T24:00:00Z</n:dt>".into(),
            true,
            false,
        ),
        (
            "<n:gy>10739</n:gy><n:gy>10739-05:00</n:gy><n:gy>123456789Z</n:gy>".into(),
            true,
            true,
        ),
        ("<n:gy>010739</n:gy>".into(), false, false),
        (
            "<n:gym>10739-05</n:gym><n:gym>10739-12+14:00</n:gym>".into(),
            true,
            true,
        ),
        ("<n:gym>10739-13</n:gym>".into(), false, false),
        ("<n:from>10739-05-31</n:from>".into(), true, true),
        ("<n:from>9999-12-31</n:from>".into(), false, false),
        ("<n:to>9999-12-31T23:59:59</n:to>".into(), true, true),
        ("<n:to>10000-01-01T00:00:00</n:to>".into(), false, false),
        ("<n:to>10739-01-01T00:00:00</n:to>".into(), false, false),
        (format!(r#"<n:w i="{N50}" y="10739"/>"#), true, true),
        (format!(r#"<n:w i="{N50}0x" y="10739"/>"#), false, false),
    ];
    for v11 in [false, true] {
        let set = if v11 { load11(LONG) } else { load(LONG) };
        let (plan, _) = build(&set);
        for (body, dynamic, valid) in &cases {
            let doc = format!(r#"<n:r xmlns:n="urn:n">{body}</n:r>"#);
            let validator = SchemaValidator::new(&set, ValidationFlags::default());
            let (shipped, _) = verdicts(&set, &plan, &doc);
            assert_eq!(
                (dynamic_valid(&validator, doc.as_bytes()), shipped),
                (*dynamic, *valid),
                "v11 {v11}: {body}: {}",
                why(&plan, &doc)
            );
        }
    }
}

/// Attributes declared without a type: `xs:anySimpleType` (Structures
/// §3.2.2.1), whose every value is valid and whose `fixed` value the runtime
/// compares as written: (body, the dynamic validator accepts, the plan answers
/// `Valid`), under XSD 1.0 and 1.1.
#[test]
fn untyped_attributes_take_every_value() {
    const SCHEMA: &str = r#"<xs:schema xmlns:xs="http://www.w3.org/2001/XMLSchema">
  <xs:attribute name="ga"/>
  <xs:attributeGroup name="G"><xs:attribute name="g"/><xs:attribute name="gf" fixed="x y"/></xs:attributeGroup>
  <xs:complexType name="C"><xs:simpleContent><xs:extension base="xs:int">
    <xs:attribute name="u"/><xs:attribute name="ud" default=" d "/><xs:attributeGroup ref="G"/>
  </xs:extension></xs:simpleContent></xs:complexType>
  <xs:element name="r"><xs:complexType><xs:choice maxOccurs="3">
    <xs:element name="c" type="C"/>
    <xs:element name="w"><xs:complexType>
      <xs:attribute name="u"/><xs:attribute name="uf" fixed="1"/><xs:attribute ref="ga"/>
      <xs:attribute name="req" use="optional"/><xs:attributeGroup ref="G"/>
    </xs:complexType></xs:element>
    <xs:element name="k"><xs:complexType><xs:sequence>
      <xs:element name="i" maxOccurs="unbounded"><xs:complexType><xs:attribute name="n"/></xs:complexType></xs:element>
    </xs:sequence></xs:complexType>
    <xs:unique name="u"><xs:selector xpath="i"/><xs:field xpath="@n"/></xs:unique></xs:element>
  </xs:choice></xs:complexType></xs:element>
</xs:schema>"#;
    let cases: &[(&str, bool, bool)] = &[
        (
            r#"<w u="anything at all" ga="&#9;" g="" req="日本"/>"#,
            true,
            true,
        ),
        (r#"<w uf="1"/><w/>"#, true, true),
        (r#"<w uf="01"/>"#, false, false),
        (r#"<w uf=" 1"/>"#, false, false),
        (r#"<w gf="x y"/>"#, true, true),
        (r#"<w gf="x  y"/>"#, false, false),
        (r#"<w x="1"/>"#, false, false),
        (r#"<c u="a&#10;b" g="1">5</c><c>6</c>"#, true, true),
        (r#"<c u="a">five</c>"#, false, false),
        (r#"<k><i n="1"/><i n="2"/></k>"#, true, false),
        (r#"<k><i n="1"/><i n="1"/></k>"#, false, false),
    ];
    for v11 in [false, true] {
        let set = if v11 { load11(SCHEMA) } else { load(SCHEMA) };
        let (plan, report) = build(&set);
        assert!(
            !report
                .uncovered
                .iter()
                .any(|u| u.contains("an attribute without a simple type")),
            "v11 {v11}: {:?}",
            report.uncovered
        );
        assert!(
            report.uncovered.iter().any(|u| u.contains("unique")),
            "v11 {v11}: the unique over an untyped attribute is reported: {:?}",
            report.uncovered
        );
        for &(body, dynamic, valid) in cases {
            let doc = format!("<r>{body}</r>");
            let validator = SchemaValidator::new(&set, ValidationFlags::default());
            let (shipped, _) = verdicts(&set, &plan, &doc);
            assert_eq!(
                (dynamic_valid(&validator, doc.as_bytes()), shipped),
                (dynamic, valid),
                "v11 {v11}: {body}: {}",
                why(&plan, &doc)
            );
        }
    }
}

/// Substitution groups (Structures §3.3.6.3, Substitution Group OK): at a
/// head's term the members the runtime takes are those its substitution
/// group map holds — not abstract, not blocked by the head's or its type's
/// {disallowed substitutions} — each governed by its own declaration: (body,
/// the dynamic validator accepts, the plan answers `Valid`), XSD 1.0 and 1.1.
#[test]
fn substitution_group_members_take_the_heads_place() {
    let xsd = r#"<xs:schema xmlns:xs="http://www.w3.org/2001/XMLSchema">
  <xs:complexType name="TB"><xs:sequence><xs:element name="x" type="xs:int" minOccurs="0"/></xs:sequence></xs:complexType>
  <xs:complexType name="TE"><xs:complexContent><xs:extension base="TB"><xs:sequence>
    <xs:element name="y" type="xs:string" minOccurs="0"/></xs:sequence></xs:extension></xs:complexContent></xs:complexType>
  <xs:element name="head" type="TB"/>
  <xs:element name="me" type="TE" substitutionGroup="head"/>
  <xs:element name="ms" substitutionGroup="head"/>
  <xs:element name="mm" type="TE" substitutionGroup="me"/>
  <xs:element name="ma" type="TE" substitutionGroup="head" abstract="true"/>
  <xs:element name="ah" type="TB" abstract="true"/>
  <xs:element name="am" type="TB" substitutionGroup="ah"/>
  <xs:element name="bh" type="TB" block="extension"/>
  <xs:element name="bm" type="TE" substitutionGroup="bh"/>
  <xs:element name="bs" substitutionGroup="bh"/>
  <xs:element name="r"><xs:complexType><xs:choice>
    <xs:element name="g"><xs:complexType><xs:sequence>
      <xs:element ref="head" maxOccurs="2"/><xs:element name="t" type="xs:int" minOccurs="0"/>
    </xs:sequence></xs:complexType></xs:element>
    <xs:element name="a"><xs:complexType><xs:sequence><xs:element ref="ah"/></xs:sequence></xs:complexType></xs:element>
    <xs:element name="b"><xs:complexType><xs:sequence><xs:element ref="bh"/></xs:sequence></xs:complexType></xs:element>
  </xs:choice></xs:complexType></xs:element>
</xs:schema>"#;
    let cases: &[(&str, bool, bool)] = &[
        ("<g><head><x>1</x></head></g>", true, true),
        ("<g><me><x>1</x><y>s</y></me><ms/></g>", true, true),
        ("<g><mm><y>s</y></mm><t>1</t></g>", true, true),
        ("<g><me><x>a</x></me></g>", false, false),
        ("<g><ms><y>s</y></ms></g>", false, false),
        ("<g><ma/></g>", false, false),
        ("<g><me/><me/><me/></g>", false, false),
        ("<g><t>1</t></g>", false, false),
        ("<a><am/></a>", true, true),
        ("<a><ah/></a>", false, false),
        ("<b><bs/></b>", true, true),
        ("<b><bm/></b>", false, false),
        (
            r#"<g xmlns:xsi="http://www.w3.org/2001/XMLSchema-instance"><me xsi:type="TE"><y>s</y></me></g>"#,
            true,
            true,
        ),
    ];
    for v11 in [false, true] {
        let set = if v11 { load11(xsd) } else { load(xsd) };
        let (plan, report) = build(&set);
        assert!(
            !report
                .uncovered
                .iter()
                .any(|u| u.contains("substitution group")),
            "v11 {v11}: {:?}",
            report.uncovered
        );
        for &(body, dynamic, valid) in cases {
            let doc = format!("<r>{body}</r>");
            let validator = SchemaValidator::new(&set, ValidationFlags::default());
            let (shipped, _) = verdicts(&set, &plan, &doc);
            assert_eq!(
                (dynamic_valid(&validator, doc.as_bytes()), shipped),
                (dynamic, valid),
                "v11 {v11}: {body}: {}",
                why(&plan, &doc)
            );
        }
    }
}

/// `xs:QName` values (Datatypes §3.3.18): the lexical form, and the prefix
/// bound in the namespaces in scope where the value occurs. Covered without
/// facets other than `pattern`; enumerations, lists, unions, simple content
/// and value constraints of QNames stay with the runtime: (body, the dynamic
/// validator accepts, the plan answers `Valid`), XSD 1.0 and 1.1.
#[test]
fn qname_values_need_a_bound_prefix() {
    let xsd = r#"<xs:schema xmlns:xs="http://www.w3.org/2001/XMLSchema" xmlns:a="urn:a">
  <xs:simpleType name="P"><xs:restriction base="xs:QName"><xs:pattern value="a:.*|[^:]*"/></xs:restriction></xs:simpleType>
  <xs:simpleType name="E"><xs:restriction base="xs:QName"><xs:enumeration value="a:x"/></xs:restriction></xs:simpleType>
  <xs:simpleType name="L"><xs:list itemType="xs:QName"/></xs:simpleType>
  <xs:simpleType name="U"><xs:union memberTypes="xs:QName xs:int"/></xs:simpleType>
  <xs:complexType name="C"><xs:simpleContent><xs:extension base="xs:QName"/></xs:simpleContent></xs:complexType>
  <xs:element name="r"><xs:complexType><xs:choice maxOccurs="unbounded">
    <xs:element name="q" type="xs:QName"/>
    <xs:element name="p" type="P"/>
    <xs:element name="e" type="E"/>
    <xs:element name="l" type="L"/>
    <xs:element name="u" type="U"/>
    <xs:element name="c" type="C"/>
    <xs:element name="f" type="xs:QName" fixed="a:x"/>
    <xs:element name="w"><xs:complexType><xs:attribute name="a" type="xs:QName"/></xs:complexType></xs:element>
    <xs:element name="wd"><xs:complexType><xs:attribute name="d" type="xs:QName" default="a:x"/></xs:complexType></xs:element>
  </xs:choice></xs:complexType></xs:element>
</xs:schema>"#;
    let cases: &[(&str, bool, bool)] = &[
        ("<q>a:b</q><q> a:b&#10;</q><q>b</q>", true, true),
        ("<q>z:b</q>", false, false),
        ("<q>a:b:c</q>", false, false),
        ("<q>:b</q>", false, false),
        ("<q>a:</q>", false, false),
        ("<q></q>", false, false),
        ("<q>1a:b</q>", false, false),
        (r#"<q xmlns:z="urn:z">z:b</q>"#, true, false),
        ("<q>xml:lang</q>", true, false),
        ("<p>a:b</p><p>c</p>", true, true),
        (r#"<p xmlns:b="urn:b">b:c</p>"#, false, false),
        ("<e>a:x</e>", true, false),
        ("<l>a:b a:c</l>", true, false),
        ("<u>a:b</u>", true, false),
        ("<c>a:b</c>", true, false),
        ("<f>a:x</f>", true, false),
        (r#"<w a="a:b"/><w a=" b "/>"#, true, true),
        (r#"<w a="z:b"/>"#, false, false),
        (r#"<w xmlns:z="urn:z" a="z:b"/>"#, true, true),
        (r#"<wd/>"#, true, false),
    ];
    for v11 in [false, true] {
        let set = if v11 { load11(xsd) } else { load(xsd) };
        let (plan, _) = build(&set);
        for &(body, dynamic, valid) in cases {
            let doc = format!(r#"<r xmlns:a="urn:a">{body}</r>"#);
            let validator = SchemaValidator::new(&set, ValidationFlags::default());
            let (shipped, _) = verdicts(&set, &plan, &doc);
            assert_eq!(
                (dynamic_valid(&validator, doc.as_bytes()), shipped),
                (dynamic, valid),
                "v11 {v11}: {body}: {}",
                why(&plan, &doc)
            );
        }
    }
}

/// QName values the tables do not read: white space outside ASCII (U+1680 is
/// a name character, so it can begin a declared prefix); and a global QName
/// attribute with a `fixed` value that an attribute wildcard takes, whose
/// value is compared by expanded name. The tables answer `Unknown` for both.
#[test]
fn qname_values_the_runtime_reads_otherwise() {
    let xsd = r#"<xs:schema xmlns:xs="http://www.w3.org/2001/XMLSchema" xmlns:a="urn:a">
  <xs:attribute name="g" type="xs:QName" fixed="a:x"/>
  <xs:attribute name="h" type="xs:QName"/>
  <xs:element name="r"><xs:complexType><xs:choice maxOccurs="3">
    <xs:element name="q" type="xs:QName"/>
    <xs:element name="w"><xs:complexType><xs:attribute name="a" type="xs:QName"/></xs:complexType></xs:element>
    <xs:element name="z"><xs:complexType><xs:anyAttribute processContents="lax"/></xs:complexType></xs:element>
  </xs:choice></xs:complexType></xs:element>
</xs:schema>"#;
    // (root's declarations, body, the plan answers `Valid`).
    let cases: &[(&str, &str, bool)] = &[
        ("xmlns:\u{1680}z=\"urn:z\"", "<q>\u{1680}z:b</q>", false),
        ("xmlns:\u{1680}z=\"urn:z\"", "<q>&#x1680;z:b</q>", false),
        ("xmlns:\u{1680}=\"urn:z\"", "<q>\u{1680}:b</q>", false),
        ("xmlns:a=\"urn:a\"", "<q>\u{1680}a:b</q>", false),
        ("xmlns:\u{1680}z=\"urn:z\"", "<w a=\"\u{1680}z:b\"/>", false),
        ("xmlns:a=\"urn:a\"", "<q>a:b</q><w a=\"a:b\"/>", true),
        ("xmlns:a=\"urn:other\"", "<z g=\"a:x\"/>", false),
        ("xmlns:a=\"urn:a\"", "<z g=\"a:x\"/>", false),
        ("xmlns:a=\"urn:a\"", "<z h=\"a:x\"/>", true),
        ("xmlns:a=\"urn:a\"", "<z h=\"y:x\"/>", false),
    ];
    for v11 in [false, true] {
        let set = if v11 { load11(xsd) } else { load(xsd) };
        let (plan, _) = build(&set);
        for &(decls, body, valid) in cases {
            let doc = format!("<r {decls}>{body}</r>");
            let (shipped, _) = verdicts(&set, &plan, &doc);
            assert_eq!(shipped, valid, "v11 {v11}: {doc}: {}", why(&plan, &doc));
        }
    }
}

/// A union of unions lists each member check once, at its first place: the
/// first member that takes a value decides, so a check met again can never
/// take it first. `Ui = union(Ui-1, Ui-1)` over `U0 = union(xs:int,
/// xs:boolean)` has two distinct member checks at every depth (it doubled
/// before: 65,534 entries at depth 14), and the verdicts are those of the
/// dynamic validator.
#[test]
fn nested_unions_list_each_member_check_once() {
    let mut xsd = String::from(
        r#"<xs:schema xmlns:xs="http://www.w3.org/2001/XMLSchema">
      <xs:simpleType name="U0"><xs:union memberTypes="xs:int xs:boolean"/></xs:simpleType>"#,
    );
    for i in 1..=14 {
        xsd += &format!(
            r#"<xs:simpleType name="U{i}"><xs:union memberTypes="U{p} U{p}"/></xs:simpleType>"#,
            p = i - 1
        );
    }
    xsd += r#"<xs:element name="r" type="U14"/></xs:schema>"#;
    for set in [load(&xsd), load11(&xsd)] {
        let (plan, _) = build(&set);
        let unions: Vec<_> = plan
            .checks
            .iter()
            .filter(|c| c.kind == model::CheckKind::Union)
            .collect();
        assert!(!unions.is_empty());
        for c in &unions {
            assert_eq!(c.max_len - c.min_len, 2, "{c:?}");
        }
        assert!(
            plan.members.len() <= 2 * unions.len(),
            "{}",
            plan.members.len()
        );
        for (doc, valid) in [
            ("<r>12</r>", true),
            ("<r>true</r>", true),
            ("<r> 0 </r>", true),
            ("<r>x</r>", false),
            ("<r>1.5</r>", false),
        ] {
            assert_eq!(verdicts(&set, &plan, doc), (valid, valid), "{doc}");
        }
    }
}
