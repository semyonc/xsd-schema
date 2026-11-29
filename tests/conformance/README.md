# W3C XSD Conformance Test Driver

This test driver validates the xsd-schema crate against the
[W3C XSD Test Suite](https://www.w3.org/XML/2004/xml-schema-test-suite/)
for both XSD 1.0 and XSD 1.1.

## Obtaining the Test Suite

Clone the W3C XSD test suite repository:

```bash
git clone https://github.com/w3c/xsdtests.git
```

The test suite is organized as:

```text
xsdtests/
├── suite.xml           # Test suite manifest (it names each contributor's test sets)
├── boeingData/         # one data directory per contributor: Boeing,
├── ibmData/            # IBM,
├── msData/             # Microsoft,
├── nistData/           # NIST,
├── oracleData/         # Oracle,
├── saxonData/          # Saxonica,
├── sunData/            # Sun Microsystems,
├── wgData/             # the W3C working group
├── *Meta/              # the test sets' manifests, by contributor
└── common/             # documents several tests share
```

## Usage

All conformance commands are run from the crate's directory (the one with its
`Cargo.toml`).

**Always run conformance tests in `--release` mode** — debug builds are ~10x slower.

Always use `--features xsd11` for conformance runs — it enables the `regexml` crate
for full XSD regex support. The runtime XSD version is controlled by
`SchemaSet::new()` (1.0) vs `SchemaSet::xsd11()` (1.1), not the cargo feature.

```bash
# XSD 1.0 conformance
cargo test --test conformance --features xsd11 --release -- --test-suite /path/to/xsdtests --version 1.0

# XSD 1.1 conformance
cargo test --test conformance --features xsd11 --release -- --test-suite /path/to/xsdtests --version 1.1

# Filter by test group
cargo test --test conformance --features xsd11 --release -- --test-suite /path/to/xsdtests --group idA001

# Filter by test name (substring match, repeatable)
cargo test --test conformance --features xsd11 --release -- --test-suite /path/to/xsdtests --name particlesA

# Verbose (per-test results)
cargo test --test conformance --features xsd11 --release -- --test-suite /path/to/xsdtests --version 1.0 --verbose

# Limit test count
cargo test --test conformance --features xsd11 --release -- --test-suite /path/to/xsdtests --max 100 --verbose

# Strict mode — exit non-zero if any test fails or errors
cargo test --test conformance --features xsd11 --release -- --test-suite /path/to/xsdtests --expect-pass

# The tests whose manifest names no XSD version (run as 1.0 above), under XSD 1.1
cargo test --test conformance --features xsd11 --release -- --test-suite /path/to/xsdtests --versionless-1.1
```

### CLI Options

| Flag | Short | Description |
|------|-------|-------------|
| `--test-suite PATH` | `-s` | Path to the cloned `xsdtests` directory (required) |
| `--version VER` | `-V` | Filter by XSD version: `1.0` or `1.1` |
| `--group NAME` | `-g` | Filter by test group name |
| `--name PATTERN` | `-n` | Filter by test name substring (repeatable) |
| `--max NUM` | `-m` | Maximum number of tests to run |
| `--verbose` | `-v` | Print per-test pass/fail results |
| `--expect-pass` | | Exit non-zero if any test fails or errors |
| `--versionless-1.1` | | Run only the tests whose manifest names no XSD version (the runs above take them as 1.0), under `SchemaSet::xsd11()` |
| `--plan-differential` | | Also run the validation plan on every instance test (feature `plan-build`; see "The plan modes") |
| `--plan-emitted` | | The same, with each plan written as a generated module's tables and read back |
| `--plan-validate` | | Also compare a generated module's `validate` with the dynamic validator on every instance test (feature `plan-build`) |
| `--help` | `-h` | Show help message |

| Environment variable | Effect |
|------|-------------|
| `CONF_NO_PSVI` | Clears `BUILD_PSVI_TYPED_VALUES` for the whole run: the pass/fail counts must be the same as without it |
| `PLAN_EMITTED_HASHES` | With `--plan-emitted`: one line `PLAN-EMITTED-HASH <test> <hash>` per instance test, the hash of the plan's text, to compare the text two builds write |
| `PLAN_DEBUG` | With a plan mode: one line `PLAN-DEBUG <test>: …` per instance test, with the plan's size and what it leaves uncovered |

### Performance Tip

**Always use `--release` mode.** The test driver is ~10x slower in debug builds,
making full suite runs impractical without it.

Save verbose output to a file first, then grep/analyze from that file
instead of re-running the full suite:

```bash
cargo test --test conformance --features xsd11 --release -- \
  --test-suite /path/to/xsdtests --version 1.0 --verbose 2>&1 > /tmp/xsd10_results.txt

grep "FAIL" /tmp/xsd10_results.txt | wc -l
grep "Schema was valid but expected invalid" /tmp/xsd10_results.txt | wc -l
tail -5 /tmp/xsd10_results.txt   # totals
```

## The plan modes

