//! The generated-validation fixture (`tests/codegen-fixture`), built with
//! Cargo the way a crate that uses the generator is built.
//!
//! Each test copies the fixture to a directory of its own under Cargo's
//! temporary directory for tests, points its path dependencies at this crate
//! (or at a changed copy of it), and runs Cargo there, offline. They take
//! minutes, so they are ignored by default:
//!
//! ```text
//! cargo test --features codegen --test codegen_fixture -- --ignored
//! ```
//!
//! Two more run only when asked: `XSD_SCHEMA_FIXTURE_TARGET=<triple>` builds
//! the fixture for that target, and `XSD_SCHEMA_FIXTURE_TOOLCHAIN=<name>`
//! builds and tests it with that toolchain (through `rustup run`).

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

const FIXTURE: &str = "tests/codegen-fixture";
const EXAMPLE: &str = "examples/generated-validation";
const PACKAGE: &str = "xsd-schema-codegen-fixture";

fn crate_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
}

/// A directory of this test's own, empty.
fn work(name: &str) -> PathBuf {
    let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR"))
        .join("codegen-fixture")
        .join(name);
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("work dir");
    dir
}

/// The target directory of a fixture copy: its own, next to it. (Cargo
/// names a root package's build directories by its path relative to its
/// workspace, so two copies in one target directory would share them.)
fn target_of(fixture: &Path) -> PathBuf {
    fixture.with_file_name(format!(
        "{}-target",
        fixture.file_name().expect("name").to_string_lossy()
    ))
}

fn copy_dir(from: &Path, to: &Path, skip: &[&str]) {
    std::fs::create_dir_all(to).expect("mkdir");
    for entry in std::fs::read_dir(from).expect("read_dir") {
        let entry = entry.expect("entry");
        let name = entry.file_name();
        if skip.iter().any(|s| name == *s) {
            continue;
        }
        let path = entry.path();
        if path.is_dir() {
            copy_dir(&path, &to.join(&name), &[]);
        } else {
            std::fs::copy(&path, to.join(&name)).expect("copy");
        }
    }
}

/// A copy of the fixture in `dir`, its dependencies at this crate; `edit`
/// may change the manifest further.
fn fixture_copy(dir: &Path, edit: impl Fn(String) -> String) -> PathBuf {
    fixture_copy_on(dir, &crate_root(), edit)
}

/// [`fixture_copy`] with its dependencies at the crate at `xsd_schema`.
fn fixture_copy_on(dir: &Path, xsd_schema: &Path, edit: impl Fn(String) -> String) -> PathBuf {
    let to = dir.join("fixture");
    copy_dir(&crate_root().join(FIXTURE), &to, &["target", "Cargo.lock"]);
    let manifest = std::fs::read_to_string(to.join("Cargo.toml")).expect("manifest");
    let manifest = manifest.replace(
        "path = \"../..\"",
        &format!("path = {:?}", xsd_schema.to_string_lossy()),
    );
    std::fs::write(to.join("Cargo.toml"), edit(manifest)).expect("manifest");
    // The versions of this crate's lockfile, so that the build is offline.
    std::fs::copy(crate_root().join("Cargo.lock"), to.join("Cargo.lock")).expect("lockfile");
    to
}

/// A copy of the sample project (`examples/generated-validation`) in `dir`,
/// its dependencies at this crate, with this crate's lockfile so that the
/// build is offline.
fn example_copy(dir: &Path) -> PathBuf {
    let to = dir.join("example");
    copy_dir(&crate_root().join(EXAMPLE), &to, &["target", "Cargo.lock"]);
    let manifest = std::fs::read_to_string(to.join("Cargo.toml")).expect("manifest");
    let manifest = manifest.replace(
        "path = \"../..\"",
        &format!("path = {:?}", crate_root().to_string_lossy()),
    );
    std::fs::write(to.join("Cargo.toml"), manifest).expect("manifest");
    std::fs::copy(crate_root().join("Cargo.lock"), to.join("Cargo.lock")).expect("lockfile");
    to
}

