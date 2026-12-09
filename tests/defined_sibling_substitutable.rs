//! XSD 1.1 `notQName="##definedSibling"`: the names a wildcard does not take
//! are those of the element declarations the content model contains, and a
//! member of a substitution group is contained ·implicitly· only when it is
//! ·substitutable· for the head. A member that the head's own `block`, or a
//! `block` on a type between the two types, keeps out of the group is no
//! sibling, so the wildcard takes it.
//!
//! Structures 1.1 §3.10.4.1, Item Valid (Wildcard): "3 If all of the
//! following are true: 3.1 W.{namespace constraint}.{disallowed names}
//! contains the keyword sibling; … then the expanded name of I does not
//! ·match· any element declaration ·contained· in the content model of T,
//! whether ·directly·, ·indirectly·, or ·implicitly·." §3.8.6.3: "A list of
//! particles implicitly contains an element declaration if and only if a
//! member of the list contains that element declaration in its ·substitution
//! group·." §3.3.6.4: "An element declaration is in the substitution group of
//! HEAD if and only if it is ·substitutable· for HEAD." §3.3.6.3, Substitution
//! Group OK (Transitive): "2.1 H.{disallowed substitutions} does not contain
//! substitution. … 2.3 The set of all {derivation method}s involved in the
//! ·derivation· of M.{type definition} from H.{type definition} does not
//! intersect with the union of (1) H.{disallowed substitutions}, (2)
//! H.{type definition}.{prohibited substitutions} …, and (3) the {prohibited
//! substitutions} … of any intermediate declared {type definition}s in the
//! ·derivation· of M.{type definition} from H.{type definition}." The rule
//! has no {abstract} condition: an abstract member that is substitutable stays
//! a sibling.
#![cfg(feature = "xsd11")]

use xsd_schema::validation::{
    drive_navigator, drive_quick_xml, CollectingValidationSink, SchemaValidator, SchemaValidity,
    ValidationFlags,
};
use xsd_schema::{RoXmlNavigator, SchemaSet, SchemaSetBuilder};

/// `h` has the type `TB`. `TE` extends `TB` and blocks extension; `TEE`
/// extends `TE`. `m_te` and `m_te_te` (a member of `m_te`) are substitutable
/// for `h`; `m_tee` and `m_te_tee` are not, as `TE` lies between `TEE` and
/// `TB`; `m_abs` is abstract and substitutable. `hb` blocks substitution, so
/// its member `mb` is not in its group.
const SCHEMA: &str = r###"<xs:schema xmlns:xs="http://www.w3.org/2001/XMLSchema">
  <xs:complexType name="TB">
    <xs:sequence><xs:element name="x" type="xs:string" minOccurs="0"/></xs:sequence>
  </xs:complexType>
  <xs:complexType name="TE" block="extension">
    <xs:complexContent><xs:extension base="TB">
      <xs:sequence><xs:element name="y" type="xs:string" minOccurs="0"/></xs:sequence>
    </xs:extension></xs:complexContent>
  </xs:complexType>
  <xs:complexType name="TEE">
    <xs:complexContent><xs:extension base="TE">
      <xs:sequence><xs:element name="z" type="xs:string" minOccurs="0"/></xs:sequence>
    </xs:extension></xs:complexContent>
  </xs:complexType>

  <xs:element name="h" type="TB"/>
  <xs:element name="m_te" type="TE" substitutionGroup="h"/>
  <xs:element name="m_tee" type="TEE" substitutionGroup="h"/>
  <xs:element name="m_te_te" type="TE" substitutionGroup="m_te"/>
  <xs:element name="m_te_tee" type="TEE" substitutionGroup="m_te"/>
  <xs:element name="m_abs" type="TB" abstract="true" substitutionGroup="h"/>

  <xs:element name="hb" type="TB" block="substitution"/>
  <xs:element name="mb" type="TB" substitutionGroup="hb"/>

  <xs:element name="doc">
    <xs:complexType>
      <xs:choice>
        <xs:element name="w">
          <xs:complexType>
            <xs:sequence>
              <xs:element ref="h"/>
              <xs:any notQName="##definedSibling" processContents="lax" minOccurs="0"/>
            </xs:sequence>
          </xs:complexType>
        </xs:element>
        <xs:element name="wa">
          <xs:complexType>
            <xs:all>
              <xs:element ref="h"/>
              <xs:any notQName="##definedSibling" processContents="lax" minOccurs="0"/>
            </xs:all>
          </xs:complexType>
        </xs:element>
        <xs:element name="wb">
          <xs:complexType>
            <xs:sequence>
              <xs:element ref="hb"/>
              <xs:any notQName="##definedSibling" processContents="lax" minOccurs="0"/>
            </xs:sequence>
          </xs:complexType>
        </xs:element>
        <xs:element name="oc">
          <xs:complexType>
            <xs:openContent mode="suffix">
              <xs:any notQName="##definedSibling" processContents="lax"/>
            </xs:openContent>
            <xs:sequence>
              <xs:element ref="h"/>
            </xs:sequence>
          </xs:complexType>
        </xs:element>
      </xs:choice>
    </xs:complexType>
  </xs:element>
