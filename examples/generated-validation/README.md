# Generated validation: a ready-to-run sample

A small program that validates order documents against a schema compiled when
the project is built. Copy this directory to start a project of your own.

```text
cargo run                       # the two sample orders in orders/
cargo run -- path/to/order.xml  # your own documents
```

It prints:

```text
orders/valid.xml: valid (answered by the generated tables)
orders/invalid.xml: the tables do not answer (Value)
orders/invalid.xml: invalid, 3 error(s):
  [cvc-enumeration-valid] enumeration constraint violation: value 'CHF' is not in the allowed set (/order)
  [cvc-pattern-valid] pattern constraint violation: value 'brg-42' does not match pattern '[A-Z]{3}-[0-9]{4}' (/order/line/sku)
  [cvc-datatype-valid] Value '0' out of range for type positiveInteger (/order/line/quantity)
```

and exits with a failure status when a document is not valid.

## What is where

| File | What it does |
| --- | --- |
| `Cargo.toml` | `xsd-schema` twice: as a dependency with the feature `plan`, and as a build dependency with `codegen`. |
| `build.rs` | Compiles `schemas/order.xsd` when the project is built and writes the validation module `order`. A schema error fails the build. |
| `schemas/order.xsd`, `schemas/common.xsd` | The schema. It is embedded in the binary; no schema file is read while the program runs. |
| `src/main.rs` | Declares the module with `include_validator!`, asks the tables first (`order::check`), and the dynamic validator for a document they do not answer (`order::validate`). |
| `orders/` | One valid and one invalid order. |

## In a project of your own

In `Cargo.toml`, name the released crate instead of the path:

```toml
[dependencies]
xsd-schema = { version = "0.4", features = ["plan"] }

[build-dependencies]
xsd-schema = { version = "0.4", features = ["codegen"] }
```

Most programs call `order::validate` alone: it runs the tables first itself and
returns the dynamic validator's errors for a document that is not valid. This
sample calls `order::check` first only to show which path answered.

The guide, [Generated Validation](../../doc/GENERATED_VALIDATION.md), has the
rest: threads, several schemas, remote imports, XSD 1.1, what the tables cover
and what they cost.