/// Run Cargo in `dir`.
fn cargo(dir: &Path, toolchain: Option<&str>, args: &[&str]) -> Output {
    let mut cmd = match toolchain {
        Some(t) => {
            let mut c = Command::new("rustup");
            c.args(["run", t, "cargo"]);
            c
        }
        None => Command::new(std::env::var_os("CARGO").unwrap_or_else(|| "cargo".into())),
    };
    // `--offline` after the subcommand, before any `--`.
    cmd.current_dir(dir)
        .arg(args[0])
        .arg("--offline")
        .args(&args[1..])
        .env("CARGO_TARGET_DIR", target_of(dir))
        .env_remove("CARGO_MANIFEST_DIR")
        .env_remove("OUT_DIR");
    if toolchain.is_some() {
        cmd.env_remove("RUSTUP_TOOLCHAIN").env_remove("CARGO");
    }
    cmd.output().expect("run cargo")
}

fn text(o: &Output) -> String {
    format!(
        "{}{}",
        String::from_utf8_lossy(&o.stdout),
        String::from_utf8_lossy(&o.stderr)
    )
}

#[track_caller]
fn ok(o: Output) -> String {
    let t = text(&o);
    assert!(o.status.success(), "cargo failed:\n{t}");
    t
}

/// The build script's output directory of the fixture at `fixture`, from a
/// build with JSON messages.
fn out_dir(fixture: &Path, json: &str) -> PathBuf {
    let marker = format!("{}#{PACKAGE}", fixture.to_string_lossy());
    for line in json.lines() {
        if !line.contains("\"reason\":\"build-script-executed\"") || !line.contains(&marker) {
            continue;
        }
        let start = line.find("\"out_dir\":\"").expect("out_dir") + "\"out_dir\":\"".len();
        let rest = &line[start..];
        let end = rest.find('"').expect("end");
        return PathBuf::from(rest[..end].replace("\\\\", "\\"));
    }
    panic!("no build-script-executed message for {marker}:\n{json}");
}

fn build_json(fixture: &Path, extra: &[&str]) -> PathBuf {
    let mut args = vec!["build", "--message-format=json"];
    args.extend_from_slice(extra);
    let out = ok(cargo(fixture, None, &args));
    out_dir(fixture, &out)
}

/// The generated files of an output directory, by name.
fn generated(dir: &Path) -> Vec<(String, Vec<u8>)> {
    let mut files: Vec<(String, Vec<u8>)> = std::fs::read_dir(dir)
        .expect("out dir")
        .map(|e| e.expect("entry").path())
        .filter(|p| p.is_file())
        .map(|p| {
            (
                p.file_name().expect("name").to_string_lossy().into_owned(),
                std::fs::read(&p).expect("read"),
            )
        })
        .collect();
    files.sort();
    files
}

/// The fixture's own tests (emitted tables against the in-process plan,
/// embedded documents, answers on documents and mutants; the module's
/// functions against the dynamic validator, the tables read by many threads
/// at once) and clippy, in both feature configurations: the generator
/// (`codegen`, so `xsd11`) with a dependency that has `plan` alone, and with
/// one that has `plan` and `xsd11`. The build has the dependency as
/// declared; the tests add `plan-build` for the plans they compare with.
#[test]
#[ignore = "runs Cargo on the fixture (minutes)"]
fn the_fixture_builds_from_clean_and_matches_the_in_process_plans() {
    let dir = work("t4");
    let fixture = fixture_copy(&dir, |m| m);
    for (features, functions) in [(&[][..], 5), (&["--features", "xsd11"][..], 6)] {
        let mut args = vec!["build"];
        args.extend_from_slice(features);
        ok(cargo(&fixture, None, &args));
        let mut args = vec!["test"];
        args.extend_from_slice(features);
        let out = ok(cargo(&fixture, None, &args));
        assert!(out.contains("test result: ok. 6 passed"), "{out}");
        let functions = format!("test result: ok. {functions} passed");
        assert!(out.contains(&functions), "{out}");
        // The guide's examples (`tests/guide.rs`; `tests/guide_v11.rs` with
        // the XSD 1.1 module).
        assert!(out.contains("test result: ok. 7 passed"), "{out}");
        if !features.is_empty() {
            assert!(out.contains("test result: ok. 1 passed"), "{out}");
        }
        let mut args = vec!["clippy", "--all-targets"];
        args.extend_from_slice(features);
        args.extend_from_slice(&["--", "-D", "warnings"]);
        ok(cargo(&fixture, None, &args));
    }
}

