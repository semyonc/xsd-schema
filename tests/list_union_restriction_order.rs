//! A restriction of a list or union type is a list or a union, whatever the
//! order of the definitions in the schema document.
//!
//! Datatypes 1.1 §4.1.2, the simple type definition of a `<restriction>`:
//! its {variety}, {item type definition} and {member type definitions} are
//! those of its {base type definition}. A schema document may define a type
//! before its base, and the base before its own base: every restriction
//! along such a chain is a list (or a union) all the same, with the item
//! type (the member types) at the chain's root.
//!
//! Each row is checked with the types written base first and derived type
//! first, for chains of one to six restrictions, under both versions. `V`
//! valid, `I` invalid, one letter per document.

use xsd_schema::validation::{
    drive_quick_xml, CollectingValidationSink, SchemaValidator, SchemaValidity, ValidationFlags,
};
use xsd_schema::{SchemaSet, SchemaSetBuilder, XsdVersion};

const XS: &str = r#"xmlns:xs="http://www.w3.org/2001/XMLSchema""#;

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

/// The definitions of `S0` (holding `root`), of `S1` … `Sn` (each a
/// restriction of the one before; `S1` holds `facet`), and of the element
/// `doc` of type `Sn` — in that order, or in the opposite one.
fn chain(n: usize, root: &str, facet: &str, derived_first: bool) -> String {
    let mut parts = vec![format!(
        r#"<xs:simpleType name="S0">{root}</xs:simpleType>"#
    )];
    for i in 1..=n {
        let facet = if i == 1 { facet } else { "" };
        parts.push(format!(
            r#"<xs:simpleType name="S{i}"><xs:restriction base="S{}">{facet}</xs:restriction></xs:simpleType>"#,
            i - 1
        ));
    }
    parts.push(format!(r#"<xs:element name="doc" type="S{n}"/>"#));
    // A list whose item type is the end of the chain (a union's restriction
    // may be an item type; a list's may not).
    parts.push(format!(
        r#"<xs:simpleType name="Items"><xs:list itemType="S{n}"/></xs:simpleType><xs:element name="items" type="Items"/>"#
    ));
    if derived_first {
        parts.reverse();
    }
    parts.concat()
}

#[test]
fn a_restriction_is_a_list_or_a_union_in_any_order_of_definition() {
    let union_by_name = r#"<xs:union memberTypes="xs:int xs:boolean"/>"#;
    let union_with_child = r#"<xs:union memberTypes="xs:int"><xs:simpleType><xs:restriction base="xs:boolean"/></xs:simpleType></xs:union>"#;
    let list_by_name = r#"<xs:list itemType="xs:int"/>"#;
    let list_with_child = r#"<xs:list><xs:simpleType><xs:restriction base="xs:int"><xs:maxInclusive value="100"/></xs:restriction></xs:simpleType></xs:list>"#;
    let union_docs: &[&str] = &[
        "<doc>7</doc>",
        "<doc>true</doc>",
        "<doc>x</doc>",
        "<doc/>",
        "<items>7 true</items>",
        "<items>7 x</items>",
    ];
    let list_docs: &[&str] = &[
        "<doc>1 2</doc>",
        "<doc>1 x</doc>",
        "<doc>1 2 3</doc>",
        "<doc/>",
    ];
    // (label, the root's content, a facet on the first restriction, the
    // documents, the verdicts)
    let rows: &[(&str, &str, &str, &[&str], &str)] = &[
        (
            "a union of named types",
            union_by_name,
            "",
            union_docs,
            "VVIIVI",
        ),
        (
            "a union of a named type and a child",
            union_with_child,
            "",
            union_docs,
            "VVIIVI",
        ),
        (
            "a union, an enumeration on its first restriction",
            union_by_name,
            r#"<xs:enumeration value="7"/><xs:enumeration value="true"/>"#,
            union_docs,
            "VVIIVI",
        ),
        (
            "a union, an enumeration that leaves one value",
            union_by_name,
            r#"<xs:enumeration value="7"/>"#,
            union_docs,
            "VIIIII",
        ),
        (
            "a list of a named type",
            list_by_name,
            "",
            list_docs,
            "VIVV",
        ),
        (
            "a list of a child type",
            list_with_child,
            "",
            list_docs,
            "VIVV",
        ),
        (
            "a list, maxLength 2 on its first restriction",
            list_by_name,
            r#"<xs:maxLength value="2"/>"#,
            list_docs,
            "VIIV",
        ),
        (
            "a list, minLength 1 on its first restriction",
            list_by_name,
            r#"<xs:minLength value="1"/>"#,
            list_docs,
            "VIVI",
        ),
    ];
    let mut wrong = Vec::new();
    for (label, root, facet, docs, want) in rows {
        for n in [1usize, 2, 3, 6] {
            for derived_first in [false, true] {
                let is_list = root.contains("<xs:list");
                let mut body = chain(n, root, facet, derived_first);
                if is_list {
                    // No list of lists (Datatypes §4.1.3).
                    let i = body.find(r#"<xs:simpleType name="Items">"#).expect("Items");
                    let j = body[i..].find(r#"type="Items"/>"#).expect("items") + i;
                    body.replace_range(i..j + r#"type="Items"/>"#.len(), "");
                }
                let text = format!(r#"<xs:schema {XS}>{body}</xs:schema>"#);
                for version in [XsdVersion::V1_0, XsdVersion::V1_1] {
                    let order = if derived_first {
                        "derived type first"
                    } else {
                        "base first"
                    };
                    let ss = match SchemaSetBuilder::with_version(version)
                        .add_source(&text, "file:///list_union_restriction_order.xsd")
                        .and_then(|b| b.compile())
                    {
                        Ok(c) => c.into_schema_set(),
                        Err(e) => {
                            wrong.push(format!(
                                "{version:?} {label}, {n} restrictions, {order}: {e}"
                            ));
                            continue;
                        }
                    };
                    assert_eq!(want.len(), docs.len(), "{label}");
                    for (doc, want) in docs.iter().zip(want.chars()) {
                        let got = verdict(&ss, doc);
                        if got != want {
                            wrong.push(format!(
                                "{version:?} {label}, {n} restrictions, {order}, {doc}: {got}, want {want}"
                            ));
                        }
                    }
                }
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
