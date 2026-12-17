//! Under XSD 1.1, a wildcard with `notQName="##definedSibling"` refuses the
//! names of every element declaration in the content model of the type it is
//! in — the whole model, not only the wildcard's own group: inline groups,
//! group references, and for an extension the base type's particle too.
//!
//! Structures §3.10.4.1, Item Valid (Wildcard), clause 3: "the expanded name
//! of I does not ·match· any element declaration ·contained· in the content
//! model of T, whether ·directly·, ·indirectly·, or ·implicitly·", where "3.6 P
//! has an ·governing type definition· T (which is always a complex type and
//! contains W in its ·content model·)". §3.8.1: "A model group indirectly
//! contains the particles, groups, wildcards, and element declarations which
//! are ·contained· by the particles it ·directly contains·."
#![cfg(feature = "xsd11")]

use xsd_schema::validation::{
    drive_quick_xml, CollectingValidationSink, SchemaValidator, SchemaValidity, ValidationFlags,
};
use xsd_schema::{SchemaSet, SchemaSetBuilder};

const W: &str = r###"<xs:any notQName="##definedSibling" processContents="lax" minOccurs="0"/>"###;

fn compile(body: &str) -> SchemaSet {
    let xsd = format!(
        r#"<xs:schema xmlns:xs="http://www.w3.org/2001/XMLSchema">
  <xs:element name="a" type="xs:string"/>
  <xs:element name="b" type="xs:string"/>
  <xs:element name="c" type="xs:string"/>{body}
</xs:schema>"#
    );
    SchemaSetBuilder::xsd11()
        .add_source(&xsd, "file:///defined_sibling_whole_content_model.xsd")
        .and_then(|b| b.compile())
        .map(|c| c.into_schema_set())
        .unwrap_or_else(|e| panic!("compiles: {e}\n{xsd}"))
}

/// (valid, messages)
fn validate(schema_set: &SchemaSet, xml: &str) -> (bool, Vec<String>) {
    let validator = SchemaValidator::new(schema_set, ValidationFlags::default());
    let (mut errors, mut warnings) = (Vec::new(), Vec::new());
    let validity = {
        let mut run = validator.start_run(CollectingValidationSink {
            errors: &mut errors,
            warnings: &mut warnings,
        });
        drive_quick_xml(xml.as_bytes(), &mut run, schema_set)
            .expect("well-formed")
            .root_validity
    };
    (
        validity == Some(SchemaValidity::Valid) && errors.is_empty(),
        errors.iter().map(|e| e.message.clone()).collect(),
    )
}

fn r(content: &str) -> String {
    format!(
        r#"
  <xs:element name="r"><xs:complexType>{content}</xs:complexType></xs:element>"#
    )
}

