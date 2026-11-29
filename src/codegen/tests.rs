//! Tests of the generator: what it reads, what it refuses, and that its
//! output depends on nothing but the schema documents.

use std::path::{Path, PathBuf};

use super::*;

/// A fresh directory under the system's temporary directory, removed on
/// drop.
struct TempDir(PathBuf);

impl TempDir {
    fn new(name: &str) -> Self {
        let dir = std::env::temp_dir().join(format!(
            "xsd_codegen_{name}_{}_{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("temp dir");
        TempDir(dir)
    }

    fn write(&self, rel: &str, content: &[u8]) {
        let path = self.0.join(rel);
        std::fs::create_dir_all(path.parent().expect("parent")).expect("dirs");
        std::fs::write(path, content).expect("write");
    }

    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

const MAIN: &str = r#"<xs:schema xmlns:xs="http://www.w3.org/2001/XMLSchema"
    xmlns:o="urn:order" xmlns:c="urn:common" targetNamespace="urn:order"
    elementFormDefault="qualified">
  <xs:import namespace="urn:common" schemaLocation="../common/common.xsd"/>
  <xs:import namespace="http://www.w3.org/XML/1998/namespace"/>
  <xs:include schemaLocation="parts.xsd"/>
  <xs:element name="order">
    <xs:complexType>
      <xs:sequence>
        <xs:element name="id" type="c:Code"/>
        <xs:element name="line" type="o:Line" maxOccurs="unbounded"/>
      </xs:sequence>
      <xs:attribute ref="xml:lang"/>
    </xs:complexType>
  </xs:element>
  <xs:element name="note" type="xs:string"/>
</xs:schema>"#;

const PARTS: &str = r#"<xs:schema xmlns:xs="http://www.w3.org/2001/XMLSchema"
    targetNamespace="urn:order" elementFormDefault="qualified">
  <xs:complexType name="Line">
    <xs:sequence>
      <xs:element name="qty" type="xs:positiveInteger"/>
      <xs:element name="text" type="xs:string" default="caf&#xE9; &quot;\&quot;"/>
    </xs:sequence>
  </xs:complexType>
</xs:schema>"#;

const COMMON: &str = r#"<xs:schema xmlns:xs="http://www.w3.org/2001/XMLSchema"
    targetNamespace="urn:common">
  <xs:simpleType name="Code">
    <xs:restriction base="xs:string">
      <xs:pattern value="[A-Z]{2}\d{3}"/>
    </xs:restriction>
  </xs:simpleType>
</xs:schema>"#;

fn order_tree(name: &str) -> TempDir {
    let dir = TempDir::new(name);
    dir.write("schema/main/order.xsd", MAIN.as_bytes());
    dir.write("schema/main/parts.xsd", PARTS.as_bytes());
    dir.write("schema/common/common.xsd", COMMON.as_bytes());
    dir
}

fn order_config() -> Configuration {
    let mut c = Configuration::new();
    c.schema("schema/main/order.xsd").module("order");
    c
}

fn keys(source: &str) -> Vec<String> {
    let start = source.find("pub static SCHEMAS").expect("SCHEMAS");
    source[start..]
        .lines()
        .skip(1)
        .take_while(|l| *l != "];")
        .map(|l| {
            let l = l.trim_start().strip_prefix("(\"").expect("key");
            l[..l.find('"').expect("end")].to_string()
        })
        .collect()
}

/// The module's fallback, compiled from what the module embeds (and from
/// nothing on disk), is the generator's set: its plan is the module's, table
/// by table, and it read every embedded document.
#[track_caller]
fn the_fallback_is_the_generators_set(c: &Configuration, g: &Generated) {
    let compiled =
        crate::plan::fallback::Compiled::compile(&g.fallback).expect("the fallback compiles");
    let (data, _) = plan::build_roots(compiled.schema_set(), &c.roots).expect("plan");
    assert_eq!(
        crate::plan::emit::first_difference(&data.as_ref(), &g.plan.as_ref()),
        None
    );
    assert_eq!(
        compiled.schema_set().loaded_schema_locations().count(),
        g.fallback.schemas.len()
    );
}

#[test]
fn every_document_read_is_embedded_under_a_relative_key() {
    let dir = order_tree("keys");
    let c = order_config();
    let g = c.generate(dir.path()).expect("generate");
    assert_eq!(
        keys(&g.source),
        [
            "embedded://xml.xsd",
            "schema/common/common.xsd",
            "schema/main/order.xsd",
            "schema/main/parts.xsd",
        ]
    );
    // The embedded bytes are the files'.
    let common = byte_string(COMMON.as_bytes());
    assert!(g.source.contains(&common));
    // Watched: the three files, by their canonical paths.
    let root = std::fs::canonicalize(dir.path()).expect("root");
    let watched: Vec<PathBuf> = g.watch.clone();
    assert_eq!(
        watched,
        [
            root.join("schema/common/common.xsd"),
            root.join("schema/main/order.xsd"),
            root.join("schema/main/parts.xsd"),
        ]
    );
    assert!(g.warnings.is_empty(), "{:?}", g.warnings);
    assert!(g.source.starts_with(&format!(
        "// auto-generated: \"xsd-schema {}\"",
        env!("CARGO_PKG_VERSION")
    )));
    assert_eq!(g.fallback.entries, ["schema/main/order.xsd"]);
    assert!(g.fallback.locations.is_empty());
    // The fallback reads no file: the same set once the files are gone.
    let gone = dir.path().to_path_buf();
    drop(dir);
    assert!(!gone.exists());
    the_fallback_is_the_generators_set(&c, &g);
}

#[test]
fn the_output_is_the_same_from_another_directory_and_names_no_path() {
    let a = order_tree("same_a");
    let b = order_tree("same_b");
    let ga = order_config().generate(a.path()).expect("a");
    let gb = order_config().generate(b.path()).expect("b");
    let ga2 = order_config().generate(a.path()).expect("a again");
    assert_eq!(ga.source, gb.source);
    assert_eq!(ga.source, ga2.source);
    for dir in [a.path(), b.path()] {
        let canonical = std::fs::canonicalize(dir).expect("canonical");
        for p in [dir.to_string_lossy(), canonical.to_string_lossy()] {
            assert!(!ga.source.contains(p.as_ref()), "{p} in the output");
        }
    }
    let tmp = std::env::temp_dir();
    assert!(!ga.source.contains(tmp.to_string_lossy().as_ref()));
}

#[test]
fn the_tables_are_the_plan_of_the_set_compiled_the_usual_way() {
    let dir = order_tree("inprocess");
    let g = order_config().generate(dir.path()).expect("generate");
    let path = dir.path().join("schema/main/order.xsd");
    let set = crate::SchemaSetBuilder::new()
        .add("", &path.to_string_lossy())
        .expect("add")
        .compile()
        .expect("compile")
        .into_schema_set();
    let (data, _) = plan::build(&set);
    let mut tables = String::new();
    emit_tables(&data, "__xsd_plan", &mut tables);
    assert!(g.source.contains(&tables));
}

#[test]
fn a_remote_location_is_refused_by_name_unless_mapped() {
    let dir = TempDir::new("remote");
    let main = r#"<xs:schema xmlns:xs="http://www.w3.org/2001/XMLSchema"
        xmlns:ds="http://www.w3.org/2000/09/xmldsig#">
      <xs:import namespace="http://www.w3.org/2000/09/xmldsig#"
          schemaLocation="http://www.w3.org/TR/xmldsig-core/xmldsig-core-schema.xsd"/>
      <xs:element name="r" type="xs:string"/>
    </xs:schema>"#;
    let dsig = r#"<xs:schema xmlns:xs="http://www.w3.org/2001/XMLSchema"
        targetNamespace="http://www.w3.org/2000/09/xmldsig#">
      <xs:element name="Signature" type="xs:string"/>
    </xs:schema>"#;
    dir.write("main.xsd", main.as_bytes());
    dir.write("vendor/dsig.xsd", dsig.as_bytes());
    let mut c = Configuration::new();
    c.schema("main.xsd").module("m");
    let err = c.generate(dir.path()).err().expect("refused");
    assert!(
        err.contains("http://www.w3.org/TR/xmldsig-core/xmldsig-core-schema.xsd"),
        "{err}"
    );
    assert!(err.contains("map_location"), "{err}");

    c.map_location(
        "http://www.w3.org/TR/xmldsig-core/xmldsig-core-schema.xsd",
        "vendor/dsig.xsd",
    );
    let g = c.generate(dir.path()).expect("mapped");
    assert_eq!(
        keys(&g.source),
        [
            "http://www.w3.org/TR/xmldsig-core/xmldsig-core-schema.xsd",
            "main.xsd"
        ]
    );
    let root = std::fs::canonicalize(dir.path()).expect("root");
    assert!(g.watch.contains(&root.join("vendor/dsig.xsd")));

    // A mapping no document uses is a warning.
    c.map_location("http://example.com/unused.xsd", "vendor/none.xsd");
    let g = c.generate(dir.path()).expect("mapped");
    assert_eq!(g.warnings.len(), 1, "{:?}", g.warnings);
}

#[test]
fn a_document_outside_the_crate_root_is_keyed_with_dot_dot() {
    let dir = order_tree("outside");
    let mut c = Configuration::new();
    c.schema("../common/common.xsd").module("common");
    let g = c
        .generate(&dir.path().join("schema/main"))
        .expect("generate");
    assert_eq!(keys(&g.source), ["../common/common.xsd"]);
    the_fallback_is_the_generators_set(&c, &g);
}

#[test]
fn documents_outside_the_crate_root_find_each_other_in_the_fallback() {
    // Keys with `..`, from the crate root and from each other, at two depths.
    let dir = order_tree("outside_fallback");
    std::fs::create_dir_all(dir.path().join("crate/inner")).expect("crate");
    let mut c = Configuration::new();
    c.schema("../../schema/main/order.xsd").module("order");
    let g = c
        .generate(&dir.path().join("crate/inner"))
        .expect("generate");
    assert_eq!(
        keys(&g.source),
        [
            "../../schema/common/common.xsd",
            "../../schema/main/order.xsd",
            "../../schema/main/parts.xsd",
            "embedded://xml.xsd",
        ]
    );
    drop(dir);
    the_fallback_is_the_generators_set(&c, &g);
}

#[test]
fn an_absolute_location_in_a_document_is_found_by_its_key() {
    let dir = TempDir::new("absolute");
    let root = std::fs::canonicalize(dir.path()).expect("root");
    dir.write(
        "lib/t.xsd",
        br#"<xs:schema xmlns:xs="http://www.w3.org/2001/XMLSchema">
          <xs:simpleType name="T"><xs:restriction base="xs:string"/></xs:simpleType>
        </xs:schema>"#,
    );
    dir.write(
        "lib/u.xsd",
        br#"<xs:schema xmlns:xs="http://www.w3.org/2001/XMLSchema">
          <xs:simpleType name="U"><xs:restriction base="xs:int"/></xs:simpleType>
        </xs:schema>"#,
    );
    let path = root.join("lib/t.xsd").to_string_lossy().into_owned();
    let file_uri = format!("file://{}#x", root.join("lib/u.xsd").to_string_lossy());
    dir.write(
        "main.xsd",
        format!(
            r#"<xs:schema xmlns:xs="http://www.w3.org/2001/XMLSchema">
              <xs:include schemaLocation="{path}"/>
              <xs:include schemaLocation="{file_uri}"/>
              <xs:element name="r"><xs:complexType><xs:sequence>
                <xs:element name="t" type="T"/><xs:element name="u" type="U"/>
              </xs:sequence></xs:complexType></xs:element>
            </xs:schema>"#
        )
        .as_bytes(),
    );
    let mut c = Configuration::new();
    c.schema("main.xsd").module("m");
    let g = c.generate(dir.path()).expect("generate");
    assert_eq!(keys(&g.source), ["lib/t.xsd", "lib/u.xsd", "main.xsd"]);
    let mut expected = vec![
        (path.clone(), "lib/t.xsd".to_string()),
        (file_uri.clone(), "lib/u.xsd".to_string()),
    ];
    expected.sort();
    assert_eq!(g.fallback.locations, expected);
    drop(dir);
    the_fallback_is_the_generators_set(&c, &g);
}

#[test]
fn a_missing_local_import_is_a_warning_watched_by_its_directory() {
    let dir = TempDir::new("missing");
    let main = r#"<xs:schema xmlns:xs="http://www.w3.org/2001/XMLSchema">
      <xs:import namespace="urn:x" schemaLocation="lib/x.xsd"/>
      <xs:element name="r" type="xs:string"/>
    </xs:schema>"#;
    dir.write("main.xsd", main.as_bytes());
    dir.write("lib/readme.txt", b"");
    let mut c = Configuration::new();
    c.schema("main.xsd").module("m");
    let g = c.generate(dir.path()).expect("generate");
    assert_eq!(g.warnings.len(), 1, "{:?}", g.warnings);
    assert!(g.warnings[0].contains("x.xsd"), "{:?}", g.warnings);
    let root = std::fs::canonicalize(dir.path()).expect("root");
    assert!(g.watch.contains(&root.join("lib")), "{:?}", g.watch);
}

#[test]
fn roots_limit_the_tables_and_must_be_global_elements() {
    let dir = order_tree("roots");
    let mut c = order_config();
    let all = c.generate(dir.path()).expect("all");
    c.root("urn:order", "order");
    let one = c.generate(dir.path()).expect("one");
    assert_ne!(all.source, one.source);
    assert!(one.source.contains("static ROOTS: [Root; 1]"));
    assert!(all.source.contains("static ROOTS: [Root; 2]"));
    c.root("urn:order", "missing");
    let err = c.generate(dir.path()).err().expect("refused");
    assert!(err.contains("{urn:order}missing"), "{err}");
}

#[test]
fn module_names_are_identifiers() {
    let dir = order_tree("names");
    for bad in [
        "", "_", "type", "9x", "a-b", "a.b", "r#x", "é", "Order", "order2B", "INVOICE", "con",
        "nul", "com1", "lpt9",
    ] {
        let mut c = Configuration::new();
        c.schema("schema/main/order.xsd").module(bad);
        assert!(c.generate(dir.path()).is_err(), "{bad:?}");
    }
    for good in ["invoice", "_x", "order2", "a_b", "console", "com10"] {
        let mut c = Configuration::new();
        c.schema("schema/main/order.xsd").module(good);
        assert!(c.generate(dir.path()).is_ok(), "{good:?}");
    }
    let mut c = Configuration::new();
    c.schema("schema/main/order.xsd");
    assert!(c.generate(dir.path()).is_err());
    assert!(Configuration::new()
        .module("m")
        .generate(dir.path())
        .is_err());
}

#[test]
fn a_schema_that_does_not_compile_fails_with_the_error() {
    let dir = TempDir::new("broken");
    dir.write(
        "bad.xsd",
        br#"<xs:schema xmlns:xs="http://www.w3.org/2001/XMLSchema">
          <xs:element name="r" type="xs:string"><xs:bogus/></xs:element>
        </xs:schema>"#,
    );
    let mut c = Configuration::new();
    c.schema("bad.xsd").module("m");
    let err = c.generate(dir.path()).err().expect("error");
    assert!(err.contains("does not compile"), "{err}");
    let mut c = Configuration::new();
    c.schema("absent.xsd").module("m");
    assert!(c.generate(dir.path()).is_err());
}

#[test]
fn an_xsd11_schema_writes_an_xsd11_module() {
    let dir = order_tree("v11");
    let mut c = order_config();
    c.xsd_version(XsdVersion::V1_1);
    let g = c.generate(dir.path()).expect("1.1");
    assert!(g.source.contains(" XSD 1.1\");"));
}

/// A `pattern` that is not an XSD regular expression fails the generator, as
/// the `xsd11` build reads the schema: a reluctant quantifier, a
/// non-capturing group.
#[test]
fn a_pattern_that_is_no_xsd_regular_expression_fails_the_generator() {
    for (n, pattern) in [r"([0-9]+?)([\w]+?)", "(?:..)*a"].into_iter().enumerate() {
        let dir = TempDir::new(&format!("pattern{n}"));
        let schema = format!(
            r#"<xs:schema xmlns:xs="http://www.w3.org/2001/XMLSchema">
              <xs:element name="r">
                <xs:simpleType>
                  <xs:restriction base="xs:string"><xs:pattern value="{pattern}"/></xs:restriction>
                </xs:simpleType>
              </xs:element>
            </xs:schema>"#
        );
        dir.write("p.xsd", schema.as_bytes());
        let mut c = Configuration::new();
        c.schema("p.xsd").module("m");
        let err = c.generate(dir.path()).err().expect("refused");
        assert!(
            err.contains("does not compile") && err.contains("invalid pattern regex"),
            "{pattern}: {err}"
        );
    }
}

#[test]
fn raw_bytes_of_a_utf16_document_are_embedded() {
    let dir = TempDir::new("utf16");
    let text = r#"<xs:schema xmlns:xs="http://www.w3.org/2001/XMLSchema">
      <xs:element name="r" type="xs:string" fixed="ĀāĂ é"/>
    </xs:schema>"#;
    let mut bytes = vec![0xFF, 0xFE];
    for u in text.encode_utf16() {
        bytes.extend_from_slice(&u.to_le_bytes());
    }
    dir.write("u.xsd", &bytes);
    let mut c = Configuration::new();
    c.schema("u.xsd").module("m");
    let g = c.generate(dir.path()).expect("generate");
    assert!(g.source.contains(&byte_string(&bytes)));
}

#[test]
fn a_directive_stays_one_line() {
    assert_eq!(
        one_line("a\ncargo:rustc-env=X=1\r\tb"),
        "a cargo:rustc-env=X=1  b"
    );
    assert_eq!(one_line("plain é"), "plain é");
}

#[test]
fn a_location_with_a_line_break_is_only_a_warning_line() {
    // An import whose location holds a line break (a character reference
    // in the attribute) and names no file: a warning, which the build
    // prints on one line.
    let dir = TempDir::new("linebreak");
    let main = r#"<xs:schema xmlns:xs="http://www.w3.org/2001/XMLSchema">
      <xs:import namespace="urn:x" schemaLocation="x&#10;cargo:rustc-env=INJECTED=1"/>
      <xs:element name="r" type="xs:string"/>
    </xs:schema>"#;
    dir.write("main.xsd", main.as_bytes());
    let mut c = Configuration::new();
    c.schema("main.xsd").module("m");
    let g = c.generate(dir.path()).expect("generate");
    assert!(
        g.warnings.iter().any(|w| w.contains('\n')),
        "{:?}",
        g.warnings
    );
    assert!(g.warnings.iter().all(|w| !one_line(w).contains('\n')));
}

#[test]
fn a_module_name_is_claimed_once_per_build_script() {
    // Names that a file system ignoring case would take for one file are
    // refused as names already (lower case only), and a second module of
    // one name is refused here.
    assert!(claim_module("claimed_once").is_ok());
    let again = claim_module("claimed_once").expect_err("twice");
    assert!(again.contains("generated twice"), "{again}");
    let dir = order_tree("case");
    let mut c = Configuration::new();
    c.schema("schema/main/order.xsd").module("Claimed_once");
    assert!(c.generate(dir.path()).is_err());
}

#[test]
fn the_catalogs_remote_location_for_an_import_without_one_is_a_warning() {
    // `xsi` has no embedded document: the catalog's location for it is
    // remote. The schema never names it, and in process the import only
    // warns; so it does here.
    let dir = TempDir::new("xsi");
    dir.write(
        "schema.xsd",
        br#"<xs:schema xmlns:xs="http://www.w3.org/2001/XMLSchema">
          <xs:import namespace="http://www.w3.org/2001/XMLSchema-instance"/>
          <xs:element name="r" type="xs:string"/>
        </xs:schema>"#,
    );
    let mut c = Configuration::new();
    c.schema("schema.xsd").module("m");
    let g = c.generate(dir.path()).expect("generated");
    assert_eq!(g.warnings.len(), 1, "{:?}", g.warnings);
    assert!(
        g.warnings[0].contains("XMLSchema-instance"),
        "{:?}",
        g.warnings
    );
    assert_eq!(keys(&g.source), ["schema.xsd"]);
    // The same location written in the schema is the schema's: refused.
    dir.write(
        "named.xsd",
        br#"<xs:schema xmlns:xs="http://www.w3.org/2001/XMLSchema">
          <xs:import namespace="http://www.w3.org/2001/XMLSchema-instance"
              schemaLocation="http://www.w3.org/2001/XMLSchema-instance.xsd"/>
          <xs:element name="r" type="xs:string"/>
        </xs:schema>"#,
    );
    let mut c = Configuration::new();
    c.schema("named.xsd").module("m");
    let err = c.generate(dir.path()).err().expect("refused");
    assert!(err.contains("XMLSchema-instance.xsd"), "{err}");
}

#[cfg(unix)]
#[test]
fn a_linked_schema_directory_keeps_the_path_the_documents_spell() {
    // `schemas` is a link to a directory outside the crate; two copies of
    // the crate at different depths give the same keys and the same text.
    let base = TempDir::new("linked");
    let vendor = base.path().join("vendor-schemas");
    std::fs::create_dir_all(&vendor).expect("vendor");
    std::fs::write(
        vendor.join("common.xsd"),
        br#"<xs:schema xmlns:xs="http://www.w3.org/2001/XMLSchema">
          <xs:simpleType name="T"><xs:restriction base="xs:string"/></xs:simpleType>
        </xs:schema>"#,
    )
    .expect("common");
    let main = br#"<xs:schema xmlns:xs="http://www.w3.org/2001/XMLSchema">
      <xs:include schemaLocation="schemas/common.xsd"/>
      <xs:element name="r" type="T"/>
    </xs:schema>"#;
    let mut sources = Vec::new();
    for rel in ["a/crate", "b/x/y/crate"] {
        let krate = base.path().join(rel);
        std::fs::create_dir_all(&krate).expect("crate");
        std::fs::write(krate.join("main.xsd"), main).expect("main");
        std::os::unix::fs::symlink(&vendor, krate.join("schemas")).expect("link");
        let mut c = Configuration::new();
        c.schema("main.xsd").module("m");
        let g = c.generate(&krate).expect("generate");
        assert_eq!(keys(&g.source), ["main.xsd", "schemas/common.xsd"]);
        the_fallback_is_the_generators_set(&c, &g);
        sources.push(g.source);
    }
    assert_eq!(sources[0], sources[1]);
}

#[test]
fn a_mapped_documents_relative_include_is_keyed_under_its_url() {
    let dir = TempDir::new("maprel");
    dir.write(
        "main.xsd",
        br#"<xs:schema xmlns:xs="http://www.w3.org/2001/XMLSchema" xmlns:v="urn:v">
          <xs:import namespace="urn:v" schemaLocation="https://example.com/v/1.0/v.xsd"/>
          <xs:element name="r" type="v:T"/>
        </xs:schema>"#,
    );
    dir.write(
        "vendor/v.xsd",
        br#"<xs:schema xmlns:xs="http://www.w3.org/2001/XMLSchema" targetNamespace="urn:v">
          <xs:include schemaLocation="types.xsd"/>
        </xs:schema>"#,
    );
    dir.write(
        "vendor/types.xsd",
        br#"<xs:schema xmlns:xs="http://www.w3.org/2001/XMLSchema" targetNamespace="urn:v">
          <xs:simpleType name="T"><xs:restriction base="xs:string"/></xs:simpleType>
        </xs:schema>"#,
    );
    let mut c = Configuration::new();
    c.schema("main.xsd")
        .module("m")
        .map_location("https://example.com/v/1.0/v.xsd", "vendor/v.xsd");
    let g = c.generate(dir.path()).expect("generate");
    // The include resolves against the key of the document that names it.
    assert_eq!(
        keys(&g.source),
        [
            "https://example.com/v/1.0/types.xsd",
            "https://example.com/v/1.0/v.xsd",
            "main.xsd"
        ]
    );
    drop(dir);
    the_fallback_is_the_generators_set(&c, &g);
}

#[test]
fn a_location_to_map_is_an_absolute_uri() {
    let dir = order_tree("relfrom");
    let mut c = order_config();
    c.map_location("lib/x.xsd", "schema/common/common.xsd");
    let err = c.generate(dir.path()).err().expect("refused");
    assert!(err.contains("absolute URI"), "{err}");
}

#[test]
fn keys_resolve_dot_dot_and_dot() {
    assert_eq!(normalize_key("a/./b/../c.xsd"), "a/c.xsd");
    assert_eq!(normalize_key("../x/../../y.xsd"), "../../y.xsd");
    assert_eq!(normalize_key("./main.xsd"), "main.xsd");
}

#[test]
fn a_missing_import_is_watched_only_inside_the_crate_root() {
    let dir = TempDir::new("watch");
    let main = r#"<xs:schema xmlns:xs="http://www.w3.org/2001/XMLSchema">
      <xs:import namespace="urn:a" schemaLocation="beside.xsd"/>
      <xs:import namespace="urn:b" schemaLocation="extra/new.xsd"/>
      <xs:import namespace="urn:c" schemaLocation="lib/deeper/new.xsd"/>
      <xs:import namespace="urn:d" schemaLocation="../../../../../../../../../far.xsd"/>
      <xs:element name="r" type="xs:string"/>
    </xs:schema>"#;
    dir.write("main.xsd", main.as_bytes());
    dir.write("lib/readme.txt", b"");
    let mut c = Configuration::new();
    c.schema("main.xsd").module("m");
    let g = c.generate(dir.path()).expect("generate");
    let root = std::fs::canonicalize(dir.path()).expect("root");
    // Only `lib` (for `lib/deeper/new.xsd`); not the root, nothing above it.
    let dirs: Vec<&PathBuf> = g.watch.iter().filter(|p| p.is_dir()).collect();
    assert_eq!(dirs, [&root.join("lib")], "{:?}", g.watch);
    assert_eq!(g.warnings.len(), 4, "{:?}", g.warnings);
    let unwatched = g
        .warnings
        .iter()
        .filter(|w| w.contains("not watched"))
        .count();
    assert_eq!(unwatched, 3, "{:?}", g.warnings);
}

#[test]
fn a_mapping_to_a_missing_file_is_an_error() {
    let dir = TempDir::new("maptypo");
    dir.write(
        "main.xsd",
        br#"<xs:schema xmlns:xs="http://www.w3.org/2001/XMLSchema">
          <xs:import namespace="urn:v" schemaLocation="https://example.com/v.xsd"/>
          <xs:element name="r" type="xs:string"/>
        </xs:schema>"#,
    );
    let mut c = Configuration::new();
    c.schema("main.xsd")
        .module("m")
        .map_location("https://example.com/v.xsd", "vendor/typo.xsd");
    let err = c.generate(dir.path()).err().expect("refused");
    assert!(err.contains("no such file"), "{err}");
}

#[test]
fn the_catalogs_remote_location_after_a_missing_local_one_is_a_warning() {
    // The import names a local file that is not there; the resolver then
    // tries the catalog's location, which is remote. The schema writes no
    // remote location: a warning, as in process.
    let dir = TempDir::new("xsi_local");
    dir.write(
        "schema.xsd",
        br#"<xs:schema xmlns:xs="http://www.w3.org/2001/XMLSchema">
          <xs:import namespace="http://www.w3.org/2001/XMLSchema-instance"
              schemaLocation="lib/XMLSchema-instance.xsd"/>
          <xs:element name="r" type="xs:string"/>
        </xs:schema>"#,
    );
    let mut c = Configuration::new();
    c.schema("schema.xsd").module("m");
    let g = c.generate(dir.path()).expect("generated");
    assert!(
        g.warnings
            .iter()
            .any(|w| w.contains("lib/XMLSchema-instance.xsd") && w.contains("catalog")),
        "{:?}",
        g.warnings
    );
}

#[cfg(unix)]
#[test]
fn two_documents_one_key_through_a_link_is_an_error_naming_it() {
    // `schemas` links to `../vendor/schemas`; `schemas/inner.xsd` includes
    // `../common.xsd`, which on disk is `vendor/common.xsd`, while the crate
    // has a `common.xsd` of its own: one key, two documents.
    let base = TempDir::new("symdotdot");
    let krate = base.path().join("crate");
    let vendor = base.path().join("vendor");
    std::fs::create_dir_all(vendor.join("schemas")).expect("vendor");
    std::fs::create_dir_all(&krate).expect("crate");
    let st = |name: &str| {
        format!(
            r#"<xs:schema xmlns:xs="http://www.w3.org/2001/XMLSchema">
              <xs:simpleType name="{name}"><xs:restriction base="xs:string"/></xs:simpleType>
            </xs:schema>"#
        )
    };
    std::fs::write(krate.join("common.xsd"), st("A")).expect("a");
    std::fs::write(vendor.join("common.xsd"), st("B")).expect("b");
    std::fs::write(
        vendor.join("schemas/inner.xsd"),
        br#"<xs:schema xmlns:xs="http://www.w3.org/2001/XMLSchema">
          <xs:include schemaLocation="../common.xsd"/>
        </xs:schema>"#,
    )
    .expect("inner");
    std::fs::write(
        krate.join("main.xsd"),
        br#"<xs:schema xmlns:xs="http://www.w3.org/2001/XMLSchema">
          <xs:include schemaLocation="common.xsd"/>
          <xs:include schemaLocation="schemas/inner.xsd"/>
          <xs:element name="a" type="A"/>
        </xs:schema>"#,
    )
    .expect("main");
    std::os::unix::fs::symlink(vendor.join("schemas"), krate.join("schemas")).expect("link");
    let mut c = Configuration::new();
    c.schema("main.xsd").module("m");
    let err = c.generate(&krate).err().expect("refused");
    assert!(
        err.contains("two schema documents are named common.xsd"),
        "{err}"
    );
}
