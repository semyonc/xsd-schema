# What's New in 0.4

0.4.0 adds validation generated at build time, for schemas that are known when
a project is built, and is a second correctness release: it changes verdicts
where 0.3.x was wrong. It also renews the dependencies, takes quick-xml's types
out of the public API and needs Rust 1.88. This page is the overview; the
detail is in the [upgrade guide](UPGRADING_0_4.md) and the
[CHANGELOG](../CHANGELOG.md). Coming from 0.2.x, read
[What's New in 0.3](WHATS_NEW_0_3.md) first.

## Generated validation

A build script compiles a schema and writes its validation tables as Rust
source; the program includes them as a module and validates without loading a
schema at run time. [Generated Validation](GENERATED_VALIDATION.md) is the
guide, and [`examples/generated-validation`](../examples/generated-validation)
a complete project to copy.

- **Three lines to set up.** `codegen::Configuration` in `build.rs` (feature
  `codegen`), `include_validator!(order)` in the program (feature `plan`),
  then `order::validate(&bytes)`.
- **Same verdicts, by construction.** The module's `check` answers
  `Verdict::Valid` from the tables alone, and only for a document the dynamic
  validator accepts; for every other document it answers `Verdict::Unknown`.
  `validate` runs `check` and gives the documents it does not answer to the
  dynamic validator, over a schema set compiled from the schema documents
  embedded in the module, so it accepts exactly what that validator accepts
  and returns its errors. Coverage changes speed, never the verdict.
- **Fast on what the tables answer.** On the README's 15.56 MB corpus `check`
  takes 61 ms where streaming validation takes 227 ms, and 4.1 ms instead of
  31 ms on a 990-item NF-e document. The tables are `static`, shared by every
  thread, and a program that calls only `check` links neither the schema
  documents nor the dynamic validator.
- **What the tables cover.** Content models, attribute uses and simple types
  with their facets; wildcards, `xs:anyType`, `xsi:type` and `xsi:nil`, mixed
  content, lists and unions, substitution groups, `xs:QName` values. Of the
  valid documents of the W3C suite `check` answers 88.7 % itself in the XSD
  1.0 tests, and 34 % in the XSD 1.1 tests, which are about the constructs the
  tables leave out. The
  [coverage section](GENERATED_VALIDATION.md#coverage) lists what is left to
  the dynamic validator (`xs:all`, most identity constraints, the XSD 1.1
  assertions and type alternatives, among others), and the generator's report
  says what a given schema uses of it.
- **Reproducible builds.** The generated text is the same in any directory,
  names no path of the build machine unless a schema document writes one, and
  compiles for any target; Cargo runs the build script again when a schema
  document it read changes.

With none of the features `plan` and `codegen` the crate is as it was.

## Other new capabilities

- **Readers that read a document in place.** `drive_quick_xml_bytes`,
  `drive_quick_xml_with_bytes` and `BufferDocumentBuilder::build_bytes` take a
  `&[u8]` and borrow each event from it instead of copying it into a buffer
  first; they check, report and build exactly what the `BufRead` functions
  do.
- **A clock for validation (XSD 1.1).** `ValidationRuntime::set_current_time`
  gives a run its current dateTime, so a verdict that depends on
  `fn:current-dateTime` is reproducible, and validation has a clock on
  `wasm32-unknown-unknown`.
- **Typed values at the element's end.** A `ValidationEventHandler` that asks
  (`wants_typed_values`) is lent each element's typed value and normalized
  value as the run found them (`after_end_element_values`), so a handler that
  builds typed records needs no second validation of the lexical forms.

## Correctness and conformance

The W3C XSD 1.0 suite passes 39,461 of 39,510 tests (the 15 failures are the
documented disputes of 0.3), XSD 1.1 2,314 of 2,319 (2,313 in 0.3.2), and
XQTS's XPath 2.0 tests 8,047 of 8,047 (the README has the commands). The
generated tables are tested against the dynamic validator document by
document, on the suites and on generated schemas, and that comparison found
many of the defects this release repairs in the validator itself, in cases
the suites barely reach:

- **White space is XML's four characters** (#x20, #x9, #xA, #xD) everywhere
  the specifications say so: in schema documents, in `xsi:type`, QName and
  list values, between the children of element-only content. A no-break space
  is no longer taken for white space; XML white space around a schema
  attribute's value (`use=" required "`) is collapsed as its type says.
- **XSD 1.1 locally declared types.** An element that a wildcard or open
  content takes, while the type declares an element of its name, is assessed
  against that declaration's type; an `xsi:type` on an element with type
  alternatives is no longer replaced by the selected type.
- **Lists and unions.** Restrictions of them are checked against the base's
  `final` and keep their white space; a union's `pattern` sees the value as
  the member type that takes it normalizes it; `block="restriction"` blocks an
  `xsi:type` to a restriction of a list or union and to a union's member.
- **Attributes.** The uses an attribute group contributes are checked as
  those of a complex type are; a restriction can no longer drop an
  attribute's type; `fixed` values of types with QName values are compared by
  value.
- **Content types.** The content type of an extension is decided once, as
  Structures §3.4.2 says: extensions with `xs:all` groups, empty compositors
  and mixed content now compile to what the Recommendation defines, in both
  versions. An element without a type in a named model group is
  `xs:anyType`'s, as one in a complex type always was.
- **Values.** `xs:base64Binary` wrapped in lines is valid; integers written
  with `_` are not; the year `0000` and the count of years before it follow
  the schema's version in every comparison; a type at the end of a long
  derivation chain (from about 64 types) is validated as its whole chain
  defines it.
- **Patterns without `xsd11`.** A pattern matches the whole value, all its
  branches together, and `\i`, `\c`, `\s` and `.` are the sets XSD defines.

Some documents and schemas that 0.3.x accepted are refused now, and the
reverse: [upgrade guide §4](UPGRADING_0_4.md#4-verdict-changes) lists them by
area. The GAEB DA XML 3.3 schemas and the WSDL corpus of the README load as
with 0.3.2.

## Verdicts that do not depend on the machine

- **The implicit timezone is UTC** when the host sets none; 0.3 took the
  machine's local offset, so an XSD 1.1 assertion comparing a date without a
  timezone with one that has a timezone could differ between machines. A host
  that wants its local time sets the offset
  (`XPathContext::with_implicit_timezone`).
- **One current dateTime per validation run.** Every assertion and type
  alternative of a run reports the same instant, where each used to read the
  clock for itself.

## Dependencies and the public API

- **Rust 1.88** is the minimum (0.3.x: 1.85). 0.3.2 stays the release for
  Rust 1.85 to 1.87.
- **quick-xml 0.42**, and no public item carries a quick-xml type any more:
  a later quick-xml release does not change this crate's API.
- **regexml-fork 0.4** is the XSD 1.1 and XPath regular-expression engine
  (`xsd11`), with the character data of Unicode 18.0 (was 15.1) and
  whole-string matches without backtracking or allocation.
- **`chrono` is gone**, in every build, with the platform crates behind it:
  the current instant comes from `std::time::SystemTime`.
- lalrpop 0.23 generates the XPath parser.

## Performance

Besides the generated tables: with `xsd11`, `xs:pattern` facets are checked
faster (a 990-item NF-e document, whose schema has 74 patterns, validates in
33 ms instead of 51 ms); the patterns of a `<simpleContent>` restriction are
compiled once, with the schema; a date, time, duration, boolean or binary
value under an `enumeration` is matched without parsing the enumeration's
literals when it is written as one of them; a value no member of deeply nested
unions accepts is refused in microseconds instead of seconds. quick-xml 0.42
checks every event for UTF-8 as it reads, which costs streaming validation
about 2 % more executed instructions; the in-place readers take about 1.5 %
off again. The measurements are in the [CHANGELOG](../CHANGELOG.md) and the
README.

## Breaking changes

The minimum Rust version; `parser::TrackedEvent::event`,
`TrackedEvent::new`, `parser::TrackedReader::inner`,
`impl From<quick_xml::Error> for SchemaError` and `parser::parse_attributes`
are removed or no longer public; the implicit timezone of XPath is UTC; on
`wasm32-unknown-unknown` `fn:current-dateTime` needs a clock from the host;
`DynamicContext::implicit_timezone_or_host` is renamed
`effective_implicit_timezone` (the old name is deprecated). Code that names
none of these and builds with Rust 1.88 needs no change. Each item, with the
0.3.x and the 0.4 code, is in the [upgrade guide](UPGRADING_0_4.md).