The validation plan is the table form of a compiled schema that a generated
validation module holds (see `doc/GENERATED_VALIDATION.md`): its `check`
answers `Valid` only for a document the dynamic validator accepts, and
`Unknown` otherwise. Three options of the driver test that claim on the suite.
They need the feature `plan-build` (with or without `xsd11`); `--plan-validate`
runs the generator itself when the build has `codegen`. Each prints lines that
start with `PLAN`, so the `FAIL` and `ERROR` lines are the same with a mode on
or off, and makes the run exit with code 3 when the claim fails.

```bash
# The plan of every instance test's schema, against the dynamic validator
cargo test --test conformance --features xsd11,plan-build --release -- --test-suite /path/to/xsdtests --version 1.0 --plan-differential

# The same, each plan written as a generated module's tables and read back first
cargo test --test conformance --features xsd11,plan-build --release -- --test-suite /path/to/xsdtests --version 1.0 --plan-emitted

# A generated module's `validate` against the dynamic validator, with the generator
cargo test --test conformance --features codegen --release -- --test-suite /path/to/xsdtests --version 1.0 --plan-validate
```

`--plan-differential` builds the plan of each instance test's schema set in
the process and runs it on the instance twice: as a module ships it, and with
the harness's delegating value tier, which hands a value the plan does not
check to the dynamic validator's own function, so that the run also tests the
names, content models and attributes around such values. Each `Valid` is
judged by the dynamic validator over the same set (`drive_quick_xml_bytes`
with a module's flags: the defaults, and for XSD 1.1 the evaluation of
assertions; no error and the root valid). The summary reads:

```text
PLAN instances 25082, dynamically valid 14028, plan panics 0, plan build 4272 ms in all
PLAN as shipped: Valid 6322 (45.1 % of the dynamically valid), false Valid 0
PLAN delegating: Valid 6911 (49.3 % of the dynamically valid), false Valid 0
```

followed by the answers on the valid instances and the rough causes of the
lost ones, and one line per test group of interest (`PLAN group nistData: …`,
`PLAN group msData/datatypes: …`). A `Valid` the dynamic validator refuses is
printed as `PLAN-UNSOUND [shipped] - <test>` (or `[delegating]`), a plan whose
build panics as `PLAN-PANIC - <test>`; either makes the run exit with code 3. A
`Valid` for an instance that the conformance run itself (with its schema hints
and entity declarations) did not accept is printed as `PLAN-DRIVER - <test>`,
for information.

`--plan-emitted` is the same run on the plan a generated module holds: each
plan is written as the generator writes its tables, read back, and must be the
same plan, table by table (a plan that does not read back is a panic).

`--plan-validate` embeds each instance test's schema documents as the
generator embeds them (with `codegen`, the generator itself does, over the
suite's directory; without it, each document is keyed by its path under the
suite), compiles them again from memory as a module's fallback does, and
compares. The summary reads:

```text
PLAN validate: instances 25082, not embedded 56, schema documents with DTD entities 0, fallback does not compile 0, plans differ 0, compared 25026: agree 25026, differ 0; validate Ok 14026, answered by check 6321, false Valid 0
```

*Not embedded* are tests the generator refuses (no schema document, a remote
location) and are listed as `PLAN validate: the generator refused: …`. The run
fails (exit code 3, with a `PLAN-VALIDATE-…` line for the test) when the
fallback does not compile where the driver's set did (`NOSET`), when the
fallback's plan differs from the plan of the files' set (`PLANS-DIFFER`), when
`validate` and the dynamic validator disagree (`DIFFERS`: both must accept, or
refuse with the same errors; a schema document is named by its key on both
sides), or when `check` answers `Valid` for a refused instance
(`FALSE-VALID`).

## Test Outcomes

Each test in the W3C suite declares an expected outcome:

| Expected | Meaning |
|----------|---------|
| `Valid` | Schema should be accepted |
| `Invalid` | Schema should be rejected |
| `NotKnown` | Instance validity is unknown; meaningless for schema tests |
| `RuntimeSchemaError` | Latent schema error surfaced during instance validation |
| `ImplementationDefined` / `ImplementationDependent` | Outcome depends on an implementation-specific choice |
| `Indeterminate` | W3C suite intentionally does not assert a single correct result |
| `InstanceValid` | Instance document should validate against its schema |
| `InstanceInvalid` | Instance document should fail validation |

The driver compares actual behavior against the expected outcome and reports
each test as **Pass**, **Fail**, **Skip**, or **Error**.

For the W3C metadata-only outcomes `implementation-defined`,
`implementation-dependent`, and `indeterminate`, the driver records a `Skip`
instead of forcing them into `valid` / `invalid`. Schema-side `notKnown` and
`runtime-schema-error` are also treated as non-asserting because the XSTS
schema defines those values as meaningless for schema tests.

## Source Files

| File | Purpose |
|------|---------|
| `driver.rs` | Main test harness: CLI parsing, test suite XML parsing, schema/instance validation, result reporting |
| `report.rs` | Report generation: plain text summary, JSON, CSV, and HTML export |
| `plan_diff.rs` | `--plan-differential` and `--plan-emitted`: the plan of each instance test against the dynamic validator, and its summary |
| `plan_validate.rs` | `--plan-validate`: a generated module's `validate` and its fallback against the dynamic validator |
| `../common/emitted_plan.rs` | The reader of the generator's table text, shared with `tests/plan_differential.rs` (`--plan-emitted`) |
