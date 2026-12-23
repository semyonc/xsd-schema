# xsd-schema

`xsd-schema` is a Rust XML Schema validator for XSD 1.0 and 1.1 with a full post-schema-validation infoset (PSVI). Its push-based API integrates with event-based parsers such as `quick-xml` and DOM-style sources such as `roxmltree`, and a built-in XPath 2.0 engine adapts to any DOM through the `DomNavigator` trait.

Dynamic validation is on a par with libxml2 and Xerces-J. Validation tables
generated at build time are roughly two to four times as fast as either. The
measurements are under [Benchmark](#benchmark).

## Documentation

| Document | Description |
| --- | --- |
| [What's New in 0.4](doc/WHATS_NEW.md) | A short overview of what 0.4.0 brings: validation generated at build time, new capabilities, correctness and conformance, the renewed dependencies, performance, and the breaking changes. |
| [Introduction](doc/INTRODUCTION.md) | Public API overview, feature sets, schema loading, validation flow, XPath entry points, and async loading notes. |
| [Architecture Overview](doc/OVERVIEW.md) | Crate structure, pipeline diagram, module map, key abstractions, milestone history, and build reference. |
| [Generated Validation](doc/GENERATED_VALIDATION.md) | Validation modules written by a build script for schemas known when the project is built: the set-up, the module's `check` and `validate`, what the tables cover and what they cost, with examples. |
| [Extensibility Guide](doc/EXTENSIBILITY.md) | Extension points for annotations/appinfo, schema loaders, DOM navigation, and custom XPath functions. |
| [Unsafe Code](doc/UNSAFE.md) | Inventory of unsafe blocks, safety invariants, and Miri verification commands. |
| [Composing XML from Rust](doc/COMPOSE.md) | XPath 2.0 with Rust values bound as `$variables`, the Lisp-style `form!` constructor, iterator pipelines for the FLWOR clauses, and serialization. |
| [Implementation Limits](doc/IMPLEMENTATION_LIMITS.md) | Where values are bounded and what happens at the bound: `xs:decimal` beyond `rust_decimal` — exact validation, the typed value, the `xs-decimal-capacity` warning, XPath behaviour; regular expressions nested more than 64 levels deep. |
| [Upgrading to 0.4](doc/UPGRADING_0_4.md) | Coming from 0.3.x: the minimum Rust version, every breaking change with the 0.3.x and the 0.4 code, the behaviour changes of the new dependencies, then the verdict changes users will see. |
| [What's New in 0.3](doc/WHATS_NEW_0_3.md), [Upgrading to 0.3](doc/UPGRADING_0_3.md) | Coming from 0.2.x: the overview of 0.3.0, and every breaking change with the 0.2.x and the 0.3 code, then its verdict changes. |
| [Changelog](CHANGELOG.md) | Release notes for every version, with upgrade notes for breaking releases. |

To validate documents against schemas that are fixed when the project is
created, compile them at build time into validation tables inside the binary,
with the dynamic validator for every document the tables do not accept:
[Generated Validation](doc/GENERATED_VALIDATION.md).

To see exactly what the validator compiled for a complex type — the authored
particle tree, the automaton it became, counters, and where each state comes
from in the schema — use the content-model inspector:
[Inspecting a compiled content model](doc/INTRODUCTION.md#7-inspecting-a-compiled-content-model).

To build XML from query results in Rust — XPath 2.0 with Rust values bound as
`$variables`, iterator pipelines for the FLWOR clauses, and a Lisp-style
constructor — use the composition layer:
[Composing XML from Rust](doc/COMPOSE.md).

## Test Results

| Suite | Command | Total | Passed | Failed | Skipped | Errors | Pass rate |
| --- | --- | ---: | ---: | ---: | ---: | ---: | ---: |
| W3C XSD 1.0  | `cargo test --test conformance --features xsd11 --release -- --test-suite ../../xsdtests --version 1.0` | 39,510 | 39,461 | 15 | 34 | 0 | 99.96% |
| W3C XSD 1.1  | `cargo test --test conformance --features xsd11 --release -- --test-suite ../../xsdtests --version 1.1` | 2,319 | 2,314 | 5 | 0 | 0 | 99.8% |
| XQTS XPath 2.0 | `cargo test --test xqts_xpath --features xsd11 --release -- -s ../../XQTS_1_0_2 --all -v -f` | 8,047 | 8,047 | 0 | 0 | 0 | 100.0% |

These results are for the build with the `xsd11` feature, the XSD 1.0 suite
included. The project is aimed at XSD 1.1, since validators for XSD 1.0 are
already available to Rust programs, and its conformance work is done in that
build. Without the feature, patterns are translated for the `regex` crate:
that build does not check a pattern's syntax, and some character classes keep
that crate's Unicode data
([Implementation Limits](doc/IMPLEMENTATION_LIMITS.md#without-the-xsd11-feature)),
so the suites are not part of that build's claims.

All 15 remaining XSD 1.0 failures and all 5 XSD 1.1 failures are documented
disputes: W3C-queried tests (Bugzilla 4146/4680/4957/6901/29085), tests that
contradict other accepted tests in the same suite (the `elemM002` /
`xsd015.e` family vs. Saxon's `Missing` group), or documented waivers.

Beyond the W3C suites, two corpora of published schemas are run locally (their
files are not part of this repository):

| Corpus | Files | Load (XSD 1.0) | Load (XSD 1.1) | Not loaded, each for a defect of its own |
| --- | ---: | ---: | ---: | --- |
| GAEB DA XML 3.3 (2021-05), the German construction data-exchange standard | 32 schemas | 32 | 32 | none |
| WSDL 1.1 services from 18 public sources (W3C Databinding patterns, Apache CXF, python-zeep, PHP SOAP interop, .NET WCF, ONVIF, IHE ITI, VMware vSphere, EU VIES, and vendor and government services) | 517 WSDL files | 459 | 482 | 35: 24 invalid schemas (each confirmed with Xerces-J), 7 broken references to other files, 3 not well-formed XML, 1 needs a schema the corpus does not hold |

The 23 WSDL files that load only in XSD 1.1 mode (ONVIF) violate XSD 1.0's Unique
Particle Attribution constraint (`cos-nonambig`), which XSD 1.1 relaxes.

## Regular-expression engine

With the `xsd11` feature, `xs:pattern` facets and the XPath functions `fn:matches`,
`fn:replace` and `fn:tokenize` use [`regexml-fork`](https://crates.io/crates/regexml-fork),
a maintained fork of [`regexml`](https://crates.io/crates/regexml) published as its own
crate under the same licenses (`Apache-2.0 OR MPL-2.0`); its
[README](https://github.com/semyonc/regexml#readme) explains why. The fork fixes engine
defects found while testing against the W3C suites — captured groups after backtracking,
counted repetitions of expressions that can match the empty string, searches that hung or
took exponential time — and adds whole-string matching, the XPath 2.0 dialect and
structured error kinds, so each pattern is compiled once and `^` and `$` are ordinary
characters as XML Schema defines them. The dependency is renamed in `Cargo.toml`
(`regexml = { package = "regexml-fork", … }`); nothing changes for code that uses
`xsd-schema`. Without the `xsd11` feature, patterns are translated for the `regex` crate.

## Benchmark

Instance-validation throughput and memory for `xsd-schema`'s three ingestion
strategies, over a synthetic dataset ≈ 15.56 MB — validated against its XSD. Each
strategy runs in its own subprocess (so RSS deltas are clean), timing is averaged
over 10 iterations, and the schema is compiled **once, off the clock**.

- **streaming** — push-based, no DOM (`drive_quick_xml` + `SchemaValidator`)
- **streaming (compiled)** — validation tables generated at build time, no
  schema at run time: a generated module's `check`
  ([Generated Validation](doc/GENERATED_VALIDATION.md))
- **DOM (roxmltree)** — third-party tree via the `DomNavigator` trait
- **DOM (BufferDoc)** — built-in compact 16-byte-node document

| Strategy | Parser | Time | Throughput | RSS delta |
| --- | --- | ---: | ---: | ---: | 
| streaming | quick-xml | 113 ms | 138.1 MB/s | **304 KB** |
| streaming (compiled) | quick-xml | 60 ms | 260.2 MB/s | 352 KB |
| DOM (roxmltree) | roxmltree | 140 ms | 111.0 MB/s | 88.3 MB |
| DOM (BufferDoc) | quick-xml | 202 ms | 77.0 MB/s | 54.5 MB |

The compiled row is for a document the tables answer fully: this dataset is
valid, and they answered `Valid` in every run; the comparison with other
engines is in the next table.

Re-measured 2026-12-23 with Rust 1.99.1 for 0.4.1, on quick-xml 0.42 and
regexml-fork 0.4.1 (eight runs per strategy, alternating with a build of 0.4.0 and
the engines of the next table, medians, spread under 3 %). In the same session
0.4.0 measured 227 / 214 / 293 ms (streaming, roxmltree, BufferDoc). On
2026-11-10 the three rows of dynamic validation (in that order here and below)
measured 237 / 214 / 297 ms, alternating with a build of 0.3.1, which measured
229 / 214 / 293 ms in the same session. All three rows were within what two
builds differ by on this machine without doing different work, so the times did
not separate 0.4.0 from 0.3.1. Counted in executed instructions, which repeat
to a few tenths of a percent, the streaming and BufferDoc rows do about 2 %
more work and the roxmltree row the same: quick-xml 0.42 checks every event
for UTF-8 as it reads, which makes reading alone about a quarter slower than
with 0.41
([quick-xml issue 1039](https://github.com/tafia/quick-xml/issues/1039)), and
reading is a small part of validation. regexml-fork 0.4 does not show
here, as this schema has no patterns; a 990-item NF-e document, whose schema
has 74, validated in 33 ms instead of 51 ms. The 0.3.1 table (2026-11-07 and
-08) read 231 / 212 / 291 ms, the 0.3.0 table (2026-10-29) 322 / 279 / 357 ms,
and on the same machine and toolchain 0.2.3 measures 296 / 252 / 325 ms.

### Throughput against libxml2 and Xerces-J

| Engine | Reads | `corpus100k`, 15.56 MB | | NF-e, 990 items, 0.73 MB | |
| --- | --- | ---: | ---: | ---: | ---: |
| `xsd-schema`, generated tables (`check`) | streaming | 59.8 ms | 260.2 MB/s | 4.08 ms | 178.2 MB/s |
| `xsd-schema`, generated tables (`validate`) | streaming | 59.8 ms | 260.2 MB/s | 4.33 ms | 167.9 MB/s |
| `xsd-schema`, dynamic validation | streaming | 112.7 ms | 138.1 MB/s | 10.7 ms | 68.1 MB/s |
| Xerces-J 2.12.2, after warm-up | streaming | 111.9 ms | 139.0 MB/s | 18.3 ms | 39.8 MB/s |
| libxml2 2.9.13 | builds a tree | 102.9 ms | 151.2 MB/s | 12.7 ms | 57.3 MB/s |

Measured in the same session as the table above: parse and validation of a
document already in memory, the schema prepared off the clock (for the
generated tables, by the build script; for the JVM, after 15 warm-up runs on
`corpus100k` and 100 on NF-e), each engine in its own process, eight rounds
alternating the engines, medians; the spread between the fastest and the
slowest run is at most 3.9 % on `corpus100k` and 4.1 % on NF-e. The machine is
an Apple M3 Pro on macOS 27.2.1, on AC power; Rust 1.99.1 (release builds),
OpenJDK 17.0.13 (Temurin) for Xerces-J 2.12.2, libxml2 2.9.13. NF-e is the
Brazilian e-invoice schema 4.00, whose types have many patterns, with a
document of invented values; with regexml-fork 0.4.0 the dynamic row measured
13.5 ms on it in the same session. Every row validates XSD 1.0; libxml2
validates XSD 1.0 only and builds a tree of the document. Both documents are
valid, and the generated tables answered `Valid` in every run: a document they
do not accept, or one that uses a construct they do not cover, also takes the
dynamic validator, at the cost of the dynamic row. The generated tables decide
validity only: no typed values and no PSVI. The module was built as a user
builds it (`plan` and the default features), so its `validate` compiles the
fallback schema set once per process before its first `Ok`: about 13 ms on
NF-e, inside the 60 runs of that row.



# AI Disclosure

This project was generated with AI as an experiment.
The generated code and content were reviewed and refined by the author.
Use of this repository is governed by its license, including any production use.
This notice is provided for transparency.

## Source Provenance

No third-party source repositories were used as rewrite sources for this codebase, with the sole exception of the author's own prior work:

- [semyonc/xpath2](https://github.com/semyonc/xpath2) — C# XPath 2.0 implementation
- WmHelp XmlPad — earlier Delphi tool by the same author together with Edward Aponasko and Alex Pospelov

A small number of Microsoft .NET API shapes are mirrored where they map naturally onto the data model, but no Microsoft source code was ported or rewritten. 