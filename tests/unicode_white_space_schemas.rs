//! White space in schema documents is the four XML characters only, under
//! XSD 1.0 and 1.1: in the attributes whose values are QNames, lists of
//! QNames, derivation sets and namespace lists, and between the children of
//! elements whose content is element-only.
//!
//! Datatypes §4.3.6: `whiteSpace="collapse"` replaces #x9, #xA and #xD by #x20,
//! collapses runs of #x20 and removes them at either end; a list's items are
//! separated by #x20. XML 1.0 §2.3: `S ::= (#x20 | #x9 | #xD | #xA)+`, the
//! white space the schema for schema documents allows between elements of
//! element-only content (Structures §3.4.4.2 clause 1.3 read against it).
//! U+00A0 and U+3000 are no name characters; U+1680 is one.

use xsd_schema::validation::{
    drive_navigator, drive_quick_xml, CollectingValidationSink, SchemaValidator, SchemaValidity,
    ValidationFlags,
};
use xsd_schema::{RoXmlNavigator, SchemaSet, SchemaSetBuilder, XsdVersion};

const VERSIONS: [XsdVersion; 2] = [XsdVersion::V1_0, XsdVersion::V1_1];

fn compile(version: XsdVersion, body: &str) -> Result<SchemaSet, String> {
    let xsd = format!(
        r#"<xs:schema xmlns:xs="http://www.w3.org/2001/XMLSchema" xmlns:t="urn:t"
             targetNamespace="urn:t" elementFormDefault="qualified">{body}</xs:schema>"#
    );
    SchemaSetBuilder::with_version(version)
        .add_source(&xsd, "file:///unicode_white_space_schemas.xsd")
        .and_then(|b| b.compile())
        .map(|c| c.into_schema_set())
        .map_err(|e| e.to_string())
}

fn validity(ss: &SchemaSet, xml: &str) -> [Option<SchemaValidity>; 2] {
    let run = |navigator: bool| {
        let v = SchemaValidator::new(ss, ValidationFlags::default());
        let (mut errors, mut warnings) = (Vec::new(), Vec::new());
        let mut rt = v.start_run(CollectingValidationSink {
            errors: &mut errors,
            warnings: &mut warnings,
        });
        if navigator {
            let doc = roxmltree::Document::parse(xml).expect("well-formed");
            let nav = RoXmlNavigator::new(&doc);
            drive_navigator(&nav, &mut rt, ss)
                .expect("drive")
                .root_validity
        } else {
            drive_quick_xml(xml.as_bytes(), &mut rt, ss)
                .expect("drive")
                .root_validity
        }
    };
    [run(false), run(true)]
}

const EL: &str = r#"<xs:element name="a" type="xs:int"/>"#;

