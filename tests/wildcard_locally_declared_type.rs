//! An element that a `lax` or `strict` wildcard takes and that has no global
//! declaration, while the wildcard's complex type declares its name locally.
//!
//! XSD 1.1 gives such an element a governing type: Structures §3.3.4.6, "The
//! ·governing type definition· of an element information item E … is the
//! first of the following which applies: … 6 An ·instance-specified type
//! definition· which ·overrides· the ·locally declared type·. 7 The ·locally
//! declared type·." The locally declared type of E within a complex type CTD
//! (§3.4.4.1) is "2 If E has the same expanded name as some element
//! declaration D which is ·contained· by CTD's content model, whether
//! ·directly·, ·indirectly·, or ·implicitly·, then the declared {type
//! definition} of D. 3 otherwise the ·locally declared type· of E within
//! CTD.{base type definition}", and absent for `xs:anyType`. With a
//! governing type the element is strictly assessed (Schema-Validity
//! Assessment (Element) clause 1), so `<a>x</a>` taken by a lax wildcard
//! after a local `a` of type `xs:int` is invalid, and one taken by a strict
//! wildcard is assessed instead of being undeclared.
//!
//! XSD 1.0 has no locally declared type: there the element is laxly assessed
//! under a lax wildcard and undeclared (`cvc-elt.1`) under a strict one. Each
//! case runs in both versions, on the streaming driver and on the navigator
//! driver. A `skip` wildcard assesses nothing in either version, and a name
//! with a global declaration is governed by it (clause 3 of the governing
//! element declaration), as before: so is a substitution group's member, the
//! one way a declaration is contained ·implicitly·.

use xsd_schema::validation::{
    drive_navigator, drive_quick_xml, CollectingValidationSink, SchemaValidator, SchemaValidity,
    ValidationFlags,
};
use xsd_schema::{RoXmlNavigator, SchemaSet, SchemaSetBuilder};

const SCHEMA: &str = r#"<xs:schema xmlns:xs="http://www.w3.org/2001/XMLSchema">
  <xs:element name="glob" type="xs:string"/>
  <xs:element name="head" type="xs:int"/>
  <xs:element name="mem" type="xs:short" substitutionGroup="head"/>
  <xs:group name="G"><xs:sequence><xs:element name="g" type="xs:int"/></xs:sequence></xs:group>
  <xs:complexType name="Pair"><xs:sequence>
    <xs:element name="x" type="xs:int"/><xs:element name="y" type="xs:string"/>
  </xs:sequence></xs:complexType>
  <xs:complexType name="Base"><xs:sequence><xs:element name="b" type="xs:int"/></xs:sequence></xs:complexType>
  <xs:complexType name="Ext"><xs:complexContent><xs:extension base="Base"><xs:sequence>
    <xs:any processContents="lax" minOccurs="0" maxOccurs="unbounded"/>
  </xs:sequence></xs:extension></xs:complexContent></xs:complexType>
  <xs:element name="doc"><xs:complexType><xs:choice>
    <xs:element name="lax"><xs:complexType><xs:sequence>
      <xs:element name="a" type="xs:int"/>
      <xs:any processContents="lax" minOccurs="0" maxOccurs="unbounded"/>
    </xs:sequence></xs:complexType></xs:element>
    <xs:element name="strict"><xs:complexType><xs:sequence>
      <xs:element name="a" type="xs:int"/>
      <xs:any processContents="strict" minOccurs="0" maxOccurs="unbounded"/>
    </xs:sequence></xs:complexType></xs:element>
    <xs:element name="skip"><xs:complexType><xs:sequence>
      <xs:element name="a" type="xs:int"/>
      <xs:any processContents="skip" minOccurs="0" maxOccurs="unbounded"/>
    </xs:sequence></xs:complexType></xs:element>
    <xs:element name="grp"><xs:complexType><xs:sequence>
      <xs:group ref="G"/>
      <xs:any processContents="lax" minOccurs="0" maxOccurs="unbounded"/>
    </xs:sequence></xs:complexType></xs:element>
    <xs:element name="cpx"><xs:complexType><xs:sequence>
      <xs:element name="p" type="Pair"/>
      <xs:any processContents="lax" minOccurs="0" maxOccurs="unbounded"/>
    </xs:sequence></xs:complexType></xs:element>
    <xs:element name="ext" type="Ext"/>
    <xs:element name="sub"><xs:complexType><xs:sequence>
      <xs:element ref="head"/>
      <xs:any processContents="lax" minOccurs="0" maxOccurs="unbounded"/>
    </xs:sequence></xs:complexType></xs:element>
    <xs:element name="gl"><xs:complexType><xs:sequence>
      <xs:element name="a" type="xs:int"/>
      <xs:any processContents="lax" minOccurs="0" maxOccurs="unbounded"/>
    </xs:sequence></xs:complexType></xs:element>
  </xs:choice></xs:complexType></xs:element>
