//! The version lock of generated tables.
//!
//! A generated module starts with `const _: () = abi_check("…");`, the
//! generator's [`ABI`] followed by the XSD version of its schema. Tables are
//! only read by the interpreter of the version and sources that wrote them: a
//! module from another version, or from other sources under the same
//! version, fails to compile with a message saying so, and so does an XSD 1.1
//! module in a build without the `xsd11` feature (its fallback could not
//! validate there). The `xsd11` feature is not part of the [`ABI`]: the
//! generator always reads schemas as the `xsd11` build does, and the tables
//! of an XSD 1.0 schema are read by a build with or without it.
//!
//! The signature of [`abi_check`] and the way a generated module reaches it
//! never change, so that a module from any version gets this message rather
//! than the type errors of tables it cannot read.

/// What a generator of this build writes before the XSD version: the crate
/// version and a fingerprint of the crate's sources (set by the build
/// script).
pub const ABI: &str = concat!(
    "xsd-schema ",
    env!("CARGO_PKG_VERSION"),
    " ",
    env!("XSD_SCHEMA_PLAN_SOURCE")
);

/// The suffix of an XSD 1.0 module's ABI.
pub const XSD10: &str = " XSD 1.0";
/// The suffix of an XSD 1.1 module's ABI.
pub const XSD11: &str = " XSD 1.1";

/// Whether `a[at..]` is `b`.
const fn rest_is(a: &[u8], at: usize, b: &[u8]) -> bool {
    if a.len() < at || a.len() - at != b.len() {
        return false;
    }
    let mut i = 0;
    while i < b.len() {
        if a[at + i] != b[i] {
            return false;
        }
        i += 1;
    }
    true
}

/// Whether `a` starts with `b`.
const fn starts_with(a: &[u8], b: &[u8]) -> bool {
    if a.len() < b.len() {
        return false;
    }
    let mut i = 0;
    while i < b.len() {
        if a[i] != b[i] {
            return false;
        }
        i += 1;
    }
    true
}

/// The check every generated module runs at compile time: `abi` must be this
/// build's [`ABI`] with [`XSD10`], or with [`XSD11`] in a build with the
/// `xsd11` feature. Panics (a compile error in a constant) otherwise.
pub const fn abi_check(abi: &str) {
    let abi = abi.as_bytes();
    let own = ABI.as_bytes();
    if starts_with(abi, own) {
        if rest_is(abi, own.len(), XSD10.as_bytes()) {
            return;
        }
        if rest_is(abi, own.len(), XSD11.as_bytes()) {
            if cfg!(feature = "xsd11") {
                return;
            }
            panic!(
                "xsd-schema: these validation tables are for XSD 1.1, which needs the `xsd11` \
                 feature of the xsd-schema dependency (the one in `[dependencies]`): enable it \
                 there"
            );
        }
    }
    panic!(concat!(
        "xsd-schema: these validation tables were written by another version of xsd-schema \
         than the one this crate is built with (xsd-schema ",
        env!("CARGO_PKG_VERSION"),
        ", sources ",
        env!("XSD_SCHEMA_PLAN_SOURCE"),
        "): give the xsd-schema build dependency (the generator) and the xsd-schema \
         dependency the same version and source, then build again"
    ));
}

#[cfg(test)]
mod tests {
    use super::*;

    fn passes(abi: &str) -> bool {
        std::panic::catch_unwind(|| abi_check(abi)).is_ok()
    }

    #[test]
    fn only_this_builds_abi_passes() {
        assert!(passes(&format!("{ABI}{XSD10}")));
        assert_eq!(passes(&format!("{ABI}{XSD11}")), cfg!(feature = "xsd11"));
        assert!(!passes(ABI));
        assert!(!passes(""));
        assert!(!passes(&format!("{ABI}{XSD10} ")));
        assert!(!passes(&format!("{ABI}x{XSD10}")));
        assert!(!passes(&format!("{} {XSD10}", &ABI[..ABI.len() - 1])));
        let other = ABI.replacen(env!("CARGO_PKG_VERSION"), "0.0.0", 1);
        assert!(!passes(&format!("{other}{XSD10}")));
    }

    #[test]
    fn the_abi_names_the_version_and_a_fingerprint() {
        let rest = ABI
            .strip_prefix(concat!("xsd-schema ", env!("CARGO_PKG_VERSION"), " "))
            .expect("version");
        assert_eq!(rest.len(), 16);
        assert!(rest.bytes().all(|b| b.is_ascii_hexdigit()));
    }
}