/// Schema documents the rule refuses, which were read as if U+00A0, U+3000
/// or U+1680 were white space.
#[test]
fn unicode_white_space_is_not_xml_white_space_in_schema_documents() {
    let refused = [
        // Text between the children of element-only content.
        format!(r#"<xs:element name="r"><xs:complexType><xs:sequence>&#xA0;{EL}</xs:sequence></xs:complexType></xs:element>"#),
        format!("<xs:element name=\"r\"><xs:complexType><xs:sequence>\u{3000}{EL}</xs:sequence></xs:complexType></xs:element>"),
        format!("<xs:element name=\"r\"><xs:complexType><xs:sequence><![CDATA[\u{1680}]]>{EL}</xs:sequence></xs:complexType></xs:element>"),
        // A QName: U+00A0 is no name character; a prefix beginning with
        // U+1680 is not `xs`.
        r#"<xs:element name="r" type="&#xA0;xs:string"/>"#.into(),
        r#"<xs:element name="r" type="&#x1680;xs:string"/>"#.into(),
        // Lists of QNames and derivation sets.
        r#"<xs:simpleType name="U"><xs:union memberTypes="xs:int&#xA0;xs:string"/></xs:simpleType>"#.into(),
        r#"<xs:complexType name="C" block="extension&#xA0;restriction"/>"#.into(),
        r#"<xs:simpleType name="S" final="list&#x3000;union"><xs:restriction base="xs:int"/></xs:simpleType>"#.into(),
    ];
    for version in VERSIONS {
        for body in &refused {
            assert!(compile(version, body).is_err(), "{version:?}: {body}");
        }
    }
}

/// A QName-valued attribute whose value is no QName (a character no name has,
/// U+3000 or U+00A0 after or inside it, or a part that is no NCName) is
/// refused where the schema is read, under XSD 1.0 too, where a reference
/// that is a QName may be resolved only where it is used (Datatypes §3.3.18:
/// the prefix and the local part are NCNames).
#[test]
fn a_qname_attribute_that_is_no_qname_is_refused() {
    for version in VERSIONS {
        for body in [
            r#"<xs:element name="r" type="xs:string&#x3000;"/>"#,
            r#"<xs:element name="r" type="xs:str&#xA0;ing"/>"#,
            r#"<xs:element name="r" type="xs:1bad"/>"#,
            r#"<xs:element name="r" type="1x:string"/>"#,
            r#"<xs:simpleType name="L"><xs:list itemType="xs:int&#xA0;"/></xs:simpleType>"#,
        ] {
            assert!(compile(version, body).is_err(), "{version:?}: {body}");
        }
        // A QName that names nothing is still left to where it is used in
        // XSD 1.0.
        let unused = r#"<xs:element name="r" type="xs:nosuchtype"/>"#;
        assert_eq!(
            compile(version, unused).is_ok(),
            version == XsdVersion::V1_0,
            "{version:?}"
        );
        if let Ok(ss) = compile(version, unused) {
            assert_eq!(
                validity(&ss, r#"<r xmlns="urn:t">x</r>"#),
                [Some(SchemaValidity::Invalid); 2]
            );
        }
    }
}

/// An XML 1.1 schema document reads NEL and LINE SEPARATOR as line feeds, in
/// CDATA sections as in text (XML 1.1 §2.11), so a CDATA section of them
/// between the children of element-only content is white space.
#[test]
fn an_xml11_line_end_in_a_cdata_section_is_white_space() {
    for version in VERSIONS {
        for cdata in ["\u{85}", "\u{2028}", "\r\u{85}"] {
            let xsd = format!(
                "<?xml version=\"1.1\"?><xs:schema xmlns:xs=\"http://www.w3.org/2001/XMLSchema\">\
                 <xs:complexType name=\"C\"><xs:sequence><![CDATA[{cdata}]]></xs:sequence></xs:complexType>\
                 </xs:schema>"
            );
            let compiled = SchemaSetBuilder::with_version(version)
                .add_source(&xsd, "file:///cdata11.xsd")
                .and_then(|b| b.compile());
            assert!(
                compiled.is_ok(),
                "{version:?} {cdata:?}: {:?}",
                compiled.err()
            );
        }
    }
}

/// The same schema documents with XML white space compile.
#[test]
fn xml_white_space_is_still_collapsed() {
    let accepted = [
        format!("<xs:element name=\"r\"><xs:complexType><xs:sequence>\n\t\r {EL}</xs:sequence></xs:complexType></xs:element>"),
        format!("<xs:element name=\"r\"><xs:complexType><xs:sequence><![CDATA[ \n\t]]>{EL}</xs:sequence></xs:complexType></xs:element>"),
        "<xs:element name=\"r\" type=\" xs:string&#9;&#10;\"/>".into(),
        "<xs:simpleType name=\"U\"><xs:union memberTypes=\" xs:int&#10;xs:string \"/></xs:simpleType>".into(),
        r#"<xs:complexType name="C" block=" extension  restriction "/>"#.into(),
        r#"<xs:simpleType name="S" final="list&#9;union"><xs:restriction base="xs:int"/></xs:simpleType>"#.into(),
        // A prefix that begins with U+1680, bound.
        "<xs:element name=\"r\" xmlns:\u{1680}x=\"http://www.w3.org/2001/XMLSchema\" type=\"\u{1680}x:string\"/>".into(),
    ];
    for version in VERSIONS {
        for body in &accepted {
            assert!(
                compile(version, body).is_ok(),
                "{version:?}: {body}: {:?}",
                compile(version, body).err()
            );
        }
    }
}

/// A wildcard's namespace list is separated by XML white space: with
/// `urn:a&#xA0;urn:b` it allows the one namespace of that name, not `urn:a`.
#[test]
fn a_namespace_list_is_separated_by_xml_white_space() {
    for version in VERSIONS {
        let ss = compile(
            version,
            r#"<xs:element name="r"><xs:complexType><xs:sequence>
                 <xs:any namespace="urn:a&#xA0;urn:b" processContents="skip"/>
               </xs:sequence></xs:complexType></xs:element>
               <xs:element name="s"><xs:complexType><xs:sequence>
                 <xs:any namespace=" urn:a&#9;urn:b " processContents="skip"/>
               </xs:sequence></xs:complexType></xs:element>"#,
        )
        .expect("schema compiles");
        use SchemaValidity::{Invalid, Valid};
        assert_eq!(
            validity(&ss, r#"<r xmlns="urn:t"><a xmlns="urn:a"/></r>"#),
            [Some(Invalid); 2],
            "{version:?}"
        );
        assert_eq!(
            validity(&ss, r#"<s xmlns="urn:t"><a xmlns="urn:a"/></s>"#),
            [Some(Valid); 2],
            "{version:?}"
        );
    }
}

/// XSD 1.1: `notNamespace` and `notQName` lists; each `notQName` item is a
/// QName (Structures §3.10.2: "List of (QName | (##defined |
/// ##definedSibling))").
#[cfg(feature = "xsd11")]
#[test]
fn xsd11_not_lists_are_separated_by_xml_white_space() {
    for not_qname in ["t:a&#xA0;t:b", "t:a&#xA0;b", "1abc", "t:a b&#x3000;"] {
        for wildcard in ["xs:any", "xs:anyAttribute"] {
            let (open, close) = if wildcard == "xs:any" {
                ("<xs:sequence>", "</xs:sequence>")
            } else {
                ("", "")
            };
            let body = format!(
                r#"<xs:complexType name="W">{open}<{wildcard} notQName="{not_qname}"/>{close}</xs:complexType>"#
            );
            assert!(compile(XsdVersion::V1_1, &body).is_err(), "{body}");
        }
    }
    let ss = compile(
        XsdVersion::V1_1,
        r#"<xs:element name="r"><xs:complexType><xs:sequence>
             <xs:any notNamespace="urn:a&#xA0;urn:b" processContents="skip"/>
           </xs:sequence></xs:complexType></xs:element>"#,
    )
    .expect("schema compiles");
    // `urn:a` is not the excluded namespace `urn:a&#xA0;urn:b`.
    assert_eq!(
        validity(&ss, r#"<r xmlns="urn:t"><a xmlns="urn:a"/></r>"#),
        [Some(SchemaValidity::Valid); 2]
    );
}
