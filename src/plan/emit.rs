//! The emitter (feature `plan-build`): a [`PlanData`] as Rust source, the
//! statics a generated module holds, and the comparison of two plans that
//! checks an emitted plan against the one it was written from.
//!
//! Every table is written as a `static` array of the model's own structs,
//! with integer and Boolean fields only, and the blob as one byte string, so
//! the compiled tables hold no pointer. Every struct is taken apart field by
//! field without `..`, here and in [`first_difference`]: a field or table
//! added to the model fails to compile until both write and compare it.
//!
//! The text depends on nothing but the plan: integers in decimal, bytes and
//! strings escaped by the rules below (not by `Debug`, whose escapes follow
//! the Unicode tables of the compiler that runs it), no path, no time.

use std::fmt::Write as _;

use super::model::*;

/// The model types the emitted items name, each by a type alias of the
/// same name (a `type` alias, not a `use`: a path in a `use` is read from
/// the crate root in the 2015 edition, a type path from the module).
const MODEL_TYPES: [&str; 24] = [
    "Span",
    "NameEntry",
    "Root",
    "GlobalAttr",
    "TypePlan",
    "Content",
    "ChildPlan",
    "StatePlan",
    "Transition",
    "Wild",
    "AttrWild",
    "AttrUse",
    "UniquePlan",
    "XsiSet",
    "XsiType",
    "CheckPlan",
    "CheckKind",
    "Lex",
    "Ws",
    "Bounds",
    "Bound",
    "PatternStep",
    "PatternTable",
    "Alphabet",
];

/// A byte string literal: printable ASCII as it is (but `"` and `\`), every
/// other byte as an escape. Never a line break, never a non-ASCII character,
/// so the compiler reads back exactly these bytes.
pub fn byte_string(bytes: &[u8]) -> String {
    let mut s = String::with_capacity(bytes.len() + 3);
    s.push_str("b\"");
    for &b in bytes {
        match b {
            b'"' => s.push_str("\\\""),
            b'\\' => s.push_str("\\\\"),
            b'\n' => s.push_str("\\n"),
            b'\r' => s.push_str("\\r"),
            b'\t' => s.push_str("\\t"),
            0x20..=0x7e => s.push(b as char),
            _ => {
                let _ = write!(s, "\\x{b:02x}");
            }
        }
    }
    s.push('"');
    s
}

/// A string literal: printable ASCII as it is (but `"` and `\`), every other
/// character as a `\u{…}` escape.
pub fn str_literal(text: &str) -> String {
    let mut s = String::with_capacity(text.len() + 2);
    s.push('"');
    for c in text.chars() {
        match c {
            '"' => s.push_str("\\\""),
            '\\' => s.push_str("\\\\"),
            ' '..='~' => s.push(c),
            _ => {
                let _ = write!(s, "\\u{{{:x}}}", c as u32);
            }
        }
    }
    s.push('"');
    s
}

/// A `u32`, with `NONE` as `N` (shorter; `N` is `u32::MAX` in the output).
fn n(v: u32) -> String {
    if v == NONE {
        "N".to_string()
    } else {
        v.to_string()
    }
}

/// An `i128`; its minimum has no literal of its own type.
fn wide(v: i128) -> String {
    if v == i128::MIN {
        "i128::MIN".to_string()
    } else {
        v.to_string()
    }
}

fn content(c: Content) -> &'static str {
    match c {
        Content::Uncovered => "Content::Uncovered",
        Content::ElementOnly => "Content::ElementOnly",
        Content::Mixed => "Content::Mixed",
        Content::Simple => "Content::Simple",
        Content::Empty => "Content::Empty",
        Content::Skip => "Content::Skip",
        Content::Lax => "Content::Lax",
        Content::Abstract => "Content::Abstract",
    }
}

fn check_kind(k: CheckKind) -> &'static str {
    match k {
        CheckKind::Uncovered => "CheckKind::Uncovered",
        CheckKind::Any => "CheckKind::Any",
        CheckKind::Value => "CheckKind::Value",
        CheckKind::Delegate => "CheckKind::Delegate",
        CheckKind::List => "CheckKind::List",
        CheckKind::Union => "CheckKind::Union",
    }
}

