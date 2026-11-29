//! A pattern facet matches the whole value against the whole regular
//! expression, and `^` and `$` outside a character class are ordinary
//! characters, in every build and under both versions.
//!
//! XSD 1.0 Part 2 Appendix F: "\[1\] regExp ::= branch ( '|' branch )*",
//! "\[2\] branch ::= piece*", "\[10\] Char ::= \[^.\\?*+()|#x5B#x5D\]", and
//! "the regular expression language defined here implicitly anchors all
//! regular expressions at the head and tail"; XSD 1.1 Part 2 Appendix G the
//! same ("\[73\] NormalChar ::= \[^.\\?*+{}()|#x5B#x5D\]"). So `a|ab` holds
//! the values `a` and `ab` and nothing that merely starts with `a` or ends
//! with `ab`, a branch may be empty, and `a$` holds the value `a$`. Under
//! `RegexCompat::LenientMs` `^` and `$` anchor, as .NET reads them, and the
//! whole value is still matched.

use xsd_schema::regex_convert::{convert_xml_pattern, ConvertOptions};
use xsd_schema::validation::{
    drive_quick_xml, CollectingValidationSink, SchemaValidator, SchemaValidity, ValidationFlags,
};
use xsd_schema::{RegexCompat, SchemaSet, SchemaSetBuilder, XsdVersion};

/// Patterns, and values with whether each is valid, under `Strict`.
const STRICT: &[(&str, &[(&str, bool)])] = &[
    (
        "a|ab",
        &[
            ("a", true),
            ("ab", true),
            ("abc", false),
            ("xab", false),
            ("", false),
        ],
    ),
    (
        r"\d{5}|\d{5}-\d{4}",
        &[
            ("12345", true),
            ("12345-6789", true),
            ("12345-67", false),
            ("x12345-6789", false),
            ("123456", false),
        ],
    ),
    (
        "x(a|b)|y",
        &[
            ("xa", true),
            ("xb", true),
            ("y", true),
            ("xay", false),
            ("yx", false),
        ],
    ),
    (
        "(a|ab)c",
        &[("ac", true), ("abc", true), ("abcc", false), ("xac", false)],
    ),
    ("a|b|c", &[("b", true), ("ab", false), ("bc", false)]),
    // Empty branches.
    ("a|", &[("", true), ("a", true), ("aa", false)]),
    ("|a", &[("", true), ("a", true), ("b", false)]),
    ("(|a)b", &[("b", true), ("ab", true), ("aab", false)]),
    // `^` and `$` at the start, in the middle and at the end.
    ("^abc", &[("^abc", true), ("abc", false)]),
    ("abc$", &[("abc$", true), ("abc", false)]),
    ("a^b", &[("a^b", true), ("ab", false)]),
    ("a$b", &[("a$b", true), ("ab", false)]),
    ("^", &[("^", true), ("", false)]),
    ("$", &[("$", true), ("", false)]),
    ("^|$", &[("^", true), ("$", true), ("", false)]),
    ("x^*y$+", &[("x^^y$$", true), ("xy$", true), ("xy", false)]),
    (
        "^a|b$",
        &[("^a", true), ("b$", true), ("a", false), ("b", false)],
    ),
    // Inside a class, `^` first negates and is otherwise itself; `$` is itself.
    (
        "[^abc]",
        &[("d", true), ("^", true), ("a", false), ("c", false)],
    ),
    ("[$^]", &[("$", true), ("^", true), ("a", false)]),
    ("[^$]", &[("a", true), ("$", false)]),
    ("[a^]", &[("^", true), ("a", true), ("b", false)]),
    // Escaped.
    (r"\^", &[("^", true), ("", false)]),
    (r"a\^b", &[("a^b", true), ("ab", false)]),
    (r"\|", &[("|", true), ("", false)]),
];

/// The same under `LenientMs`: `^` and `$` anchor, the whole value is matched.
const LENIENT: &[(&str, &[(&str, bool)])] = &[
    ("^abc$", &[("abc", true), ("^abc$", false)]),
    ("abc$", &[("abc", true), ("abc$", false)]),
    (
        "a|ab",
        &[("a", true), ("ab", true), ("abc", false), ("xab", false)],
    ),
    (
        "^a|b$",
        &[("a", true), ("b", true), ("ab", false), ("^a", false)],
    ),
    ("a$b", &[("a$b", false), ("ab", false)]),
    ("[$^]", &[("$", true), ("^", true)]),
    ("(?:a|b)+", &[("abba", true), ("abc", false)]),
];

