//! The turn-key drivers report what the handler-driven drivers report.
//!
//! `drive_quick_xml` and `drive_quick_xml_bytes` call no hook and hand out no
//! value, so they take steps of their own through the run: an attribute, and
//! the text of a leaf element, is checked in its lexical form where nothing
//! reads its value; the text of `<e>text</e>` is validated and the element
//! ended in one step, on the bytes of the input where they can be used as
//! they are; comments and processing instructions are passed over. None of
//! that may change what a document is found to be.
//!
//! Each made-up document here is driven four ways — `drive_quick_xml`,
//! `drive_quick_xml_bytes`, `drive_quick_xml_with` with a handler that takes
//! no values, `drive_quick_xml_with_bytes` with one that takes them — with
//! and without `BUILD_PSVI_TYPED_VALUES`, under XSD 1.0 and XSD 1.1. The four
//! must agree on the outcome or the refusal, on every error and on every
//! warning.
//!
//! The documents vary what those steps look at: how the namespaces are
//! declared (default namespace, prefixes, declarations on inner elements, a
//! prefix that shadows the one of the `xsi` namespace, an unbound prefix),
//! `xsi:type` and `xsi:nil`, how text is written (character and entity
//! references, CDATA sections, comments and processing instructions inside a
//! run, the line ends of XML 1.0 and 1.1), attribute-value normalization,
//! valid and invalid values of each kind of type, `fixed` and `default`
//! values, IDs and IDREFs, fields of identity constraints on attributes and
//! on element text, mixed, empty and simple content, elements and attributes
//! a lax wildcard takes, and content out of order. A second set of documents
//! holds leaf elements whose type is a complex type with simple content, made
//! in each of the ways there are; a list of such leaves states the verdict too.

use std::convert::Infallible;

use xsd_schema::validation::{
    drive_quick_xml, drive_quick_xml_bytes, drive_quick_xml_with, drive_quick_xml_with_bytes,
    CollectingValidationSink, DriveOutcome, EndElementInfo, EndElementValues, NoopHandler,
    SchemaValidator, ValidationEventHandler, ValidationFlags,
};
use xsd_schema::{SchemaSet, SchemaSetBuilder, XsdVersion};

// ── The four ways ─────────────────────────────────────────────────────────

/// A handler that takes each element's values: the element ends then go
/// through the runtime's value step.
struct TakesValues;

impl ValidationEventHandler for TakesValues {
    type Error = Infallible;
    fn wants_typed_values(&self) -> bool {
        true
    }
}

#[derive(Clone, Copy, Debug)]
enum Way {
    /// `drive_quick_xml`: layer 1 over a buffered source.
    Stream,
    /// `drive_quick_xml_bytes`: layer 1 over the bytes.
    Bytes,
    /// `drive_quick_xml_with`: layer 2, verdicts only.
    StreamWithHandler,
    /// `drive_quick_xml_with_bytes`: layer 2, with the values.
    BytesWithValues,
}

const WAYS: [Way; 4] = [
    Way::Stream,
    Way::Bytes,
    Way::StreamWithHandler,
    Way::BytesWithValues,
];

/// What one drive of a document reported.
#[derive(Debug, PartialEq)]
struct Seen {
    /// The root's validity and the depth, or the refusal.
    outcome: String,
    errors: Vec<String>,
    warnings: Vec<String>,
}

fn drive(schema_set: &SchemaSet, flags: ValidationFlags, document: &[u8], way: Way) -> Seen {
    let validator = SchemaValidator::new(schema_set, flags);
    let (mut errors, mut warnings) = (Vec::new(), Vec::new());
    let mut runtime = validator.start_run(CollectingValidationSink {
        errors: &mut errors,
        warnings: &mut warnings,
    });
    // Layer 1 ends the run itself, after a document it did not refuse; so
    // does this, for layer 2.
    let driven: Result<DriveOutcome, String> = match way {
        Way::Stream => {
            drive_quick_xml(document, &mut runtime, schema_set).map_err(|e| format!("{e:?}"))
        }
        Way::Bytes => {
            drive_quick_xml_bytes(document, &mut runtime, schema_set).map_err(|e| format!("{e:?}"))
        }
        Way::StreamWithHandler => {
            drive_quick_xml_with(document, &mut runtime, schema_set, &mut NoopHandler)
                .map_err(|e| format!("{e:?}"))
                .and_then(|outcome| match runtime.end_validation() {
                    Ok(_) => Ok(outcome),
                    Err(e) => Err(format!("Validation({e:?})")),
                })
        }
        Way::BytesWithValues => {
            drive_quick_xml_with_bytes(document, &mut runtime, schema_set, &mut TakesValues)
                .map_err(|e| format!("{e:?}"))
                .and_then(|outcome| match runtime.end_validation() {
                    Ok(_) => Ok(outcome),
                    Err(e) => Err(format!("Validation({e:?})")),
                })
        }
    };
    drop(runtime);
    Seen {
        outcome: match driven {
            Ok(outcome) => format!("{:?} at depth {}", outcome.root_validity, outcome.max_depth),
            Err(refusal) => refusal,
        },
        errors: errors.iter().map(|e| format!("{e:?}")).collect(),
        warnings: warnings.iter().map(|w| format!("{w:?}")).collect(),
    }
}

/// What the corpus turned out to hold, so that a generator that no longer
/// makes one of the kinds fails the test.
#[derive(Default)]
struct Tally {
    valid: usize,
    with_errors: usize,
    refused: usize,
    warned: usize,
    constraints: std::collections::BTreeSet<String>,
}

/// Drives every document every way and compares; returns the tally of the
/// first flag set.
fn compare_all(
    label: &str,
    schema_set: &SchemaSet,
    extra: ValidationFlags,
    documents: &[Vec<u8>],
) -> Tally {
    let mut tally = Tally::default();
    let with_values = ValidationFlags::default() | extra;
    let flag_sets = [
        with_values,
        with_values & !ValidationFlags::BUILD_PSVI_TYPED_VALUES,
    ];
    for (set, flags) in flag_sets.into_iter().enumerate() {
        for (index, document) in documents.iter().enumerate() {
            let first = drive(schema_set, flags, document, WAYS[0]);
            for way in &WAYS[1..] {
                let other = drive(schema_set, flags, document, *way);
                assert_eq!(
                    first,
                    other,
                    "{label}, flag set {set}, document {index}: {:?} and {way:?} differ on\n{}",
                    WAYS[0],
                    String::from_utf8_lossy(document)
                );
            }
            if set == 0 {
                if first.outcome.starts_with("Some(Valid)") && first.errors.is_empty() {
                    tally.valid += 1;
                } else if !first.outcome.starts_with("Some(") {
                    tally.refused += 1;
                } else if !first.errors.is_empty() {
                    tally.with_errors += 1;
                }
                if !first.warnings.is_empty() {
                    tally.warned += 1;
                }
                for error in &first.errors {
                    if let Some(rest) = error.split("constraint: \"").nth(1) {
                        if let Some(code) = rest.split('"').next() {
                            tally.constraints.insert(code.to_string());
                        }
                    }
                }
            }
        }
    }
    tally
}

// ── Made-up documents ─────────────────────────────────────────────────────

/// SplitMix64: the documents are the same on every run.
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    fn below(&mut self, n: usize) -> usize {
        (self.next() % n as u64) as usize
    }

    /// True `percent` times in a hundred.
    fn chance(&mut self, percent: u64) -> bool {
        self.next() % 100 < percent
    }

    fn pick<'a>(&mut self, items: &[&'a str]) -> &'a str {
        items[self.below(items.len())]
    }
}

/// Valid and invalid literals of a kind of type.
fn literals(kind: &str) -> (&'static [&'static str], &'static [&'static str]) {
    match kind {
        "integer" => (
            &[
                "0",
                "-1",
                "+7",
                "007",
                "123456789012345678901234567890",
                " 42 ",
                "\n5\t",
                "-0",
            ],
            &["", "1.0", "abc", "1 2", "--1", "0x10", "\u{661}", "1e2"],
        ),
        "token" => (&["a", "a b", "  a   b  ", "", "x\ty", "<&>", "a\nb"], &[]),
        "boolean" => (
            &["true", "false", "1", "0", " true ", "\tfalse\n"],
            &["TRUE", "yes", "", "2", "t rue", "01"],
        ),
        "date" => (
            &[
                "2024-02-29",
                "0001-01-01",
                "2024-01-01Z",
                "2024-01-01+14:00",
                " 2024-03-04 ",
                "-0044-03-15",
            ],
            &[
                "2024-02-30",
                "24-01-01",
                "2024-1-1",
                "2024-01-01T00:00:00",
                "",
                "2024-01-01+15:00",
                "2024-13-01",
            ],
        ),
        "Amount" => (
            &[
                "0",
                "1.5",
                "-100",
                "99999.99",
                "+3.10",
                "000001.50",
                "123456.78",
                " 7 ",
                ".5",
                "5.",
            ],
            &[
                "-100.01",
                "1.234",
                "1234567.89",
                "abc",
                "",
                "1e3",
                "1,5",
                ".",
            ],
        ),
        "Code" => (
            &["A", "Ab1", "A b", "  Abc  ", "ABCDEF", "A  b"],
            &["a", "ABCDEFG", "A_b", "", "Ab\u{e9}", "1A"],
        ),
        "Kept" => (
            &["ab", "  ", "a b c", "123456789", "\t\n", "a\nb"],
            &["a", "", "1234567890"],
        ),
        "normalized" => (&["", "a", " a  b ", "a\tb", "a\nb"], &[]),
        "Colour" => (
            &["red", "dark blue", ""],
            &["blue", " red", "dark  blue", "RED", "red "],
        ),
        "Large" => (
            &[
                "0",
                "99999999999999999999999999999999",
                "12345678901234567890123456789",
                "+5",
                " 9 ",
            ],
            &["-1", "100000000000000000000000000000000", "1.0", ""],
        ),
        "ID" => (
            &["a1", "_x", "b-2", "c.3", " d4 "],
            &["1a", "a b", "", "a:b"],
        ),
        "QName" => (
            &["x", "xs:int", "t:x", "p:y"],
            &["un:bound", ":x", "a:b:c", ""],
        ),
        "Either" => (
            &["12", "2024-01-01", "red", "", " 7 "],
            &["blue", "1.5", "2024-02-30"],
        ),
        "Ints" => (
            &["1 2 3", "", "  7  ", "1\n2"],
            &["1 a", "1.0", "2147483648"],
        ),
        "double" => (
            &["1", "1e3", "INF", "-INF", "NaN", "  .5 ", "-0"],
            &["inf", "1e", "", "+INF", "1 2"],
        ),
        "decimal" => (
            &[
                "1.0",
                "1",
                ".5",
                "5.",
                "-0",
                "12345678901234567890123456789.123",
                "+00.10",
            ],
            &["1e1", "", ".", "1,0"],
        ),
        "int" => (
            &["1", "-2147483648", "2147483647", "+0", " 3 "],
            &["2147483648", "1.0", "", "a", "- 1"],
        ),
        "string" => (&["", "a", " a ", "a\n\tb", "]]>x", "\u{e9}\u{4e2d}"], &[]),
        other => panic!("no literals of {other}"),
    }
}