/// Two copies in two directories write the same bytes, and no path.
#[test]
#[ignore = "runs Cargo on the fixture (minutes)"]
fn two_directories_give_byte_identical_output_without_a_path() {
    let dir = work("t5");
    let a = fixture_copy(&dir.join("a"), |m| m);
    let b = fixture_copy(&dir.join("b"), |m| m);
    for features in [&[][..], &["--features", "xsd11"][..]] {
        let out_a = build_json(&a, features);
        let out_b = build_json(&b, features);
        assert_ne!(out_a, out_b);
        let (ga, gb) = (generated(&out_a), generated(&out_b));
        assert!(ga.len() >= 4, "{ga:?}");
        assert_eq!(
            ga.iter().map(|(n, _)| n).collect::<Vec<_>>(),
            gb.iter().map(|(n, _)| n).collect::<Vec<_>>()
        );
        for ((name, x), (_, y)) in ga.iter().zip(&gb) {
            assert!(x == y, "{name} differs between the two directories");
            if !name.ends_with(".rs") {
                continue;
            }
            let source = String::from_utf8_lossy(x);
            let home = std::env::var("HOME").unwrap_or_else(|_| "/nonexistent-home".into());
            for p in [
                a.to_string_lossy().into_owned(),
                b.to_string_lossy().into_owned(),
                crate_root().to_string_lossy().into_owned(),
                target_of(&a).to_string_lossy().into_owned(),
                target_of(&b).to_string_lossy().into_owned(),
                home,
            ] {
                assert!(!source.contains(&p), "{name} names {p}");
            }
            for pattern in ["/Users/", "/home/", "/private/", "/tmp/", ":\\\\", "file:"] {
                assert!(!source.contains(pattern), "{name} names a path ({pattern})");
            }
        }
    }
}

fn touch_append(path: &Path, text: &str) {
    // Past the build's start time, whatever the file system's resolution.
    std::thread::sleep(std::time::Duration::from_millis(1100));
    let mut content = std::fs::read(path).expect("read");
    content.extend_from_slice(text.as_bytes());
    std::fs::write(path, content).expect("write");
}

fn build_script_ran(out: &str) -> bool {
    out.lines().any(|l| {
        l.contains("Running")
            && l.contains(&format!("{PACKAGE}-"))
            && l.contains("build-script-build")
    })
}

/// A changed schema document (imported, or read through a mapping) runs the
/// build script again; an unchanged tree and a changed instance document do
/// not.
#[test]
#[ignore = "runs Cargo on the fixture (minutes)"]
fn a_changed_document_rebuilds_and_nothing_else_does() {
    let dir = work("rerun");
    let fixture = fixture_copy(&dir, |m| m);
    let out = build_json(&fixture, &[]);
    let before = std::fs::read(out.join("order.rs")).expect("order.rs");

    let again = ok(cargo(&fixture, None, &["build", "-v"]));
    assert!(
        !build_script_ran(&again),
        "an unchanged tree ran the build script:\n{again}"
    );
    assert!(again.contains(&format!("Fresh {PACKAGE}")), "{again}");

    touch_append(&fixture.join("documents/order-valid-1.xml"), "\n");
    let doc = ok(cargo(&fixture, None, &["build", "-v"]));
    assert!(
        !build_script_ran(&doc),
        "an instance document ran the build script:\n{doc}"
    );

    touch_append(
        &fixture.join("schemas/order/common/common.xsd"),
        "<!-- changed -->\n",
    );
    let changed = ok(cargo(&fixture, None, &["build", "-v"]));
    assert!(
        build_script_ran(&changed),
        "an imported document did not rebuild:\n{changed}"
    );
    let after = std::fs::read(out.join("order.rs")).expect("order.rs");
    assert_ne!(before, after);
    let header = |b: &[u8]| {
        String::from_utf8_lossy(b)
            .lines()
            .nth(1)
            .map(str::to_string)
    };
    assert_ne!(
        header(&before),
        header(&after),
        "the schema hash follows the documents"
    );

    touch_append(
        &fixture.join("schemas/vendor/vendor.xsd"),
        "<!-- changed -->\n",
    );
    let mapped = ok(cargo(&fixture, None, &["build", "-v"]));
    assert!(
        build_script_ran(&mapped),
        "a mapped document did not rebuild:\n{mapped}"
    );

    let last = ok(cargo(&fixture, None, &["build", "-v"]));
    assert!(!build_script_ran(&last), "{last}");
}

