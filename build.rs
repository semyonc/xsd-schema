//! Build script for xsd-schema crate.
//!
//! This script configures LALRPOP to generate the XPath parser
//! when the `xsd11` feature is enabled.

fn main() {
    // With a rerun directive Cargo runs this script again only when a named
    // file changes (this one; LALRPOP names each grammar it processes), not
    // after every change to a file of the package.
    println!("cargo:rerun-if-changed=build.rs");

    // Grammars are searched under `src` only. The crate root also holds
    // `target`, where rustc creates and removes files while this script runs:
    // a search from the root (`lalrpop::process_root`) reads all of it and
    // fails when one of those files disappears under it. The generated parser
    // stays at `$OUT_DIR/xpath/parser.rs`, where `src/xpath/parser.rs`
    // includes it from.
    #[cfg(feature = "xsd11")]
    lalrpop::Configuration::new()
        .set_in_dir("src")
        .emit_rerun_directives(true)
        .process()
        .expect("Failed to process LALRPOP grammar");

    // With the `plan` feature: the fingerprint of the crate's sources that
    // the version lock of generated validation tables compares, so that
    // tables written by one copy of the crate are not read by another copy
    // under the same version.
    if std::env::var_os("CARGO_FEATURE_PLAN").is_some() {
        plan_source_fingerprint();
    }
}

/// A 64-bit FNV-1a hash of the crate's manifest, this script and every
/// source file under `src` and `assets` (Rust sources, grammars, embedded
/// schemas), in the order of their paths relative to the crate root, each
/// with its path: as `XSD_SCHEMA_PLAN_SOURCE`, in 16 hexadecimal digits.
/// Regular files only, and none whose name starts with `.` (an editor's
/// lock or backup file, which may be a link to nothing).
fn plan_source_fingerprint() {
    use std::path::{Path, PathBuf};

    fn collect(dir: &Path, out: &mut Vec<PathBuf>) {
        let Ok(entries) = std::fs::read_dir(dir) else {
            return;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if entry.file_name().to_string_lossy().starts_with('.') {
                continue;
            }
            if path.is_dir() {
                collect(&path, out);
            } else if path.is_file()
                && matches!(
                    path.extension().and_then(|e| e.to_str()),
                    Some("rs" | "lalrpop" | "xsd")
                )
            {
                out.push(path);
            }
        }
    }

    let root = PathBuf::from(std::env::var_os("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR"));
    let mut files = vec![root.join("Cargo.toml"), root.join("build.rs")];
    println!("cargo:rerun-if-changed=Cargo.toml");
    for dir in ["src", "assets"] {
        collect(&root.join(dir), &mut files);
        println!("cargo:rerun-if-changed={dir}");
    }
    let mut keyed: Vec<(String, PathBuf)> = files
        .into_iter()
        .filter_map(|p| {
            let rel = p.strip_prefix(&root).ok()?;
            let key: Vec<String> = rel
                .components()
                .map(|c| c.as_os_str().to_string_lossy().into_owned())
                .collect();
            Some((key.join("/"), p))
        })
        .collect();
    keyed.sort();
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    let mut eat = |bytes: &[u8]| {
        for &b in bytes {
            h = (h ^ u64::from(b)).wrapping_mul(0x0000_0100_0000_01b3);
        }
    };
    for (key, path) in &keyed {
        // A file the compiler cannot read either is no source of this build.
        let Ok(content) = std::fs::read(path) else {
            continue;
        };
        eat(key.as_bytes());
        eat(&[0]);
        eat(&(content.len() as u64).to_le_bytes());
        eat(&content);
    }
    println!("cargo:rustc-env=XSD_SCHEMA_PLAN_SOURCE={h:016x}");
}