const XSI: &str = "http://www.w3.org/2001/XMLSchema-instance";

/// One document in the making.
struct Writer<'r> {
    rng: &'r mut Rng,
    index: usize,
    xml11: bool,
    /// How the target namespace is bound on the root.
    style: &'static str,
    /// Where the `xsi` namespace is declared.
    xsi_at: &'static str,
    xsi_prefix: &'static str,
    /// Whether the root declares the prefix of the other namespace.
    other_at_root: bool,
    indent: &'static str,
    ids: Vec<String>,
}

impl Writer<'_> {
    /// A literal of the kind, invalid `bad` times in a hundred.
    fn literal(&mut self, kind: &str, bad: u64) -> &'static str {
        let (valid, invalid) = literals(kind);
        if !invalid.is_empty() && self.rng.chance(bad) {
            self.rng.pick(invalid)
        } else {
            self.rng.pick(valid)
        }
    }

    fn escaped(value: &str) -> String {
        value
            .replace('&', "&amp;")
            .replace('<', "&lt;")
            .replace("]]>", "]]&gt;")
    }

    /// The value as character data, written one of many ways.
    fn text(&mut self, value: &str) -> String {
        let mut parts: Vec<String> = Vec::new();
        for ch in value.chars() {
            let roll = self.rng.below(100);
            let part = match ch {
                '&' => self.rng.pick(&["&amp;", "&#38;", "&#x26;"]).to_string(),
                '<' => self.rng.pick(&["&lt;", "&#60;"]).to_string(),
                '>' => "&gt;".to_string(),
                '\n' if self.xml11 => self
                    .rng
                    .pick(&[
                        "\n", "\r\n", "\r", "&#10;", "\u{85}", "\u{2028}", "\r\u{85}",
                    ])
                    .to_string(),
                '\n' => self
                    .rng
                    .pick(&["\n", "\n", "\r\n", "\r", "&#10;"])
                    .to_string(),
                '\t' => self.rng.pick(&["\t", "&#9;"]).to_string(),
                _ if roll < 4 => format!("&#{};", ch as u32),
                _ if roll < 7 => format!("&#x{:X};", ch as u32),
                _ => ch.to_string(),
            };
            parts.push(part);
        }
        let roll = self.rng.below(100);
        if !parts.is_empty() && roll < 10 {
            // Markup inside the run that is no character data.
            let at = self.rng.below(parts.len() + 1);
            let markup = self
                .rng
                .pick(&["<!--c-->", "<?p d?>", "<!---->", "<![CDATA[]]>"]);
            parts.insert(at, markup.to_string());
        } else if roll < 16 && !value.is_empty() && !value.contains("]]>") && !value.contains('\r')
        {
            let chars: Vec<char> = value.chars().collect();
            let from = self.rng.below(chars.len() + 1);
            let to = from + self.rng.below(chars.len() + 1 - from);
            let cut = |range: &[char]| range.iter().collect::<String>();
            return format!(
                "{}<![CDATA[{}]]>{}",
                Self::escaped(&cut(&chars[..from])),
                cut(&chars[from..to]),
                Self::escaped(&cut(&chars[to..]))
            );
        }
        parts.concat()
    }

    /// The value as a quoted attribute value.
    fn quoted(&mut self, value: &str) -> String {
        let quote = if self.rng.chance(33) { '\'' } else { '"' };
        let mut out = String::new();
        out.push(quote);
        for ch in value.chars() {
            let roll = self.rng.below(100);
            match ch {
                '&' => out.push_str("&amp;"),
                '<' => out.push_str("&lt;"),
                '"' if quote == '"' => out.push_str("&quot;"),
                '\'' if quote == '\'' => out.push_str("&apos;"),
                '\n' => out.push_str(self.rng.pick(&["\n", "&#10;", "\r\n", " "])),
                '\t' => out.push_str(self.rng.pick(&["\t", "&#9;"])),
                _ if roll < 5 => out.push_str(&format!("&#{};", ch as u32)),
                _ => out.push(ch),
            }
        }
        out.push(quote);
        out
    }

    fn name(local: &str, prefix: &str) -> String {
        if prefix.is_empty() {
            local.to_string()
        } else {
            format!("{prefix}:{local}")
        }
    }

    /// A leaf element with a literal of the kind.
    fn leaf(
        &mut self,
        local: &str,
        kind: &str,
        prefix: &str,
        bad: u64,
        attributes: &str,
    ) -> String {
        let value = self.literal(kind, bad);
        let name = Self::name(local, prefix);
        if value.is_empty() && self.rng.chance(50) {
            return format!("<{name}{attributes}{}/>", self.rng.pick(&["", " "]));
        }
        let text = self.text(value);
        format!(
            "<{name}{attributes}>{text}</{name}{}>",
            self.rng.pick(&["", "", " "])
        )
    }

    /// An element a lax wildcard takes.
    fn foreign(&mut self, depth: usize) -> String {
        let declared = if self.other_at_root {
            ""
        } else {
            " xmlns:o=\"urn:o\""
        };
        let roll = self.rng.below(100);
        if roll < 30 {
            let value = self.literal("int", 20);
            return format!("<o:known{declared}>{}</o:known>", self.text(value));
        }
        if roll < 55 {
            let mut children = String::new();
            for _ in 0..self.rng.below(3) {
                let value = self.literal("boolean", 20);
                children.push_str(&format!("<o:v>{}</o:v>", self.text(value)));
            }
            let width = if self.rng.chance(60) {
                let value = self.literal("decimal", 20);
                format!(" w={}", self.quoted(value))
            } else {
                String::new()
            };
            return format!("<o:box{declared}{width}>{children}</o:box>");
        }
        if roll < 80 {
            // Names no schema declares, more of them than the driver's name
            // cache has slots.
            let name = format!("u{}", self.rng.below(400));
            let inner = if depth < 2 && self.rng.chance(30) {
                self.foreign(depth + 1)
            } else {
                let value = self.literal("string", 0);
                self.text(value)
            };
            return format!(
                "<o:{name}{declared} a{}=\"1\">{inner}</o:{name}>",
                self.rng.below(300)
            );
        }
        let (n, z) = (self.rng.below(50), self.rng.below(3));
        let value = self.literal("token", 0);
        format!(
            "<z:n{n} xmlns:z=\"urn:z{z}\" z:q=\"v\">{}<plain xmlns=\"\"/></z:n{n}>",
            self.text(value)
        )
    }

    /// One `rec` element, the `k`th of the document.
    fn record(&mut self, k: usize) -> String {
        let mut prefix = if self.style == "prefix" { "t" } else { "" };
        let mut declarations = String::new();
        if self.style == "mixed" {
            let roll = self.rng.below(100);
            if roll < 35 {
                prefix = "p";
                declarations.push_str(" xmlns:p=\"urn:t\"");
            } else if roll < 42 {
                // Unbound, unless an ancestor declared it: not well-formed.
                prefix = "p";
            } else if roll < 55 {
                declarations.push_str(" xmlns=\"urn:t\"");
            } else if roll < 60 {
                declarations.push_str(" xmlns=\"\"");
            }
        }
        let i = self.index;
        let mut attributes: Vec<String> = Vec::new();
        if self.rng.chance(92) {
            let code = if self.rng.chance(80) {
                format!("C{}", if self.rng.chance(90) { k } else { 0 })
            } else {
                self.literal("token", 0).to_string()
            };
            attributes.push(format!("code={}", self.quoted(&code)));
        }
        let optional: [(&str, &str, u64); 13] = [
            ("n", "int", 30),
            ("b", "boolean", 30),
            ("fx", "", 20),
            ("d", "date", 30),
            ("amt", "Amount", 30),
            ("id", "ID", 25),
            ("idr", "", 15),
            ("q", "QName", 15),
            ("s", "Code", 30),
            ("col", "Colour", 25),
            ("un", "Either", 20),
            ("str", "string", 25),
            ("ns", "normalized", 20),
        ];
        for (name, kind, percent) in optional {
            if !self.rng.chance(percent) {
                continue;
            }
            let value = match name {
                "fx" => self.rng.pick(&["1", "1", " 1", "2", ""]).to_string(),
                "idr" => {
                    if !self.ids.is_empty() && self.rng.chance(80) {
                        self.ids[self.rng.below(self.ids.len())].clone()
                    } else {
                        "nope".to_string()
                    }
                }
                "id" => {
                    let value = if self.rng.chance(85) {
                        format!("id{i}_{}", self.ids.len())
                    } else {
                        self.literal(kind, 20).to_string()
                    };
                    self.ids.push(value.trim().to_string());
                    value
                }
                _ => self.literal(kind, 20).to_string(),
            };
            attributes.push(format!("{name}={}", self.quoted(&value)));
        }
        let roll = self.rng.below(100);
        if roll < 8 {
            let value = self.literal("string", 0);
            attributes.push(format!("unknown={}", self.quoted(value)));
        } else if roll < 16 {
            attributes.push("xml:lang=\"en\"".to_string());
        } else if roll < 24 && self.other_at_root {
            let value = self.literal("int", 20);
            attributes.push(format!("o:oa={}", self.quoted(value)));
        } else if roll < 30 && self.other_at_root {
            attributes.push(format!("o:x{}=\"?\"", self.rng.below(300)));
        }
        let mut extended = false;
        let roll = self.rng.below(100);
        if roll < 12 && self.xsi_at != "none" {
            let type_prefix = match self.style {
                "prefix" => "t:",
                "default" => "",
                _ if prefix == "p" && !declarations.is_empty() => "p:",
                _ => "",
            };
            let type_name = self.rng.pick(&["RecX", "RecX", "Rec", "Nope", "Amount"]);
            attributes.push(format!(
                "{}:type=\"{type_prefix}{type_name}\"",
                self.xsi_prefix
            ));
            extended = true;
        } else if roll < 15 {
            // With whatever `xsi` and `t` are bound to here, if anything.
            attributes.push("xsi:type=\"t:RecX\"".to_string());
        }
        if self.rng.chance(5) {
            declarations.push_str(&format!(" xmlns:{}=\"urn:shadow\"", self.xsi_prefix));
        }
        // In another order each time.
        for at in (1..attributes.len()).rev() {
            let with = self.rng.below(at + 1);
            attributes.swap(at, with);
        }
        if extended && self.rng.chance(50) {
            let value = self.literal("integer", 20);
            attributes.push(format!("x={}", self.quoted(value)));
        }

        let mut children: Vec<String> = Vec::new();
        if self.rng.chance(95) {
            let name = Self::name("num", prefix);
            children.push(if self.rng.chance(30) {
                self.leaf("num", "integer", prefix, 5, "")
            } else {
                let number = if self.rng.chance(95) { 1000 * i + k } else { 1 };
                format!("<{name}>{number}</{name}>")
            });
        }
        if self.rng.chance(50) {
            let name = Self::name("label", prefix);
            children.push(if self.rng.chance(35) {
                let nil = self
                    .rng
                    .pick(&["true", "true", "1", "false", "0", "bogus", " true "]);
                let body = self.rng.pick(&["", "", "", " ", "x", "<!--c-->"]);
                let declared = if self.xsi_at == "use" {
                    format!(" xmlns:{}=\"{XSI}\"", self.xsi_prefix)
                } else {
                    String::new()
                };
                let attribute = format!("{declared} {}:nil=\"{nil}\"", self.xsi_prefix);
                if body.is_empty() && self.rng.chance(50) {
                    format!("<{name}{attribute}/>")
                } else {
                    format!("<{name}{attribute}>{body}</{name}>")
                }
            } else {
                self.leaf("label", "token", prefix, 20, "")
            });
        }
        // Elements whose declaration has a `default`.
        for (local, kind, percent) in [("flag", "boolean", 40), ("col", "Colour", 30)] {
            if !self.rng.chance(percent) {
                continue;
            }
            let name = Self::name(local, prefix);
            children.push(if self.rng.chance(40) {
                match self.rng.below(5) {
                    0 => format!("<{name}/>"),
                    1 => format!("<{name}></{name}>"),
                    2 => format!("<{name}> </{name}>"),
                    3 => format!("<{name}><!--c--></{name}>"),
                    _ => format!("<{name}><![CDATA[]]></{name}>"),
                }
            } else {
                self.leaf(local, kind, prefix, 20, "")
            });
        }
        if self.rng.chance(30) {
            let name = Self::name("fix", prefix);
            children.push(if self.rng.chance(80) {
                let value = self.rng.pick(&["F X", "F X", "F  X", "", "f x", " F X"]);
                format!("<{name}>{}</{name}>", self.text(value))
            } else {
                format!("<{name}/>")
            });
        }
        for (local, kind, percent) in [
            ("day", "date", 40),
            ("amt", "Amount", 40),
            ("code", "Code", 40),
            ("ws", "Kept", 30),
            ("norm", "normalized", 30),
            ("big", "Large", 30),
        ] {
            if self.rng.chance(percent) {
                children.push(self.leaf(local, kind, prefix, 20, ""));
            }
        }
        for _ in 0..[0, 0, 1, 2][self.rng.below(4)] {
            let name = Self::name("ref", prefix);
            let value = if self.rng.chance(90) {
                (1000 * i + 1 + self.rng.below(5)).to_string()
            } else {
                self.literal("integer", 20).to_string()
            };
            children.push(format!("<{name}>{value}</{name}>"));
        }
        if self.rng.chance(35) {
            let mut on = String::new();
            if self.rng.chance(70) {
                let value = self.rng.pick(&["a", "b", " a ", "a"]);
                on.push_str(&format!(" u={}", self.quoted(value)));
            }
            if self.rng.chance(30) {
                let value = self.literal("boolean", 20);
                on.push_str(&format!(" k={}", self.quoted(value)));
            }
            children.push(self.leaf("sc", "date", prefix, 15, &on));
        }
        if self.rng.chance(25) {
            let name = Self::name("mix", prefix);
            let mut body = String::new();
            for _ in 0..self.rng.below(4) {
                if self.rng.chance(60) {
                    let value = self.literal("string", 0);
                    body.push_str(&self.text(value));
                } else {
                    let inner = Self::name("i", prefix);
                    let value = self.literal("int", 20);
                    body.push_str(&format!("<{inner}>{}</{inner}>", self.text(value)));
                }
            }
            let on = if self.rng.chance(50) {
                let value = self.literal("Amount", 20);
                format!(" m={}", self.quoted(value))
            } else {
                String::new()
            };
            children.push(format!("<{name}{on}>{body}</{name}>"));
        }
        if self.rng.chance(30) {
            let name = Self::name("emp", prefix);
            let mut on = String::new();
            if self.rng.chance(90) {
                let value = self.literal("integer", 20);
                on.push_str(&format!(" a={}", self.quoted(value)));
            }
            if self.rng.chance(40) {
                let value = self.literal("Colour", 20);
                on.push_str(&format!(" c={}", self.quoted(value)));
            }
            if self.rng.chance(30) {
                let value = self.rng.pick(&["x y", " x  y ", "xy"]);
                on.push_str(&format!(" t={}", self.quoted(value)));
            }
            let body = self.rng.pick(&[
                "",
                "",
                "",
                "",
                " ",
                "x",
                "<!--c-->",
                "<![CDATA[ ]]>",
                "&#32;",
            ]);
            children.push(if body.is_empty() && self.rng.chance(60) {
                format!("<{name}{on}/>")
            } else {
                format!("<{name}{on}>{body}</{name}>")
            });
        }
        if self.rng.chance(20) {
            let name = Self::name("idel", prefix);
            let value = if self.rng.chance(85) {
                format!("e{i}_{}", self.ids.len())
            } else {
                self.literal("ID", 20).to_string()
            };
            self.ids.push(value.trim().to_string());
            children.push(format!("<{name}>{}</{name}>", self.text(&value)));
        }
        for (local, kind, percent) in [
            ("qn", "QName", 15),
            ("un", "Either", 25),
            ("lst", "Ints", 25),
            ("dbl", "double", 25),
        ] {
            if self.rng.chance(percent) {
                children.push(self.leaf(local, kind, prefix, 20, ""));
            }
        }
        for _ in 0..[0, 0, 0, 1, 2][self.rng.below(5)] {
            children.push(self.foreign(0));
        }
        if extended && self.rng.chance(60) {
            children.push(self.leaf("extra", "decimal", prefix, 20, ""));
        }
        // Out of order, twice, or with something that does not belong.
        let roll = self.rng.below(100);
        if !children.is_empty() && roll < 5 {
            for at in (1..children.len()).rev() {
                let with = self.rng.below(at + 1);
                children.swap(at, with);
            }
        } else if !children.is_empty() && roll < 8 {
            let again = children[self.rng.below(children.len())].clone();
            children.push(again);
        } else if roll < 11 {
            let stray = match self.rng.below(5) {
                0 => "text".to_string(),
                1 => "&#32;".to_string(),
                2 => "<![CDATA[ ]]>".to_string(),
                3 => format!("<{}/>", Self::name("nope", prefix)),
                _ => "&amp;".to_string(),
            };
            let at = self.rng.below(children.len() + 1);
            children.insert(at, stray);
        }

        let name = Self::name("rec", prefix);
        let between = if self.rng.chance(90) { self.indent } else { "" };
        let mut body = String::new();
        for child in &children {
            body.push_str(between);
            body.push_str(child);
        }
        if !children.is_empty() {
            body.push_str(between);
        }
        let mut on = declarations;
        for attribute in &attributes {
            on.push(' ');
            on.push_str(attribute);
        }
        if children.is_empty() && self.rng.chance(50) {
            format!("<{name}{on}/>")
        } else {
            format!("<{name}{on}>{body}</{name}>")
        }
    }

    fn document(&mut self) -> Vec<u8> {
        let root_prefix = if self.style == "prefix" { "t" } else { "" };
        let mut declarations = if self.style == "prefix" {
            " xmlns:t=\"urn:t\"".to_string()
        } else {
            " xmlns=\"urn:t\"".to_string()
        };
        if self.style != "prefix" && self.rng.chance(50) {
            declarations.push_str(" xmlns:t=\"urn:t\"");
        }
        if self.xsi_at == "root" {
            declarations.push_str(&format!(" xmlns:{}=\"{XSI}\"", self.xsi_prefix));
        }
        if self.other_at_root {
            declarations.push_str(" xmlns:o=\"urn:o\"");
        }
        if self.rng.chance(15) {
            declarations.push_str(" xmlns:xs=\"http://www.w3.org/2001/XMLSchema\"");
        }
        let mut on = String::new();
        if self.rng.chance(50) {
            let value = self.literal("decimal", 20);
            on.push_str(&format!(" ver={}", self.quoted(value)));
        }
        if self.rng.chance(15) && self.other_at_root {
            let value = self.literal("int", 20);
            on.push_str(&format!(" o:oa={}", self.quoted(value)));
        }
        if self.rng.chance(10) {
            on.push_str(" xml:space=\"preserve\"");
        }
        if self.rng.chance(8) && self.xsi_at == "root" {
            on.push_str(&format!(
                " {}:schemaLocation=\"urn:q q.xsd\"",
                self.xsi_prefix
            ));
        }
        let count = [0, 1, 2, 3, 3, 4, 6, 9][self.rng.below(8)];
        let mut records: Vec<String> = (0..count).map(|k| self.record(k)).collect();
        if !records.is_empty() && self.rng.chance(7) {
            let at = self.rng.below(records.len());
            let stray = self
                .rng
                .pick(&["<!--c-->", "<?pi x?>", "stray", "<![CDATA[x]]>"]);
            records.insert(at, stray.to_string());
        }
        let root = Self::name("root", root_prefix);
        let mut document = String::new();
        if self.xml11 {
            document.push_str(self.rng.pick(&[
                "<?xml version=\"1.1\"?>",
                "<?xml version=\"1.1\" encoding=\"UTF-8\"?>\n",
            ]));
        } else {
            document.push_str(self.rng.pick(&[
                "",
                "",
                "<?xml version=\"1.0\"?>",
                "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\r\n",
                "<?xml version='1.0' encoding='utf-8'?>\n",
            ]));
        }
        let roll = self.rng.below(100);
        if roll < 5 {
            document.push_str(&format!("<!DOCTYPE {root}>\n"));
        } else if roll < 8 {
            document.push_str(&format!("<!DOCTYPE {root} [<!ENTITY e \"x\">]>"));
        } else if roll < 10 {
            document.push_str(&format!("<!DOCTYPE {root} SYSTEM \"a.dtd\">"));
        }
        if self.rng.chance(10) {
            document.push_str("<!-- before --><?pi before?>\n");
        }
        if records.is_empty() && self.rng.chance(30) {
            document.push_str(&format!("<{root}{declarations}{on}/>"));
        } else {
            document.push_str(&format!("<{root}{declarations}{on}>"));
            for record in &records {
                document.push_str(self.indent);
                document.push_str(record);
            }
            if !records.is_empty() {
                document.push_str(self.indent);
            }
            document.push_str(&format!("</{root}>"));
        }
        document.push_str(
            self.rng
                .pick(&["", "", "\n", "<!-- after -->", "\r\n<?pi after?>"]),
        );
        let mut bytes = Vec::new();
        if self.rng.chance(5) {
            bytes.extend_from_slice(b"\xEF\xBB\xBF");
        }
        bytes.extend_from_slice(document.as_bytes());
        bytes
    }
}

