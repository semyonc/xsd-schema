//! `block="restriction"` (and `#all`, and `blockDefault`) blocks every
//! derivation of a simple type, whatever its variety, under XSD 1.0 and 1.1:
//! an `xsi:type` naming a restriction of a list, a list or union type for an
//! `xs:anySimpleType` element, or a member of a union for a union-typed
//! element, and the same derivations in a substitution group.
//!
//! Structures §3.16.6.3 (Type Derivation OK (Simple)): "For a simple type
//! definition (call it D …) to be validly ·derived· from a type definition
//! (call this B …) subject to a set of blocking keywords drawn from the set
//! {extension, restriction, list, union} (of which only restriction is
//! actually relevant; call this set S) one of the following must be true: 1
//! They are the same type definition. 2 All of the following are true: 2.1
//! restriction is not in S, or in D.{base type definition}.{final}; 2.2 …"
//! (clause 2.2.4, a union's transitive membership, is one of the 2.2
//! alternatives, so 2.1 governs it too).

use xsd_schema::validation::{
    drive_navigator, drive_quick_xml, CollectingValidationSink, SchemaValidator, SchemaValidity,
    ValidationFlags,
};
use xsd_schema::{RoXmlNavigator, SchemaSet, SchemaSetBuilder, XsdVersion};

use SchemaValidity::{Invalid, Valid};

const VERSIONS: [XsdVersion; 2] = [XsdVersion::V1_0, XsdVersion::V1_1];

fn compile(version: XsdVersion, attrs: &str, body: &str) -> Result<SchemaSet, String> {
    let xsd = format!(
        r#"<xs:schema xmlns:xs="http://www.w3.org/2001/XMLSchema" xmlns:t="urn:t"
             targetNamespace="urn:t" elementFormDefault="qualified" {attrs}>{body}</xs:schema>"#
    );
    SchemaSetBuilder::with_version(version)
        .add_source(&xsd, "file:///simple_type_blocking.xsd")
        .and_then(|b| b.compile())
        .map(|c| c.into_schema_set())
        .map_err(|e| e.to_string())
}

fn validator(ss: &SchemaSet) -> SchemaValidator<'_> {
    #[cfg(feature = "xsd11")]
    {
        SchemaValidator::new_fragment_buffer(ss, ValidationFlags::default())
    }
    #[cfg(not(feature = "xsd11"))]
    {
        SchemaValidator::new(ss, ValidationFlags::default())
    }
}

/// Root validity and error codes from the streaming and the navigator reader.
fn verdicts(ss: &SchemaSet, xml: &str) -> [(Option<SchemaValidity>, Vec<String>); 2] {
    let run = |navigator: bool| {
        let v = validator(ss);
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
            validity,
            errors.iter().map(|e| e.constraint.to_string()).collect(),
        )
    };
    [run(false), run(true)]
}

/// With `plan-build`: whether the tables answer `Valid`.
#[cfg(feature = "plan-build")]
fn plan_valid(ss: &SchemaSet, xml: &str) -> bool {
    use xsd_schema::plan;
    let (data, _) = plan::build(ss);
    let mut scratch = plan::Scratch::new();
    plan::check(data.as_ref(), xml.as_bytes(), &mut scratch) == plan::Verdict::Valid
}

fn check(ss: &SchemaSet, label: &str, body: &str, expected: SchemaValidity, code: Option<&str>) {
    let xml = format!(
        r#"<t:r xmlns:t="urn:t" xmlns:xs="http://www.w3.org/2001/XMLSchema" xmlns:xsi="http://www.w3.org/2001/XMLSchema-instance">{body}</t:r>"#
    );
    for (driver, (validity, errors)) in ["stream", "navigator"].into_iter().zip(verdicts(ss, &xml))
    {
        assert_eq!(
            validity,
            Some(expected),
            "{label} {driver}: {body} ({errors:?})"
        );
        if let Some(code) = code {
            assert!(
                errors.iter().any(|e| e == code),
                "{label} {driver}: {body}: expected {code}, got {errors:?}"
            );
        }
    }
    #[cfg(feature = "plan-build")]
    if expected == Invalid {
        assert!(
            !plan_valid(ss, &xml),
            "{label}: the tables answer Valid for {body}"
        );
    }
}