/// A copy of this crate in `dir`, enough to build it as a dependency, with
/// `edit` applied to its manifest and `lib_suffix` appended to `src/lib.rs`.
fn crate_copy(dir: &Path, edit: impl Fn(String) -> String, lib_suffix: &str) -> PathBuf {
    let to = dir.join("xsd-schema");
    for sub in ["src", "assets", "doc"] {
        copy_dir(&crate_root().join(sub), &to.join(sub), &[]);
    }
    std::fs::copy(crate_root().join("build.rs"), to.join("build.rs")).expect("build.rs");
    // The manifest without its test, bench and example targets.
    let manifest = std::fs::read_to_string(crate_root().join("Cargo.toml")).expect("manifest");
    let mut out = String::new();
    let mut skip = false;
    for line in manifest.lines() {
        if line.starts_with('[') {
            skip = matches!(line, "[[test]]" | "[[bench]]" | "[[example]]");
        }
        if !skip {
            out.push_str(line);
            out.push('\n');
        }
    }
    std::fs::write(to.join("Cargo.toml"), edit(out)).expect("manifest");
    let lib = to.join("src/lib.rs");
    let mut source = std::fs::read_to_string(&lib).expect("lib.rs");
    source.push_str(lib_suffix);
    std::fs::write(&lib, source).expect("lib.rs");
    to
}

/// A copy of the fixture whose dependency is the crate at `runtime`; its
/// generator, this crate, is renamed (Cargo takes one path per dependency
/// name), and it has no dev-dependencies.
fn fixture_against(dir: &Path, runtime: &Path) -> PathBuf {
    let runtime = runtime.to_string_lossy().into_owned();
    let fixture = fixture_copy(dir, |m| {
        let mut out = String::new();
        let mut section = String::new();
        for line in m.lines() {
            if line.starts_with('[') {
                section = line.to_string();
            }
            match section.as_str() {
                "[dev-dependencies]" => continue,
                "[dependencies]" if line.starts_with("xsd-schema =") => {
                    out.push_str(&format!(
                        "xsd-schema = {{ path = {runtime:?}, features = [\"plan\"] }}\n"
                    ));
                    continue;
                }
                "[build-dependencies]" if line.starts_with("xsd-schema =") => {
                    out.push_str(&line.replacen(
                        "xsd-schema = {",
                        "xsd-schema-generator = { package = \"xsd-schema\",",
                        1,
                    ));
                    out.push('\n');
                    continue;
                }
                _ => {}
            }
            out.push_str(line);
            out.push('\n');
        }
        out
    });
    let build = fixture.join("build.rs");
    let script = std::fs::read_to_string(&build).expect("build.rs");
    std::fs::write(
        &build,
        script.replace("xsd_schema::", "xsd_schema_generator::"),
    )
    .expect("build.rs");
    fixture
}

#[track_caller]
fn fails_with(o: Output, message: &str) {
    let t = text(&o);
    assert!(!o.status.success(), "the build passed:\n{t}");
    assert!(t.contains(message), "expected {message:?} in:\n{t}");
}

/// The guide's first build script (`doc/GENERATED_VALIDATION.md`, "A project
/// from start to end"), as a crate's own `build.rs`: its first `rust no_run`
/// block without the lines rustdoc hides.
fn the_guides_build_script(guide: &str) -> String {
    let start = guide.find("```rust no_run\n").expect("a build script") + "```rust no_run\n".len();
    let end = start + guide[start..].find("```\n").expect("its end");
    guide[start..end]
        .lines()
        .filter(|l| !l.starts_with("# "))
        .map(|l| format!("{l}\n"))
        .collect()
}

/// The guide's build script, run as the build script of a copy of the fixture
/// whose schema has a pattern that is not an XSD regular expression, fails
/// with the message the guide shows ("When the build fails"); the same script
/// on the fixture as it is builds.
#[test]
#[ignore = "runs Cargo on the fixture (minutes)"]
fn the_guides_build_script_fails_as_the_guide_shows() {
    let guide =
        std::fs::read_to_string(crate_root().join("doc/GENERATED_VALIDATION.md")).expect("guide");
    let dir = work("guide-build");
    let fixture = fixture_copy(&dir, |m| m);
    std::fs::write(fixture.join("build.rs"), the_guides_build_script(&guide)).expect("build.rs");
    std::fs::write(
        fixture.join("src/lib.rs"),
        "xsd_schema::include_validator!(pub order);\n",
    )
    .expect("lib.rs");
    ok(cargo(&fixture, None, &["build"]));
    let common = fixture.join("schemas/order/common/common.xsd");
    let schema = std::fs::read_to_string(&common).expect("common.xsd");
    assert!(schema.contains("[A-Z]{2}\\d{3}\""));
    std::fs::write(
        &common,
        schema.replace("[A-Z]{2}\\d{3}\"", "[A-Z]{2}\\d{3}+?\""),
    )
    .expect("write");
    // The line the guide shows, with the crate's directory for `…/orders`.
    let mark = "<!-- shown; the test the_guides_build_script_fails_as_the_guide_shows";
    let shown = &guide[guide.find(mark).expect("the shown failure")..];
    let line = shown
        .lines()
        .find(|l| l.starts_with("  Error: "))
        .expect("the error line")
        .trim_start();
    let root = std::fs::canonicalize(&fixture).expect("canonical");
    let expected = line.replace("…/orders", &root.to_string_lossy());
    let out = cargo(&fixture, None, &["build"]);
    fails_with(out, &expected);
}

