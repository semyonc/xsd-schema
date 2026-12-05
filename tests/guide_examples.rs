//! The guide `doc/GENERATED_VALIDATION.md` and the fixture crate
//! `tests/codegen-fixture` say the same thing.
//!
//! The guide's examples of a generated module's functions cannot be doctests
//! of this crate (they need a module a build script wrote), so the fixture
//! holds them: each Rust block the guide marks as compiled in a fixture file
//! must be in that file as the guide writes it, where the fixture's tests
//! compile and run it, and each output the guide shows for such a file must be
//! in it too (the file's tests compare it with what the module answers). The
//! blocks the guide only shows (the manifests, the `include_validator!` lines,
//! the build scripts' settings) must agree with the fixture's own files. The
//! output of a failing build is checked by `tests/codegen_fixture.rs`.

use std::path::Path;

fn read(rel: &str) -> String {
    std::fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join(rel))
        .unwrap_or_else(|e| panic!("{rel}: {e}"))
}

/// The blocks of `lang` that follow `mark` in `guide`.
fn marked(guide: &str, mark: &str, lang: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut rest = guide;
    let open = format!("\n```{lang}\n");
    while let Some(at) = rest.find(mark) {
        rest = &rest[at + mark.len()..];
        let body = rest
            .strip_prefix(open.as_str())
            .unwrap_or_else(|| panic!("a {lang} block right after {mark}"));
        let end = body.find("```\n").expect("the block ends");
        out.push(body[..end].to_string());
        rest = &body[end..];
    }
    out
}

/// The fixture files that hold the guide's examples, with the number of Rust
/// blocks and shown outputs the guide marks for each.
const FILES: [(&str, usize, usize); 2] = [("guide.rs", 5, 2), ("guide_v11.rs", 1, 1)];

#[test]
fn every_marked_block_and_output_is_in_the_fixture_as_written() {
    let guide = read("doc/GENERATED_VALIDATION.md");
    for (file, rust, text) in FILES {
        let fixture = read(&format!("tests/codegen-fixture/tests/{file}"));
        let code = marked(
            &guide,
            &format!(
                "<!-- compiled and run in the fixture: tests/codegen-fixture/tests/{file} -->"
            ),
            "rust ignore",
        );
        let shown = marked(
            &guide,
            &format!("<!-- shown; the fixture's tests/{file} checks it -->"),
            "text",
        );
        assert_eq!((code.len(), shown.len()), (rust, text), "{file}");
        for block in code.iter().chain(&shown) {
            assert!(
                fixture.contains(block.as_str()),
                "not in {file} as the guide writes it:\n{block}"
            );
        }
        // The file holds the guide's blocks first, and its own code after
        // them: every line before its first own item is in a block, or is the
        // file's header.
        let own = fixture
            .find("\n/// What ")
            .unwrap_or_else(|| panic!("{file}: the shown outputs' constants"));
        for line in fixture[..own].lines() {
            let in_block = code.iter().any(|b| b.lines().any(|l| l == line));
            assert!(
                in_block
                    || line.is_empty()
                    || line.starts_with("//!")
                    || line.starts_with("#![cfg(")
                    || line.starts_with("use xsd_schema_codegen_fixture::")
                    || line == "use xsd_schema::plan::ValidateError;",
                "{file}: a line before the tests that the guide does not show: {line}"
            );
        }
    }
}

#[test]
fn the_blocks_the_guide_only_shows_agree_with_the_fixture() {
    let guide = read("doc/GENERATED_VALIDATION.md");
    let manifest = read("tests/codegen-fixture/Cargo.toml");
    let modules = read("tests/codegen-fixture/modules.rs");
    let lib = read("tests/codegen-fixture/src/lib.rs");
    // The manifests: `plan` (and `xsd11` for an XSD 1.1 schema) on the
    // dependency, `codegen` on the build dependency, as the fixture has them.
    let dep = "[dependencies]\nxsd-schema = { version = \"0.4\", features = [\"plan\"] }";
    let dep11 =
        "[dependencies]\nxsd-schema = { version = \"0.4\", features = [\"plan\", \"xsd11\"] }";
    let build =
        "[build-dependencies]\nxsd-schema = { version = \"0.4\", features = [\"codegen\"] }";
    assert!(guide.contains(&format!("{dep}\n\n{build}")));
    assert!(guide.contains(&format!("{dep11}\n\n{build}")));
    assert!(manifest
        .contains("[dependencies]\nxsd-schema = { path = \"../..\", features = [\"plan\"] }"));
    assert!(manifest.contains("xsd11 = [\"xsd-schema/xsd11\""));
    assert!(manifest.contains(
        "[build-dependencies]\nxsd-schema = { path = \"../..\", features = [\"codegen\"] }"
    ));
    // The build scripts' settings are the fixture's modules: the order schema
    // with its mapping and root, the wide schema, the XSD 1.1 schema.
    for setting in [
        ".schema(\"schemas/order/main/order.xsd\")",
        "\"https://example.com/fixture/vendor.xsd\",\n            \"schemas/vendor/vendor.xsd\",",
        ".root(\"urn:fixture:order\", \"order\")",
        ".schema(\"schemas/wide.xsd\")",
        ".schema(\"schemas/v11/v11.xsd\")\n        .xsd_version(xsd_schema::XsdVersion::V1_1)",
    ] {
        assert!(guide.contains(setting), "{setting}");
    }
    for setting in [
        "name: \"order\",\n        schemas: &[\"schemas/order/main/order.xsd\"],\n        roots: &[(\"urn:fixture:order\", \"order\")],",
        "\"https://example.com/fixture/vendor.xsd\",\n            \"schemas/vendor/vendor.xsd\",",
        "name: \"wide\",\n        schemas: &[\"schemas/wide.xsd\"],",
        "name: \"v11\",\n        schemas: &[\"schemas/v11/v11.xsd\"],",
    ] {
        assert!(modules.contains(setting), "{setting}");
    }
    // The macro lines.
    assert!(guide.contains("```rust ignore\nxsd_schema::include_validator!(pub order);\n```"));
    assert!(guide.contains(
        "```rust ignore\nxsd_schema::include_validator!(pub order);\nxsd_schema::include_validator!(pub wide);\n```"
    ));
    for module in ["order", "wide", "v11"] {
        assert!(
            lib.contains(&format!("    pub {module}\n);")),
            "include_validator!(pub {module})"
        );
    }
}