fn ws(w: Ws) -> &'static str {
    match w {
        Ws::Preserve => "Ws::Preserve",
        Ws::Replace => "Ws::Replace",
        Ws::Collapse => "Ws::Collapse",
    }
}

fn lex(l: Lex) -> &'static str {
    match l {
        Lex::String => "Lex::String",
        Lex::Name => "Lex::Name",
        Lex::NCName => "Lex::NCName",
        Lex::NmToken => "Lex::NmToken",
        Lex::Language => "Lex::Language",
        Lex::Integer => "Lex::Integer",
        Lex::Decimal => "Lex::Decimal",
        Lex::Boolean => "Lex::Boolean",
        Lex::Float => "Lex::Float",
        Lex::Double => "Lex::Double",
        Lex::DateTime => "Lex::DateTime",
        Lex::Date => "Lex::Date",
        Lex::Time => "Lex::Time",
        Lex::GYearMonth => "Lex::GYearMonth",
        Lex::GYear => "Lex::GYear",
        Lex::GMonthDay => "Lex::GMonthDay",
        Lex::GDay => "Lex::GDay",
        Lex::GMonth => "Lex::GMonth",
        Lex::Duration => "Lex::Duration",
        Lex::YearMonthDuration => "Lex::YearMonthDuration",
        Lex::DayTimeDuration => "Lex::DayTimeDuration",
        Lex::HexBinary => "Lex::HexBinary",
        Lex::Base64Binary => "Lex::Base64Binary",
        Lex::QName => "Lex::QName",
    }
}

fn span(s: Span) -> String {
    let Span { start, len } = s;
    format!("Span {{ start: {start}, len: {len} }}")
}

fn bound(b: Bound) -> String {
    let Bound {
        set,
        mant,
        scale,
        frac,
    } = b;
    format!(
        "Bound {{ set: {set}, mant: {}, scale: {scale}, frac: {} }}",
        wide(mant),
        span(frac)
    )
}

/// One table: `static NAME: [Type; len] = [ … ];`, one element per line.
fn table<T: Copy>(out: &mut String, name: &str, ty: &str, items: &[T], f: impl Fn(T) -> String) {
    let _ = writeln!(
        out,
        "#[allow(clippy::unreadable_literal)]\nstatic {name}: [{ty}; {}] = [",
        items.len()
    );
    for &item in items {
        let _ = writeln!(out, "    {},", f(item));
    }
    out.push_str("];\n");
}

/// A table of `u32`, sixteen to a line.
fn words(out: &mut String, name: &str, items: &[u32]) {
    let _ = writeln!(
        out,
        "#[allow(clippy::unreadable_literal)]\nstatic {name}: [u32; {}] = [",
        items.len()
    );
    for line in items.chunks(16) {
        out.push_str("   ");
        for &v in line {
            let _ = write!(out, " {},", n(v));
        }
        out.push('\n');
    }
    out.push_str("];\n");
}