const ANOTHER_VERSION: &str = "written by another version of xsd-schema";

/// Tables written by one version and compiled against another: the
/// intended message, nothing else first.
#[test]
#[ignore = "runs Cargo on the fixture and a copy of this crate (minutes)"]
fn tables_of_another_version_do_not_compile() {
    let dir = work("version");
    let version = format!("version = {:?}", env!("CARGO_PKG_VERSION"));
    let other = crate_copy(
        &dir,
        |m| m.replacen(&version, "version = \"0.99.0\"", 1),
        "",
    );
    // An editor's lock file, a link to nothing, among the sources: the
    // fingerprint of the sources passes it by.
    #[cfg(unix)]
    std::os::unix::fs::symlink("nobody@host.1:2", other.join("src/plan/.#emit.rs"))
        .expect("lock file");
    let fixture = fixture_against(&dir, &other);
    let out = cargo(&fixture, None, &["build"]);
    let t = text(&out);
    fails_with(out, ANOTHER_VERSION);
    let first = t
        .lines()
        .find(|l| l.starts_with("error"))
        .unwrap_or_default();
    assert!(
        first.contains("E0080") || first.contains("evaluat"),
        "first error: {first}\n{t}"
    );
}

/// The same version from other sources is another build of the crate: its
/// generator writes another fingerprint, which the lock refuses (see the
/// version lock's own tests). Cargo does not put two path copies of one
/// version in one build, so the two are built apart here.
#[test]
#[ignore = "runs Cargo on the fixture and a copy of this crate (minutes)"]
fn other_sources_under_the_same_version_write_another_fingerprint() {
    let abi = |fixture: &Path| -> String {
        let out = build_json(fixture, &[]);
        let source = std::fs::read_to_string(out.join("wide.rs")).expect("wide.rs");
        let line = source
            .lines()
            .find(|l| l.contains("abi_check("))
            .expect("abi_check")
            .to_string();
        line
    };
    let dir = work("sources");
    let ours = abi(&fixture_copy(&dir.join("ours"), |m| m));
    let other = crate_copy(&dir, |m| m, "\n// Another copy of the sources.\n");
    let theirs = abi(&fixture_copy_on(&dir.join("theirs"), &other, |m| m));
    let version = format!("\"xsd-schema {} ", env!("CARGO_PKG_VERSION"));
    assert!(
        ours.contains(&version) && theirs.contains(&version),
        "{ours}\n{theirs}"
    );
    assert_ne!(ours, theirs);
}

/// An XSD 1.1 module in a build whose dependency lacks `xsd11` (the
/// generator has it, as `codegen` always does).
#[test]
#[ignore = "runs Cargo on the fixture (minutes)"]
fn xsd11_tables_need_the_feature_in_the_dependency() {
    let dir = work("xsd11");
    let fixture = fixture_copy(&dir, |m| m);
    fails_with(
        cargo(&fixture, None, &["build", "--features", "v11-module"]),
        "these validation tables are for XSD 1.1",
    );
}

