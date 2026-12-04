//! The {prohibited substitutions} (`block`) of the complex types between a
//! substitution group member's type and its head's type keep the member out of
//! the head's place, under XSD 1.0 and 1.1, through both readers; with
//! `plan-build` the tables answer `Valid` only where the validator accepts.
//!
//! Structures §3.3.6.3 Substitution Group OK (Transitive) clause 2.3: "The set
//! of all {derivation method}s involved in the ·derivation· of
//! M.{type definition} from H.{type definition} does not intersect with the
//! union of (1) H.{disallowed substitutions}, (2) H.{type
//! definition}.{prohibited substitutions} (if H.{type definition} is complex,
//! otherwise the empty set), and (3) the {prohibited substitutions}
//! (respectively the empty set) of any intermediate declared {type
//! definition}s in the ·derivation· of M.{type definition} from H.{type
//! definition}."

use xsd_schema::validation::{
    drive_navigator, drive_quick_xml, CollectingValidationSink, SchemaValidator, SchemaValidity,
    ValidationFlags,
};
use xsd_schema::{RoXmlNavigator, SchemaSet, SchemaSetBuilder, XsdVersion};

const SCHEMA: &str = r#"<xs:schema xmlns:xs="http://www.w3.org/2001/XMLSchema" xmlns:t="urn:t"
    targetNamespace="urn:t" elementFormDefault="qualified">
  <xs:complexType name="TB"><xs:sequence><xs:element name="a" type="xs:int" minOccurs="0"/></xs:sequence></xs:complexType>
  <!-- An intermediate type that blocks extension. -->
  <xs:complexType name="TE" block="extension"><xs:complexContent><xs:extension base="t:TB">
    <xs:sequence><xs:element name="b" type="xs:int" minOccurs="0"/></xs:sequence></xs:extension></xs:complexContent></xs:complexType>
  <xs:complexType name="TEE"><xs:complexContent><xs:extension base="t:TE">
    <xs:sequence><xs:element name="c" type="xs:int" minOccurs="0"/></xs:sequence></xs:extension></xs:complexContent></xs:complexType>
  <!-- One that blocks restriction, then a restriction of it. -->
  <xs:complexType name="TX" block="restriction"><xs:complexContent><xs:extension base="t:TB">
    <xs:sequence><xs:element name="b" type="xs:int" minOccurs="0"/></xs:sequence></xs:extension></xs:complexContent></xs:complexType>
  <xs:complexType name="TXR"><xs:complexContent><xs:restriction base="t:TX">
    <xs:sequence><xs:element name="a" type="xs:int" minOccurs="0"/></xs:sequence></xs:restriction></xs:complexContent></xs:complexType>
  <xs:complexType name="TXE"><xs:complexContent><xs:extension base="t:TX"/></xs:complexContent></xs:complexType>
  <xs:element name="h" type="t:TB"/>
  <xs:element name="m_e" type="t:TE" substitutionGroup="t:h"/>
  <xs:element name="m_ee" type="t:TEE" substitutionGroup="t:h"/>
  <xs:element name="m_xr" type="t:TXR" substitutionGroup="t:h"/>
  <xs:element name="m_xe" type="t:TXE" substitutionGroup="t:h"/>
  <!-- A member of a member: in h's place its type's derivation passes TE;
       in m_e's place TE is the head's own type (item (2)). -->
  <xs:element name="m_ee2" type="t:TEE" substitutionGroup="t:m_e"/>
  <xs:element name="r"><xs:complexType><xs:sequence>
    <xs:element ref="t:h" minOccurs="0" maxOccurs="unbounded"/>
    <xs:element name="w" minOccurs="0" maxOccurs="unbounded"><xs:complexType><xs:sequence>
      <xs:element ref="t:m_e" maxOccurs="unbounded"/></xs:sequence></xs:complexType></xs:element>
  </xs:sequence></xs:complexType></xs:element>
</xs:schema>"#;

fn compile(version: XsdVersion) -> SchemaSet {
    SchemaSetBuilder::with_version(version)
        .add_source(SCHEMA, "file:///substitution_intermediate_block.xsd")
        .expect("source")
        .compile()
        .expect("schema compiles")
        .into_schema_set()
}

fn valid(ss: &SchemaSet, xml: &str, navigator: bool) -> bool {
    let v = SchemaValidator::new(ss, ValidationFlags::default());
    let (mut errors, mut warnings) = (Vec::new(), Vec::new());
    let validity = {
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
    errors.is_empty() && validity == Some(SchemaValidity::Valid)
}

#[cfg(feature = "plan-build")]
fn plan_valid(ss: &SchemaSet, xml: &str) -> bool {
    use xsd_schema::plan;
    let (data, _) = plan::build(ss);
    let mut scratch = plan::Scratch::new();
    plan::check(data.as_ref(), xml.as_bytes(), &mut scratch) == plan::Verdict::Valid
}

#[test]
fn an_intermediate_types_block_keeps_a_member_out_of_the_heads_place() {
    for version in [XsdVersion::V1_0, XsdVersion::V1_1] {
        let ss = compile(version);
        for (body, expected) in [
            ("<t:h/>", true),
            // TE's own block does not apply to TE.
            ("<t:m_e><t:b>1</t:b></t:m_e>", true),
            // TB -> TE (block extension) -> TEE by extension: blocked.
            ("<t:m_ee/>", false),
            ("<t:m_ee2/>", false),
            // TB -> TX (block restriction) -> TXR by restriction: blocked;
            // TXE by extension: not.
            ("<t:m_xr/>", false),
            ("<t:m_xe/>", true),
            // In m_e's place TE is the head's type, which blocks extension
            // (item (2)).
            ("<t:w><t:m_ee2/></t:w>", false),
            ("<t:w><t:m_e/></t:w>", true),
        ] {
            let xml = format!(r#"<t:r xmlns:t="urn:t">{body}</t:r>"#);
            for navigator in [false, true] {
                assert_eq!(
                    valid(&ss, &xml, navigator),
                    expected,
                    "{version:?} navigator {navigator}: {body}"
                );
            }
            #[cfg(feature = "plan-build")]
            if !expected {
                assert!(
                    !plan_valid(&ss, &xml),
                    "{version:?}: the tables answer Valid for {body}"
                );
            }
        }
    }
}