fn documents(count: usize, seed: u64) -> Vec<Vec<u8>> {
    (0..count)
        .map(|index| {
            let mut rng = Rng(seed.wrapping_mul(1_000_003).wrapping_add(index as u64));
            let xml11 = rng.chance(8);
            let style = rng.pick(&["default", "default", "prefix", "mixed", "mixed"]);
            let xsi_at = rng.pick(&["root", "root", "root", "root", "use", "none"]);
            let xsi_prefix = if xsi_at == "root" && rng.chance(25) {
                "i"
            } else {
                "xsi"
            };
            let other_at_root = rng.chance(60);
            let indent = rng.pick(&["", "", "\n  ", "\r\n\t", " "]);
            Writer {
                rng: &mut rng,
                index,
                xml11,
                style,
                xsi_at,
                xsi_prefix,
                other_at_root,
                indent,
                ids: Vec::new(),
            }
            .document()
        })
        .collect()
}

// ── The schemas ───────────────────────────────────────────────────────────

const RECORDS: &str = r###"<xs:schema xmlns:xs="http://www.w3.org/2001/XMLSchema" targetNamespace="urn:t"
           xmlns:t="urn:t" elementFormDefault="qualified">
  <xs:import namespace="urn:o"/>
  <xs:element name="root">
    <xs:complexType>
      <xs:sequence>
        <xs:element name="rec" type="t:Rec" minOccurs="0" maxOccurs="unbounded"/>
      </xs:sequence>
      <xs:attribute name="ver" type="xs:decimal"/>
      <xs:anyAttribute namespace="##other" processContents="lax"/>
    </xs:complexType>
    <xs:unique name="uCode"><xs:selector xpath="t:rec"/><xs:field xpath="@code"/></xs:unique>
    <xs:key name="kNum"><xs:selector xpath="t:rec"/><xs:field xpath="t:num"/></xs:key>
    <xs:keyref name="rNum" refer="t:kNum"><xs:selector xpath="t:rec/t:ref"/><xs:field xpath="."/></xs:keyref>
    <xs:unique name="uDay"><xs:selector xpath="t:rec/t:sc"/><xs:field xpath="@u"/><xs:field xpath="."/></xs:unique>
  </xs:element>
  <xs:simpleType name="Amount">
    <xs:restriction base="xs:decimal">
      <xs:totalDigits value="8"/><xs:fractionDigits value="2"/><xs:minInclusive value="-100"/>
    </xs:restriction>
  </xs:simpleType>
  <xs:simpleType name="Code">
    <xs:restriction base="xs:token">
      <xs:pattern value="[A-Z][A-Za-z0-9 ]{0,7}"/><xs:maxLength value="6"/>
    </xs:restriction>
  </xs:simpleType>
  <xs:simpleType name="Kept">
    <xs:restriction base="xs:string"><xs:minLength value="2"/><xs:maxLength value="9"/></xs:restriction>
  </xs:simpleType>
  <xs:simpleType name="Colour">
    <xs:restriction base="xs:string">
      <xs:enumeration value="red"/><xs:enumeration value="dark blue"/><xs:enumeration value=""/>
    </xs:restriction>
  </xs:simpleType>
  <xs:simpleType name="Large">
    <xs:restriction base="xs:nonNegativeInteger">
      <xs:maxInclusive value="99999999999999999999999999999999"/>
    </xs:restriction>
  </xs:simpleType>
  <xs:simpleType name="Either"><xs:union memberTypes="xs:int xs:date t:Colour"/></xs:simpleType>
  <xs:simpleType name="Ints"><xs:list itemType="xs:int"/></xs:simpleType>
  <xs:complexType name="SC">
    <xs:simpleContent>
      <xs:extension base="xs:date">
        <xs:attribute name="u" type="xs:token"/>
        <xs:attribute name="k" type="xs:boolean" default="true"/>
      </xs:extension>
    </xs:simpleContent>
  </xs:complexType>
  <xs:complexType name="Mix" mixed="true">
    <xs:sequence>
      <xs:element name="i" type="xs:int" minOccurs="0" maxOccurs="unbounded"/>
    </xs:sequence>
    <xs:attribute name="m" type="t:Amount"/>
  </xs:complexType>
  <xs:complexType name="Emp">
    <xs:attribute name="a" type="xs:integer" use="required"/>
    <xs:attribute name="c" type="t:Colour" default="red"/>
    <xs:attribute name="t" type="xs:token" fixed="x y"/>
  </xs:complexType>
  <xs:complexType name="Rec">
    <xs:sequence>
      <xs:element name="num" type="xs:integer"/>
      <xs:element name="label" type="xs:token" nillable="true" minOccurs="0"/>
      <xs:element name="flag" type="xs:boolean" default="true" minOccurs="0"/>
      <xs:element name="col" type="t:Colour" default="red" minOccurs="0"/>
      <xs:element name="fix" type="xs:string" fixed="F X" minOccurs="0"/>
      <xs:element name="day" type="xs:date" minOccurs="0"/>
      <xs:element name="amt" type="t:Amount" minOccurs="0"/>
      <xs:element name="code" type="t:Code" minOccurs="0"/>
      <xs:element name="ws" type="t:Kept" minOccurs="0"/>
      <xs:element name="norm" type="xs:normalizedString" minOccurs="0"/>
      <xs:element name="big" type="t:Large" minOccurs="0"/>
      <xs:element name="ref" type="xs:integer" minOccurs="0" maxOccurs="unbounded"/>
      <xs:element name="sc" type="t:SC" minOccurs="0"/>
      <xs:element name="mix" type="t:Mix" minOccurs="0"/>
      <xs:element name="emp" type="t:Emp" minOccurs="0"/>
      <xs:element name="idel" type="xs:ID" minOccurs="0"/>
      <xs:element name="qn" type="xs:QName" minOccurs="0"/>
      <xs:element name="un" type="t:Either" minOccurs="0"/>
      <xs:element name="lst" type="t:Ints" minOccurs="0"/>
      <xs:element name="dbl" type="xs:double" minOccurs="0"/>
      <xs:any namespace="##other" processContents="lax" minOccurs="0" maxOccurs="unbounded"/>
    </xs:sequence>
    <xs:attribute name="code" type="xs:token" use="required"/>
    <xs:attribute name="n" type="xs:int"/>
    <xs:attribute name="b" type="xs:boolean" default="false"/>
    <xs:attribute name="fx" type="xs:string" fixed="1"/>
    <xs:attribute name="d" type="xs:date"/>
    <xs:attribute name="amt" type="t:Amount"/>
    <xs:attribute name="id" type="xs:ID"/>
    <xs:attribute name="idr" type="xs:IDREF"/>
    <xs:attribute name="q" type="xs:QName"/>
    <xs:attribute name="s" type="t:Code"/>
    <xs:attribute name="col" type="t:Colour"/>
    <xs:attribute name="un" type="t:Either"/>
    <xs:attribute name="str" type="xs:string"/>
    <xs:attribute name="ns" type="xs:normalizedString"/>
    <xs:anyAttribute namespace="##other" processContents="lax"/>
  </xs:complexType>
  <xs:complexType name="RecX">
    <xs:complexContent>
      <xs:extension base="t:Rec">
        <xs:sequence><xs:element name="extra" type="xs:decimal" minOccurs="0"/></xs:sequence>
        <xs:attribute name="x" type="xs:integer"/>
      </xs:extension>
    </xs:complexContent>
  </xs:complexType>