/// The tables of `plan` as Rust items, for a module that has `support` (the
/// path of the crate's hidden support module) in scope: the statics and
/// `pub static PLAN`, the plan as slices of them.
pub fn emit_tables(plan: &PlanData, support: &str, out: &mut String) {
    // Every table, by name: a table added to the plan does not compile here
    // until it is written.
    let PlanData {
        namespaces,
        names,
        name_table,
        roots,
        globals,
        global_attrs,
        types,
        children,
        states,
        transitions,
        wilds,
        attr_wilds,
        wild_ns,
        attrs,
        uniques,
        xsi_sets,
        xsi_types,
        checks,
        bounds,
        enum_literals,
        members,
        literals,
        pattern_steps,
        patterns,
        pattern_trans,
        alphabets,
        excluded,
        bytes,
        hint_check,
        skip_child,
        lax_child,
        delegates: _,
    } = plan;

    for ty in MODEL_TYPES {
        let _ = writeln!(out, "#[allow(dead_code)]\ntype {ty} = {support}::{ty};");
    }
    let _ = writeln!(out, "type PlanRef<'a> = {support}::PlanRef<'a>;");
    out.push_str("const N: u32 = u32::MAX;\n");

    table(out, "NAMESPACES", "Span", namespaces, span);
    table(out, "NAMES", "NameEntry", names, |e| {
        let NameEntry { ns, start, len } = e;
        format!("NameEntry {{ ns: {}, start: {start}, len: {len} }}", n(ns))
    });
    words(out, "NAME_TABLE", name_table);
    let root = |r: Root| {
        let Root { name, child } = r;
        format!("Root {{ name: {}, child: {} }}", n(name), n(child))
    };
    table(out, "ROOTS", "Root", roots, root);
    table(out, "GLOBALS", "Root", globals, root);
    table(out, "GLOBAL_ATTRS", "GlobalAttr", global_attrs, |a| {
        let GlobalAttr { name, check, fixed } = a;
        format!(
            "GlobalAttr {{ name: {}, check: {}, fixed: {} }}",
            n(name),
            n(check),
            n(fixed)
        )
    });
    table(out, "TYPES", "TypePlan", types, |t| {
        let TypePlan {
            content: c,
            start,
            check,
            attr_start,
            attr_end,
            required,
            awild,
        } = t;
        format!(
            "TypePlan {{ content: {}, start: {}, check: {}, attr_start: {attr_start}, \
             attr_end: {attr_end}, required: {required}, awild: {} }}",
            content(c),
            n(start),
            n(check),
            n(awild)
        )
    });
    table(out, "CHILDREN", "ChildPlan", children, |c| {
        let ChildPlan {
            ty,
            flags,
            value,
            unique,
            xsi,
        } = c;
        format!(
            "ChildPlan {{ ty: {}, flags: {flags}, value: {}, unique: {}, xsi: {} }}",
            n(ty),
            n(value),
            n(unique),
            n(xsi)
        )
    });
    table(out, "STATES", "StatePlan", states, |s| {
        let StatePlan {
            t_start,
            t_end,
            accept,
        } = s;
        format!("StatePlan {{ t_start: {t_start}, t_end: {t_end}, accept: {accept} }}")
    });
    table(out, "TRANSITIONS", "Transition", transitions, |t| {
        let Transition { name, next, child } = t;
        format!(
            "Transition {{ name: {}, next: {}, child: {} }}",
            n(name),
            n(next),
            n(child)
        )
    });
    table(out, "WILDS", "Wild", wilds, |w| {
        let Wild {
            state,
            ns,
            next,
            process,
        } = w;
        format!(
            "Wild {{ state: {state}, ns: {}, next: {}, process: {process} }}",
            n(ns),
            n(next)
        )
    });
    table(out, "ATTR_WILDS", "AttrWild", attr_wilds, |w| {
        let AttrWild {
            process,
            negated,
            ns_start,
            ns_end,
        } = w;
        format!(
            "AttrWild {{ process: {process}, negated: {negated}, ns_start: {ns_start}, \
             ns_end: {ns_end} }}"
        )
    });
    words(out, "WILD_NS", wild_ns);
    table(out, "ATTRS", "AttrUse", attrs, |a| {
        let AttrUse {
            name,
            check,
            bit,
            fixed,
        } = a;
        format!(
            "AttrUse {{ name: {}, check: {}, bit: {bit}, fixed: {} }}",
            n(name),
            n(check),
            n(fixed)
        )
    });
    table(out, "UNIQUES", "UniquePlan", uniques, |u| {
        let UniquePlan { attr } = u;
        format!("UniquePlan {{ attr: {} }}", n(attr))
    });
    table(out, "XSI_SETS", "XsiSet", xsi_sets, |x| {
        let XsiSet { start, end } = x;
        format!("XsiSet {{ start: {start}, end: {end} }}")
    });
    table(out, "XSI_TYPES", "XsiType", xsi_types, |x| {
        let XsiType { name, ty } = x;
        format!("XsiType {{ name: {}, ty: {} }}", n(name), n(ty))
    });
    table(out, "CHECKS", "CheckPlan", checks, |c| {
        let CheckPlan {
            kind,
            lex: l,
            ws: w,
            flags,
            min_len,
            max_len,
            enum_start,
            enum_end,
            pat_start,
            pat_end,
            bounds,
            next,
            delegate,
        } = c;
        format!(
            "CheckPlan {{ kind: {}, lex: {}, ws: {}, flags: {flags}, min_len: {}, \
             max_len: {}, enum_start: {}, enum_end: {}, pat_start: {}, pat_end: {}, \
             bounds: {}, next: {}, delegate: {} }}",
            check_kind(kind),
            lex(l),
            ws(w),
            n(min_len),
            n(max_len),
            n(enum_start),
            n(enum_end),
            n(pat_start),
            n(pat_end),
            n(bounds),
            n(next),
            n(delegate)
        )
    });
    table(out, "BOUNDS", "Bounds", bounds, |b| {
        let Bounds {
            min_incl,
            min_excl,
            max_incl,
            max_excl,
            int_lo,
            int_hi,
            total_digits,
            fraction_digits,
            zoned,
        } = b;
        format!(
            "Bounds {{ min_incl: {}, min_excl: {}, max_incl: {}, max_excl: {}, \
             int_lo: {}, int_hi: {}, total_digits: {}, fraction_digits: {}, zoned: {zoned} }}",
            bound(min_incl),
            bound(min_excl),
            bound(max_incl),
            bound(max_excl),
            wide(int_lo),
            wide(int_hi),
            n(total_digits),
            n(fraction_digits)
        )
    });
    words(out, "ENUM_LITERALS", enum_literals);
    words(out, "MEMBERS", members);
    table(out, "LITERALS", "Span", literals, span);
    table(out, "PATTERN_STEPS", "PatternStep", pattern_steps, |p| {
        let PatternStep { table, alphabet } = p;
        format!(
            "PatternStep {{ table: {}, alphabet: {} }}",
            n(table),
            n(alphabet)
        )
    });
    table(out, "PATTERNS", "PatternTable", patterns, |p| {
        let PatternTable {
            classes,
            stride,
            trans,
            states,
            start,
            accept,
        } = p;
        format!(
            "PatternTable {{ classes: {classes}, stride: {stride}, trans: {trans}, \
             states: {states}, start: {start}, accept: {accept} }}"
        )
    });
    words(out, "PATTERN_TRANS", pattern_trans);
    table(out, "ALPHABETS", "Alphabet", alphabets, |a| {
        let Alphabet {
            ascii_lo,
            ascii_hi,
            non_ascii,
            excl_start,
            excl_end,
        } = a;
        format!(
            "Alphabet {{ ascii_lo: {ascii_lo}, ascii_hi: {ascii_hi}, \
             non_ascii: {non_ascii}, excl_start: {excl_start}, excl_end: {excl_end} }}"
        )
    });
    table(out, "EXCLUDED", "(u32, u32)", excluded, |(a, b)| {
        format!("({}, {})", n(a), n(b))
    });
    let _ = writeln!(out, "static BYTES: &[u8] = {};", byte_string(bytes));

    // The plan as slices of the statics, every field by name.
    let _ = writeln!(
        out,
        "#[doc(hidden)]\n#[allow(dead_code, unreachable_pub)]\npub static PLAN: PlanRef<'static> = PlanRef {{"
    );
    for field in [
        "namespaces",
        "names",
        "name_table",
        "roots",
        "globals",
        "global_attrs",
        "types",
        "children",
        "states",
        "transitions",
        "wilds",
        "attr_wilds",
        "wild_ns",
        "attrs",
        "uniques",
        "xsi_sets",
        "xsi_types",
        "checks",
        "bounds",
        "enum_literals",
        "members",
        "literals",
        "pattern_steps",
        "patterns",
        "pattern_trans",
        "alphabets",
        "excluded",
    ] {
        let _ = writeln!(out, "    {field}: &{},", field.to_ascii_uppercase());
    }
    out.push_str("    bytes: BYTES,\n");
    let _ = writeln!(out, "    hint_check: {},", n(*hint_check));
    let _ = writeln!(out, "    skip_child: {},", n(*skip_child));
    let _ = writeln!(out, "    lax_child: {},", n(*lax_child));
    out.push_str("};\n");
}

