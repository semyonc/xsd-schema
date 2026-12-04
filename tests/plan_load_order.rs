//! The tables do not depend on the order in which a schema's documents were
//! read. A generated module compiles its fallback set from the documents it
//! embeds, in an order of its own, and `validate` uses the tables only where
//! they are those of that set; a builder whose output followed the reading
//! order would make the two differ for the same schema.
//!
//! The names a wildcard excludes (XSD 1.1 `notQName`, `##defined`: the names
//! of the global element declarations) join the content model's alphabet.
//! The set lists them in the order its documents gave them, so the builder
//! orders them by namespace name and local name, as it does the namespace
//! classes, the members of a substitution group, the global declarations and
//! the types an `xsi:type` may name.
#![cfg(all(feature = "plan-build", feature = "xsd11"))]

use xsd_schema::plan;
use xsd_schema::plan::emit::first_difference;
use xsd_schema::{SchemaSet, SchemaSetBuilder};

const MAIN: &str = r#"<xs:schema xmlns:xs="http://www.w3.org/2001/XMLSchema" xmlns:z="urn:z">
  <xs:import namespace="urn:z" schemaLocation="imported.xsd"/>
  <xs:element name="root" type="z:zing"/>
  <xs:element name="zang"/>
  <xs:element name="alpha"/>
  <xs:element name="omega"/>
</xs:schema>"#;

const IMPORTED: &str = r###"<xs:schema xmlns:xs="http://www.w3.org/2001/XMLSchema"
    targetNamespace="urn:z" xmlns:z="urn:z">
  <xs:complexType name="zing">
    <xs:sequence>
      <xs:element name="name" type="xs:string" form="unqualified"/>
      <xs:any namespace="##local ##targetNamespace" notQName="##defined"
              processContents="skip" maxOccurs="unbounded"/>
    </xs:sequence>
  </xs:complexType>
  <xs:element name="zang"/>
  <xs:element name="zong"/>
  <xs:element name="zeng"/>
  <xs:element name="beta"/>
</xs:schema>"###;

fn set(imported_first: bool) -> SchemaSet {
    let main = (MAIN, "file:///load-order/main.xsd");
    let imported = (IMPORTED, "file:///load-order/imported.xsd");
    let (first, second) = if imported_first {
        (imported, main)
    } else {
        (main, imported)
    };
    SchemaSetBuilder::xsd11()
        .add_source(first.0, first.1)
        .expect("first document accepted")
        .add_source(second.0, second.1)
        .expect("second document accepted")
        .compile()
        .expect("schema compiles")
        .into_schema_set()
}

#[test]
fn excluded_names_do_not_follow_the_reading_order() {
    let a = plan::build(&set(true)).0;
    let b = plan::build(&set(false)).0;
    assert_eq!(first_difference(&a.as_ref(), &b.as_ref()), None);
}

// Three documents in three namespaces that use each other's elements, types,
// groups and attributes: a substitution group across namespaces, wildcards
// of several namespace constraints (in XSD 1.1 with `notQName="##defined"` on
// element and attribute wildcards, and `notNamespace`), a union, a list, a
// QName, an attribute without a type, a typeless element in a named group,
// `xsi:type` targets in every document and a narrow `xs:unique`. `{1.1 …}`
// marks text that only the XSD 1.1 form has.

const NO_NS: &str = r#"<xs:schema xmlns:xs="http://www.w3.org/2001/XMLSchema"
    xmlns:a="urn:a" xmlns:b="urn:b">
  <xs:import namespace="urn:a" schemaLocation="a.xsd"/>
  <xs:import namespace="urn:b" schemaLocation="b.xsd"/>
  <xs:element name="root">
    <xs:complexType>
      <xs:sequence>
        <xs:element ref="a:head" maxOccurs="unbounded"/>
        <xs:group ref="a:G"/>
        <xs:element ref="b:lst"/>
        <xs:element name="w1" type="b:W1" maxOccurs="unbounded"/>
        <xs:element name="w2" type="b:W2"/>
        <xs:element name="w3" type="b:W3"/>
      </xs:sequence>
      <xs:attribute name="untyped"/>
      <xs:attribute ref="a:ga"/>
    </xs:complexType>
    <xs:unique name="uq"><xs:selector xpath="./w1"/><xs:field xpath="@id"/></xs:unique>
  </xs:element>
  <xs:complexType name="LocalT">
    <xs:complexContent><xs:extension base="a:HeadT"/></xs:complexContent>
  </xs:complexType>
  <xs:element name="gamma"/>
  <xs:element name="delta" type="xs:int"/>
</xs:schema>"#;

