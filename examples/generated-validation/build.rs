//! Compiles `schemas/order.xsd` (and the document it includes) when the
//! project is built, and writes the validation module `order` to
//! `$OUT_DIR/order.rs`. A schema error fails the build here.
//!
//! Cargo runs this script again when it, or a schema document it read,
//! changes.

fn main() -> Result<(), Box<dyn std::error::Error>> {
    xsd_schema::codegen::Configuration::new()
        .schema("schemas/order.xsd")
        .module("order")
        // .emit_report(true) writes `$OUT_DIR/order.report`: what the tables
        // cover, and what they leave to the dynamic validator.
        .process()
}
