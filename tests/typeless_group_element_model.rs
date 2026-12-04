//! The compiled model of a named model group gives a local element
//! declaration without a type `xs:anyType` in every place that holds it: the
//! group's `resolved_particles`, its `resolved_particle_types` and the
//! declaration. Structures §3.3.2 ({type definition}): "… 4 ·xs:anyType·."
//! Also for the group a redefinition and an override install.

use std::fs;
use std::path::{Path, PathBuf};

use xsd_schema::arenas::ResolvedParticleTerm;
use xsd_schema::{SchemaSet, SchemaSetBuilder, TypeKey, XsdVersion};

const XS: &str = r#"xmlns:xs="http://www.w3.org/2001/XMLSchema""#;

fn compile(version: XsdVersion, name: &str, files: &[(&str, String)]) -> SchemaSet {
    let dir: PathBuf = Path::new(env!("CARGO_TARGET_TMPDIR"))
        .join("typeless_group_element_model")
        .join(name);
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    for (file, text) in files {
        fs::write(dir.join(file), text).unwrap();
    }
    SchemaSetBuilder::with_version(version)
        .add("", &dir.join("main.xsd").to_string_lossy())
        .and_then(|b| b.compile())
        .unwrap_or_else(|e| panic!("{name}: {e}"))
        .into_schema_set()
}

/// Every local element particle of the group `G` (the one the name resolves
/// to) has `xs:anyType` in both places. `resolved_particles` is indexed by
/// the group's own particles, `resolved_particle_types` and
/// `resolved_particle_elements` by its element particles only (a group
/// reference holds no slot there); these groups have no nested compositor.
fn assert_any_type(ss: &SchemaSet, label: &str, expected_elements: usize) {
    let name = ss.name_table.get("G").expect("G");
    let key = ss.lookup_model_group(None, name).expect("group G");
    let group = &ss.arenas.model_groups[key];
    let any_type = TypeKey::Complex(ss.any_type_key());
    let mut seen = 0;
    let mut flat = 0usize;
    for (i, particle) in group.resolved_particles.iter().enumerate() {
        if let ResolvedParticleTerm::Element {
            resolved_type,
            resolved_ref: None,
        } = particle
        {
            let (i, at) = (flat, i);
            flat += 1;
            seen += 1;
            assert_eq!(
                *resolved_type,
                Some(any_type),
                "{label}: resolved_particles[{at}]"
            );
            assert_eq!(
                group.resolved_particle_types.get(i).copied().flatten(),
                Some(any_type),
                "{label}: resolved_particle_types[{i}]"
            );
            let decl = group.resolved_particle_elements[i].expect("declaration");
            assert_eq!(
                ss.arenas.elements[decl].resolved_type,
                Some(any_type),
                "{label}: declaration {i}"
            );
        }
    }
    assert_eq!(seen, expected_elements, "{label}");
}

#[test]
fn a_typeless_group_element_is_any_type_everywhere() {
    for version in [XsdVersion::V1_0, XsdVersion::V1_1] {
        for compositor in ["sequence", "choice", "all"] {
            let ss = compile(
                version,
                &format!("plain-{compositor}-{version:?}"),
                &[(
                    "main.xsd",
                    format!(
                        r#"<xs:schema {XS}><xs:group name="G"><xs:{compositor}><xs:element name="a"/><xs:element name="c"/></xs:{compositor}></xs:group></xs:schema>"#
                    ),
                )],
            );
            assert_any_type(&ss, &format!("{compositor} {version:?}"), 2);
        }
    }
}

#[test]
fn also_after_redefine() {
    for version in [XsdVersion::V1_0, XsdVersion::V1_1] {
        let ss = compile(
            version,
            &format!("redefine-{version:?}"),
            &[
                (
                    "base.xsd",
                    format!(
                        r#"<xs:schema {XS}><xs:group name="G"><xs:sequence><xs:element name="a"/></xs:sequence></xs:group></xs:schema>"#
                    ),
                ),
                (
                    "main.xsd",
                    format!(
                        r#"<xs:schema {XS}><xs:redefine schemaLocation="base.xsd"><xs:group name="G"><xs:sequence><xs:group ref="G"/><xs:element name="b"/></xs:sequence></xs:group></xs:redefine></xs:schema>"#
                    ),
                ),
            ],
        );
        assert_any_type(&ss, &format!("redefine {version:?}"), 1);
    }
}

#[cfg(feature = "xsd11")]
#[test]
fn also_after_override() {
    let ss = compile(
        XsdVersion::V1_1,
        "override",
        &[
            (
                "base.xsd",
                format!(
                    r#"<xs:schema {XS}><xs:group name="G"><xs:sequence><xs:element name="a" type="xs:int"/></xs:sequence></xs:group></xs:schema>"#
                ),
            ),
            (
                "main.xsd",
                format!(
                    r#"<xs:schema {XS}><xs:override schemaLocation="base.xsd"><xs:group name="G"><xs:sequence><xs:element name="a"/><xs:element name="b"/></xs:sequence></xs:group></xs:override></xs:schema>"#
                ),
            ),
        ],
    );
    assert_any_type(&ss, "override", 2);
}

/// A local declaration with an anonymous type (§3.3.2, {type definition}:
/// "1 The type definition corresponding to the <simpleType> or <complexType>
/// element information item in the [children]") has that type in both places
/// too.
#[test]
fn an_anonymous_type_is_in_both_places() {
    for version in [XsdVersion::V1_0, XsdVersion::V1_1] {
        let ss = compile(
            version,
            &format!("anonymous-{version:?}"),
            &[(
                "main.xsd",
                format!(
                    r#"<xs:schema {XS}><xs:group name="G"><xs:sequence>
  <xs:element name="s"><xs:simpleType><xs:restriction base="xs:int"/></xs:simpleType></xs:element>
  <xs:element name="b" type="xs:int"/>
  <xs:element name="c"><xs:complexType><xs:sequence/></xs:complexType></xs:element>
</xs:sequence></xs:group></xs:schema>"#
                ),
            )],
        );
        let name = ss.name_table.get("G").unwrap();
        let group = &ss.arenas.model_groups[ss.lookup_model_group(None, name).unwrap()];
        for (i, particle) in group.resolved_particles.iter().enumerate() {
            let ResolvedParticleTerm::Element { resolved_type, .. } = particle else {
                panic!("{version:?}: particle {i}");
            };
            assert!(
                resolved_type.is_some(),
                "{version:?}: resolved_particles[{i}]"
            );
            assert_eq!(
                *resolved_type, group.resolved_particle_types[i],
                "{version:?}: particle {i}"
            );
            let decl = group.resolved_particle_elements[i].expect("declaration");
            assert_eq!(
                *resolved_type, ss.arenas.elements[decl].resolved_type,
                "{version:?}: declaration {i}"
            );
        }
    }
}
