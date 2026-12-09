//! XSD 1.1: an *abstract* member of a substitution group whose head the
//! parent's content model declares is contained ·implicitly· by that content
//! model, as a non-abstract member is. When the {open content} takes it, its
//! ·locally declared type· is the member's own declared type, so it has no
//! governing element declaration — the abstract global declaration plays no
//! part — and that type governs it, or an `xsi:type` that overrides it.
//!
//! Structures 1.1 §3.8.6.3: "A list of particles implicitly contains an
//! element declaration if and only if a member of the list contains that
//! element declaration in its ·substitution group·." §3.3.6.4: "An element
//! declaration is in the substitution group of HEAD if and only if it is
//! ·substitutable· for HEAD" (Substitution Group OK (Transitive), §3.3.6.3,
//! has no {abstract} condition). §3.4.4.1, the ·locally declared type· of E
//! within CTD: "2 If E has the same expanded name as some element
//! declaration D which is ·contained· by CTD's content model, whether
//! ·directly·, ·indirectly·, or ·implicitly·, then the declared {type
//! definition} of D." §3.3.4.6, governing element declaration: "4 A
//! declaration ·resolved· to by E's [local name] and [namespace name],
//! provided that none of the following is true: … 4.3 a ·non-absent·
//! ·locally declared type· exists for E".
//!
//! A wildcard *particle* that takes the abstract member is unchanged: its
//! global declaration governs (clause 3), and it is abstract (Element Locally
//! Valid (Element) clause 2).
#![cfg(feature = "xsd11")]

use xsd_schema::validation::{
    drive_navigator, drive_quick_xml, CollectingValidationSink, SchemaValidator, SchemaValidity,
    ValidationFlags,
};
use xsd_schema::{RoXmlNavigator, SchemaSet, SchemaSetBuilder, XsdVersion};

/// `mab` (abstract) and `mc` are members of `h`'s group, both of type `M`,
/// which requires `x`; `M2` extends `M`. `r`'s type takes other elements by
/// its open content (`{DEFAULT}` or `{OWN}`), `w`'s by a wildcard particle.
const SCHEMA: &str = r###"<xs:schema xmlns:xs="http://www.w3.org/2001/XMLSchema">
  {DEFAULT}
  <xs:complexType name="H"/>
  <xs:complexType name="M"><xs:complexContent><xs:extension base="H">
    <xs:attribute name="x" use="required"/></xs:extension></xs:complexContent></xs:complexType>
  <xs:complexType name="M2"><xs:complexContent><xs:extension base="M">
    <xs:attribute name="z"/></xs:extension></xs:complexContent></xs:complexType>
  <xs:element name="h" type="H"/>
  <xs:element name="mab" type="M" substitutionGroup="h" abstract="true"/>
  <xs:element name="mc" type="M" substitutionGroup="h"/>
  <xs:element name="doc"><xs:complexType><xs:choice>
    <xs:element name="r"><xs:complexType>{OWN}
      <xs:sequence><xs:element ref="h"/></xs:sequence>
    </xs:complexType></xs:element>
    <xs:element name="w"><xs:complexType>
      <xs:sequence><xs:element ref="h"/><xs:any processContents="{PC}"/></xs:sequence>
    </xs:complexType></xs:element>
  </xs:choice></xs:complexType></xs:element>
</xs:schema>"###;

const XSI: &str = r#"xmlns:xsi="http://www.w3.org/2001/XMLSchema-instance""#;

fn compile(mode: &str, pc: &str, default: bool) -> SchemaSet {
    let any = format!(r#"<xs:any processContents="{pc}"/>"#);
    let (d, own) = if default {
        (
            format!(r#"<xs:defaultOpenContent mode="{mode}">{any}</xs:defaultOpenContent>"#),
            String::new(),
        )
    } else {
        (
            String::new(),
            format!(r#"<xs:openContent mode="{mode}">{any}</xs:openContent>"#),
        )
    };
    let xsd = SCHEMA
        .replace("{DEFAULT}", &d)
        .replace("{OWN}", &own)
        .replace("{PC}", pc);
    SchemaSetBuilder::with_version(XsdVersion::V1_1)
        .add_source(
            &xsd,
            "file:///open_content_abstract_substitution_member.xsd",
        )
        .and_then(|b| b.compile())
        .unwrap_or_else(|e| panic!("schema compiles: {e:?}\n{xsd}"))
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

/// (document, valid?) — in `r` the open content takes the second child.
fn cases() -> Vec<(String, bool)> {
    [
        // The record's case: M governs `mab`, which has `x`.
        (r#"<r><h/><mab x="1"/></r>"#, true),
        // M governs: `x` is required.
        (r#"<r><h/><mab/></r>"#, false),
        // The non-abstract twin, as before.
        (r#"<r><h/><mc x="1"/></r>"#, true),
        (r#"<r><h/><mc/></r>"#, false),
        // An xsi:type that overrides M governs instead (clause 6) ...
        (r#"<r><h/><mab xsi:type="M2" x="1" z="2"/></r>"#, true),
        (r#"<r><h/><mab xsi:type="M2" z="2"/></r>"#, false),
        // ... one that does not override it makes the element invalid.
        (r#"<r><h/><mab xsi:type="H"/></r>"#, false),
        // A wildcard particle: the abstract global declaration governs.
        (r#"<w><h/><mab x="1"/></w>"#, false),
        (r#"<w><h/><mc x="1"/></w>"#, true),
    ]
    .into_iter()
    .map(|(body, ok)| (format!("<doc {XSI}>{body}</doc>"), ok))
    .collect()
}

#[test]
fn an_abstract_substitution_member_has_its_own_type_under_open_content() {
    let mut failures = Vec::new();
    for default in [false, true] {
        for mode in ["interleave", "suffix"] {
            for pc in ["lax", "strict"] {
                let ss = compile(mode, pc, default);
                for (xml, expected) in cases() {
                    for navigator in [false, true] {
                        let (valid, errors) = run(&ss, &xml, navigator);
                        if valid != expected {
                            failures.push(format!(
                                "default={default} {mode} {pc} navigator={navigator}: {xml}\n  \
                                 expected valid={expected}, got errors={errors:?}"
                            ));
                        }
                    }
                }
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
    for default in [false, true] {
        for pc in ["lax", "strict"] {
            let ss = compile("interleave", pc, default);
            let (data, _) = plan::build(&ss);
            let mut scratch = plan::Scratch::new();
            for (xml, expected) in cases() {
                if plan::check(data.as_ref(), xml.as_bytes(), &mut scratch) == plan::Verdict::Valid
                {
                    assert!(expected, "tables Valid for {xml} (default={default} {pc})");
                }
            }
        }
    }
}
