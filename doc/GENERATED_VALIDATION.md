# Generated Validation

A usual business application works with a fixed set of schemas that is known
when the project is created. The invoices, orders, tax messages or bank files
it accepts are defined by schemas that are part of the project: they are
checked in with its source, and they change with a release of the application,
not while it runs.

Such schemas can be compiled when the project is built, and this crate can do
that from a build script:

- the schema is checked when the project is built: a schema error fails the
  build, not the first request;
- its validation tables ship inside the binary: there is no schema file to
  deploy, and no schema to compile when the program starts;
- a valid document is answered by the tables, without the dynamic validator
  and without a `SchemaSet`.

Every error message still comes from the dynamic validator: the tables answer
only "valid" or "don't know", and a document they do not accept is validated
again by the dynamic validator, which reports exactly what it reports today.

## In brief

1. In `Cargo.toml`, name this crate twice: as a dependency with the feature
   `plan`, and as a build dependency with the feature `codegen`.
2. In `build.rs`, name the schema and a module:
   `Configuration::new().schema("schemas/order.xsd").module("order").process()`.
3. In the program, declare the module with
   `xsd_schema::include_validator!(order);` and call `order::validate(&bytes)`.

A complete project to copy is in the repository, under
[`examples/generated-validation`](../examples/generated-validation): a schema,
the build script, a program that validates order files, and two sample orders.
`cargo run` there prints the verdict for each.

The rest of this guide:

