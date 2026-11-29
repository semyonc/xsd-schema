//! The guide `doc/GENERATED_VALIDATION.md` and the fixture crate
//! `tests/codegen-fixture` say the same thing.
//!
//! The guide's examples of a generated module's functions cannot be doctests
//! of this crate (they need a module a build script wrote), so the fixture
//! holds them: each block the guide marks with
//! `<!-- the fixture: tests/codegen-fixture/tests/guide.rs -->` must be in
//! that file as the guide writes it, where the fixture's tests compile and
//! run it. The blocks the guide only shows (the manifest, `build.rs`, the
//! macro line) must agree with the fixture's own files.

use std::path::Path;

const MARK: &str = "<!-- the fixture: tests/codegen-fixture/tests/guide.rs -->";

fn read(rel: &str) -> String {
    std::fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join(rel))
        .unwrap_or_else(|e| panic!("{rel}: {e}"))
}

/// The code blocks that follow `MARK` in `guide`.
fn marked_blocks(guide: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut rest = guide;
    while let Some(at) = rest.find(MARK) {
        rest = &rest[at + MARK.len()..];
        let open = rest
            .strip_prefix("\n```rust,ignore\n")
            .expect("a rust,ignore block right after the mark");
        let end = open.find("```\n").expect("the block ends");
        out.push(open[..end].to_string());
        rest = &open[end..];
    }
    out
}

#[test]
fn every_marked_block_is_in_the_fixture_as_written() {
    let guide = read("doc/GENERATED_VALIDATION.md");
    let fixture = read("tests/codegen-fixture/tests/guide.rs");
    let blocks = marked_blocks(&guide);
    assert_eq!(blocks.len(), 3);
    for block in &blocks {
        assert!(
            fixture.contains(block.as_str()),
            "not in the fixture as the guide writes it:\n{block}"
        );
    }
    // And the fixture's file holds those blocks and its tests, nothing the
    // guide does not show: every line before its tests is in a block, or is
    // the module's own header.
    let code = &fixture[..fixture.find("\nfn document(").expect("the tests")];
    for line in code.lines() {
        let shown = blocks.iter().any(|b| b.lines().any(|l| l == line));
        assert!(
            shown
                || line.is_empty()
                || line.starts_with("//!")
                || line.starts_with("use xsd_schema_codegen_fixture::"),
            "a line of the fixture the guide does not show: {line}"
        );
    }
}

#[test]
fn the_blocks_the_guide_only_shows_agree_with_the_fixture() {
    let guide = read("doc/GENERATED_VALIDATION.md");
    let manifest = read("tests/codegen-fixture/Cargo.toml");
    let modules = read("tests/codegen-fixture/modules.rs");
    let lib = read("tests/codegen-fixture/src/lib.rs");
    // The manifest: `plan` on the dependency, `codegen` on the build
    // dependency.
    assert!(
        guide.contains("[dependencies]\nxsd-schema = { version = \"0.4\", features = [\"plan\"] }")
    );
    assert!(guide.contains(
        "[build-dependencies]\nxsd-schema = { version = \"0.4\", features = [\"codegen\"] }"
    ));
    assert!(manifest
        .contains("[dependencies]\nxsd-schema = { path = \"../..\", features = [\"plan\"] }"));
    assert!(manifest.contains(
        "[build-dependencies]\nxsd-schema = { path = \"../..\", features = [\"codegen\"] }"
    ));
    // `build.rs`: the fixture's `order` module, from the same schema.
    assert!(guide.contains(".schema(\"schemas/order/main/order.xsd\")\n        .module(\"order\")"));
    assert!(
        modules.contains("name: \"order\",\n        schemas: &[\"schemas/order/main/order.xsd\"],")
    );
    // The macro line.
    assert!(guide.contains("xsd_schema::include_validator!(pub order);"));
    assert!(lib.contains("xsd_schema::include_validator!(") && lib.contains("    pub order\n);"));
}