</xs:schema>"#;

const XSI: &str = r#"xmlns:xsi="http://www.w3.org/2001/XMLSchema-instance" xmlns:xs="http://www.w3.org/2001/XMLSchema""#;

fn schema(v11: bool) -> SchemaSet {
    let b = if v11 {
        SchemaSetBuilder::xsd11()
    } else {
        SchemaSetBuilder::new()
    };
    b.add_source(SCHEMA, "file:///wildcard_locally_declared_type.xsd")
        .expect("schema source accepted")
        .compile()
        .expect("schema compiles")
        .into_schema_set()
}

fn streaming(set: &SchemaSet, xml: &str) -> Option<SchemaValidity> {
    let validator = SchemaValidator::new(set, ValidationFlags::default());
    let (mut errors, mut warnings) = (Vec::new(), Vec::new());
    let mut runtime = validator.start_run(CollectingValidationSink {
        errors: &mut errors,
        warnings: &mut warnings,
    });
    drive_quick_xml(xml.as_bytes(), &mut runtime, set)
        .expect("driver completes")
        .root_validity
}

fn navigator(set: &SchemaSet, xml: &str) -> Option<SchemaValidity> {
    let validator = SchemaValidator::new(set, ValidationFlags::default());
    let doc = roxmltree::Document::parse(xml).expect("well-formed instance");
    let nav = RoXmlNavigator::new(&doc);
    let (mut errors, mut warnings) = (Vec::new(), Vec::new());
    let mut runtime = validator.start_run(CollectingValidationSink {
        errors: &mut errors,
        warnings: &mut warnings,
    });
    drive_navigator(&nav, &mut runtime, set)
        .expect("navigator drive completes")
        .root_validity
}

/// (content of `doc`, valid under XSD 1.0, valid under XSD 1.1).
const CASES: &[(&str, bool, bool)] = &[
    // A lax wildcard: the second `a` is the wildcard's.
    ("<lax><a>1</a><a>2</a></lax>", true, true),
    ("<lax><a>1</a><a>x</a></lax>", true, false),
    ("<lax><a>1</a><a><a>1</a></a></lax>", true, false),
    // `xsi:type` overrides the locally declared type only with a type
    // derived from it (clause 6).
    (
        r#"<lax><a>1</a><a xsi:type="xs:short">5</a></lax>"#,
        true,
        true,
    ),
    (
        r#"<lax><a>1</a><a xsi:type="xs:short">99999</a></lax>"#,
        false,
        false,
    ),
    (
        r#"<lax><a>1</a><a xsi:type="xs:string">x</a></lax>"#,
        true,
        false,
    ),
    // A name the type does not declare: laxly assessed in both.
    ("<lax><a>1</a><z>x</z></lax>", true, true),
    // A strict wildcard: undeclared in XSD 1.0, assessed in XSD 1.1.
    ("<strict><a>1</a><a>2</a></strict>", false, true),
    ("<strict><a>1</a><a>x</a></strict>", false, false),
    ("<strict><a>1</a><z>x</z></strict>", false, false),
    // A skip wildcard assesses nothing.
    ("<skip><a>1</a><a>x</a></skip>", true, true),
    // Declared through a model group reference (·indirectly·).
    ("<grp><g>1</g><g>2</g></grp>", true, true),
    ("<grp><g>1</g><g>x</g></grp>", true, false),
    // A complex type: its content is checked too.
    (
        "<cpx><p><x>1</x><y>s</y></p><p><x>2</x><y>t</y></p></cpx>",
        true,
        true,
    ),
    (
        "<cpx><p><x>1</x><y>s</y></p><p><y>t</y></p></cpx>",
        true,
        false,
    ),
    // Declared in the base type only (clause 3 of the definition).
    ("<ext><b>1</b><b>2</b></ext>", true, true),
    ("<ext><b>1</b><b>x</b></ext>", true, false),
    // A name with a global declaration is governed by it.
    ("<gl><a>1</a><glob>x</glob></gl>", true, true),
    // A substitution group's member is contained ·implicitly·, but it is a
    // global declaration, which governs (clause 3 of the governing element
    // declaration): the locally declared type never applies to it.
    (
        "<sub><head>1</head><mem>5</mem><head>2</head></sub>",
        true,
        true,
    ),
    ("<sub><head>1</head><mem>99999</mem></sub>", false, false),
    ("<sub><head>1</head><head>x</head></sub>", false, false),
];