/// The first difference between two plans, table by table and element by
/// element (`None`: equal in every table and field).
pub fn first_difference(a: &PlanRef<'_>, b: &PlanRef<'_>) -> Option<String> {
    fn slices<T: PartialEq + std::fmt::Debug>(name: &str, a: &[T], b: &[T]) -> Option<String> {
        if a.len() != b.len() {
            return Some(format!("{name}: {} entries against {}", a.len(), b.len()));
        }
        a.iter()
            .zip(b)
            .position(|(x, y)| x != y)
            .map(|i| format!("{name}[{i}]: {:?} against {:?}", a[i], b[i]))
    }
    let PlanRef {
        namespaces,
        names,
        name_table,
        roots,
        globals,
        global_attrs,
        types,
        children,
        states,
        transitions,
        wilds,
        attr_wilds,
        wild_ns,
        attrs,
        uniques,
        xsi_sets,
        xsi_types,
        checks,
        bounds,
        enum_literals,
        members,
        literals,
        pattern_steps,
        patterns,
        pattern_trans,
        alphabets,
        excluded,
        bytes,
        hint_check,
        skip_child,
        lax_child,
    } = *a;
    slices("namespaces", namespaces, b.namespaces)
        .or_else(|| slices("names", names, b.names))
        .or_else(|| slices("name_table", name_table, b.name_table))
        .or_else(|| slices("roots", roots, b.roots))
        .or_else(|| slices("globals", globals, b.globals))
        .or_else(|| slices("global_attrs", global_attrs, b.global_attrs))
        .or_else(|| slices("types", types, b.types))
        .or_else(|| slices("children", children, b.children))
        .or_else(|| slices("states", states, b.states))
        .or_else(|| slices("transitions", transitions, b.transitions))
        .or_else(|| slices("wilds", wilds, b.wilds))
        .or_else(|| slices("attr_wilds", attr_wilds, b.attr_wilds))
        .or_else(|| slices("wild_ns", wild_ns, b.wild_ns))
        .or_else(|| slices("attrs", attrs, b.attrs))
        .or_else(|| slices("uniques", uniques, b.uniques))
        .or_else(|| slices("xsi_sets", xsi_sets, b.xsi_sets))
        .or_else(|| slices("xsi_types", xsi_types, b.xsi_types))
        .or_else(|| slices("checks", checks, b.checks))
        .or_else(|| slices("bounds", bounds, b.bounds))
        .or_else(|| slices("enum_literals", enum_literals, b.enum_literals))
        .or_else(|| slices("members", members, b.members))
        .or_else(|| slices("literals", literals, b.literals))
        .or_else(|| slices("pattern_steps", pattern_steps, b.pattern_steps))
        .or_else(|| slices("patterns", patterns, b.patterns))
        .or_else(|| slices("pattern_trans", pattern_trans, b.pattern_trans))
        .or_else(|| slices("alphabets", alphabets, b.alphabets))
        .or_else(|| slices("excluded", excluded, b.excluded))
        .or_else(|| slices("bytes", bytes, b.bytes))
        .or_else(|| {
            (hint_check != b.hint_check)
                .then(|| format!("hint_check: {hint_check} against {}", b.hint_check))
        })
        .or_else(|| {
            (skip_child != b.skip_child)
                .then(|| format!("skip_child: {skip_child} against {}", b.skip_child))
        })
        .or_else(|| {
            (lax_child != b.lax_child)
                .then(|| format!("lax_child: {lax_child} against {}", b.lax_child))
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every model type the emitted items name is one the support module of
    /// a generated module exports: the `use` below compiles only if it is,
    /// and the test holds only if the list is `MODEL_TYPES` (a regression:
    /// tables once named types the support module did not export, and no
    /// generated module compiled).
    #[test]
    fn the_support_module_exports_every_model_type() {
        #[allow(unused_imports)]
        use crate::__plan::{
            Alphabet, AttrUse, AttrWild, Bound, Bounds, CheckKind, CheckPlan, ChildPlan, Content,
            GlobalAttr, Lex, NameEntry, PatternStep, PatternTable, Root, Span, StatePlan,
            Transition, TypePlan, UniquePlan, Wild, Ws, XsiSet, XsiType,
        };
        let mut exported = [
            "Alphabet",
            "AttrUse",
            "AttrWild",
            "Bound",
            "Bounds",
            "CheckKind",
            "CheckPlan",
            "ChildPlan",
            "Content",
            "GlobalAttr",
            "Lex",
            "NameEntry",
            "PatternStep",
            "PatternTable",
            "Root",
            "Span",
            "StatePlan",
            "Transition",
            "TypePlan",
            "UniquePlan",
            "Wild",
            "Ws",
            "XsiSet",
            "XsiType",
        ];
        let mut named = MODEL_TYPES;
        exported.sort_unstable();
        named.sort_unstable();
        assert_eq!(exported, named);
    }

    #[test]
    fn escapes_read_back_as_the_bytes() {
        let all: Vec<u8> = (0..=255u8).collect();
        let lit = byte_string(&all);
        assert!(lit.is_ascii() && !lit.contains('\n'));
        assert_eq!(unescape(&lit[2..lit.len() - 1]), all);
        let s = "a\"b\\c\u{0}\u{7f}é\u{202e}\u{10ffff}\r\n";
        let lit = str_literal(s);
        assert!(lit.is_ascii() && !lit.contains('\n'));
        let back = unescape(&lit[1..lit.len() - 1]);
        assert_eq!(String::from_utf8(back).expect("utf8"), s);
    }

    /// The escapes the emitter writes, read the way the compiler reads them.
    fn unescape(s: &str) -> Vec<u8> {
        let b = s.as_bytes();
        let mut out = Vec::new();
        let mut i = 0;
        while i < b.len() {
            if b[i] != b'\\' {
                out.push(b[i]);
                i += 1;
                continue;
            }
            match b[i + 1] {
                b'n' => out.push(b'\n'),
                b'r' => out.push(b'\r'),
                b't' => out.push(b'\t'),
                b'\\' => out.push(b'\\'),
                b'"' => out.push(b'"'),
                b'x' => {
                    out.push(u8::from_str_radix(&s[i + 2..i + 4], 16).expect("hex"));
                    i += 4;
                    continue;
                }
                b'u' => {
                    let end = s[i..].find('}').expect("}") + i;
                    let c = u32::from_str_radix(&s[i + 3..end], 16).expect("hex");
                    let mut buf = [0u8; 4];
                    out.extend_from_slice(
                        char::from_u32(c)
                            .expect("char")
                            .encode_utf8(&mut buf)
                            .as_bytes(),
                    );
                    i = end + 1;
                    continue;
                }
                other => panic!("escape {other}"),
            }
            i += 2;
        }
        out
    }

    #[test]
    fn a_difference_in_any_table_is_found() {
        let mut a = PlanData::default();
        a.names.push(NameEntry {
            ns: 0,
            start: 0,
            len: 1,
        });
        a.bytes.push(b'x');
        a.hint_check = 3;
        let b = a.clone();
        assert_eq!(first_difference(&a.as_ref(), &b.as_ref()), None);
        let mut c = a.clone();
        c.bytes[0] = b'y';
        assert!(first_difference(&a.as_ref(), &c.as_ref())
            .expect("bytes")
            .starts_with("bytes[0]"));
        let mut c = a.clone();
        c.hint_check = NONE;
        assert!(first_difference(&a.as_ref(), &c.as_ref())
            .expect("hint")
            .starts_with("hint_check"));
        let mut c = a.clone();
        c.pattern_trans.push(1);
        assert!(first_difference(&a.as_ref(), &c.as_ref())
            .expect("len")
            .starts_with("pattern_trans: 0 entries against 1"));
    }

    #[test]
    fn the_text_is_the_same_for_the_same_plan() {
        let mut a = PlanData::default();
        a.bounds.push(Bounds {
            min_incl: Bound::NONE,
            min_excl: Bound::NONE,
            max_incl: Bound {
                set: true,
                mant: i128::MIN,
                scale: 4,
                frac: Span { start: 0, len: 0 },
            },
            max_excl: Bound::NONE,
            int_lo: i128::MIN,
            int_hi: i128::MAX,
            total_digits: NONE,
            fraction_digits: 2,
            zoned: false,
        });
        let (mut x, mut y) = (String::new(), String::new());
        emit_tables(&a, "s", &mut x);
        emit_tables(&a.clone(), "s", &mut y);
        assert_eq!(x, y);
        assert!(x.contains("mant: i128::MIN"));
        assert!(x.contains("int_hi: 170141183460469231731687303715884105727"));
        assert!(x.contains("pub static PLAN: PlanRef<'static>"));
    }
}
