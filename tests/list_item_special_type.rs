//! XSD 1.1: a list's item type and a union's member types are not special
//! type definitions, so `xs:anySimpleType` is refused as one (as
//! `xs:anyAtomicType` already was).
//!
//! Structures 1.1 §3.16.6.2 Derivation Valid (Restriction, Simple) clause 2.1:
//! "D.{item type definition} is not a special type definition and either
//! D.{item type definition}.{variety} = atomic or …"; clause 3.1:
//! "D.{member type definitions} does not contain a special type definition".
//! The XSD 1.0 rule is left as it was (`xs:anySimpleType` accepted).

use xsd_schema::{SchemaSetBuilder, XsdVersion};

fn compiles(version: XsdVersion, item: &str) -> bool {
    let xsd = format!(
        r#"<xs:schema xmlns:xs="http://www.w3.org/2001/XMLSchema">
  <xs:simpleType name="L"><xs:list itemType="{item}"/></xs:simpleType>
</xs:schema>"#
    );
    SchemaSetBuilder::with_version(version)
        .add_source(&xsd, "file:///list_item_special_type.xsd")
        .and_then(|b| b.compile())
        .is_ok()
}

#[test]
fn a_special_type_is_no_list_item_type_in_xsd11() {
    assert!(!compiles(XsdVersion::V1_1, "xs:anySimpleType"));
    assert!(!compiles(XsdVersion::V1_1, "xs:anyAtomicType"));
    assert!(compiles(XsdVersion::V1_1, "xs:string"));
    assert!(compiles(XsdVersion::V1_0, "xs:anySimpleType"));
    assert!(compiles(XsdVersion::V1_0, "xs:string"));
}

fn union_compiles(version: XsdVersion, members: &str) -> bool {
    let xsd = format!(
        r#"<xs:schema xmlns:xs="http://www.w3.org/2001/XMLSchema">
  <xs:simpleType name="U"><xs:union memberTypes="{members}"/></xs:simpleType>
</xs:schema>"#
    );
    SchemaSetBuilder::with_version(version)
        .add_source(&xsd, "file:///union_member_special_type.xsd")
        .and_then(|b| b.compile())
        .is_ok()
}

#[test]
fn a_special_type_is_no_union_member_type_in_xsd11() {
    assert!(!union_compiles(XsdVersion::V1_1, "xs:anySimpleType"));
    assert!(!union_compiles(XsdVersion::V1_1, "xs:int xs:anySimpleType"));
    assert!(!union_compiles(XsdVersion::V1_1, "xs:anyAtomicType"));
    assert!(union_compiles(XsdVersion::V1_1, "xs:int xs:string"));
    assert!(union_compiles(XsdVersion::V1_0, "xs:anySimpleType"));
    assert!(union_compiles(XsdVersion::V1_0, "xs:int xs:string"));
}