- [Is it for you?](#is-it-for-you) and [what it gives and what it
  costs](#what-it-gives-and-what-it-costs);
- [a project from start to end](#a-project-from-start-to-end), then the
  module's functions one by one: [`validate`](#validating-a-document),
  [`check`](#the-fast-path-by-hand), [threads](#threads),
  [`with_schema_set`](#typed-values-and-other-flags);
- more of the build script: [two schemas and chosen
  roots](#two-schemas-and-chosen-roots), [XSD 1.1](#xsd-11), [the generator's
  report](#what-the-tables-cover-the-generators-report);
- without a build script: [a plan built at start-up](#a-plan-built-at-start-up);
- what can go wrong: [the build fails](#when-the-build-fails), [the schema does
  not compile at run time](#when-the-schema-does-not-compile-at-run-time);
- reference: [coverage](#coverage), [the embedded schema
  documents](#the-embedded-schema-documents).

## Is it for you?

It is for a program whose schemas are known when it is built: a service that
accepts one family of messages, a batch job over invoice files, a gateway that
filters documents before they reach the rest of a system. A program that reads
its schema when it starts, rather than when it is built, can build the same
tables then ([a plan built at start-up](#a-plan-built-at-start-up)): what this
guide says of the tables, what they answer and what they cover, holds for it;
the build script and the module's `validate` and `with_schema_set` do not.

It is not for:

- **a program that receives schemas while it runs** (an editor, a validation
  service for any schema, a tool that reads `xsi:schemaLocation`): it compiles
  them with [`SchemaSetBuilder`] and validates with [`SchemaValidator`], the
  dynamic validator, which stays the complete one;
- **a caller that needs typed values or the PSVI of every document**: the
  tables decide validity only, so such a caller runs the dynamic validator
  anyway (the module lends it its `SchemaSet` for that, below);
- **input that is not in memory**: the tables read a byte slice, and a
  document they do not accept is read again, so a `Read` source must be read
  into memory first.
- **a very large schema set that its documents reach almost whole** (through
  `xsi:type`, say): its tables can run to tens of megabytes of source and
  gigabytes of compiler memory ([large schema sets](#large-schema-sets)).

## What it gives and what it costs

Measured on this crate's development machine (Apple silicon, Rust 1.99.1,
release builds) for three real schemas, with documents whose values are made
up in the schemas' structure (the UBL one is the OASIS distribution's example
invoice):

| | NF-e 4.00 | FatturaPA 1.2 | UBL 2.1 Invoice |
| --- | ---: | ---: | ---: |
| Schema documents (embedded) | 5, 0.61 MB | 2, 0.08 MB | 14, 2.92 MB |
| Generated module (Rust source) | 4.03 MB | 0.39 MB | 5.69 MB |
| Build-script time, Cargo's default (`opt-level = 0`) | 1.08–1.11 s | 97–101 ms | 0.74–0.76 s |
| Build-script time, `build-override` at `opt-level = 3` | 0.23–0.24 s | 18–19 ms | 108–118 ms |
| Release binary calling `check` alone | 1.73 MB | 0.85 MB | 1.46 MB |
| Release binary calling `validate` | 6.92 MB | 5.66 MB | 9.06 MB |
| Small document | 10 items, 12 KB | 10 lines, 5.8 KB | the example, 19.6 KB |
| `check` of it | 0.053 ms | 0.019 ms | 0.061 ms |
| Large document | 990 items, 762 KB | 1,000 lines, 324 KB | 1,000 lines, 1.88 MB |
| `check` of it | 4.1 ms | 1.1 ms | 5.9 ms |
| `validate` of the small document when `check` does not answer it | 0.21 ms | 0.060 ms | 0.24 ms |
| `validate` of the large document when `check` does not answer it | 15.5 ms | 3.1 ms | 22.3 ms |
| Compiling the fallback `SchemaSet`, once per thread that needs it | 13–15 ms | 2.9–3.2 ms | 31–33 ms |

The binary rows are the whole program: the second includes the dynamic
validator and the embedded schema documents, which a program that calls only
`check` does not link. The two `validate` rows are the cost of a document that
falls back: they were measured on the same documents with a second root
element appended, which the tables refuse at once and the dynamic validator
reads to the end before it refuses.

What it does not cover yet matters as much: the tables leave a document to the
dynamic validator when it uses a construct they do not cover (below). For such
documents `validate` costs `check` up to where it stopped, plus the dynamic
validation.

### Large schema sets

The tables grow with the content models, not with the schema documents. An
element with a large `maxOccurs` takes one state per occurrence (a content
model is covered up to 20,000 states; a larger one is left to the dynamic
validator), and in a long sequence of optional elements each element may
follow any earlier one, so its transitions grow with the square of its
length. Three sets of web-service schemas, measured as above with a program
that calls `check` alone (compiling its crate, the module included, with
`CARGO_INCREMENTAL=0`: the time and the compiler's peak memory):

| | Set A | Set B | Set C |
| --- | ---: | ---: | ---: |
| Schema documents (embedded) | 5, 0.20 MB | 46, 2.62 MB | 11, 3.03 MB |
| Global elements | 62 | 429 | 3,963 |
| What makes the tables large | 50 lists of `maxOccurs="10000"` | sequences of up to 364 optional elements | 7,657 types |
| Generated module (Rust source) | 60.3 MB | 52.2 MB | 16.4 MB |
| Compiling the crate, debug | 13.0 s, 3.0 GB | 14.3 s, 2.9 GB | 2.4 s, 0.8 GB |
| Compiling the crate, release | 13.0 s, 3.0 GB | 11.1 s, 2.9 GB | 2.7 s, 0.8 GB |
| Release binary calling `check` alone | 13.1 MB | 11.7 MB | 4.2 MB |
| **With `root`: the requests one service receives** | 5 roots | 42 roots | 1,262 roots |
| Generated module (Rust source) | 2.7 MB | 52.2 MB | 16.3 MB |
| Compiling the crate, debug | 0.6 s, 0.2 GB | 12.2 s, 2.9 GB | 2.3 s, 0.8 GB |
| Compiling the crate, release | 1.3 s, 0.2 GB | 11.9 s, 2.9 GB | 2.5 s, 0.8 GB |
| Release binary calling `check` alone | 1.3 MB | 11.7 MB | 4.2 MB |

Tables of the size of sets A and B cost more than most projects will want
to pay: each compilation of the crate that includes the module takes about
13 seconds and 3 GB of memory more, and the binary carries 12 to 13 MB of
tables. Two remedies are at hand:

- **Chosen roots.** `root` ([Two schemas, and chosen
  roots](#two-schemas-and-chosen-roots)) keeps only the content models a
  program's documents can reach: a service of set A that receives five of
  its requests needs 2.7 MB of source and 1.3 MB of binary. It does not help when the documents a program receives
  reach an abstract type, or a base type that the other types extend: an
  `xsi:type` may name any type derived from it, so the tables keep them all.
  The requests of sets B and C do, and `root` changes almost nothing there.
- **A crate of its own.** The module is compiled with the crate that
  includes it, at every change to that crate. In a small library crate of
  its own, which the program depends on, it is compiled again only when the
  schemas change.

For a set like B, measure the build before adopting the tables; the dynamic
validator alone costs nothing at build time.

## A project from start to end

The examples of this guide are one project: a service that accepts orders. Its
schema is `schemas/order/main/order.xsd`, which includes and imports three more
documents of the project and imports one by a remote location.

`Cargo.toml` has the crate twice, as a dependency with `plan` and as a build
dependency with `codegen`:

```toml
[dependencies]
xsd-schema = { version = "0.4", features = ["plan"] }

[build-dependencies]
xsd-schema = { version = "0.4", features = ["codegen"] }
```

`build.rs` names the schema and the module:

```rust no_run
# #[cfg(feature = "codegen")]
fn main() -> Result<(), Box<dyn std::error::Error>> {
    xsd_schema::codegen::Configuration::new()
        .schema("schemas/order/main/order.xsd")
        .map_location(
            "https://example.com/fixture/vendor.xsd",
            "schemas/vendor/vendor.xsd",
        )
        .module("order")
        .process()
}
# #[cfg(not(feature = "codegen"))]
# fn main() {}
```

and `src/lib.rs` declares the module:

```rust ignore
xsd_schema::include_validator!(pub order);
```

`process` compiles the schema, builds the tables, and writes them with every
schema document it read to `$OUT_DIR/order.rs`; `include_validator!` includes
that file as the module `order`. Cargo runs the build script again when
`build.rs` or any of those documents changes. A build script fetches nothing:
the schema imports `https://example.com/fixture/vendor.xsd`, and
`map_location` reads that document from a file of the project (it is embedded
under its URL). Without the mapping the build fails and names the location.

The schema is named in `build.rs` rather than in a macro of the source because
a build script can tell Cargo which documents it read, so a change to any
included or imported document rebuilds the module, and the schema is compiled
once per build rather than at each expansion of a macro (in an editor's
language server too). A macro would also need a crate of its own, since a
procedural macro crate can export nothing else.

Three things to know about the two `Cargo.toml` entries:

- **The same version.** The build dependency and the dependency must be the
  same version of this crate: a module written by another version does not
  compile, and says so.
- **Built apart.** With Cargo's feature resolver 2 (the default from edition
  2021) the two entries are built separately, so the `xsd11` that `codegen`
  brings stays in the build script. With resolver 1 their features unify, and
  the program is built with `codegen` and `xsd11` too.
- **Unoptimized by default.** The generator runs unoptimized, as every build
  script does. For a large schema an optimized generator cuts the build
  script's time (the table above) at the cost of compiling it once more:

```toml
[profile.dev.build-override]
opt-level = 3
[profile.release.build-override]
opt-level = 3
```

## The module's functions

A generated module has three functions:

| Function | What it answers | When to call it |
| --- | --- | --- |
| `order::validate(&bytes)` | `Ok(())`, or the dynamic validator's errors | Almost always: it runs the tables first, and the dynamic validator only for a document they do not accept. |
| `order::check(&bytes, &mut scratch)` | `Verdict::Valid` or `Verdict::Unknown` | When the program wants the tables alone: to count the documents that fall back, to send them elsewhere, or to link no schema at all. |
| `order::with_schema_set(\|set\| …)` | Whatever the closure returns | For more than a verdict: typed values, other validation flags, parse limits. |

The sections below take them in that order.

## Validating a document

<!-- compiled and run in the fixture: tests/codegen-fixture/tests/guide.rs -->
```rust ignore
use xsd_schema::plan::{Scratch, UnknownReason, ValidateError, Verdict};

/// Validates an order and prints what the dynamic validator found.
pub fn validate_and_print(document: &[u8]) -> bool {
    match order::validate(document) {
        Ok(()) => true,
        Err(ValidateError::Invalid(report)) => {
            for error in report.errors() {
                println!("{error}");
            }
            false
        }
        Err(ValidateError::Drive(e)) => {
            println!("not validated: {e}");
            false
        }
        Err(e) => {
            println!("{e}");
            false
        }
    }
}
```

For an order that repeats a line's `sku` (an `xs:unique` of the schema) and
gives its total five fraction digits, it prints the dynamic validator's own
messages, each with the element it concerns:

<!-- shown; the fixture's tests/guide.rs checks it -->
```text
[cvc-identity-constraint.4.2.2] Unique constraint 'sku': duplicate key value detected (/order/line)
[cvc-fractionDigits-valid] fractionDigits constraint violation: value has 5 fraction digits, maximum is 4 (/order/total)
```

`validate` is what most programs call. It runs the tables first; for a
document they do not answer `Valid` it runs the dynamic validator, over a
`SchemaSet` compiled from the embedded schema documents. It returns `Ok`
exactly when the dynamic validator accepts the document, and otherwise what
that validator found:

- `ValidateError::Invalid`: the document is well-formed and not valid. The
  report has the validator's errors, its warnings and the root's validity.
- `ValidateError::Drive`: the document is not well-formed XML. Bytes that are
  not UTF-8 are such a document: transcode with `decode_xml_to_utf8_bytes`
  first. (A transcoded document whose declaration still names its old
  encoding is left to the dynamic validator by the tables.)
- `ValidateError::Schema`: this build cannot compile the module's schema
  ([below](#when-the-schema-does-not-compile-at-run-time)); it does not happen
  in a build with `xsd11`.

Warnings of an accepted document are not reported: a document the tables
accept is never run through the dynamic validator.

### What `validate` decides

The verdict is validity as the module's XSD version defines it. For an XSD 1.0
module that is the dynamic validator with `ValidationFlags::default()`; for an
XSD 1.1 module, the same flags and `PROCESS_ASSERTIONS`, so that `xs:assert`
of a type (its own or one it inherits) is evaluated as the assertion facets of
simple types are. A caller who wants other flags builds its own validator over
the module's set (`with_schema_set`, below).

With those flags the dynamic validator applies every constraint of the
schema: content models, attributes, simple types and their facets, identity
constraints, `xs:ID` and `xs:IDREF`, and in XSD 1.1 assertions, type
alternatives and open content. What it does not do, for `validate` as for any
caller of `SchemaValidator` with these settings:

- it processes no DTD: an entity the internal subset declares cannot be
  referred to (the document is not well-formed), and an `xs:ENTITY` or
  `xs:ENTITIES` value is checked as a name only, since no unparsed entity is
  declared (`ValidationRuntime::set_unparsed_entities` is how a caller with a
  DTD supplies them);
- it does not read the schema documents an `xsi:schemaLocation` or
  `xsi:noNamespaceSchemaLocation` names: they are hints, and the module's
  schema is the one it was built with;
- warnings stay warnings, and an accepted document's warnings are not
  returned;
- an attribute in the `xml:` namespace needs a declaration or a wildcard that
  allows it, as the Recommendation says (`ALLOW_XML_ATTRIBUTES` is off);
- the root must be a declared global element, or carry an `xsi:type` (the
  default validation root);
- no parse limit applies: the default `ParseLimits` bound nothing. A service
  that must bound its input checks the document's size first, or validates
  through `with_schema_set` with `ValidationRuntime::set_parse_limits` (and
  then does not take `check`'s `Valid` for a document beyond its limits);
- in XSD 1.1, `fn:current-dateTime` is the system clock, in UTC.

## The fast path by hand

<!-- compiled and run in the fixture: tests/codegen-fixture/tests/guide.rs -->
```rust ignore
use std::cell::RefCell;
use std::collections::HashMap;

thread_local! {
    static SCRATCH: RefCell<Scratch> = RefCell::new(Scratch::new());
}

/// Accepts a document from the tables when they can, and otherwise asks the
/// dynamic validator; `fallbacks` counts why the tables could not.
pub fn accept(
    document: &[u8],
    fallbacks: &mut HashMap<UnknownReason, usize>,
) -> Result<(), ValidateError> {
    let verdict = SCRATCH.with(|s| order::check(document, &mut s.borrow_mut()));
    match verdict {
        Verdict::Valid => Ok(()),
        Verdict::Unknown(reason) => {
            *fallbacks.entry(reason).or_default() += 1;
            order::validate(document)
        }
    }
}
```

`check` is the tables alone. It never touches a `SchemaSet`, and a program
that calls nothing else does not even link the schema documents. It answers
`Verdict::Valid` only for a document the dynamic validator accepts, and
`Verdict::Unknown` for every other: **`Unknown` does not mean invalid**, it
means "ask the dynamic validator".

On `Unknown`, call `validate`, or hand the document to a slower path of the
program. (`validate` runs the tables again before the dynamic validator, so a
document that falls back costs one `check` more this way.)

The `UnknownReason` says where the tables stopped, not why a document would be
invalid: `Construct` (a construct they do not cover), `Value` (a value they
did not accept), `Structure`, `Reader`, `Prolog`. Counted over a day's
documents, it shows what keeps them from the fast path.

`check` reports no warnings, and its `Valid` is the verdict of `validate`: a
program that validates with other flags (`STRICT_MODE`, say) does not take it
as its own.

`Scratch` holds the buffers `check` works in. Keep one per thread or task: it
holds no state from one call to the next, so it serves every module, and a
task that moves to another thread takes it along.

## Threads

<!-- compiled and run in the fixture: tests/codegen-fixture/tests/guide.rs -->
```rust ignore
use std::sync::atomic::{AtomicUsize, Ordering};

/// Validates documents on four threads at once; returns how many are valid.
pub fn count_valid(documents: &[Vec<u8>]) -> usize {
    let next = AtomicUsize::new(0);
    let valid = AtomicUsize::new(0);
    std::thread::scope(|s| {
        for _ in 0..4 {
            s.spawn(|| {
                let mut scratch = Scratch::new();
                while let Some(document) = documents.get(next.fetch_add(1, Ordering::Relaxed)) {
                    let ok = order::check(document, &mut scratch) == Verdict::Valid
                        || order::validate(document).is_ok();
                    if ok {
                        valid.fetch_add(1, Ordering::Relaxed);
                    }
                }
            });
        }
    });
    valid.into_inner()
}
```

The tables are plain `static` data, read by every thread at once; the module
asserts at compile time that they are `Sync`. Nothing is copied per thread.

The fallback `SchemaSet` is not `Sync`, so each thread that needs one compiles
its own, from the embedded documents, on its first need, and keeps it for the
thread's life. A thread whose documents the tables all accept never compiles
one, so a service whose documents are covered and valid pays no compile at
start-up. A thread that does need it pays the compile once (the last row of
the table above). Two consequences:

- a pool of worker threads compiles at most one set per worker, and holds it
  in memory as long as the worker lives;
- a program that starts a thread per document pays the compile in every such
  thread that meets a document the tables do not accept. Keep such work on
  long-lived threads.

`validate`, `with_schema_set` and `check` may be called from inside
`with_schema_set`: of the same module, they reach the same set; of another
module, that module's set. They are not for the destructor of a thread-local
value: the module's state and the dynamic validator's own thread-locals may be
gone by then, and a panic in such a destructor aborts the process.

## Typed values and other flags

<!-- compiled and run in the fixture: tests/codegen-fixture/tests/guide.rs -->
```rust ignore
use xsd_schema::validation::{
    drive_quick_xml_bytes, CollectingValidationSink, SchemaValidator, ValidationFlags,
};

/// The errors of the dynamic validator with warnings counted as errors.
pub fn strict_errors(document: &[u8]) -> Result<usize, String> {
    order::with_schema_set(|set| {
        let flags = ValidationFlags::default() | ValidationFlags::STRICT_MODE;
        let validator = SchemaValidator::new(set, flags);
        let (mut errors, mut warnings) = (Vec::new(), Vec::new());
        let mut runtime = validator.start_run(CollectingValidationSink {
            errors: &mut errors,
            warnings: &mut warnings,
        });
        let outcome = drive_quick_xml_bytes(document, &mut runtime, set);
        drop(runtime);
        outcome.map(|_| errors.len()).map_err(|e| e.to_string())
    })
    .map_err(|e| e.to_string())?
}
```

`with_schema_set` lends this thread's `SchemaSet`, the one `validate` falls
back to, for anything else: typed values and the PSVI, other flags, other
parse limits (`ValidationRuntime::set_parse_limits`), another validation
root. Preparing a `SchemaValidator` over it took 0.06 ms (FatturaPA),
0.28–0.29 ms (NF-e) and 0.56–0.61 ms (UBL) on the machine of the table above.

## Two schemas, and chosen roots

A project with a second schema writes a second module. `root` limits a
module's tables to the documents whose root is one of the given global
elements:

```rust no_run
# #[cfg(feature = "codegen")]
fn main() -> Result<(), Box<dyn std::error::Error>> {
    xsd_schema::codegen::Configuration::new()
        .schema("schemas/order/main/order.xsd")
        .map_location(
            "https://example.com/fixture/vendor.xsd",
            "schemas/vendor/vendor.xsd",
        )
        .root("urn:fixture:order", "order")
        .module("order")
        .process()?;
    xsd_schema::codegen::Configuration::new()
        .schema("schemas/wide.xsd")
        .module("wide")
        .process()
}
# #[cfg(not(feature = "codegen"))]
# fn main() {}
```

```rust ignore
xsd_schema::include_validator!(pub order);
xsd_schema::include_validator!(pub wide);
```

<!-- compiled and run in the fixture: tests/codegen-fixture/tests/guide.rs -->
```rust ignore
/// Whether the tables of both modules accept their documents, with one
/// scratch for both.
pub fn both_valid(order_document: &[u8], wide_document: &[u8], scratch: &mut Scratch) -> bool {
    order::check(order_document, scratch) == Verdict::Valid
        && wide::check(wide_document, scratch) == Verdict::Valid
}
```

`root` limits the tables, not the schema: for a document whose root is
another global element of the order schema (the vendor's `stamp`, say),
`order::check` answers `Unknown`, and `order::validate` validates it against
the whole schema. A module limited to the roots a program receives has
smaller tables.

## XSD 1.1

For an XSD 1.1 schema, the dependency needs `xsd11` as well (the generator has
it already):

```toml
[dependencies]
xsd-schema = { version = "0.4", features = ["plan", "xsd11"] }

[build-dependencies]
xsd-schema = { version = "0.4", features = ["codegen"] }
```

and `build.rs` says which version the schema is:

```rust no_run
# #[cfg(feature = "codegen")]
fn main() -> Result<(), Box<dyn std::error::Error>> {
    xsd_schema::codegen::Configuration::new()
        .schema("schemas/v11/v11.xsd")
        .xsd_version(xsd_schema::XsdVersion::V1_1)
        .module("v11")
        .process()
}
# #[cfg(not(feature = "codegen"))]
# fn main() {}
```

A module for XSD 1.1 does not compile in a dependency without `xsd11`, and
says so. Its tables cover the schema's structures as for XSD 1.0; an element
whose type has an assertion (its own or inherited), a simple type with an
assertion facet, and an element with type alternatives are left to the
dynamic validator, which `validate` runs with assertions evaluated:

<!-- compiled and run in the fixture: tests/codegen-fixture/tests/guide_v11.rs -->
```rust ignore
/// The first assertion the event breaks, if `validate` refuses it for one.
pub fn broken_assertion(event: &[u8]) -> Option<String> {
    match v11::validate(event) {
        Err(ValidateError::Invalid(report)) => report
            .errors()
            .iter()
            .find(|e| e.constraint == "cvc-assertion")
            .map(|e| e.to_string()),
        _ => None,
    }
}
```

For an event whose `low` is above its `high`, against
`<xs:assert test="low le high"/>`:

<!-- shown; the fixture's tests/guide_v11.rs checks it -->
```text
[cvc-assertion] Assertion 'low le high' failed (/event/checked)
```

Evaluating assertions buffers each asserted element while the dynamic
validator streams. On a schema whose 1,000 elements of one document are all of
an asserted type (`low le high`), it took the dynamic validation of that 43 KB
document from 0.6 ms to 2.4 ms on the machine of the table above.

## What the tables cover: the generator's report

`emit_report(true)` makes the build script write `$OUT_DIR/<module>.report`
and print a warning that names it:

```rust no_run
# #[cfg(feature = "codegen")]
fn main() -> Result<(), Box<dyn std::error::Error>> {
    xsd_schema::codegen::Configuration::new()
        .schema("schemas/order/main/order.xsd")
        .map_location(
            "https://example.com/fixture/vendor.xsd",
            "schemas/vendor/vendor.xsd",
        )
        .module("order")
        .emit_report(true)
        .process()
}
# #[cfg(not(feature = "codegen"))]
# fn main() {}
```

The report of the order module lists the documents it embeds, what the tables
leave to the dynamic validator, and the distinct pattern steps with a table
and without one (the patterns of one restriction step are one step, counted
once however many types share it):

<!-- shown; the fixture's tests/guide.rs checks it -->
```text
xsd-schema codegen report: module order

schema documents (5):
  embedded://xml.xsd (8836 bytes)
  https://example.com/fixture/vendor.xsd (579 bytes)
  schemas/order/common/common.xsd (515 bytes)
  schemas/order/main/order.xsd (2745 bytes)
  schemas/order/main/parts.xsd (1806 bytes)

not covered (0): a document that needs one of these is left to the dynamic validator

pattern steps: 2 with a table, 0 without:
```

Here the tables cover everything the order schema uses. For a schema that
uses what they do not cover, the report has a line for each such type or
declaration, such as `value type Code: Uncovered (union of QName)`: a
document that needs it takes the fallback. The XML namespace's schema
document (`embedded://xml.xsd`) comes with this crate, for the `xml:lang`
attribute the order schema imports.

## A plan built at start-up

A program that reads its schema when it starts, from files deployed beside it
or named in its configuration, has no build script to compile it. It can build
the same tables when it starts, from the `SchemaSet` it compiled, with
`plan-build` on the dependency (and `xsd11` for an XSD 1.1 schema):

```toml
[dependencies]
xsd-schema = { version = "0.4.1", features = ["plan-build"] }
```

`plan-build` brings the crate `regex-automata`, which builds the tables of the
pattern facets.

```rust
# #[cfg(feature = "plan-build")]
# fn main() -> Result<(), Box<dyn std::error::Error>> {
use xsd_schema::plan::{Plan, Scratch, Verdict};
use xsd_schema::validation::{
    drive_quick_xml_bytes, CollectingValidationSink, SchemaValidator, SchemaValidity,
    ValidationFlags,
};
use xsd_schema::SchemaSetBuilder;

// At start-up: the schema, then its tables.
let schema = r#"<xs:schema xmlns:xs="http://www.w3.org/2001/XMLSchema"
        targetNamespace="urn:example:order" elementFormDefault="qualified">
      <xs:element name="order">
        <xs:complexType>
          <xs:sequence>
            <xs:element name="qty" type="xs:positiveInteger"/>
          </xs:sequence>
        </xs:complexType>
      </xs:element>
    </xs:schema>"#;
let set = SchemaSetBuilder::new()
    .add_source(schema, "file:///etc/orders/order.xsd")?
    .compile()?
    .into_schema_set();
let (plan, report) = Plan::build_for_roots(&set, &[("urn:example:order", "order")])?;
for line in report.uncovered() {
    eprintln!("left to the dynamic validator: {line}");
}
let validator = SchemaValidator::new(&set, ValidationFlags::default());

// Each document: the tables, and the dynamic validator where they do not answer.
let accept = |document: &[u8], scratch: &mut Scratch| -> bool {
    if plan.check(document, scratch) == Verdict::Valid {
        return true;
    }
    let (mut errors, mut warnings) = (Vec::new(), Vec::new());
    let mut runtime = validator.start_run(CollectingValidationSink {
        errors: &mut errors,
        warnings: &mut warnings,
    });
    let outcome = drive_quick_xml_bytes(document, &mut runtime, &set);
    drop(runtime);
    matches!(outcome, Ok(o) if o.root_validity == Some(SchemaValidity::Valid)) && errors.is_empty()
};

let mut scratch = Scratch::new();
assert!(accept(b"<order xmlns='urn:example:order'><qty>2</qty></order>", &mut scratch));
assert!(!accept(b"<order xmlns='urn:example:order'><qty>0</qty></order>", &mut scratch));
# Ok(())
# }
# #[cfg(not(feature = "plan-build"))]
# fn main() {}
```

`Plan::build(&set)` builds the tables of every global element;
`Plan::build_for_roots` those of the roots given, as `root` does for a module:
a document with another root answers `Unknown`. Both return a `PlanReport`
beside the plan, the generator's report without its list of documents:
`uncovered()` has a line for each type, declaration or check the tables leave
to the dynamic validator, `patterns_built()` counts the distinct pattern steps
with a table and `patterns_refused()` has a line for each one without (a step
is the patterns of one restriction, counted once however many types share it). A `PlanError` says
why no plan was built: no root given, a root that is no global element of the
set (each one is named), or an XSD 1.1 set in a build without `xsd11`, which is
refused, as a module for XSD 1.1 is in such a build, rather than given tables
that answer `Unknown` for everything.

`plan.check` answers as a module's `check` does ([the fast path by
hand](#the-fast-path-by-hand)): `Valid` only for a document that the dynamic
validator of this build accepts over the set the plan was built from, with
`ValidationFlags::default()` (for XSD 1.1, also `PROCESS_ASSERTIONS`) and the
default `ParseLimits`; `Unknown` for every other, which means "ask the dynamic
validator". A plan has no `validate`: the program has the set, and runs the
dynamic validator itself, as above, where its errors are.

Three things to keep in mind:

- **The same set.** The plan does not borrow the set it was built from (a plan
  is `Send` and `Sync`; a `SchemaSet` is `Send` but not `Sync`), so nothing
  stops a program from running the dynamic validator over another set: one
  compiled from other documents, or the same set changed after the plan was
  built. The plan's `Valid` would then be about a schema the program no longer
  validates against. Build the plan right after compiling the set, and keep
  the two together.
- **Other flags and limits.** A program that validates with other flags
  (`STRICT_MODE`, `ALLOW_XML_ATTRIBUTES`) does not take `check`'s `Valid` as
  its verdict. `check` reads with the default `ParseLimits`, which bound
  nothing: a program that bounds its input applies its limits itself, before
  `check` or in its own run of the dynamic validator, as with a module ([what
  `validate` decides](#what-validate-decides)).
- **Threads.** One plan serves every thread: share it by reference or in an
  `Arc`, with a `Scratch` per thread or task (one `Scratch` serves every plan
  and every module). The dynamic validator needs a `SchemaSet` in each thread
  that falls back: compile one per worker, from the same documents, as a
  generated module does.

### What a plan costs

Building the tables costs time and memory at start-up, and each document
they answer pays some of it back: it costs `check` instead of the dynamic
validator. Measured on the machine of the [table
above](#what-it-gives-and-what-it-costs) (a release build with `plan-build`
and without `xsd11`), on the schema of the example and on the schemas and
documents of that table, all of which the tables answer `Valid`:

| | The example | NF-e 4.00 | FatturaPA 1.2 | UBL 2.1 Invoice |
| --- | ---: | ---: | ---: | ---: |
| Compiling the `SchemaSet` | 0.03 ms | 14.3–14.8 ms | 3.3–3.5 ms | 31.3–32.5 ms |
| `Plan::build_for_roots`, one root | 0.03 ms | 166–167 ms | 2.8–3.0 ms | 16.3–16.7 ms |
| Pattern steps with a table | 0 | 85 | 30 | 0 |
| Heap the plan holds | 0.6 KB | 1.01 MB | 0.14 MB | 0.73 MB |
| Heap at its highest while the plan is built, above the start | 17 KB | 7.6 MB | 1.09 MB | 3.3 MB |
| Heap the compiled set holds, for comparison | 0.11 MB | 15.3 MB | 1.50 MB | 13.5 MB |
| Small document | 53 B | 12 KB | 5.8 KB | 19.6 KB |
| `plan.check` of it | 0.4–0.5 µs | 0.054–0.055 ms | 0.019–0.020 ms | 0.061–0.062 ms |
| The dynamic validator over it | 1.3 µs | 0.165–0.167 ms | 0.041 ms | 0.179–0.186 ms |
| **The plan has paid for itself after** | **23–35 documents** | **1,502–1,962** | **127–142** | **135–146** |
| Large document | | 762 KB | 324 KB | 1.88 MB |
| `plan.check` of it | | 4.18–4.22 ms | 1.07–1.08 ms | 5.78–5.87 ms |
| The dynamic validator over it | | 12.0–12.2 ms | 2.04–2.07 ms | 16.5–16.6 ms |
| **The plan has paid for itself after** | | **21–28 documents** | **3–4** | **2** |

How the figures were taken. A time range is the fastest and the median run:
the set was compiled 22 times and each plan built 11 times, each time over a
freshly compiled set; `check` and the dynamic validator (a `SchemaValidator`
made once, then a run per document, as in the example) ran in 9 batches of at
least 150 ms each, after three warm-up calls. The heap rows come from a
counting allocator: what dropping the plan frees, how much the heap grew while
the set was compiled, and the highest the heap rose above its level when
a build over the set started (the higher of `Plan::build` and
`build_for_roots`, which differ by at most 0.5 MB). That build also leaves in the set the facets
it computed for the simple types (0.89 MB for NF-e, whose set then holds 16.1
MB; 0.16 MB for FatturaPA, whose set then holds 1.65 MB), which the dynamic
validator computes and keeps too as it meets them. A plan has paid for itself
after the build divided by what each document saves (the dynamic validator
less `check`), rounded up: one end of a range from the median times, the other
from instruction counts (`/usr/bin/time -l`, the difference between a process
that runs the operation a number of times and one that runs it none), which
decide where two times are within a few percent. `Plan::build`, every global
element, costs the same as `build_for_roots` for these schemas (within 1 % of
instructions), its plan answers as fast, and it holds at most 13 KB more (the
entries of UBL's 1,621 global elements).

So a plan of one of these schemas has paid for itself after some 130 to 150
documents the size of an invoice, or 1,500 to 2,000 for NF-e, whose build takes
more than ten times its compile; over large documents, after 2 to 4, or 20 to
30 for NF-e. A document the tables leave to the dynamic validator saves nothing: it
costs `check` up to where it stopped, on top of the dynamic validation. A
program that validates fewer documents of a schema than that in its lifetime is
better served by the dynamic validator alone.

`plan-build` also makes the program larger: it brings the plan builder and
`regex-automata`. The sample project
([`examples/generated-validation`](../examples/generated-validation): `check`
with the order schema's generated module, then `validate`) and the same
program with `plan-build` instead of `plan`, which reads the schema when it
starts and builds its plan with `Plan::build`, measure as follows. For
comparison, the same program with neither feature validates with the dynamic
validator alone:

| Release binary | Dynamic validator alone | Generated module (`plan`) | Plan built at start-up (`plan-build`) |
| --- | ---: | ---: | ---: |
| `cargo build --release` | 5.44 MB | 5.50 MB | 6.04 MB (+0.54 MB) |
| with `strip = true` | 4.37 MB | 4.41 MB | 4.85 MB (+0.44 MB) |

So the plan built at start-up adds about 10 % to the program; the generated
module, whose tables are statics, adds 36 to 62 KB to the dynamic validator. How
the figures were taken: the size of each binary file, built by Rust 1.99.1 for
`aarch64-apple-darwin` (Mach-O; other targets differ) with Cargo's default
release profile, which keeps the symbols and drops the debug information
(Cargo 1.77 and later), and again with `strip = true` set for the release
profile; no `lto`, one build directory. The three programs read the same
schema and documents and answer the same; the increase in parentheses is over
the generated module.

## When the build fails

A schema that does not compile fails the build script with the schema error
and its location. For a `pattern` that is not an XSD regular expression
(`[A-Z]{2}\d{3}+?`: a quantifier after a quantifier) in
`schemas/order/common/common.xsd`, Cargo prints (paths shortened):

<!-- shown; the test the_guides_build_script_fails_as_the_guide_shows (tests/codegen_fixture.rs) checks it -->
```text
error: failed to run custom build command for `orders v0.1.0 (…/orders)`

Caused by:
  process didn't exit successfully: `…/build-script-build` (exit status: 1)
  --- stderr
  Error: "xsd-schema codegen: the schema does not compile: Schema structural error at …/orders/schemas/order/common/common.xsd:4:3: invalid pattern regex '[A-Z]{2}\\d{3}+?': invalid regular expression: No expression before quantifier (constraint: pattern-valid)"
```

The generator compiles schemas as the `xsd-schema` build with `xsd11` does,
so a pattern that the build without `xsd11` would take, though it is not an
XSD regular expression, fails here too. A remote location the schema reads
and `map_location` does not map fails the build with that location named.

## When the schema does not compile at run time

The build script compiles the schema as the `xsd11` build of this crate does.
A program built **without** `xsd11` compiles the embedded documents with its
own regular expression engine, and the two differ in which patterns they
take, both ways:

- the build without `xsd11` accepts some patterns that are not XSD regular
  expressions; the generator refuses those, so they never reach a module;
- the build without `xsd11` refuses some patterns that are, whose compiled
  form exceeds the size limit of its engine (a counted repetition such as
  `\w{1000}` or `\c{1,5000}`); the generator takes them.

In the W3C XSD 1.0 test suite no schema is of the second kind. For a module
of one, a program built without `xsd11` has no dynamic validator, and the
outcome is defined:

- `validate` and `with_schema_set` return `ValidateError::Schema` and
  `SchemaUnavailable` (with the schema error) on every call, in every thread,
  from the first: in a build without `xsd11` the first `Ok` of the process
  waits until one thread has compiled the set, so `validate` never accepts a
  document its build could not validate;
- `check` still answers from the tables, which the generator's build checked:
  its `Valid` is that build's verdict.

The remedy is `xsd11` on the dependency. In a build with `xsd11` the generator
has compiled the embedded documents itself, from memory and by their keys,
before it wrote the module, so the fallback compiles there.

## Coverage

The tables answer `Valid` only where the dynamic validator accepts; where a
document needs what they do not cover, `check` answers `Unknown` and
`validate` asks the dynamic validator. Coverage changes speed, never the
verdict.

Besides content models, attribute uses and simple types, the tables cover:

- element wildcards (`xs:any`) with `skip`, `lax` and `strict` processing and
  every namespace constraint, and in XSD 1.1 the names a wildcard excludes
  (`notQName`, `##defined`, `##definedSibling`). An element a `skip` wildcard
  takes is read to its end and not validated; one a `lax` or `strict`
  wildcard takes is validated against the global declaration of its name; a
  `lax` one without such a declaration as `xs:anyType`;
- attribute wildcards (`xs:anyAttribute`) without `notQName`, with the same
  three kinds of processing;
- `xs:anyType` content: any attributes, text and children, a child with a
  global declaration validated against it;
- `xsi:type` naming a type derived from the declared one (not by a method the
  declaration or its type blocks), abstract types included: an element of an
  abstract type is valid only with such an `xsi:type`;
- `xsi:nil` on a nillable declaration: a nilled element has no content and is
  not checked against its type, but its attributes are;
- mixed content: the children as the content model has them, any text,
  character references and CDATA sections between them;
- list types (`xs:list`, and `xs:NMTOKENS`) whose item type the tables check:
  the value collapsed and split at spaces, `length`, `minLength` and
  `maxLength` counting the items, `pattern` and `enumeration` on the whole
  collapsed value, and each item checked against the item type;
- union types whose member types the tables check: a value is valid when a
  member type takes it, each member reading it with its own white space, and
  the union's own `pattern` matches it as read by the member type that takes
  it;
- numbers and dates of any width the dynamic validator reads: integers of
  any size where the type's range is unbounded (`xs:integer`, and
  `xs:nonNegativeInteger` and the like on their open side), with
  `totalDigits` and the bounds; decimals of any length where no range or
  digit facet applies; years of five to nine digits in `xs:dateTime`,
  `xs:date`, `xs:gYearMonth` and `xs:gYear`;
- attributes declared without a type, which are `xs:anySimpleType`'s: any
  value, and a `fixed` value as written;
- substitution groups: where the content model names a head, any member the
  head's group admits (not abstract, not blocked by the head's or its type's
  `block`), validated against its own declaration;
- in XSD 1.1, an element a `lax` or `strict` wildcard takes without a global
  declaration of its name while the type declares that name locally:
  validated against the local declaration's type;
- `xs:QName` values in elements and attributes, with `pattern` facets: the
  lexical form, and its prefix bound where the value occurs.

In this release the tables leave a document to the dynamic validator when it
meets, among others: `xsi:type` or `xsi:nil` on an element a wildcard takes
without a global declaration (and in skipped content), `xsi:type` on an
element with a `default` or `fixed` value or inside an `xs:unique`, a
`default` or `fixed` value on an element of mixed content, `xs:all`, `xs:ID`
values in lists and unions, `xs:ID` references (`xs:IDREF`, `xs:IDREFS`),
`xs:QName` values with a facet other than `pattern`, with a `default` or
`fixed` value, in simple content, as list items or union members (and in an
element's content when only that element declares the prefix), `xs:NOTATION`,
union types with an `enumeration` of their own, a restriction of a complex
type whose simple content is a list or a union, identity constraints other
than an `xs:unique` over one attribute of the selected children (and such an
`xs:unique` where a wildcard may take a child, on an element of type
`xs:anyType`, or over an attribute declared without a type or of type
`xs:QName`), an attribute wildcard with `notQName`, abstract element
declarations, in XSD 1.1 an element a wildcard takes whose name the type also
declares locally with `xsi:type` on it, and the XSD 1.1 assertions and type
alternatives.
Values the tables do not read also stay with the dynamic validator: decimals
of more than 36 digits under a range or digit facet, years of ten digits or
more, negative years and the year 0000 (which XSD 1.0 and 1.1 read
differently). `Configuration::emit_report(true)` lists what a schema uses of
the constructs above; such values are found only in documents.

## The embedded schema documents

The module embeds every schema document the build script read, byte for byte,
in the program's binary when it calls `validate` or `with_schema_set`. Check
that their licences allow that: most standards bodies publish their schemas
for such use, but not all.

Each document is embedded under a key: the path relative to the crate root
(with `/` between the parts) as the documents name each other, or the remote
location a `map_location` maps to a file. A document outside the crate root is
keyed with `..` from the crate root, so the key spells the directories on the
way, which may hold a user name; keep schemas inside the crate to avoid that.
At run time the documents are found by their keys and nothing else is read:
no file and no network; each directive leads to the document it led the
generator to. A message that cites a schema document (an assertion error,
say) names it by its location in the module's set:
`xsd-schema-module:///<key>` (with `_/` segments before the key when a key
starts with `..`), a mapped document by its URL, the XML namespace's document
as `embedded://xml.xsd`.

The generated file names no path of the machine that built it, unless a schema
document writes one (an absolute `schemaLocation`, which the module keeps as
written), and the same project gives the same file in any directory and on any
host whose file system reads the schema's locations alike: a schema that
relies on a file system that ignores case, on a symbolic link, or on `\` as a
separator leads its directives elsewhere (or nowhere) where those do not
hold.

## See also

- [`examples/generated-validation`](../examples/generated-validation) in the
  repository: a complete project to run and copy.
- The [Introduction](INTRODUCTION.md) (section 10): the shortest form of the
  set-up, among the crate's other entry points.
- The [Architecture Overview](OVERVIEW.md): the two executors over one
  compiled schema and the invariant between them.

## Where the examples are compiled

- The `build.rs` blocks are compiled as doctests of this crate (with the
  `codegen` feature), and the plan built at start-up is run as one (with the
  `plan-build` feature).
- The Rust blocks marked in this file's source as compiled in the fixture are
  in `tests/codegen-fixture/tests/guide.rs` and `guide_v11.rs` of the
  repository, a crate with a real build script, whose tests run them; a test of
  this crate checks that each such block is there as it is written here.
- The manifest blocks, the `include_validator!` lines and the outputs are
  shown; the tests check them against the fixture's files, its report and
  what its functions and a failing build print.
- The sample project under `examples/generated-validation` is built and run
  by a test of this crate, which compares what it prints with its README.

[`SchemaSetBuilder`]: https://docs.rs/xsd-schema/latest/xsd_schema/struct.SchemaSetBuilder.html
[`SchemaValidator`]: https://docs.rs/xsd-schema/latest/xsd_schema/validation/struct.SchemaValidator.html