const TYPES: &str = r#"
  <xs:simpleType name="I"><xs:list itemType="xs:int"/></xs:simpleType>
  <xs:simpleType name="I2"><xs:restriction base="t:I"><xs:maxLength value="3"/></xs:restriction></xs:simpleType>
  <xs:simpleType name="U"><xs:union memberTypes="xs:int xs:string"/></xs:simpleType>
  <xs:simpleType name="U2"><xs:restriction base="t:U"><xs:pattern value="\d+"/></xs:restriction></xs:simpleType>"#;

fn elements(block: &str) -> String {
    let block = if block.is_empty() {
        String::new()
    } else {
        format!(r#" block="{block}""#)
    };
    format!(
        r#"<xs:element name="r"><xs:complexType><xs:choice minOccurs="0" maxOccurs="unbounded">
    <xs:element name="i" type="t:I"{block}/>
    <xs:element name="s" type="xs:anySimpleType"{block}/>
    <xs:element name="a"{block}/>
    <xs:element name="u" type="t:U"{block}/>
  </xs:choice></xs:complexType></xs:element>"#
    )
}

/// The derivations a blocked `xsi:type` may not use, and those it may.
fn rows() -> Vec<(&'static str, bool)> {
    vec![
        // (body, derived by restriction of a simple type: blocked)
        (r#"<t:i xsi:type="t:I2">1 2</t:i>"#, true),
        (r#"<t:s xsi:type="t:I">1 2</t:s>"#, true),
        (r#"<t:s xsi:type="t:U">x</t:s>"#, true),
        (r#"<t:s xsi:type="xs:int">1</t:s>"#, true),
        (r#"<t:a xsi:type="t:I">1 2</t:a>"#, true),
        (r#"<t:a xsi:type="t:U">x</t:a>"#, true),
        (r#"<t:u xsi:type="xs:int">1</t:u>"#, true),
        (r#"<t:u xsi:type="xs:string">x</t:u>"#, true),
        (r#"<t:u xsi:type="t:U2">1</t:u>"#, true),
        // The declared type itself.
        (r#"<t:i xsi:type="t:I">1 2</t:i>"#, false),
        (r#"<t:u xsi:type="t:U">x</t:u>"#, false),
        (r#"<t:s xsi:type="xs:anySimpleType">x</t:s>"#, false),
    ]
}

#[test]
fn restriction_blocks_every_derivation_of_a_simple_type() {
    for version in VERSIONS {
        for (label, attrs, block) in [
            ("block=restriction", "", "restriction"),
            ("block=#all", "", "#all"),
            (
                "blockDefault=restriction",
                r#"blockDefault="restriction""#,
                "",
            ),
            ("blockDefault=#all", r##"blockDefault="#all""##, ""),
        ] {
            let ss = compile(version, attrs, &format!("{TYPES}{}", elements(block)))
                .unwrap_or_else(|e| panic!("{version:?} {label}: {e}"));
            for (body, blocked) in rows() {
                if blocked {
                    check(&ss, label, body, Invalid, Some("cvc-elt.4.3"));
                } else {
                    check(&ss, label, body, Valid, None);
                }
            }
        }
    }
}

/// `extension`, and no block at all, block none of these derivations.
#[test]
fn extension_and_no_block_leave_them_open() {
    for version in VERSIONS {
        for (label, block) in [("block=extension", "extension"), ("no block", "")] {
            let ss = compile(version, "", &format!("{TYPES}{}", elements(block)))
                .unwrap_or_else(|e| panic!("{version:?} {label}: {e}"));
            for (body, _) in rows() {
                check(&ss, label, body, Valid, None);
            }
        }
    }
}

/// A substitution group: the head's `final="restriction"` excludes members
/// whose type derives from the head's by any simple derivation (Structures
/// §3.3.6.3, the head's {substitution group exclusions}); the head's
/// `block="restriction"` keeps such members out of its place in an instance.
#[test]
fn a_substitution_group_head_blocks_and_finalizes_the_same_derivations() {
    for version in VERSIONS {
        for (head_type, member_type) in [
            ("t:U", "xs:int"),
            ("t:I", "t:I2"),
            ("xs:anySimpleType", "t:I"),
        ] {
            let members = |head: &str| {
                format!(
                    r#"{TYPES}
  <xs:element name="h" type="{head_type}" {head}/>
  <xs:element name="m" type="{member_type}" substitutionGroup="t:h"/>
  <xs:element name="r"><xs:complexType><xs:sequence>
    <xs:element ref="t:h" maxOccurs="unbounded"/>
  </xs:sequence></xs:complexType></xs:element>"#
                )
            };
            let label = format!("{version:?} {head_type} <- {member_type}");
            assert!(
                compile(version, "", &members(r#"final="restriction""#)).is_err(),
                "{label}: final=restriction"
            );
            let blocked = compile(version, "", &members(r#"block="restriction""#))
                .unwrap_or_else(|e| panic!("{label}: {e}"));
            check(&blocked, &label, "<t:m>1</t:m>", Invalid, None);
            check(&blocked, &label, "<t:h>1</t:h>", Valid, None);
            let open = compile(version, "", &members(r#"block="extension""#))
                .unwrap_or_else(|e| panic!("{label}: {e}"));
            check(&open, &label, "<t:m>1</t:m>", Valid, None);
        }
    }
}

/// A complex type with simple content derives from `xs:anyType` through its
/// simple base, which must itself be validly derived given the same set
/// (§3.4.6.5 Type Derivation OK (Complex) clause 2.3.2.2): restriction in the
/// set blocks it (§3.16.6.3 clause 2.1).
#[test]
fn a_simple_content_type_is_blocked_by_restriction_toward_any_type() {
    let ct = r#"<xs:complexType name="CT"><xs:simpleContent><xs:extension base="xs:int"/></xs:simpleContent></xs:complexType>"#;
    for version in VERSIONS {
        for (decl, blocked) in [
            (r#"<xs:element name="a" block="restriction"/>"#, true),
            (
                r#"<xs:element name="a" type="xs:anyType" block="restriction"/>"#,
                true,
            ),
            (r#"<xs:element name="a" block="substitution"/>"#, false),
            (r#"<xs:element name="a"/>"#, false),
        ] {
            let body = format!(
                r#"{ct}<xs:element name="r"><xs:complexType><xs:sequence>{decl}</xs:sequence></xs:complexType></xs:element>"#
            );
            let ss = compile(version, "", &body).unwrap_or_else(|e| panic!("{version:?}: {e}"));
            let doc = r#"<t:a xsi:type="t:CT">1</t:a>"#;
            if blocked {
                check(&ss, decl, doc, Invalid, Some("cvc-elt.4.3"));
            } else {
                check(&ss, decl, doc, Valid, None);
            }
        }
        // As a substitution group member of an untyped head.
        let subst = |head: &str| {
            format!(
                r#"{ct}<xs:element name="h" {head}/><xs:element name="m" type="t:CT" substitutionGroup="t:h"/>
  <xs:element name="r"><xs:complexType><xs:sequence><xs:element ref="t:h"/></xs:sequence></xs:complexType></xs:element>"#
            )
        };
        assert!(
            compile(version, "", &subst(r#"final="restriction""#)).is_err(),
            "{version:?}"
        );
        let ss = compile(version, "", &subst(r#"block="restriction""#)).expect("compiles");
        check(&ss, "block", "<t:m>1</t:m>", Invalid, None);
        let ss = compile(version, "", &subst("")).expect("compiles");
        check(&ss, "open", "<t:m>1</t:m>", Valid, None);
    }
}

/// The head's {substitution group exclusions} (`final`) are checked against
/// each direct affiliation (e-props-correct.4), not against a member of a
/// member: Substitution Group OK (Transitive) (§3.3.6.3 clause 2.3) does not
/// name them.
#[test]
fn a_heads_final_does_not_reach_a_member_of_a_member() {
    for version in VERSIONS {
        let union = format!(
            r#"{TYPES}
  <xs:element name="hu" type="t:U" final="restriction"/>
  <xs:element name="mu" substitutionGroup="t:hu"/>
  <xs:element name="xu" type="xs:int" substitutionGroup="t:mu"/>
  <xs:element name="r"><xs:complexType><xs:sequence><xs:element ref="t:hu" maxOccurs="unbounded"/></xs:sequence></xs:complexType></xs:element>"#
        );
        let ss = compile(version, "", &union).unwrap_or_else(|e| panic!("{version:?}: {e}"));
        check(
            &ss,
            "union head final",
            "<t:xu>1</t:xu><t:mu>x</t:mu>",
            Valid,
            None,
        );
        let complex = r#"
  <xs:complexType name="TB"><xs:sequence><xs:element name="a" minOccurs="0"/></xs:sequence></xs:complexType>
  <xs:complexType name="TE"><xs:complexContent><xs:extension base="t:TB"><xs:sequence><xs:element name="b" minOccurs="0"/></xs:sequence></xs:extension></xs:complexContent></xs:complexType>
  <xs:element name="head" type="t:TB" final="extension"/>
  <xs:element name="m1" type="t:TB" substitutionGroup="t:head"/>
  <xs:element name="m2" type="t:TE" substitutionGroup="t:m1"/>
  <xs:element name="r"><xs:complexType><xs:sequence><xs:element ref="t:head" maxOccurs="unbounded"/></xs:sequence></xs:complexType></xs:element>"#;
        let ss = compile(version, "", complex).unwrap_or_else(|e| panic!("{version:?}: {e}"));
        check(&ss, "complex head final", "<t:m2/><t:m1/>", Valid, None);
        // A direct member the head's final excludes is still refused.
        let direct = complex.replace(
            r#"substitutionGroup="t:m1""#,
            r#"substitutionGroup="t:head""#,
        );
        assert!(compile(version, "", &direct).is_err(), "{version:?}");
    }
}

/// Clause 2.2.4.3: "The {facets} property of B and of any intervening union
/// datatypes is empty" — the {facets} property overlays the base type's
/// (§3.16.2), so a restriction that adds no facet of its own to a patterned
/// union still has the pattern.
#[test]
fn a_union_inherits_its_bases_facets_for_the_membership_clause() {
    let types = r#"
  <xs:simpleType name="U"><xs:union memberTypes="xs:int xs:string"/></xs:simpleType>
  <xs:simpleType name="U2"><xs:restriction base="t:U"><xs:pattern value="\d"/></xs:restriction></xs:simpleType>
  <xs:simpleType name="U3"><xs:restriction base="t:U2"/></xs:simpleType>
  <xs:simpleType name="U5"><xs:union memberTypes="t:U3"/></xs:simpleType>
  <xs:element name="r"><xs:complexType><xs:choice maxOccurs="unbounded">
    <xs:element name="u" type="t:U"/><xs:element name="u3" type="t:U3"/><xs:element name="u5" type="t:U5"/>
  </xs:choice></xs:complexType></xs:element>"#;
    for version in VERSIONS {
        let ss = compile(version, "", types).unwrap_or_else(|e| panic!("{version:?}: {e}"));
        check(&ss, "u", r#"<t:u xsi:type="xs:int">55</t:u>"#, Valid, None);
        check(
            &ss,
            "u3",
            r#"<t:u3 xsi:type="xs:int">55</t:u3>"#,
            Invalid,
            None,
        );
        check(
            &ss,
            "u5",
            r#"<t:u5 xsi:type="xs:int">55</t:u5>"#,
            Invalid,
            None,
        );
    }
}
