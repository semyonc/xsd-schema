//! Generates one validation module per entry of `modules.rs`.

#[allow(dead_code)]
#[path = "modules.rs"]
mod modules;

fn main() {
    let v11 = std::env::var_os("CARGO_FEATURE_V11_MODULE").is_some();
    for m in modules::MODULES {
        if m.xsd11 && !v11 {
            continue;
        }
        let mut c = xsd_schema::codegen::Configuration::new();
        for schema in m.schemas {
            c.schema(schema);
        }
        for (namespace, local) in m.roots {
            c.root(namespace, local);
        }
        for (from, to) in m.maps {
            c.map_location(from, to);
        }
        if m.xsd11 {
            c.xsd_version(xsd_schema::XsdVersion::V1_1);
        }
        c.module(m.name).emit_report(m.report);
        if let Err(e) = c.process() {
            panic!("{e}");
        }
    }
}