/// A schema whose `pattern` is not an XSD regular expression fails the build
/// script with the schema's error, whatever the dependency's `xsd11` setting:
/// the generator reads it as the `xsd11` build does. (A build without `xsd11`
/// accepts both patterns as its validator's own; a plan built there would
/// answer for a schema an `xsd11` build refuses.)
#[test]
#[ignore = "runs Cargo on the fixture (minutes)"]
fn a_pattern_that_is_no_xsd_regular_expression_fails_the_build_script() {
    let dir = work("bad-pattern");
    let fixture = fixture_copy(&dir, |m| m);
    let modules = fixture.join("modules.rs");
    let list = std::fs::read_to_string(&modules).expect("modules.rs");
    let end = list.rfind("];").expect("end of MODULES");
    let entry = "    Module {
        name: \"bad_pattern\",
        schemas: &[\"schemas/bad-pattern.xsd\"],
        roots: &[],
        maps: &[],
        xsd11: false,
        report: false,
        documents: &[],
    },
";
    std::fs::write(&modules, format!("{}{entry}{}", &list[..end], &list[end..]))
        .expect("modules.rs");
    for pattern in [r"([0-9]+?)([\w]+?)", "(?:..)*a"] {
        std::fs::write(
            fixture.join("schemas/bad-pattern.xsd"),
            format!(
                r#"<xs:schema xmlns:xs="http://www.w3.org/2001/XMLSchema">
  <xs:element name="r">
    <xs:simpleType>
      <xs:restriction base="xs:string"><xs:pattern value="{pattern}"/></xs:restriction>
    </xs:simpleType>
  </xs:element>
</xs:schema>
"#
            ),
        )
        .expect("schema");
        for features in [&[][..], &["--features", "xsd11"][..]] {
            let mut args = vec!["build"];
            args.extend_from_slice(features);
            fails_with(
                cargo(&fixture, None, &args),
                &format!("invalid pattern regex '{pattern}'"),
            );
        }
    }
}

/// A build for another target (`XSD_SCHEMA_FIXTURE_TARGET`): the tables are
/// source, so they compile for any target.
#[test]
#[ignore = "runs Cargo on the fixture (minutes)"]
fn the_fixture_builds_for_another_target() {
    let Ok(target) = std::env::var("XSD_SCHEMA_FIXTURE_TARGET") else {
        eprintln!("skipped: XSD_SCHEMA_FIXTURE_TARGET is not set");
        return;
    };
    let dir = work("cross");
    let fixture = fixture_copy(&dir, |m| m);
    for features in [&[][..], &["--features", "xsd11"][..]] {
        let mut args = vec!["build", "--lib", "--target", target.as_str()];
        args.extend_from_slice(features);
        ok(cargo(&fixture, None, &args));
    }
}

/// The fixture's build and tests with another toolchain
/// (`XSD_SCHEMA_FIXTURE_TOOLCHAIN`, such as the minimum supported version).
#[test]
#[ignore = "runs Cargo on the fixture (minutes)"]
fn the_fixture_builds_and_passes_with_another_toolchain() {
    let Ok(toolchain) = std::env::var("XSD_SCHEMA_FIXTURE_TOOLCHAIN") else {
        eprintln!("skipped: XSD_SCHEMA_FIXTURE_TOOLCHAIN is not set");
        return;
    };
    let dir = work("toolchain");
    let fixture = fixture_copy(&dir, |m| m);
    for features in [&[][..], &["--features", "xsd11"][..]] {
        let mut args = vec!["test"];
        args.extend_from_slice(features);
        let out = ok(cargo(&fixture, Some(&toolchain), &args));
        assert!(out.contains("test result: ok. 6 passed"), "{out}");
    }
}

/// The sample project of `examples/generated-validation` builds and runs as
/// its README says: the tables answer its valid order, its invalid order gets
/// the dynamic validator's three errors and a failing exit status, and the
/// README shows the lines the program prints.
#[test]
#[ignore = "runs Cargo on the example (minutes)"]
fn the_example_project_builds_and_runs_as_its_readme_says() {
    let dir = work("example");
    let example = example_copy(&dir);
    let all = cargo(&example, None, &["run", "--quiet"]);
    let printed = text(&all).replace(&format!("{}/", example.to_string_lossy()), "");
    assert!(
        !all.status.success(),
        "an invalid order: a failing status\n{printed}"
    );
    let readme = std::fs::read_to_string(example.join("README.md")).expect("README");
    let start = readme
        .find("orders/valid.xml: valid")
        .expect("the shown output");
    let shown = &readme[start..start + readme[start..].find("```").expect("its end")];
    assert_eq!(shown.lines().count(), 6, "{shown}");
    for line in shown.lines() {
        assert!(printed.contains(line), "not printed: {line}\n{printed}");
    }
    let valid = ok(cargo(
        &example,
        None,
        &["run", "--quiet", "--", "orders/valid.xml"],
    ));
    assert!(
        valid.contains("orders/valid.xml: valid (answered by the generated tables)"),
        "{valid}"
    );
}