</xs:schema>"###;

const OTHER: &str = r#"<xs:schema xmlns:xs="http://www.w3.org/2001/XMLSchema" targetNamespace="urn:o"
           elementFormDefault="qualified">
  <xs:element name="known" type="xs:int"/>
  <xs:element name="box">
    <xs:complexType>
      <xs:sequence><xs:element name="v" type="xs:boolean" minOccurs="0" maxOccurs="unbounded"/></xs:sequence>
      <xs:attribute name="w" type="xs:decimal"/>
    </xs:complexType>
  </xs:element>
  <xs:attribute name="oa" type="xs:int"/>
</xs:schema>"#;

fn records_schema(version: XsdVersion) -> SchemaSet {
    SchemaSetBuilder::with_version(version)
        .add_source(RECORDS, "file:///records.xsd")
        .expect("records.xsd accepted")
        .add_source(OTHER, "file:///other.xsd")
        .expect("other.xsd accepted")
        .compile()
        .expect("the schemas compile")
        .into_schema_set()
}

// ── Tests ─────────────────────────────────────────────────────────────────

#[test]
fn layer_1_reports_what_layer_2_reports() {
    let documents = documents(400, 1);
    for version in [XsdVersion::V1_0, XsdVersion::V1_1] {
        let schema_set = records_schema(version);
        let tally = compare_all(
            &format!("{version:?}"),
            &schema_set,
            ValidationFlags::empty(),
            &documents,
        );
        // The corpus holds every kind of document, and errors of many kinds.
        assert!(
            tally.valid >= 20,
            "{version:?}: {} valid documents",
            tally.valid
        );
        assert!(
            tally.with_errors >= 200,
            "{version:?}: {} documents with errors",
            tally.with_errors
        );
        assert!(
            tally.refused >= 20,
            "{version:?}: {} refused documents",
            tally.refused
        );
        assert!(
            tally.warned >= 5,
            "{version:?}: {} documents with warnings",
            tally.warned
        );
        for code in [
            "cvc-datatype-valid",
            "cvc-pattern-valid",
            "cvc-enumeration-valid",
            "cvc-complex-type.2.4",
            "cvc-complex-type.4",
            "cvc-attribute.4",
            "cvc-elt.5.2.2",
            "cvc-elt.3.2.1",
            "cvc-id.2",
            "cvc-identity-constraint.4.2.1",
            "cvc-identity-constraint.4.2.2",
            "cvc-identity-constraint.4.3",
        ] {
            assert!(
                tally.constraints.contains(code),
                "{version:?}: no {code} among {:?}",
                tally.constraints
            );
        }
    }
}