fn run(v11: bool, driver: fn(&SchemaSet, &str) -> Option<SchemaValidity>, name: &str) {
    let set = schema(v11);
    for &(content, valid10, valid11) in CASES {
        let xml = format!("<doc {XSI}>{content}</doc>");
        let expected = if v11 { valid11 } else { valid10 };
        let got = driver(&set, &xml);
        let want = if expected {
            SchemaValidity::Valid
        } else {
            SchemaValidity::Invalid
        };
        assert_eq!(
            got,
            Some(want),
            "XSD {}, {name}: {content}",
            if v11 { "1.1" } else { "1.0" }
        );
    }
}

#[test]
fn xsd10_has_no_locally_declared_type() {
    run(false, streaming, "streaming");
    run(false, navigator, "navigator");
}

#[cfg(feature = "xsd11")]
#[test]
fn xsd11_assesses_against_the_locally_declared_type() {
    run(true, streaming, "streaming");
    run(true, navigator, "navigator");
}

/// The same rule in a schema with a target namespace: a local declaration is
/// in it only when qualified (`elementFormDefault`, `form`), and the locally
/// declared type belongs to the element of that expanded name. An abstract
/// locally declared type cannot validate the element (Element Locally Valid
/// (Type) clause 2: "If T is a complex type definition, then T.{abstract} =
/// false.").
const TNS_SCHEMA: &str = r#"<xs:schema xmlns:xs="http://www.w3.org/2001/XMLSchema"
    targetNamespace="urn:t" xmlns:t="urn:t">
  <xs:complexType name="Abs" abstract="true"><xs:sequence>
    <xs:element name="x" type="xs:int" minOccurs="0"/></xs:sequence></xs:complexType>
  <xs:complexType name="Conc"><xs:complexContent><xs:extension base="t:Abs"/></xs:complexContent></xs:complexType>
  <xs:element name="doc"><xs:complexType><xs:choice>
    <xs:element name="u"><xs:complexType><xs:sequence>
      <xs:element name="a" type="xs:int"/>
      <xs:any processContents="lax" minOccurs="0" maxOccurs="unbounded"/>
    </xs:sequence></xs:complexType></xs:element>
    <xs:element name="q"><xs:complexType><xs:sequence>
      <xs:element name="a" type="xs:int" form="qualified"/>
      <xs:any processContents="lax" minOccurs="0" maxOccurs="unbounded"/>
    </xs:sequence></xs:complexType></xs:element>
    <xs:element name="ab"><xs:complexType><xs:sequence>
      <xs:element name="a" type="t:Abs"/>
      <xs:any processContents="lax" minOccurs="0" maxOccurs="unbounded"/>
    </xs:sequence></xs:complexType></xs:element>
  </xs:choice></xs:complexType></xs:element>