/// (case, schema body, instance): the instance repeats a name the content
/// model declares outside the wildcard's group, where only the wildcard can
/// take it.
fn refused() -> Vec<(&'static str, String, &'static str)> {
    vec![
        (
            "a local element beside the wildcard's group",
            r(&format!(
                r#"<xs:sequence><xs:element name="a" type="xs:string"/>
                   <xs:sequence><xs:element ref="b"/>{W}</xs:sequence></xs:sequence>"#
            )),
            "<r><a/><b/><a/></r>",
        ),
        (
            "an element reference beside the wildcard's group",
            r(&format!(
                r#"<xs:sequence><xs:element ref="a"/>
                   <xs:sequence><xs:element ref="b"/>{W}</xs:sequence></xs:sequence>"#
            )),
            "<r><a/><b/><a/></r>",
        ),
        (
            "a choice: the other branch",
            r(&format!(
                r#"<xs:choice><xs:element ref="a"/>
                   <xs:sequence><xs:element ref="b"/>{W}</xs:sequence></xs:choice>"#
            )),
            "<r><b/><a/></r>",
        ),
        (
            "an extension: the base type's particle",
            format!(
                r#"
  <xs:complexType name="B"><xs:sequence><xs:element ref="a"/></xs:sequence></xs:complexType>
  <xs:element name="r"><xs:complexType><xs:complexContent><xs:extension base="B">
    <xs:sequence><xs:element ref="b"/>{W}</xs:sequence>
  </xs:extension></xs:complexContent></xs:complexType></xs:element>"#
            ),
            "<r><a/><b/><a/></r>",
        ),
        (
            "an extension: the wildcard in the base, the name in the extension",
            format!(
                r#"
  <xs:complexType name="B"><xs:sequence><xs:element ref="a"/>{W}</xs:sequence></xs:complexType>
  <xs:element name="r"><xs:complexType><xs:complexContent><xs:extension base="B">
    <xs:sequence><xs:element ref="c"/><xs:element ref="b"/></xs:sequence>
  </xs:extension></xs:complexContent></xs:complexType></xs:element>"#
            ),
            "<r><a/><b/><c/><b/></r>",
        ),
        (
            "the wildcard in a referenced group",
            format!(
                r#"
  <xs:group name="g"><xs:sequence><xs:element ref="b"/>{W}</xs:sequence></xs:group>{}"#,
                r(r#"<xs:sequence><xs:element ref="a"/><xs:group ref="g"/></xs:sequence>"#)
            ),
            "<r><a/><b/><a/></r>",
        ),
        (
            "the name in an inline inner group",
            r(&format!(
                r#"<xs:sequence><xs:sequence><xs:element ref="a"/></xs:sequence>{W}</xs:sequence>"#
            )),
            "<r><a/><a/></r>",
        ),
    ]
}

/// Cases that were refused already and stay refused.
fn refused_before_and_after() -> Vec<(&'static str, String, &'static str)> {
    vec![
        (
            "the name in the wildcard's own sequence",
            r(&format!(
                r#"<xs:sequence><xs:element ref="a"/>{W}</xs:sequence>"#
            )),
            "<r><a/><a/></r>",
        ),
        (
            "the name in a group referenced from the wildcard's sequence",
            format!(
                r#"
  <xs:group name="ga"><xs:sequence><xs:element ref="a"/></xs:sequence></xs:group>{}"#,
                r(&format!(
                    r#"<xs:sequence><xs:group ref="ga"/>{W}</xs:sequence>"#
                ))
            ),
            "<r><a/><a/></r>",
        ),
        (
            "open content with the wildcard, the name in an inner sequence",
            r(r###"<xs:openContent mode="suffix">
                   <xs:any notQName="##definedSibling" processContents="lax"/>
                 </xs:openContent>
                 <xs:sequence><xs:sequence><xs:element ref="a"/></xs:sequence></xs:sequence>"###),
            "<r><a/><a/></r>",
        ),
    ]
}

/// Names the content model does not declare are still taken.
fn accepted() -> Vec<(&'static str, String, &'static str)> {
    vec![
        (
            "a name declared elsewhere in the schema only",
            r(&format!(
                r#"<xs:sequence><xs:element ref="a"/>
                   <xs:sequence><xs:element name="c" type="xs:string"/>{W}</xs:sequence></xs:sequence>"#
            )),
            "<r><a/><c/><b/></r>",
        ),
        (
            "a particle with maxOccurs 0 declares no name",
            r(&format!(
                r#"<xs:sequence><xs:element ref="a" minOccurs="0" maxOccurs="0"/>
                   <xs:sequence><xs:element ref="b"/>{W}</xs:sequence></xs:sequence>"#
            )),
            "<r><b/><a/></r>",
        ),
        (
            "a restriction's content model is its own particle",
            r###"
  <xs:complexType name="B"><xs:sequence><xs:element ref="a" minOccurs="0"/>
    <xs:any notQName="##definedSibling" processContents="lax" minOccurs="0" maxOccurs="2"/>
  </xs:sequence></xs:complexType>
  <xs:element name="r"><xs:complexType><xs:complexContent><xs:restriction base="B">
    <xs:sequence><xs:any notQName="##definedSibling" processContents="lax" minOccurs="0"/></xs:sequence>
  </xs:restriction></xs:complexContent></xs:complexType></xs:element>"###
            .to_string(),
            "<r><a/></r>",
        ),
    ]
}

#[test]
fn defined_sibling_reads_the_whole_content_model() {
    let mut wrong = Vec::new();
    for (case, body, xml) in refused().into_iter().chain(refused_before_and_after()) {
        let schema_set = compile(&body);
        if validate(&schema_set, xml).0 {
            wrong.push(format!("{case}: {xml} is valid"));
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

#[test]
fn names_the_content_model_does_not_declare_are_taken() {
    let mut wrong = Vec::new();
    for (case, body, xml) in accepted() {
        let schema_set = compile(&body);
        let (valid, messages) = validate(&schema_set, xml);
        if !valid {
            wrong.push(format!("{case}: {xml}: {messages:?}"));
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// A group that `xs:redefine` redefines refers to the original from inside:
/// the names of the original group are in the content model too.
#[test]
fn a_redefined_group_brings_the_names_of_the_original() {
    use std::{fs, path::Path};
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("defined_sibling_whole_content_model");
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    fs::write(
        dir.join("base.xsd"),
        r#"<xs:schema xmlns:xs="http://www.w3.org/2001/XMLSchema">
  <xs:element name="a" type="xs:string"/>
  <xs:element name="b" type="xs:string"/>
  <xs:group name="g"><xs:sequence><xs:element ref="a"/></xs:sequence></xs:group>
</xs:schema>"#,
    )
    .unwrap();
    fs::write(
        dir.join("main.xsd"),
        format!(
            r#"<xs:schema xmlns:xs="http://www.w3.org/2001/XMLSchema">
  <xs:redefine schemaLocation="base.xsd">
    <xs:group name="g"><xs:sequence><xs:group ref="g"/><xs:element ref="b"/></xs:sequence></xs:group>
  </xs:redefine>
  <xs:element name="r"><xs:complexType>
    <xs:sequence><xs:group ref="g"/>{W}</xs:sequence>
  </xs:complexType></xs:element>
</xs:schema>"#
        ),
    )
    .unwrap();
    let schema_set = SchemaSetBuilder::xsd11()
        .add("", &dir.join("main.xsd").to_string_lossy())
        .and_then(|b| b.compile())
        .map(|c| c.into_schema_set())
        .expect("compiles");
    for xml in ["<r><a/><b/><a/></r>", "<r><a/><b/><b/></r>"] {
        assert!(!validate(&schema_set, xml).0, "{xml} is valid");
    }
    assert!(validate(&schema_set, "<r><a/><b/><c/></r>").0);
}

/// The generated validation tables read the same content models: they never
/// answer `Valid` for a document the validator now refuses.
#[cfg(feature = "plan-build")]
#[test]
fn the_tables_do_not_answer_valid_where_the_validator_refuses() {
    use xsd_schema::plan::{Plan, Scratch, Verdict};
    for (case, body, xml) in refused() {
        let schema_set = compile(&body);
        let (plan, _) = Plan::build(&schema_set).expect("a plan");
        let mut scratch = Scratch::new();
        assert_ne!(
            plan.check(xml.as_bytes(), &mut scratch),
            Verdict::Valid,
            "{case}: {xml}"
        );
    }
}

/// The smallest case, with the message the upgrading guide quotes.
#[test]
fn the_smallest_case_and_its_message() {
    let schema_set = compile(&r(&format!(
        r#"<xs:sequence>
    <xs:sequence><xs:element ref="a"/></xs:sequence>
    {W}
  </xs:sequence>"#
    )));
    let (valid, messages) = validate(&schema_set, "<r><a/><a/></r>");
    assert!(!valid);
    assert_eq!(
        messages,
        ["Element 'a' is not allowed at this position in the content model"]
    );
}