/// What the lexical steps must leave to the full ones under XSD 1.1: an
/// element whose attributes and text an assertion reads, attributes that a
/// type alternative reads or whose type it decides, an inherited attribute.
#[cfg(feature = "xsd11")]
#[test]
fn layer_1_reports_what_layer_2_reports_where_xpath_reads_the_document() {
    const XSD: &str = r#"<xs:schema xmlns:xs="http://www.w3.org/2001/XMLSchema">
  <xs:attribute name="unit" type="xs:token" inheritable="true"/>
  <xs:complexType name="Checked">
    <xs:simpleContent>
      <xs:extension base="xs:integer">
        <xs:attribute name="kind" type="xs:token"/>
        <xs:assert test=". ge 0"/>
      </xs:extension>
    </xs:simpleContent>
  </xs:complexType>
  <xs:complexType name="Metres">
    <xs:simpleContent>
      <xs:extension base="xs:decimal"><xs:attribute name="note" type="xs:string"/></xs:extension>
    </xs:simpleContent>
  </xs:complexType>
  <xs:complexType name="Other">
    <xs:simpleContent>
      <xs:extension base="xs:string"><xs:attribute name="note" type="xs:string"/></xs:extension>
    </xs:simpleContent>
  </xs:complexType>
  <xs:element name="val" type="xs:integer">
    <xs:alternative test="@kind = 'checked'" type="Checked"/>
    <xs:alternative type="xs:integer"/>
  </xs:element>
  <xs:element name="len">
    <xs:alternative test="@unit = 'm'" type="Metres"/>
    <xs:alternative type="Other"/>
  </xs:element>
  <xs:complexType name="Item">
    <xs:simpleContent>
      <xs:extension base="xs:string">
        <xs:attribute name="kind" type="xs:token"/>
        <xs:attribute name="code" type="xs:decimal"/>
      </xs:extension>
    </xs:simpleContent>
  </xs:complexType>
  <xs:complexType name="Numbered">
    <xs:simpleContent>
      <xs:restriction base="Item">
        <xs:attribute name="code" type="xs:integer"/>
      </xs:restriction>
    </xs:simpleContent>
  </xs:complexType>
  <xs:element name="item" type="Item">
    <xs:alternative test="@kind = 'n'" type="Numbered"/>
  </xs:element>
  <xs:element name="doc">
    <xs:complexType>
      <xs:sequence>
        <xs:element name="pair" minOccurs="0" maxOccurs="unbounded">
          <xs:complexType>
            <xs:sequence>
              <xs:element name="a" type="xs:integer"/>
              <xs:element name="b" type="xs:integer"/>
              <xs:element name="s" type="xs:string" minOccurs="0"/>
            </xs:sequence>
            <xs:attribute name="sum" type="xs:integer" use="required"/>
            <xs:attribute name="tag" type="xs:token"/>
            <xs:assert test="a + b = @sum"/>
            <xs:assert test="not(s) or string-length(s) = string-length(@tag)"/>
          </xs:complexType>
        </xs:element>
        <xs:element ref="val" minOccurs="0" maxOccurs="unbounded"/>
        <xs:element ref="len" minOccurs="0" maxOccurs="unbounded"/>
        <xs:element ref="item" minOccurs="0" maxOccurs="unbounded"/>
      </xs:sequence>
      <xs:attribute ref="unit"/>
    </xs:complexType>
  </xs:element>
</xs:schema>"#;
    let schema_set = SchemaSetBuilder::with_version(XsdVersion::V1_1)
        .add_source(XSD, "file:///xpath.xsd")
        .expect("xpath.xsd accepted")
        .compile()
        .expect("the schema compiles")
        .into_schema_set();

    let documents: Vec<Vec<u8>> = (0..300)
        .map(|index| {
            let mut rng = Rng(7_000_003 + index as u64);
            let mut document = String::from("<doc");
            if rng.chance(60) {
                document.push_str(&format!(" unit=\"{}\"", rng.pick(&["m", "m", "ft", " m "])));
            }
            document.push('>');
            for _ in 0..rng.below(4) {
                let (a, b) = (rng.below(50), rng.below(50));
                let sum = if rng.chance(80) { a + b } else { a + b + 1 };
                let tag = rng.pick(&["", "x", "xy", "x y", " xy "]);
                let s = rng.pick(&[
                    "",
                    "x",
                    "xy",
                    "x&amp;y",
                    "<![CDATA[xy]]>",
                    "x<!--c-->y",
                    " xy",
                ]);
                document.push_str(&format!("<pair sum=\"{sum}\""));
                if rng.chance(70) {
                    document.push_str(&format!(" tag=\"{tag}\""));
                }
                document.push_str(&format!(
                    "><a>{}</a><b>{b}</b>",
                    if rng.chance(90) {
                        a.to_string()
                    } else {
                        "a".to_string()
                    }
                ));
                if rng.chance(60) {
                    document.push_str(&format!("<s>{s}</s>"));
                }
                document.push_str("</pair>");
            }
            for _ in 0..rng.below(4) {
                let kind = rng.pick(&[
                    "",
                    "",
                    " kind=\"checked\"",
                    " kind=\"other\"",
                    " kind=' checked '",
                ]);
                let value = rng.pick(&["42", "0", "-1", " 7 ", "x", "", "4&#50;", "4<!--c-->2"]);
                document.push_str(&format!("<val{kind}>{value}</val>"));
            }
            for _ in 0..rng.below(3) {
                let unit = rng.pick(&["", "", " unit=\"m\"", " unit=\"ft\""]);
                let note = rng.pick(&["", " note=\"n\""]);
                let value = rng.pick(&["1.5", "12", "long", "", " 3 ", "1e3"]);
                document.push_str(&format!("<len{unit}{note}>{value}</len>"));
            }
            for _ in 0..rng.below(3) {
                let kind = rng.pick(&["", " kind=\"n\"", " kind=\"s\"", " kind=\" n \""]);
                let code = rng.pick(&[
                    "",
                    " code=\"12\"",
                    " code=\"1.5\"",
                    " code=\"abc\"",
                    " code=\" 7 \"",
                ]);
                document.push_str(&format!("<item{kind}{code}>text</item>"));
            }
            document.push_str("</doc>");
            document.into_bytes()
        })
        .collect();

    let tally = compare_all(
        "assertions and type alternatives",
        &schema_set,
        ValidationFlags::PROCESS_ASSERTIONS,
        &documents,
    );
    assert!(tally.valid >= 20, "{} valid documents", tally.valid);
    assert!(
        tally.with_errors >= 100,
        "{} documents with errors",
        tally.with_errors
    );
    for code in [
        "cvc-assertion",
        "cvc-datatype-valid",
        "cvc-complex-type.3.2",
    ] {
        assert!(
            tally.constraints.iter().any(|c| c.starts_with(code)),
            "no {code} among {:?}",
            tally.constraints
        );
    }

    // Without assertions no fragment of the document is built, and the type
    // alternatives alone keep an attribute from being checked before its
    // element's type is known.
    let tally = compare_all(
        "type alternatives without assertions",
        &schema_set,
        ValidationFlags::empty(),
        &documents,
    );
    assert!(tally.valid >= 20, "{} valid documents", tally.valid);
    assert!(
        tally.with_errors >= 100,
        "{} documents with errors",
        tally.with_errors
    );
    assert!(
        !tally
            .constraints
            .iter()
            .any(|c| c.starts_with("cvc-assertion")),
        "an assertion was evaluated: {:?}",
        tally.constraints
    );
    assert!(
        tally.constraints.iter().any(|c| c == "cvc-datatype-valid"),
        "no cvc-datatype-valid among {:?}",
        tally.constraints
    );
}

/// Elements whose type is a complex type with simple content, of every way to
/// make one.
const LEAVES: &str = r#"<xs:schema xmlns:xs="http://www.w3.org/2001/XMLSchema">
  <xs:simpleType name="Amount">
    <xs:restriction base="xs:decimal">
      <xs:totalDigits value="8"/><xs:fractionDigits value="2"/><xs:minInclusive value="-100"/>
    </xs:restriction>
  </xs:simpleType>
  <xs:simpleType name="Code">
    <xs:restriction base="xs:token">
      <xs:pattern value="[A-Z][A-Za-z0-9 ]{0,7}"/><xs:maxLength value="6"/>
    </xs:restriction>
  </xs:simpleType>
  <xs:simpleType name="Either"><xs:union memberTypes="xs:int xs:date"/></xs:simpleType>

  <!-- An extension of a built-in type, and of types with facets. -->
  <xs:complexType name="Money">
    <xs:simpleContent>
      <xs:extension base="xs:decimal">
        <xs:attribute name="cur" type="xs:token" use="required"/>
        <xs:attribute name="v" type="xs:int" default="1"/>
      </xs:extension>
    </xs:simpleContent>
  </xs:complexType>
  <xs:complexType name="Priced">
    <xs:simpleContent>
      <xs:extension base="Amount"><xs:attribute name="cur" type="xs:token"/></xs:extension>
    </xs:simpleContent>
  </xs:complexType>
  <xs:complexType name="Coded">
    <xs:simpleContent>
      <xs:extension base="Code"><xs:attribute name="list" type="xs:string" fixed="L"/></xs:extension>
    </xs:simpleContent>
  </xs:complexType>
  <xs:complexType name="Text">
    <xs:simpleContent>
      <xs:extension base="xs:string"><xs:attribute name="cur" type="xs:token"/></xs:extension>
    </xs:simpleContent>
  </xs:complexType>
  <!-- Restrictions: facets of their own, attributes only, an inline type. -->
  <xs:complexType name="Short">
    <xs:simpleContent>
      <xs:restriction base="Money"><xs:totalDigits value="4"/><xs:maxInclusive value="500"/></xs:restriction>
    </xs:simpleContent>
  </xs:complexType>
  <xs:complexType name="ShortNoted">
    <xs:simpleContent>
      <xs:extension base="Short"><xs:attribute name="note" type="xs:string"/></xs:extension>
    </xs:simpleContent>
  </xs:complexType>
  <xs:complexType name="Trimmed">
    <xs:simpleContent>
      <xs:restriction base="Text"><xs:maxLength value="3"/><xs:whiteSpace value="collapse"/></xs:restriction>
    </xs:simpleContent>
  </xs:complexType>
  <xs:complexType name="MoneyV">
    <xs:simpleContent>
      <xs:restriction base="Money"><xs:attribute name="v" type="xs:int" use="required"/></xs:restriction>
    </xs:simpleContent>
  </xs:complexType>
  <xs:complexType name="Listed">
    <xs:simpleContent>
      <xs:restriction base="Text">
        <xs:simpleType>
          <xs:restriction base="xs:string"><xs:enumeration value="red"/><xs:enumeration value="dark blue"/></xs:restriction>
        </xs:simpleType>
      </xs:restriction>
    </xs:simpleContent>
  </xs:complexType>
  <xs:complexType name="Tokened">
    <xs:simpleContent>
      <xs:restriction base="Text"><xs:simpleType><xs:restriction base="xs:token"/></xs:simpleType></xs:restriction>
    </xs:simpleContent>
  </xs:complexType>
  <xs:complexType name="Loose" mixed="true">
    <xs:sequence><xs:element name="i" type="xs:int" minOccurs="0"/></xs:sequence>
  </xs:complexType>
  <xs:complexType name="Tight">
    <xs:simpleContent>
      <xs:restriction base="Loose"><xs:simpleType><xs:restriction base="Code"/></xs:simpleType></xs:restriction>
    </xs:simpleContent>
  </xs:complexType>
  <xs:complexType name="Never" abstract="true">
    <xs:simpleContent><xs:extension base="Money"/></xs:simpleContent>
  </xs:complexType>
  <!-- Contents that need the value, or a member or an item type. -->
  <xs:complexType name="Number">
    <xs:simpleContent>
      <xs:extension base="xs:integer"><xs:attribute name="g" type="xs:token"/></xs:extension>
    </xs:simpleContent>
  </xs:complexType>
  <xs:complexType name="Named">
    <xs:simpleContent>
      <xs:extension base="xs:token"><xs:attribute name="id" type="xs:ID"/></xs:extension>
    </xs:simpleContent>
  </xs:complexType>
  <xs:complexType name="Pointer">
    <xs:simpleContent>
      <xs:extension base="xs:IDREF"><xs:attribute name="g" type="xs:token"/></xs:extension>
    </xs:simpleContent>
  </xs:complexType>
  <xs:complexType name="Identified">
    <xs:simpleContent>
      <xs:extension base="xs:ID"><xs:attribute name="g" type="xs:token"/></xs:extension>
    </xs:simpleContent>
  </xs:complexType>
  <xs:complexType name="Double">
    <xs:simpleContent>
      <xs:extension base="xs:double"><xs:attribute name="g" type="xs:token"/></xs:extension>
    </xs:simpleContent>
  </xs:complexType>
  <xs:complexType name="OneOf">
    <xs:simpleContent>
      <xs:extension base="Either"><xs:attribute name="g" type="xs:token"/></xs:extension>
    </xs:simpleContent>
  </xs:complexType>

  <xs:element name="money" type="Money"/>
  <xs:element name="priced" type="Priced"/>
  <xs:element name="coded" type="Coded"/>
  <xs:element name="text" type="Text"/>
  <xs:element name="short" type="Short"/>
  <xs:element name="noted" type="ShortNoted"/>
  <xs:element name="trimmed" type="Trimmed"/>
  <xs:element name="moneyV" type="MoneyV"/>
  <xs:element name="listed" type="Listed"/>
  <xs:element name="tight" type="Tight"/>
  <xs:element name="double" type="Double"/>
  <xs:element name="oneOf" type="OneOf"/>
  <xs:element name="fixed" type="Priced" fixed="1.5"/>
  <xs:element name="fixedText" type="Text" fixed="F X"/>
  <xs:element name="dflt" type="Coded" default="Abc"/>
  <xs:element name="fixedSpaces" type="Text" fixed="a  b"/>
  <xs:element name="dfltSpaces" type="Text" default="a  b"/>
  <xs:element name="none" type="Priced" nillable="true"/>
  <xs:element name="n" type="Number"/>
  <xs:element name="ref" type="Number"/>
  <xs:element name="named" type="Named"/>
  <xs:element name="pointer" type="Pointer"/>
  <xs:element name="identified" type="Identified"/>
  <!-- The constraint's element is the leaf its field selects. -->
  <xs:element name="own" type="Number">
    <xs:key name="kOwn"><xs:selector xpath="."/><xs:field xpath="."/><xs:field xpath="@g"/></xs:key>
  </xs:element>
  <xs:element name="doc">
    <xs:complexType>
      <xs:choice minOccurs="0" maxOccurs="unbounded">
        <xs:element ref="money"/><xs:element ref="priced"/><xs:element ref="coded"/>
        <xs:element ref="text"/><xs:element ref="short"/><xs:element ref="noted"/>
        <xs:element ref="trimmed"/><xs:element ref="moneyV"/><xs:element ref="listed"/>
        <xs:element ref="tight"/><xs:element ref="double"/><xs:element ref="oneOf"/>
        <xs:element ref="fixed"/><xs:element ref="fixedText"/><xs:element ref="dflt"/>
        <xs:element ref="fixedSpaces"/><xs:element ref="dfltSpaces"/>
        <xs:element ref="none"/><xs:element ref="n"/><xs:element ref="ref"/>
        <xs:element ref="named"/><xs:element ref="pointer"/><xs:element ref="identified"/>
        <xs:element ref="own"/>
      </xs:choice>
    </xs:complexType>
    <xs:key name="kN"><xs:selector xpath="n"/><xs:field xpath="."/></xs:key>
    <xs:keyref name="rN" refer="kN"><xs:selector xpath="ref"/><xs:field xpath="."/></xs:keyref>
    <xs:unique name="uCoded"><xs:selector xpath="coded|tight"/><xs:field xpath="."/></xs:unique>
  </xs:element>