const NS_A: &str = r#"<xs:schema xmlns:xs="http://www.w3.org/2001/XMLSchema"
    targetNamespace="urn:a" xmlns:a="urn:a" xmlns:b="urn:b" elementFormDefault="qualified">
  <xs:import namespace="urn:b" schemaLocation="b.xsd"/>
  <xs:element name="head" type="a:HeadT"/>
  <xs:complexType name="HeadT">
    <xs:sequence><xs:element name="v" type="xs:int" minOccurs="0"/></xs:sequence>
    <xs:attribute name="u"/>
  </xs:complexType>
  <xs:complexType name="ExtT">
    <xs:complexContent><xs:extension base="a:HeadT">
      <xs:sequence><xs:element name="x" type="a:U"/></xs:sequence>
    </xs:extension></xs:complexContent>
  </xs:complexType>
  <xs:element name="ma" type="a:ExtT" substitutionGroup="a:head"/>
  <xs:simpleType name="U"><xs:union memberTypes="xs:int xs:date"/></xs:simpleType>
  <xs:simpleType name="L"><xs:list itemType="xs:int"/></xs:simpleType>
  <xs:attribute name="ga" type="a:U"/>
  <xs:group name="G">
    <xs:sequence>
      <xs:element name="typeless"/>
      <xs:element ref="b:qn" minOccurs="0"/>
    </xs:sequence>
  </xs:group>
  <xs:element name="zeta"/>
  <xs:element name="alpha"/>
</xs:schema>"#;

const NS_B: &str = r###"<xs:schema xmlns:xs="http://www.w3.org/2001/XMLSchema"
    targetNamespace="urn:b" xmlns:a="urn:a" xmlns:b="urn:b" elementFormDefault="qualified">
  <xs:import namespace="urn:a" schemaLocation="a.xsd"/>
  <xs:element name="qn" type="xs:QName"/>
  <xs:element name="mb" type="b:BT" substitutionGroup="a:head"/>
  <xs:complexType name="BT">
    <xs:complexContent><xs:extension base="a:HeadT">
      <xs:attribute name="t" type="a:L"/>
    </xs:extension></xs:complexContent>
  </xs:complexType>
  <xs:element name="lst" type="a:L"/>
  <xs:complexType name="W1">
    <xs:sequence>
      <xs:any namespace="##targetNamespace urn:a" processContents="lax" minOccurs="0"
              maxOccurs="unbounded" {1.1 notQName="##defined"}/>
    </xs:sequence>
    <xs:attribute name="id" type="xs:string"/>
  </xs:complexType>
  <xs:complexType name="W2">
    <xs:sequence>
      <xs:any namespace="##other" processContents="strict" minOccurs="0"
              maxOccurs="unbounded" {1.1 notQName="##defined a:alpha"}/>
    </xs:sequence>
    <xs:anyAttribute namespace="##any" processContents="lax" {1.1 notQName="##defined"}/>
  </xs:complexType>
  <xs:complexType name="W3">
    <xs:sequence>
      <xs:any {ns} processContents="skip" minOccurs="0"/>
    </xs:sequence>
    <xs:anyAttribute namespace="urn:a ##local" processContents="strict"/>
  </xs:complexType>
  <xs:element name="beta"/>
  <xs:element name="omega" type="b:W1"/>
</xs:schema>"###;

/// The document's text in the form of `version`.
fn form(text: &str, v11: bool) -> String {
    let mut out = text.replace(
        "{ns}",
        if v11 {
            r###"notNamespace="urn:a ##local""###
        } else {
            r###"namespace="##other""###
        },
    );
    while let Some(start) = out.find("{1.1 ") {
        let end = start + out[start..].find('}').expect("a closed marker");
        let inner = if v11 {
            out[start + 5..end].to_string()
        } else {
            String::new()
        };
        out.replace_range(start..=end, &inner);
    }
    out
}

fn three(order: [usize; 3], v11: bool) -> SchemaSet {
    let docs = [
        (form(NO_NS, v11), "file:///order/main.xsd"),
        (form(NS_A, v11), "file:///order/a.xsd"),
        (form(NS_B, v11), "file:///order/b.xsd"),
    ];
    let mut builder = if v11 {
        SchemaSetBuilder::xsd11()
    } else {
        SchemaSetBuilder::new()
    };
    for i in order {
        builder = builder
            .add_source(&docs[i].0, docs[i].1)
            .expect("document accepted");
    }
    builder
        .compile()
        .expect("schema compiles")
        .into_schema_set()
}

const ORDERS: [[usize; 3]; 6] = [
    [0, 1, 2],
    [0, 2, 1],
    [1, 0, 2],
    [1, 2, 0],
    [2, 0, 1],
    [2, 1, 0],
];

fn same_tables_in_every_order(v11: bool) {
    let first = plan::build(&three(ORDERS[0], v11)).0;
    for order in &ORDERS[1..] {
        let other = plan::build(&three(*order, v11)).0;
        assert_eq!(
            first_difference(&first.as_ref(), &other.as_ref()),
            None,
            "XSD {}, documents read in the order {order:?}",
            if v11 { "1.1" } else { "1.0" }
        );
    }
}

#[test]
fn three_documents_in_every_order_give_the_same_tables_xsd10() {
    same_tables_in_every_order(false);
}

#[test]
fn three_documents_in_every_order_give_the_same_tables_xsd11() {
    same_tables_in_every_order(true);
}
