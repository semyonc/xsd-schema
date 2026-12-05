//! XSD 1.1: an attribute an attribute wildcard takes, with a global
//! declaration, must have a type validly substitutable for the type a base
//! type declares for its name (Element Locally Valid (Complex Type) clause 5);
//! XSD 1.0 has no such clause. Both readers; with `plan-build` the tables
//! answer `Valid` only where the validator accepts.
//!
//! Structures 1.1 §3.4.4.2 clause 5: "For each element information item in
//! E.[children] and each attribute information item in E.[attributes], if
//! neither the ·governing type definition· nor the ·locally declared type· is
//! ·absent·, then the ·governing type definition· is the same as, or is
//! ·validly substitutable· for, the ·locally declared type·, ·without
//! limitation·." §3.4.4.1: the ·locally declared type· of A within CTD is
//! "absent" for `xs:anyType`, "the {type definition} of D" when "A has the
//! same expanded name as some attribute declaration D which is the {attribute
//! declaration} of some Attribute Use contained by CTD's {attribute uses}",
//! "otherwise the ·locally declared type· of A within CTD.{base type
//! definition}".

use xsd_schema::validation::{
    drive_navigator, drive_quick_xml, CollectingValidationSink, SchemaValidator, SchemaValidity,
    ValidationFlags,
};
use xsd_schema::{RoXmlNavigator, SchemaSet, SchemaSetBuilder, XsdVersion};

fn schema(process: &str, global: &str) -> String {
    format!(
        r###"<xs:schema xmlns:xs="http://www.w3.org/2001/XMLSchema" xmlns:t="urn:t"
    targetNamespace="urn:t" elementFormDefault="qualified" attributeFormDefault="qualified">
  <xs:simpleType name="Small"><xs:restriction base="xs:int"><xs:maxInclusive value="9"/></xs:restriction></xs:simpleType>
  <xs:attribute name="a" {global}/>
  <xs:complexType name="B">
    <xs:attribute ref="t:a"/>
    <xs:anyAttribute namespace="##any" processContents="{process}"/>
  </xs:complexType>
  <xs:complexType name="B2">
    <xs:attribute name="a" type="xs:int"/>
    <xs:anyAttribute namespace="##any" processContents="{process}"/>
  </xs:complexType>
  <!-- A restriction that prohibits the name: the wildcard takes it. -->
  <xs:complexType name="R"><xs:complexContent><xs:restriction base="t:B2">
    <xs:attribute name="a" use="prohibited"/>
    <xs:anyAttribute namespace="##any" processContents="{process}"/>
  </xs:restriction></xs:complexContent></xs:complexType>
  <!-- An extension of it: its {{attribute uses}} still lack the name. -->
  <xs:complexType name="RE"><xs:complexContent><xs:extension base="t:R"/></xs:complexContent></xs:complexType>
  <xs:element name="r"><xs:complexType><xs:choice minOccurs="0" maxOccurs="unbounded">
    <xs:element name="b" type="t:B"/>
    <xs:element name="e" type="t:R"/>
    <xs:element name="x" type="t:RE"/>
  </xs:choice></xs:complexType></xs:element>
</xs:schema>"###
    )
}

fn compile(version: XsdVersion, xsd: &str) -> SchemaSet {
    SchemaSetBuilder::with_version(version)
        .add_source(xsd, "file:///attribute_locally_declared_type.xsd")
        .expect("source")
        .compile()
        .unwrap_or_else(|e| panic!("{version:?}: {e}"))
        .into_schema_set()
}

fn verdict(ss: &SchemaSet, xml: &str, navigator: bool) -> (bool, Vec<String>) {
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
    (
        errors.is_empty() && validity == Some(SchemaValidity::Valid),
        errors.iter().map(|e| e.constraint.to_string()).collect(),
    )
}

#[cfg(feature = "plan-build")]
fn plan_valid(ss: &SchemaSet, xml: &str) -> bool {
    use xsd_schema::plan;
    let (data, _) = plan::build(ss);
    let mut scratch = plan::Scratch::new();
    plan::check(data.as_ref(), xml.as_bytes(), &mut scratch) == plan::Verdict::Valid
}

#[test]
fn a_wildcard_attribute_is_checked_against_the_type_a_base_declares() {
    // (global declaration's type, the value, valid under 1.1).
    for (global, value, valid11) in [
        // xs:string is not validly substitutable for xs:int.
        (r#"type="xs:string""#, "x", false),
        (r#"type="xs:string""#, "5", false),
        // xs:anySimpleType (no type) neither.
        ("", "5", false),
        // A restriction of xs:int is; xs:int itself is the same type.
        (r#"type="t:Small""#, "5", true),
        (r#"type="t:Small""#, "50", false),
        (r#"type="xs:int""#, "50", true),
    ] {
        for process in ["lax", "strict"] {
            for version in [XsdVersion::V1_0, XsdVersion::V1_1] {
                let xsd = schema(process, global);
                let ss = compile(version, &xsd);
                // Under 1.0 only the value counts.
                let value_ok = match global {
                    r#"type="t:Small""# => value == "5",
                    _ => true,
                };
                let expected = if version == XsdVersion::V1_1 {
                    valid11
                } else {
                    value_ok
                };
                for element in ["e", "x"] {
                    let xml = format!(r#"<t:r xmlns:t="urn:t"><t:{element} t:a="{value}"/></t:r>"#);
                    for navigator in [false, true] {
                        let (valid, errors) = verdict(&ss, &xml, navigator);
                        assert_eq!(
                            valid, expected,
                            "{version:?} {process} [{global}] navigator {navigator}: {xml} ({errors:?})"
                        );
                        if version == XsdVersion::V1_1 && value_ok && !valid11 {
                            assert!(
                                errors.iter().any(|e| e == "cvc-complex-type.5"),
                                "{errors:?}"
                            );
                        }
                    }
                    #[cfg(feature = "plan-build")]
                    if !expected {
                        assert!(
                            !plan_valid(&ss, &xml),
                            "{version:?}: the tables answer Valid for {xml}"
                        );
                    }
                }
                // The base type's own use of the global: no wildcard.
                let own = format!(r#"<t:r xmlns:t="urn:t"><t:b t:a="{value}"/></t:r>"#);
                assert_eq!(verdict(&ss, &own, false).0, value_ok, "{version:?} {own}");
            }
        }
    }
}