</xs:schema>"#;

fn single_schema(version: XsdVersion, xsd: &str) -> SchemaSet {
    SchemaSetBuilder::with_version(version)
        .add_source(xsd, "file:///leaves.xsd")
        .expect("the schema is accepted")
        .compile()
        .expect("the schema compiles")
        .into_schema_set()
}

/// Drives each document every way: all must agree, and must find it valid
/// (`""`) or report this constraint first.
fn check_verdicts(
    label: &str,
    schema_set: &SchemaSet,
    extra: ValidationFlags,
    cases: &[(&str, &str)],
) {
    for (document, constraint) in cases {
        // Declared here, to keep the cases short.
        let name_end = document.find([' ', '>', '/']).expect("a start tag");
        let (start, rest) = document.split_at(name_end);
        let document = format!("{start} xmlns:xsi=\"{XSI}\"{rest}");
        compare_all(label, schema_set, extra, &[document.clone().into_bytes()]);
        let flags = ValidationFlags::default() | extra;
        let seen = drive(schema_set, flags, document.as_bytes(), Way::Stream);
        let as_expected = match seen.errors.first() {
            None => constraint.is_empty() && seen.outcome.starts_with("Some(Valid)"),
            Some(error) => {
                !constraint.is_empty()
                    && seen.outcome.starts_with("Some(Invalid)")
                    && error.contains(&format!("constraint: \"{constraint}\""))
            }
        };
        assert!(
            as_expected,
            "{label}: expected {constraint:?}, got {seen:?} for\n{document}"
        );
    }
}

/// Every way to make simple content, with a value that it takes and one that
/// it does not, and everything else that can decide about such an element.
#[test]
fn a_leaf_with_simple_content_gets_the_verdict_of_its_content_type() {
    let leaves = [
        // An extension of a built-in type: the value, and the attributes.
        ("<money cur='E'>1.50</money>", ""),
        ("<money cur='E'> 1.50\n</money>", ""),
        ("<money cur='E'>1.5O</money>", "cvc-datatype-valid"),
        ("<money cur='E'></money>", "cvc-datatype-valid"),
        ("<money cur='E'/>", "cvc-datatype-valid"),
        ("<money cur='E'>1<!--c-->.5</money>", ""),
        ("<money cur='E'>1<!--c-->.5.</money>", "cvc-datatype-valid"),
        ("<money>1.50</money>", "cvc-complex-type.4"),
        ("<money cur='E' v='x'>1.50</money>", "cvc-datatype-valid"),
        (
            "<money cur='E' w='x'>1.50</money>",
            "cvc-complex-type.3.2.2",
        ),
        // Of a type with facets.
        ("<priced>-100</priced>", ""),
        ("<priced>-100.01</priced>", "cvc-minInclusive-valid"),
        ("<priced>1.234</priced>", "cvc-fractionDigits-valid"),
        ("<coded>  Ab  </coded>", ""),
        ("<coded>ab</coded>", "cvc-pattern-valid"),
        ("<coded>ABCDEFG</coded>", "cvc-maxLength-valid"),
        ("<coded/>", "cvc-pattern-valid"),
        // A restriction with facets of its own, and what derives from it:
        // valid for the type below, not for this one.
        ("<short cur='E'>500</short>", ""),
        ("<short cur='E'>12345</short>", "cvc-totalDigits-valid"),
        ("<short cur='E'>501</short>", "cvc-maxInclusive-valid"),
        ("<noted cur='E'>500</noted>", ""),
        ("<noted cur='E'>501</noted>", "cvc-maxInclusive-valid"),
        ("<text>abcd</text>", ""),
        ("<trimmed>  a  b </trimmed>", ""),
        ("<trimmed>abcd</trimmed>", "cvc-maxLength-valid"),
        // A restriction of the attributes only.
        ("<moneyV cur='E' v='2'>1.50</moneyV>", ""),
        ("<moneyV cur='E' v='2'>x</moneyV>", "cvc-datatype-valid"),
        ("<moneyV cur='E'>1.50</moneyV>", "cvc-complex-type.4"),
        // A restriction to an inline type, of simple and of mixed content.
        ("<listed>dark blue</listed>", ""),
        ("<listed>blue</listed>", "cvc-enumeration-valid"),
        ("<tight>Ab</tight>", ""),
        ("<tight>ab</tight>", "cvc-pattern-valid"),
        // Contents that the lexical form does not decide.
        ("<double>1e3</double>", ""),
        ("<double>1e</double>", "cvc-datatype-valid"),
        ("<oneOf>2024-02-29</oneOf>", ""),
        ("<oneOf>2024-02-30</oneOf>", "cvc-simple-type"),
        // A fixed value is compared by value, a default stands for nothing.
        ("<fixed>1.50</fixed>", ""),
        ("<fixed>1.6</fixed>", "cvc-elt.5.2.2"),
        ("<fixed/>", ""),
        ("<fixedText>F X</fixedText>", ""),
        ("<fixedText>F  X</fixedText>", "cvc-elt.5.2.2"),
        ("<dflt/>", ""),
        ("<dflt></dflt>", ""),
        ("<dflt><!--c--></dflt>", ""),
        ("<dflt> </dflt>", "cvc-pattern-valid"),
        ("<dflt>B</dflt>", ""),
        ("<dflt>b</dflt>", "cvc-pattern-valid"),
        ("<fixedSpaces>a  b</fixedSpaces>", ""),
        ("<dfltSpaces/>", ""),
        ("<dfltSpaces xsi:type='Tokened'/>", "cvc-elt.5.1.1"),
        ("<dfltSpaces xsi:type='Tokened'>a  b</dfltSpaces>", ""),
        // A nilled element has no content.
        ("<none xsi:nil='true' cur='E'/>", ""),
        ("<none xsi:nil='true' cur='E'></none>", ""),
        ("<none xsi:nil='true'>1.5</none>", "cvc-elt.3.2.1"),
        ("<none xsi:nil='false'>1.5</none>", ""),
        ("<none xsi:nil='false'>x</none>", "cvc-datatype-valid"),
        ("<none xsi:nil='false'/>", "cvc-datatype-valid"),
        ("<money cur='E' xsi:nil='true'/>", "cvc-elt.3.1"),
        // The type is the one that `xsi:type` names.
        ("<money cur='E' xsi:type='Short'>500</money>", ""),
        (
            "<money cur='E' xsi:type='Short'>501</money>",
            "cvc-maxInclusive-valid",
        ),
        (
            "<money cur='E' xsi:type='MoneyV'>1.5</money>",
            "cvc-complex-type.4",
        ),
        ("<money cur='E' v='1' xsi:type='MoneyV'>1.5</money>", ""),
        ("<money cur='E' xsi:type='Never'>1.5</money>", "cvc-type.2"),
        (
            "<text xsi:type='Trimmed'>abcd</text>",
            "cvc-maxLength-valid",
        ),
        ("<text xsi:type='Listed'>red</text>", ""),
        (
            "<text xsi:type='Listed'>abc</text>",
            "cvc-enumeration-valid",
        ),
        // An element among the text.
        ("<money cur='E'><b/>1</money>", "cvc-complex-type.2.4"),
        ("<money cur='E'>1<b/></money>", "cvc-complex-type.2.4"),
        // IDs and IDREFs, in the content and beside it.
        ("<named id='a'>x</named>", ""),
        ("<named id='1'>x</named>", "cvc-datatype-valid"),
        ("<identified>a</identified>", ""),
        ("<pointer>a</pointer>", "cvc-id.1"),
        // A constraint of the leaf itself.
        ("<own g='a'>1</own>", ""),
        ("<own>1</own>", "cvc-identity-constraint.4.2.1"),
    ];
    let documents = [
        // Fields are compared by value.
        ("<doc><n>1</n><n>2</n><ref>01</ref><ref>+2</ref></doc>", ""),
        (
            "<doc><n>1</n><n>01</n></doc>",
            "cvc-identity-constraint.4.2.2",
        ),
        (
            "<doc><n g='a'>1</n><ref>2</ref></doc>",
            "cvc-identity-constraint.4.3",
        ),
        (
            "<doc><coded>A b</coded><tight>  A  b </tight></doc>",
            "cvc-identity-constraint.4.2.2",
        ),
        ("<doc><own g='a'>1</own><own g='a'>1</own></doc>", ""),
        ("<doc><named id='a'>x</named><pointer>a</pointer></doc>", ""),
        (
            "<doc><named id='a'>x</named><named id='a'>x</named></doc>",
            "cvc-id.2",
        ),
        (
            "<doc><named id='a'>x</named><identified>a</identified></doc>",
            "cvc-id.2",
        ),
        (
            "<doc><named id='a'>x</named><pointer>b</pointer></doc>",
            "cvc-id.1",
        ),
    ];
    for version in [XsdVersion::V1_0, XsdVersion::V1_1] {
        let label = format!("{version:?}");
        let schema_set = single_schema(version, LEAVES);
        let check = |cases: &[(&str, &str)]| {
            check_verdicts(&label, &schema_set, ValidationFlags::empty(), cases);
        };
        // The leaf as the root, and under a parent.
        check(&leaves);
        for (leaf, constraint) in leaves {
            check(&[(&format!("<doc>{leaf}</doc>"), constraint)]);
        }
        check(&documents);
        // The value that the type named by `xsi:type` reads in the text is
        // compared with the value of the declaration, which its own type
        // reads (Structures 1.1 §3.3.4.3 clause 5.2.2.2.2).
        if version == XsdVersion::V1_1 {
            check(&[(
                "<fixedSpaces xsi:type='Tokened'>a  b</fixedSpaces>",
                "cvc-elt.5.2.2",
            )]);
        }
    }
}