fn compile(version: XsdVersion, compat: RegexCompat, pattern: &str) -> Result<SchemaSet, String> {
    let pattern = pattern
        .replace('&', "&amp;")
        .replace('"', "&quot;")
        .replace('<', "&lt;");
    let text = format!(
        r#"<xs:schema xmlns:xs="http://www.w3.org/2001/XMLSchema">
  <xs:element name="v"><xs:simpleType><xs:restriction base="xs:string">
    <xs:pattern value="{pattern}"/>
  </xs:restriction></xs:simpleType></xs:element>
</xs:schema>"#
    );
    let mut builder = SchemaSetBuilder::with_version(version);
    builder.set_regex_compatibility(compat);
    builder
        .add_source(&text, "file:///pattern_whole_value.xsd")
        .map_err(|e| e.to_string())?
        .compile()
        .map(|c| c.into_schema_set())
        .map_err(|e| e.to_string())
}

fn valid(ss: &SchemaSet, value: &str) -> bool {
    let value = value.replace('&', "&amp;").replace('<', "&lt;");
    let xml = format!("<v>{value}</v>");
    let v = SchemaValidator::new(ss, ValidationFlags::default());
    let (mut errors, mut warnings) = (Vec::new(), Vec::new());
    let mut rt = v.start_run(CollectingValidationSink {
        errors: &mut errors,
        warnings: &mut warnings,
    });
    let root = drive_quick_xml(xml.as_bytes(), &mut rt, ss)
        .expect("drive")
        .root_validity;
    drop(rt);
    match (root, errors.is_empty()) {
        (Some(SchemaValidity::Valid), true) => true,
        (Some(SchemaValidity::Invalid), false) => false,
        other => panic!("{xml}: {other:?}"),
    }
}

/// A plan built from the schema set answers `Valid` only for a value the
/// dynamic validator accepts.
#[cfg(feature = "plan-build")]
fn plan_valid(ss: &SchemaSet, value: &str) -> bool {
    use xsd_schema::plan;
    let value = value.replace('&', "&amp;").replace('<', "&lt;");
    let xml = format!("<v>{value}</v>");
    let (data, _) = plan::build(ss);
    let mut scratch = plan::Scratch::new();
    plan::check(data.as_ref(), xml.as_bytes(), &mut scratch) == plan::Verdict::Valid
}

#[test]
fn a_pattern_matches_the_whole_value() {
    let mut wrong = Vec::new();
    for version in [XsdVersion::V1_0, XsdVersion::V1_1] {
        for (compat, table) in [
            (RegexCompat::Strict, STRICT),
            (RegexCompat::LenientMs, LENIENT),
        ] {
            for &(pattern, values) in table {
                let ss = match compile(version, compat, pattern) {
                    Ok(ss) => ss,
                    Err(e) => {
                        wrong.push(format!("{version:?} {compat:?} {pattern:?}: refused: {e}"));
                        continue;
                    }
                };
                for &(value, want) in values {
                    let got = valid(&ss, value);
                    if got != want {
                        wrong.push(format!(
                            "{version:?} {compat:?} {pattern:?} on {value:?}: {got}, want {want}"
                        ));
                    }
                    #[cfg(feature = "plan-build")]
                    if plan_valid(&ss, value) && !want {
                        wrong.push(format!(
                            "{version:?} {compat:?} {pattern:?} on {value:?}: plan Valid"
                        ));
                    }
                }
            }
        }
    }
    assert!(
        wrong.is_empty(),
        "{} wrong:\n{}",
        wrong.len(),
        wrong.join("\n")
    );
}

/// The public translation for the `regex` crate gives the same answers: an
/// XSD pattern (`ConvertOptions::xsd()`, `xsd_v1_0()`) is matched as a whole
/// with `^` and `$` as themselves; an XPath expression (`xpath()`) is not
/// anchored and keeps `^` and `$` as anchors (F&O 1.0 §7.6.1).
#[test]
fn the_public_translation_anchors_xsd_patterns_as_a_whole() {
    for options in [ConvertOptions::xsd(), ConvertOptions::xsd_v1_0()] {
        for &(pattern, values) in STRICT {
            let regex = regex::Regex::new(&convert_xml_pattern(pattern, options))
                .unwrap_or_else(|e| panic!("{pattern:?}: {e}"));
            for &(value, want) in values {
                assert_eq!(regex.is_match(value), want, "{pattern:?} on {value:?}");
            }
        }
    }
    // The XPath dialect's text is what it was: `^` and `$` stay anchors, no
    // group is added.
    for pattern in ["^a|b$", "a$", "x|^y", "^[^abc]$", "a|ab"] {
        assert_eq!(
            convert_xml_pattern(pattern, ConvertOptions::xpath()),
            pattern
        );
    }
    let xpath = |pattern: &str| {
        regex::Regex::new(&convert_xml_pattern(pattern, ConvertOptions::xpath())).unwrap()
    };
    assert!(xpath("b").is_match("abc"));
    assert!(xpath("^a|c$").is_match("abc"));
    assert!(!xpath("^b").is_match("abc"));
    assert!(!xpath("a$").is_match("abc"));
}