</xs:schema>"###;

fn compile() -> SchemaSet {
    SchemaSetBuilder::xsd11()
        .add_source(SCHEMA, "file:///defined_sibling_substitutable.xsd")
        .and_then(|b| b.compile())
        .unwrap_or_else(|e| panic!("schema compiles: {e:?}"))
        .into_schema_set()
}

/// (valid?, the errors as `[constraint] message`).
fn run(ss: &SchemaSet, xml: &str, navigator: bool) -> (bool, Vec<String>) {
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
    let messages: Vec<String> = errors
        .iter()
        .map(|e| format!("[{}] {}", e.constraint, e.message))
        .collect();
    (
        messages.is_empty() && validity == Some(SchemaValidity::Valid),
        messages,
    )
}

/// (document, valid?).
fn cases() -> Vec<(String, bool)> {
    [
        // A block on an intermediate type: `TE` blocks extension between `TEE` and `TB`, so
        // `m_tee` is no member of `h`'s group and the wildcard takes it.
        (r#"<w><h/><m_tee/></w>"#, true),
        // A substitutable member stays a sibling.
        (r#"<w><h/><m_te/></w>"#, false),
        // Members of a member: substitutable for `h`, and not.
        (r#"<w><h/><m_te_te/></w>"#, false),
        (r#"<w><h/><m_te_tee/></w>"#, true),
        // An abstract member that is substitutable stays a sibling.
        (r#"<w><h/><m_abs/></w>"#, false),
        // The particle `h` takes a substitutable member, and only one.
        (r#"<w><m_te/></w>"#, true),
        (r#"<w><m_tee/></w>"#, false),
        // The head's own block="substitution": `mb` is in no group of `hb`.
        (r#"<wb><hb/><mb/></wb>"#, true),
        (r#"<wb><mb/></wb>"#, false),
        // The same names under an `xs:all`.
        (r#"<wa><h/><m_tee/></wa>"#, true),
        (r#"<wa><m_te_tee/><h/></wa>"#, true),
        (r#"<wa><h/><m_te/></wa>"#, false),
        // The same names for an open content wildcard.
        (r#"<oc><h/><m_tee/></oc>"#, true),
        (r#"<oc><h/><m_te_tee/></oc>"#, true),
        (r#"<oc><h/><m_te/></oc>"#, false),
        (r#"<oc><h/><m_abs/></oc>"#, false),
    ]
    .into_iter()
    .map(|(body, ok)| (format!("<doc>{body}</doc>"), ok))
    .collect()
}

#[test]
fn a_member_that_is_not_substitutable_is_no_defined_sibling() {
    let ss = compile();
    let mut failures = Vec::new();
    for (xml, expected) in cases() {
        for navigator in [false, true] {
            let (valid, errors) = run(&ss, &xml, navigator);
            if valid != expected {
                failures.push(format!(
                    "navigator={navigator}: {xml}\n  expected valid={expected}, got errors={errors:?}"
                ));
            }
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

/// The generated tables never answer `Valid` where the validator refuses.
#[cfg(feature = "plan-build")]
#[test]
fn the_tables_do_not_answer_valid_where_the_validator_refuses() {
    use xsd_schema::plan;
    let ss = compile();
    let (data, _) = plan::build(&ss);
    let mut scratch = plan::Scratch::new();
    for (xml, expected) in cases() {
        if plan::check(data.as_ref(), xml.as_bytes(), &mut scratch) == plan::Verdict::Valid {
            assert!(expected, "tables Valid for {xml}");
        }
    }
}