/// A handler that keeps the normalized value of each element, and whether it
/// came with a typed value.
struct KeepsValues(Vec<(Option<String>, bool)>);

impl ValidationEventHandler for KeepsValues {
    type Error = Infallible;
    fn wants_typed_values(&self) -> bool {
        true
    }
    fn after_end_element_values(
        &mut self,
        _: &EndElementInfo,
        values: EndElementValues<'_>,
        _: usize,
    ) -> Result<(), Infallible> {
        self.0.push((
            values.normalized_value.map(str::to_string),
            values.typed_value.is_some(),
        ));
        Ok(())
    }
}

/// A handler that takes the values gets those of such a leaf as long as the
/// run retains them, whatever a drive without one checks by its form alone.
#[test]
fn a_handler_gets_the_value_of_a_leaf_with_simple_content() {
    let leaves = [
        ("<money cur='E'> 1.50 </money>", Some("1.50")),
        ("<priced>7</priced>", Some("7")),
        ("<coded>  A  b </coded>", Some("A b")),
        ("<text>  a </text>", Some("  a ")),
        ("<short cur='E'>500</short>", Some("500")),
        ("<moneyV cur='E' v='2'>1.50</moneyV>", Some("1.50")),
        ("<listed>dark blue</listed>", Some("dark blue")),
        ("<tight> Ab </tight>", Some("Ab")),
        ("<fixed>1.50</fixed>", Some("1.50")),
        ("<dflt/>", Some("Abc")),
        ("<money cur='E'>x</money>", None),
    ];
    for version in [XsdVersion::V1_0, XsdVersion::V1_1] {
        let schema_set = single_schema(version, LEAVES);
        let validator = SchemaValidator::new(&schema_set, ValidationFlags::default());
        for (leaf, value) in leaves {
            let (mut errors, mut warnings) = (Vec::new(), Vec::new());
            let mut runtime = validator.start_run(CollectingValidationSink {
                errors: &mut errors,
                warnings: &mut warnings,
            });
            let mut handler = KeepsValues(Vec::new());
            drive_quick_xml_with_bytes(leaf.as_bytes(), &mut runtime, &schema_set, &mut handler)
                .expect("well-formed");
            assert_eq!(
                handler.0,
                [(value.map(str::to_string), value.is_some())],
                "{version:?}: {leaf}"
            );
        }
    }
}

/// One leaf of [`LEAVES`], with whatever attributes and text.
fn leaf_with_simple_content(writer: &mut Writer<'_>, bad: u64) -> String {
    let (name, kind) = [
        ("money", "decimal"),
        ("money", "decimal"),
        ("priced", "Amount"),
        ("coded", "Code"),
        ("text", "string"),
        ("short", "Amount"),
        ("noted", "decimal"),
        ("trimmed", "Colour"),
        ("moneyV", "int"),
        ("listed", "Colour"),
        ("tight", "Code"),
        ("double", "double"),
        ("oneOf", "date"),
        ("fixed", "Amount"),
        ("fixedText", "Colour"),
        ("dflt", "Code"),
        ("none", "Amount"),
        ("n", "integer"),
        ("ref", "integer"),
        ("named", "token"),
        ("pointer", "ID"),
        ("identified", "ID"),
        ("own", "integer"),
    ][writer.rng.below(23)];
    let mut on = String::new();
    let attributes: &[(&str, &str, u64)] = match name {
        "money" | "short" | "noted" => &[("cur", "token", 95), ("v", "int", 25)],
        "moneyV" => &[("cur", "token", 97), ("v", "int", 95)],
        "coded" | "dflt" => &[("list", "Kept", 4)],
        "named" => &[("id", "ID", 40)],
        "own" => &[("g", "token", 90)],
        "n" | "ref" | "double" | "oneOf" | "pointer" | "identified" => &[("g", "token", 30)],
        _ => &[("cur", "token", 30)],
    };
    for (attribute, kind, percent) in attributes {
        if writer.rng.chance(*percent) {
            let value = writer.literal(kind, bad);
            on.push_str(&format!(" {attribute}={}", writer.quoted(value)));
        }
    }
    if writer.rng.chance(12) {
        let type_name = match name {
            "money" => writer
                .rng
                .pick(&["Short", "MoneyV", "Money", "ShortNoted", "Never"]),
            "text" => writer.rng.pick(&["Trimmed", "Listed", "Text"]),
            _ => writer.rng.pick(&["Priced", "xs:decimal", "Nope"]),
        };
        on.push_str(&format!(" xsi:type=\"{type_name}\""));
    }
    if writer.rng.chance(if name == "none" { 40 } else { 1 }) {
        let nil = writer.rng.pick(&["true", "true", "1", "false", "bogus"]);
        on.push_str(&format!(" xsi:nil=\"{nil}\""));
        if writer.rng.chance(60) {
            return format!("<{name}{on}/>");
        }
    }
    let roll = writer.rng.below(100);
    if (name == "short" || name == "noted") && roll < 50 {
        let value = writer.rng.pick(&["500", "0.5", " 1 ", "501", "12345"]);
        return format!("<{name}{on}>{}</{name}>", writer.text(value));
    }
    if name == "fixed" && roll < 70 {
        let value = writer.rng.pick(&["1.5", "1.50", " +1.5 ", ""]);
        return format!("<{name}{on}>{}</{name}>", writer.text(value));
    }
    if name == "fixedText" && roll < 70 {
        return format!("<{name}{on}>{}</{name}>", writer.text("F X"));
    }
    if name == "dflt" && roll < 40 {
        let body = writer.rng.pick(&["", "<!--c-->", "<![CDATA[]]>", " "]);
        return format!("<{name}{on}>{body}</{name}>");
    }
    if (name == "n" && roll < 85) || (name == "ref" && roll < 70) {
        // Numbers that meet: keys, duplicates and references to them.
        let value = writer.rng.below(if name == "n" { 400 } else { 40 });
        return format!("<{name}{on}>{value}</{name}>");
    }
    if roll < 2 {
        let value = writer.literal(kind, bad);
        let text = writer.text(value);
        return format!(
            "<{name}{on}>{text}<b/>{}</{name}>",
            writer.rng.pick(&["", "1"])
        );
    }
    writer.leaf(name, kind, "", bad, &on)
}