</xs:schema>"#;

/// (content of `t:doc`, valid under XSD 1.0, valid under XSD 1.1).
const TNS_CASES: &[(&str, bool, bool)] = &[
    // An unqualified local `a`: `{}a` has its type, `{urn:t}a` has none.
    ("<u><a>1</a><a>2</a></u>", true, true),
    ("<u><a>1</a><a>x</a></u>", true, false),
    ("<u><a>1</a><t:a>x</t:a></u>", true, true),
    // A qualified local `t:a`: the reverse.
    ("<q><t:a>1</t:a><t:a>x</t:a></q>", true, false),
    ("<q><t:a>1</t:a><a>x</a></q>", true, true),
    // An abstract locally declared type.
    (
        r#"<ab><a xsi:type="t:Conc"/><a xsi:type="t:Conc"><x>1</x></a></ab>"#,
        true,
        true,
    ),
    (r#"<ab><a xsi:type="t:Conc"/><a/></ab>"#, true, false),
];

fn run_tns(v11: bool) {
    let b = if v11 {
        SchemaSetBuilder::xsd11()
    } else {
        SchemaSetBuilder::new()
    };
    let set = b
        .add_source(TNS_SCHEMA, "file:///wildcard_locally_declared_type_tns.xsd")
        .expect("schema source accepted")
        .compile()
        .expect("schema compiles")
        .into_schema_set();
    for &(content, valid10, valid11) in TNS_CASES {
        let xml = format!(
            r#"<t:doc xmlns:t="urn:t" xmlns:xsi="http://www.w3.org/2001/XMLSchema-instance">{content}</t:doc>"#
        );
        let expected = if v11 { valid11 } else { valid10 };
        let want = if expected {
            SchemaValidity::Valid
        } else {
            SchemaValidity::Invalid
        };
        for (name, driver) in [
            (
                "streaming",
                streaming as fn(&SchemaSet, &str) -> Option<SchemaValidity>,
            ),
            ("navigator", navigator),
        ] {
            assert_eq!(
                driver(&set, &xml),
                Some(want),
                "XSD {}, {name}: {content}",
                if v11 { "1.1" } else { "1.0" }
            );
        }
    }
}

#[test]
fn xsd10_with_a_target_namespace() {
    run_tns(false);
}

#[cfg(feature = "xsd11")]
#[test]
fn xsd11_with_a_target_namespace_and_an_abstract_type() {
    run_tns(true);
}

/// The dynamic check of Element Declarations Consistent (Structures §3.4.4.2
/// clause 5) compares an element a wildcard takes, governed by a global
/// declaration, with the local declarations of its own expanded name: an
/// unqualified local `a` says nothing about `t:a`.
#[cfg(feature = "xsd11")]
#[test]
fn xsd11_edc_compares_declarations_of_the_same_expanded_name() {
    let xsd = TNS_SCHEMA.replace(
        r#"<xs:element name="doc">"#,
        r#"<xs:element name="a" type="xs:string"/><xs:element name="doc">"#,
    );
    let set = SchemaSetBuilder::xsd11()
        .add_source(&xsd, "file:///wildcard_locally_declared_type_edc.xsd")
        .expect("schema source accepted")
        .compile()
        .expect("schema compiles")
        .into_schema_set();
    for (content, valid) in [
        ("<u><a>1</a><t:a>x</t:a></u>", true),
        ("<u><a>1</a><a>x</a></u>", false),
        ("<q><t:a>1</t:a><t:a>x</t:a></q>", false),
    ] {
        let xml = format!(r#"<t:doc xmlns:t="urn:t">{content}</t:doc>"#);
        let want = if valid {
            SchemaValidity::Valid
        } else {
            SchemaValidity::Invalid
        };
        assert_eq!(streaming(&set, &xml), Some(want), "{content}");
        assert_eq!(navigator(&set, &xml), Some(want), "{content}");
    }
}