/// Documents of up to eight leaves; `around` gives the start tag and the end
/// tag, `leaf` writes one of them, with invalid values so many times in a
/// hundred.
fn documents_of_leaves(
    count: usize,
    seed: u64,
    around: impl Fn(&mut Rng) -> (String, String),
    leaf: impl Fn(&mut Writer<'_>, u64) -> String,
) -> Vec<Vec<u8>> {
    (0..count)
        .map(|index| {
            let mut rng = Rng(seed.wrapping_mul(1_000_003).wrapping_add(index as u64));
            let (mut document, end) = around(&mut rng);
            let bad = [0, 0, 10, 30][rng.below(4)];
            let leaves = 1 + rng.below(8);
            let indent = rng.pick(&["", "\n  "]);
            let mut writer = Writer {
                rng: &mut rng,
                index,
                xml11: false,
                style: "default",
                xsi_at: "root",
                xsi_prefix: "xsi",
                other_at_root: false,
                indent,
                ids: Vec::new(),
            };
            for _ in 0..leaves {
                document.push_str(writer.indent);
                document.push_str(&leaf(&mut writer, bad));
            }
            document.push_str(&end);
            document.into_bytes()
        })
        .collect()
}

/// The leaves of [`LEAVES`] in made-up documents: every spelling of their
/// text, several to a document, with the fields and the IDs of all of them.
#[test]
fn layer_1_reports_what_layer_2_reports_of_leaves_with_simple_content() {
    let documents = documents_of_leaves(
        600,
        3,
        |_| {
            let start =
                format!("<doc xmlns:xsi=\"{XSI}\" xmlns:xs=\"http://www.w3.org/2001/XMLSchema\">");
            (start, "</doc>".to_string())
        },
        leaf_with_simple_content,
    );
    for version in [XsdVersion::V1_0, XsdVersion::V1_1] {
        let schema_set = single_schema(version, LEAVES);
        let label = format!("{version:?}");
        let tally = compare_all(&label, &schema_set, ValidationFlags::empty(), &documents);
        assert!(tally.valid >= 60, "{label}: {} valid", tally.valid);
        assert!(
            tally.with_errors >= 200,
            "{label}: {} with errors",
            tally.with_errors
        );
        for code in [
            "cvc-complex-type.2.4",
            "cvc-complex-type.4",
            "cvc-datatype-valid",
            "cvc-elt.3.2.1",
            "cvc-elt.5.2.2",
            "cvc-enumeration-valid",
            "cvc-fractionDigits-valid",
            "cvc-id.1",
            "cvc-id.2",
            "cvc-identity-constraint.4.2.1",
            "cvc-identity-constraint.4.2.2",
            "cvc-identity-constraint.4.3",
            "cvc-maxInclusive-valid",
            "cvc-maxLength-valid",
            "cvc-pattern-valid",
            "cvc-totalDigits-valid",
            "cvc-type.2",
        ] {
            assert!(
                tally.constraints.contains(code),
                "{label}: no {code} among {:?}",
                tally.constraints
            );
        }
    }
}

/// Under XSD 1.1: assertions of the leaf's type, of a type it derives from
/// and of its parent, which read the value, and type alternatives, which
/// decide what the content is.
#[cfg(feature = "xsd11")]
#[test]
fn a_leaf_with_simple_content_gets_its_verdict_where_xpath_reads_the_document() {
    const XSD: &str = r#"<xs:schema xmlns:xs="http://www.w3.org/2001/XMLSchema">
  <xs:attribute name="unit" type="xs:token" inheritable="true"/>
  <xs:complexType name="Number">
    <xs:simpleContent>
      <xs:extension base="xs:integer"><xs:attribute name="k" type="xs:token"/></xs:extension>
    </xs:simpleContent>
  </xs:complexType>
  <!-- An assertion of the type; one that is inherited; one that is a facet. -->
  <xs:complexType name="Even">
    <xs:simpleContent>
      <xs:extension base="Number"><xs:assert test="$value mod 2 = 0"/></xs:extension>
    </xs:simpleContent>
  </xs:complexType>
  <xs:complexType name="EvenNoted">
    <xs:simpleContent>
      <xs:extension base="Even"><xs:attribute name="note" type="xs:string"/></xs:extension>
    </xs:simpleContent>
  </xs:complexType>
  <xs:complexType name="EvenKeyed">
    <xs:simpleContent>
      <xs:restriction base="Even"><xs:attribute name="k" type="xs:token" use="required"/></xs:restriction>
    </xs:simpleContent>
  </xs:complexType>
  <xs:complexType name="NotThirteen">
    <xs:simpleContent>
      <xs:restriction base="Number"><xs:assertion test="$value ne 13"/></xs:restriction>
    </xs:simpleContent>
  </xs:complexType>
  <xs:simpleType name="Odd">
    <xs:restriction base="xs:integer"><xs:assertion test="$value mod 2 = 1"/></xs:restriction>
  </xs:simpleType>
  <xs:complexType name="OddNoted">
    <xs:simpleContent>
      <xs:extension base="Odd"><xs:attribute name="note" type="xs:string"/></xs:extension>
    </xs:simpleContent>
  </xs:complexType>
  <!-- What the alternatives choose from. -->
  <xs:complexType name="Limit">
    <xs:simpleContent>
      <xs:extension base="xs:decimal"><xs:attribute ref="unit"/></xs:extension>
    </xs:simpleContent>
  </xs:complexType>
  <xs:complexType name="UpToTen">
    <xs:simpleContent>
      <xs:restriction base="Limit"><xs:maxInclusive value="10"/></xs:restriction>
    </xs:simpleContent>
  </xs:complexType>
  <xs:complexType name="Whole">
    <xs:simpleContent>
      <xs:restriction base="Limit">
        <xs:simpleType><xs:restriction base="xs:integer"/></xs:simpleType>
      </xs:restriction>
    </xs:simpleContent>
  </xs:complexType>
  <xs:complexType name="AtLeastOne">
    <xs:simpleContent>
      <xs:extension base="Limit"><xs:assert test="$value ge 1"/></xs:extension>
    </xs:simpleContent>
  </xs:complexType>
  <xs:complexType name="Word">
    <xs:simpleContent>
      <xs:extension base="xs:token"><xs:attribute name="k" type="xs:token"/></xs:extension>
    </xs:simpleContent>
  </xs:complexType>

  <xs:element name="number" type="Number"/>
  <xs:element name="even" type="Even"/>
  <xs:element name="evenNoted" type="EvenNoted"/>
  <xs:element name="evenKeyed" type="EvenKeyed"/>
  <xs:element name="notThirteen" type="NotThirteen"/>
  <xs:element name="oddNoted" type="OddNoted"/>
  <xs:element name="limit" type="Limit">
    <xs:alternative test="@unit = 'ten'" type="UpToTen"/>
    <xs:alternative test="@unit = 'whole'" type="Whole"/>
    <xs:alternative test="@unit = 'one'" type="AtLeastOne"/>
    <xs:alternative test="@unit = 'no'" type="xs:error"/>
  </xs:element>
  <xs:element name="word" type="Word"/>
  <xs:element name="doc">
    <xs:complexType>
      <xs:choice minOccurs="0" maxOccurs="unbounded">
        <xs:element ref="number"/><xs:element ref="even"/><xs:element ref="evenNoted"/>
        <xs:element ref="evenKeyed"/><xs:element ref="notThirteen"/><xs:element ref="oddNoted"/>
        <xs:element ref="limit"/><xs:element ref="word"/><xs:element ref="read"/>
      </xs:choice>
      <xs:attribute ref="unit"/>
    </xs:complexType>
  </xs:element>
  <xs:element name="read">
    <xs:complexType>
      <xs:choice minOccurs="0" maxOccurs="unbounded">
        <xs:element ref="number"/><xs:element ref="word"/>
      </xs:choice>
      <xs:attribute name="sum" type="xs:integer"/>
      <xs:assert test="not(@sum) or sum(number) = @sum"/>
      <xs:assert test="every $w in word satisfies string-length($w) le 5"/>
    </xs:complexType>
  </xs:element>
</xs:schema>"#;
    let schema_set = single_schema(XsdVersion::V1_1, XSD);

    let decided_without_assertions = [
        ("<number>7</number>", ""),
        ("<number>x</number>", "cvc-datatype-valid"),
        ("<even>8</even>", ""),
        ("<even>x</even>", "cvc-datatype-valid"),
        ("<evenKeyed k='a'>8</evenKeyed>", ""),
        ("<evenKeyed>8</evenKeyed>", "cvc-complex-type.4"),
        // The type is the one of the alternative that the attributes choose,
        // among them an inherited one.
        ("<limit>10.5</limit>", ""),
        ("<limit unit='m'>10.5</limit>", ""),
        ("<limit unit='ten'>10</limit>", ""),
        ("<limit unit='ten'>10.5</limit>", "cvc-maxInclusive-valid"),
        ("<limit unit='whole'>10</limit>", ""),
        ("<limit unit='whole'>10.5</limit>", "cvc-datatype-valid"),
        ("<limit unit='one'>1</limit>", ""),
        ("<doc unit='ten'><limit>10</limit></doc>", ""),
        (
            "<doc unit='ten'><limit>10.5</limit></doc>",
            "cvc-maxInclusive-valid",
        ),
        ("<doc unit='ten'><limit unit='m'>10.5</limit></doc>", ""),
        (
            "<doc unit='whole'><limit>10.5</limit></doc>",
            "cvc-datatype-valid",
        ),
    ];
    let decided_by_assertions = [
        ("<even>7</even>", "cvc-assertion"),
        ("<evenNoted note='n'>8</evenNoted>", ""),
        ("<evenNoted note='n'>7</evenNoted>", "cvc-assertion"),
        ("<evenKeyed k='a'>7</evenKeyed>", "cvc-assertion"),
        ("<notThirteen>12</notThirteen>", ""),
        ("<notThirteen>13</notThirteen>", "cvc-assertion"),
        ("<oddNoted>7</oddNoted>", ""),
        ("<oddNoted>8</oddNoted>", "cvc-assertion"),
        ("<limit unit='one'>0.5</limit>", "cvc-assertion"),
        ("<doc unit='one'><limit>0.5</limit></doc>", "cvc-assertion"),
        // The assertion of the parent reads the value of the leaf.
        (
            "<read sum='10'><number>7</number><number> 03 </number></read>",
            "",
        ),
        (
            "<read sum='11'><number>7</number><number>3</number></read>",
            "cvc-assertion",
        ),
        ("<read><word k='a'>  ab  cd  </word></read>", ""),
        ("<read><word k='a'>abc  de</word></read>", "cvc-assertion"),
    ];
    let with_assertions = ValidationFlags::PROCESS_ASSERTIONS;
    let label = "with assertions";
    check_verdicts(
        label,
        &schema_set,
        with_assertions,
        &decided_without_assertions,
    );
    check_verdicts(label, &schema_set, with_assertions, &decided_by_assertions);
    check_verdicts(
        "without assertions",
        &schema_set,
        ValidationFlags::empty(),
        &decided_without_assertions,
    );

    let documents = documents_of_leaves(
        500,
        4,
        |rng| {
            let sum = 5 * rng.below(6);
            let start = match rng.below(6) {
                0 | 1 => "<doc>".to_string(),
                2 => "<doc unit='ten'>".to_string(),
                3 => "<doc unit='whole'>".to_string(),
                4 => "<doc><read>".to_string(),
                _ => format!("<doc unit='one'><read sum='{sum}'>"),
            };
            let end = if start.contains("<read") {
                "</read></doc>"
            } else {
                "</doc>"
            };
            (start, end.to_string())
        },
        |writer, bad| {
            let name = writer.rng.pick(&[
                "number",
                "number",
                "number",
                "word",
                "word",
                "even",
                "evenNoted",
                "evenKeyed",
                "notThirteen",
                "oddNoted",
                "limit",
                "limit",
                "limit",
            ]);
            let mut on = String::new();
            if name == "evenKeyed" || (name != "limit" && writer.rng.chance(15)) {
                on.push_str(" k='a'");
            }
            if name == "limit" && writer.rng.chance(60) {
                let unit = writer
                    .rng
                    .pick(&["ten", "whole", "one", "m", " ten ", "no"]);
                on.push_str(&format!(" unit='{unit}'"));
            }
            if name == "word" {
                return writer.leaf(name, "token", "", bad, &on);
            }
            if writer.rng.chance(20) {
                return writer.leaf(name, "integer", "", bad, &on);
            }
            let value = match name {
                "limit" => writer.rng.pick(&["1", "10", "10.5", "0.5", "7"]),
                "even" | "evenNoted" | "evenKeyed" => writer.rng.pick(&["2", "4", "16", "3"]),
                "oddNoted" => writer.rng.pick(&["1", "3", "5", "4"]),
                _ => writer.rng.pick(&["5", "10", "15", "13"]),
            };
            format!("<{name}{on}>{}</{name}>", writer.text(value))
        },
    );
    // Assertions that are facets of a simple type are evaluated either way.
    for (label, extra) in [
        (label, with_assertions),
        ("without assertions", ValidationFlags::empty()),
    ] {
        let tally = compare_all(label, &schema_set, extra, &documents);
        assert!(tally.valid >= 50, "{label}: {} valid", tally.valid);
        assert!(
            tally.with_errors >= 150,
            "{label}: {} with errors",
            tally.with_errors
        );
        for code in [
            "cvc-assertion",
            "cvc-datatype-valid",
            "cvc-maxInclusive-valid",
        ] {
            assert!(
                tally.constraints.contains(code),
                "{label}: no {code} among {:?}",
                tally.constraints
            );
        }
    }
}
