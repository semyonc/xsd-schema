//! A plan through the generator's text: written as a generated module writes
//! its tables, then read back here into a `PlanData` by a reader of its own
//! (a small parser of the Rust literals the tables are made of, with every
//! struct read field by field), so that a differential can run on the plan a
//! generated module holds. The reader refuses anything it does not expect: a
//! missing or extra table, field or element.

use std::collections::BTreeMap;

use xsd_schema::plan::emit::emit_tables;
use xsd_schema::plan::model::*;
use xsd_schema::plan::PlanData;

/// `plan` written as a generated module's tables and read back. Panics when
/// the text does not read back as the same plan, table by table.
pub fn through_emitted(plan: &PlanData) -> PlanData {
    let mut text = String::new();
    emit_tables(plan, "support", &mut text);
    let mut back = read_tables(&text).unwrap_or_else(|e| panic!("emitted tables: {e}"));
    // The harness's delegating tier is no part of the text.
    back.delegates = plan.delegates.clone();
    if back != *plan {
        let diff = xsd_schema::plan::emit::first_difference(&back.as_ref(), &plan.as_ref());
        panic!("the emitted tables read back as another plan: {diff:?}");
    }
    back
}

/// A 64-bit FNV-1a hash of the emitted tables' text.
#[allow(dead_code)]
pub fn text_hash(plan: &PlanData) -> u64 {
    let mut text = String::new();
    emit_tables(plan, "support", &mut text);
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for &b in text.as_bytes() {
        h = (h ^ u64::from(b)).wrapping_mul(0x0000_0100_0000_01b3);
    }
    h
}

#[derive(Debug, Clone)]
enum V {
    Int(i128),
    Word(String),
    Struct(String, Vec<(String, V)>),
    Tuple(Vec<V>),
    Bytes(Vec<u8>),
    Array(Vec<V>),
}

struct P<'a> {
    s: &'a [u8],
    i: usize,
}

impl<'a> P<'a> {
    fn ws(&mut self) {
        while self.i < self.s.len() && (self.s[self.i] as char).is_ascii_whitespace() {
            self.i += 1;
        }
    }

    fn peek(&mut self) -> Option<u8> {
        self.ws();
        self.s.get(self.i).copied()
    }

    fn eat(&mut self, t: &str) -> Result<(), String> {
        self.ws();
        if self.s[self.i..].starts_with(t.as_bytes()) {
            self.i += t.len();
            Ok(())
        } else {
            Err(format!("expected {t:?} at {}", self.context()))
        }
    }

    fn context(&self) -> String {
        let end = (self.i + 40).min(self.s.len());
        String::from_utf8_lossy(&self.s[self.i..end]).into_owned()
    }

    fn word(&mut self) -> Result<String, String> {
        self.ws();
        let start = self.i;
        loop {
            while self.i < self.s.len()
                && (self.s[self.i].is_ascii_alphanumeric() || self.s[self.i] == b'_')
            {
                self.i += 1;
            }
            // A path: `Content::Simple`, `i128::MIN`.
            if self.s[self.i..].starts_with(b"::") && self.i > start {
                self.i += 2;
            } else {
                break;
            }
        }
        if start == self.i {
            return Err(format!("expected a word at {}", self.context()));
        }
        Ok(String::from_utf8_lossy(&self.s[start..self.i]).into_owned())
    }

    fn value(&mut self) -> Result<V, String> {
        match self.peek().ok_or("end of input")? {
            b'-' | b'0'..=b'9' => {
                let start = self.i;
                self.i += 1;
                while self.i < self.s.len() && self.s[self.i].is_ascii_digit() {
                    self.i += 1;
                }
                let t = std::str::from_utf8(&self.s[start..self.i]).map_err(|e| e.to_string())?;
                t.parse::<i128>()
                    .map(V::Int)
                    .map_err(|e| format!("{t}: {e}"))
            }
            b'(' => {
                self.eat("(")?;
                let mut items = Vec::new();
                while self.peek() != Some(b')') {
                    items.push(self.value()?);
                    if self.peek() == Some(b',') {
                        self.eat(",")?;
                    }
                }
                self.eat(")")?;
                Ok(V::Tuple(items))
            }
            b'[' => {
                self.eat("[")?;
                let mut items = Vec::new();
                while self.peek() != Some(b']') {
                    items.push(self.value()?);
                    self.eat(",")?;
                }
                self.eat("]")?;
                Ok(V::Array(items))
            }
            b'b' if self.s.get(self.i + 1) == Some(&b'"') => {
                self.i += 2;
                let mut out = Vec::new();
                loop {
                    let c = *self.s.get(self.i).ok_or("unterminated byte string")?;
                    self.i += 1;
                    match c {
                        b'"' => break,
                        b'\\' => {
                            let e = self.s[self.i];
                            self.i += 1;
                            out.push(match e {
                                b'n' => b'\n',
                                b'r' => b'\r',
                                b't' => b'\t',
                                b'\\' => b'\\',
                                b'"' => b'"',
                                b'0' => 0,
                                b'x' => {
                                    let h = std::str::from_utf8(&self.s[self.i..self.i + 2])
                                        .map_err(|e| e.to_string())?;
                                    self.i += 2;
                                    u8::from_str_radix(h, 16).map_err(|e| e.to_string())?
                                }
                                other => return Err(format!("escape {}", other as char)),
                            });
                        }
                        0x20..=0x7e => out.push(c),
                        other => return Err(format!("raw byte {other:#x} in a byte string")),
                    }
                }
                Ok(V::Bytes(out))
            }
            _ => {
                let w = self.word()?;
                if self.peek() == Some(b'{') {
                    self.eat("{")?;
                    let mut fields = Vec::new();
                    while self.peek() != Some(b'}') {
                        let f = self.word()?;
                        self.eat(":")?;
                        fields.push((f, self.value()?));
                        if self.peek() == Some(b',') {
                            self.eat(",")?;
                        }
                    }
                    self.eat("}")?;
                    Ok(V::Struct(w, fields))
                } else {
                    Ok(V::Word(w))
                }
            }
        }
    }
}

/// The fields of one struct literal, taken one by one; [`Fields::done`]
/// refuses one left over.
struct Fields {
    ty: String,
    map: BTreeMap<String, V>,
}

impl Fields {
    fn of(v: &V, ty: &str) -> Result<Fields, String> {
        match v {
            V::Struct(name, fields) if name == ty => {
                let mut map = BTreeMap::new();
                for (k, v) in fields {
                    if map.insert(k.clone(), v.clone()).is_some() {
                        return Err(format!("{ty}: field {k} twice"));
                    }
                }
                Ok(Fields {
                    ty: ty.to_string(),
                    map,
                })
            }
            other => Err(format!("expected a {ty}, found {other:?}")),
        }
    }

    fn take(&mut self, f: &str) -> Result<V, String> {
        self.map
            .remove(f)
            .ok_or_else(|| format!("{}: no field {f}", self.ty))
    }

    fn int(&mut self, f: &str) -> Result<i128, String> {
        int(&self.take(f)?)
    }

    fn u32(&mut self, f: &str) -> Result<u32, String> {
        u32_of(&self.take(f)?)
    }

    fn u8(&mut self, f: &str) -> Result<u8, String> {
        let v = self.int(f)?;
        u8::try_from(v).map_err(|e| format!("{f}: {e}"))
    }

    fn u64(&mut self, f: &str) -> Result<u64, String> {
        let v = self.int(f)?;
        u64::try_from(v).map_err(|e| format!("{f}: {e}"))
    }

    fn boolean(&mut self, f: &str) -> Result<bool, String> {
        match self.take(f)? {
            V::Word(w) if w == "true" => Ok(true),
            V::Word(w) if w == "false" => Ok(false),
            other => Err(format!("{f}: not a bool: {other:?}")),
        }
    }

    fn word(&mut self, f: &str) -> Result<String, String> {
        match self.take(f)? {
            V::Word(w) => Ok(w),
            other => Err(format!("{f}: not a path: {other:?}")),
        }
    }

    fn span(&mut self, f: &str) -> Result<Span, String> {
        span(&self.take(f)?)
    }

    fn bound(&mut self, f: &str) -> Result<Bound, String> {
        let v = self.take(f)?;
        let mut b = Fields::of(&v, "Bound")?;
        let out = Bound {
            set: b.boolean("set")?,
            mant: b.int("mant")?,
            scale: b.u32("scale")?,
            frac: b.span("frac")?,
        };
        b.done()?;
        Ok(out)
    }

    fn done(self) -> Result<(), String> {
        match self.map.keys().next() {
            Some(k) => Err(format!("{}: unknown field {k}", self.ty)),
            None => Ok(()),
        }
    }
}

fn int(v: &V) -> Result<i128, String> {
    match v {
        V::Int(n) => Ok(*n),
        V::Word(w) if w == "N" => Ok(i128::from(u32::MAX)),
        V::Word(w) if w == "i128::MIN" => Ok(i128::MIN),
        other => Err(format!("not an integer: {other:?}")),
    }
}

fn u32_of(v: &V) -> Result<u32, String> {
    let n = int(v)?;
    u32::try_from(n).map_err(|e| format!("{n}: {e}"))
}

fn span(v: &V) -> Result<Span, String> {
    let mut s = Fields::of(v, "Span")?;
    let out = Span {
        start: s.u32("start")?,
        len: s.u32("len")?,
    };
    s.done()?;
    Ok(out)
}

fn variant<T: Copy>(w: &str, ty: &str, all: &[(&str, T)]) -> Result<T, String> {
    let name = w
        .strip_prefix(ty)
        .and_then(|r| r.strip_prefix("::"))
        .ok_or_else(|| format!("{w}: not a {ty}"))?;
    all.iter()
        .find(|(n, _)| *n == name)
        .map(|(_, v)| *v)
        .ok_or_else(|| format!("{w}: no such variant"))
}

fn content(w: &str) -> Result<Content, String> {
    use Content::*;
    variant(
        w,
        "Content",
        &[
            ("Uncovered", Uncovered),
            ("ElementOnly", ElementOnly),
            ("Mixed", Mixed),
            ("Simple", Simple),
            ("Empty", Empty),
            ("Skip", Skip),
            ("Lax", Lax),
            ("Abstract", Abstract),
        ],
    )
}

fn check_kind(w: &str) -> Result<CheckKind, String> {
    use CheckKind::*;
    variant(
        w,
        "CheckKind",
        &[
            ("Uncovered", Uncovered),
            ("Any", Any),
            ("Value", Value),
            ("Delegate", Delegate),
            ("List", List),
            ("Union", Union),
        ],
    )
}

fn ws(w: &str) -> Result<Ws, String> {
    use Ws::*;
    variant(
        w,
        "Ws",
        &[
            ("Preserve", Preserve),
            ("Replace", Replace),
            ("Collapse", Collapse),
        ],
    )
}

fn lex(w: &str) -> Result<Lex, String> {
    use Lex::*;
    variant(
        w,
        "Lex",
        &[
            ("String", String),
            ("Name", Name),
            ("NCName", NCName),
            ("NmToken", NmToken),
            ("Language", Language),
            ("Integer", Integer),
            ("Decimal", Decimal),
            ("Boolean", Boolean),
            ("Float", Float),
            ("Double", Double),
            ("DateTime", DateTime),
            ("Date", Date),
            ("Time", Time),
            ("GYearMonth", GYearMonth),
            ("GYear", GYear),
            ("GMonthDay", GMonthDay),
            ("GDay", GDay),
            ("GMonth", GMonth),
            ("Duration", Duration),
            ("YearMonthDuration", YearMonthDuration),
            ("DayTimeDuration", DayTimeDuration),
            ("HexBinary", HexBinary),
            ("Base64Binary", Base64Binary),
            ("QName", QName),
        ],
    )
}

/// Read the tables `emit_tables` wrote.
fn read_tables(text: &str) -> Result<PlanData, String> {
    // Every `static NAME: … = value;`.
    let mut statics: BTreeMap<String, V> = BTreeMap::new();
    let text = format!("\n{text}");
    let mut rest = text.as_str();
    while let Some(at) = rest.find("\nstatic ") {
        let item = &rest[at + "\nstatic ".len()..];
        let colon = item.find(':').ok_or("no type")?;
        let name = item[..colon].trim().to_string();
        let eq = item.find(" = ").ok_or("no value")?;
        let mut p = P {
            s: &item.as_bytes()[eq + 3..],
            i: 0,
        };
        let v = p.value()?;
        p.eat(";")?;
        if statics.insert(name.clone(), v).is_some() {
            return Err(format!("static {name} twice"));
        }
        rest = &item[eq + 3 + p.i..];
    }
    let field = |name: &str| -> Result<u32, String> {
        let v = text
            .split(&format!("{name}: "))
            .nth(1)
            .and_then(|r| r.split(',').next())
            .ok_or(format!("no {name}"))?;
        if v == "N" {
            Ok(NONE)
        } else {
            v.parse().map_err(|e| format!("{name}: {e}"))
        }
    };
    let hint_check = field("hint_check")?;
    let skip_child = field("skip_child")?;
    let lax_child = field("lax_child")?;

    fn take(statics: &mut BTreeMap<String, V>, name: &str) -> Result<Vec<V>, String> {
        match statics.remove(name) {
            Some(V::Array(items)) => Ok(items),
            Some(other) => Err(format!("{name}: not an array: {other:?}")),
            None => Err(format!("no table {name}")),
        }
    }
    let statics_ref = &mut statics;
    let mut take = |name: &str| take(statics_ref, name);

    fn all<T>(items: Vec<V>, f: impl Fn(&V) -> Result<T, String>) -> Result<Vec<T>, String> {
        items.iter().map(f).collect()
    }

    let namespaces = all(take("NAMESPACES")?, span)?;
    let names = all(take("NAMES")?, |v| {
        let mut f = Fields::of(v, "NameEntry")?;
        let e = NameEntry {
            ns: f.u32("ns")?,
            start: f.u32("start")?,
            len: f.u32("len")?,
        };
        f.done()?;
        Ok(e)
    })?;
    let name_table = all(take("NAME_TABLE")?, u32_of)?;
    let root = |v: &V| {
        let mut f = Fields::of(v, "Root")?;
        let r = Root {
            name: f.u32("name")?,
            child: f.u32("child")?,
        };
        f.done()?;
        Ok(r)
    };
    let roots = all(take("ROOTS")?, root)?;
    let globals = all(take("GLOBALS")?, root)?;
    let global_attrs = all(take("GLOBAL_ATTRS")?, |v| {
        let mut f = Fields::of(v, "GlobalAttr")?;
        let a = GlobalAttr {
            name: f.u32("name")?,
            check: f.u32("check")?,
            fixed: f.u32("fixed")?,
        };
        f.done()?;
        Ok(a)
    })?;
    let types = all(take("TYPES")?, |v| {
        let mut f = Fields::of(v, "TypePlan")?;
        let t = TypePlan {
            content: content(&f.word("content")?)?,
            start: f.u32("start")?,
            check: f.u32("check")?,
            attr_start: f.u32("attr_start")?,
            attr_end: f.u32("attr_end")?,
            required: f.u64("required")?,
            awild: f.u32("awild")?,
        };
        f.done()?;
        Ok(t)
    })?;
    let children = all(take("CHILDREN")?, |v| {
        let mut f = Fields::of(v, "ChildPlan")?;
        let c = ChildPlan {
            ty: f.u32("ty")?,
            flags: f.u8("flags")?,
            value: f.u32("value")?,
            unique: f.u32("unique")?,
            xsi: f.u32("xsi")?,
        };
        f.done()?;
        Ok(c)
    })?;
    let states = all(take("STATES")?, |v| {
        let mut f = Fields::of(v, "StatePlan")?;
        let s = StatePlan {
            t_start: f.u32("t_start")?,
            t_end: f.u32("t_end")?,
            accept: f.boolean("accept")?,
        };
        f.done()?;
        Ok(s)
    })?;
    let transitions = all(take("TRANSITIONS")?, |v| {
        let mut f = Fields::of(v, "Transition")?;
        let t = Transition {
            name: f.u32("name")?,
            next: f.u32("next")?,
            child: f.u32("child")?,
        };
        f.done()?;
        Ok(t)
    })?;
    let wilds = all(take("WILDS")?, |v| {
        let mut f = Fields::of(v, "Wild")?;
        let w = Wild {
            state: f.u32("state")?,
            ns: f.u32("ns")?,
            next: f.u32("next")?,
            process: f.u8("process")?,
        };
        f.done()?;
        Ok(w)
    })?;
    let attr_wilds = all(take("ATTR_WILDS")?, |v| {
        let mut f = Fields::of(v, "AttrWild")?;
        let w = AttrWild {
            process: f.u8("process")?,
            negated: f.boolean("negated")?,
            ns_start: f.u32("ns_start")?,
            ns_end: f.u32("ns_end")?,
        };
        f.done()?;
        Ok(w)
    })?;
    let wild_ns = all(take("WILD_NS")?, u32_of)?;
    let attrs = all(take("ATTRS")?, |v| {
        let mut f = Fields::of(v, "AttrUse")?;
        let a = AttrUse {
            name: f.u32("name")?,
            check: f.u32("check")?,
            bit: f.u8("bit")?,
            fixed: f.u32("fixed")?,
        };
        f.done()?;
        Ok(a)
    })?;
    let uniques = all(take("UNIQUES")?, |v| {
        let mut f = Fields::of(v, "UniquePlan")?;
        let u = UniquePlan {
            attr: f.u32("attr")?,
        };
        f.done()?;
        Ok(u)
    })?;
    let xsi_sets = all(take("XSI_SETS")?, |v| {
        let mut f = Fields::of(v, "XsiSet")?;
        let x = XsiSet {
            start: f.u32("start")?,
            end: f.u32("end")?,
        };
        f.done()?;
        Ok(x)
    })?;
    let xsi_types = all(take("XSI_TYPES")?, |v| {
        let mut f = Fields::of(v, "XsiType")?;
        let x = XsiType {
            name: f.u32("name")?,
            ty: f.u32("ty")?,
        };
        f.done()?;
        Ok(x)
    })?;
    let checks = all(take("CHECKS")?, |v| {
        let mut f = Fields::of(v, "CheckPlan")?;
        let c = CheckPlan {
            kind: check_kind(&f.word("kind")?)?,
            lex: lex(&f.word("lex")?)?,
            ws: ws(&f.word("ws")?)?,
            flags: f.u8("flags")?,
            min_len: f.u32("min_len")?,
            max_len: f.u32("max_len")?,
            enum_start: f.u32("enum_start")?,
            enum_end: f.u32("enum_end")?,
            pat_start: f.u32("pat_start")?,
            pat_end: f.u32("pat_end")?,
            bounds: f.u32("bounds")?,
            next: f.u32("next")?,
            delegate: f.u32("delegate")?,
        };
        f.done()?;
        Ok(c)
    })?;
    let bounds = all(take("BOUNDS")?, |v| {
        let mut f = Fields::of(v, "Bounds")?;
        let b = Bounds {
            min_incl: f.bound("min_incl")?,
            min_excl: f.bound("min_excl")?,
            max_incl: f.bound("max_incl")?,
            max_excl: f.bound("max_excl")?,
            int_lo: f.int("int_lo")?,
            int_hi: f.int("int_hi")?,
            total_digits: f.u32("total_digits")?,
            fraction_digits: f.u32("fraction_digits")?,
            zoned: f.boolean("zoned")?,
        };
        f.done()?;
        Ok(b)
    })?;
    let enum_literals = all(take("ENUM_LITERALS")?, u32_of)?;
    let members = all(take("MEMBERS")?, u32_of)?;
    let literals = all(take("LITERALS")?, span)?;
    let pattern_steps = all(take("PATTERN_STEPS")?, |v| {
        let mut f = Fields::of(v, "PatternStep")?;
        let p = PatternStep {
            table: f.u32("table")?,
            alphabet: f.u32("alphabet")?,
        };
        f.done()?;
        Ok(p)
    })?;
    let patterns = all(take("PATTERNS")?, |v| {
        let mut f = Fields::of(v, "PatternTable")?;
        let p = PatternTable {
            classes: f.u32("classes")?,
            stride: f.u32("stride")?,
            trans: f.u32("trans")?,
            states: f.u32("states")?,
            start: f.u32("start")?,
            accept: f.u32("accept")?,
        };
        f.done()?;
        Ok(p)
    })?;
    let pattern_trans = all(take("PATTERN_TRANS")?, u32_of)?;
    let alphabets = all(take("ALPHABETS")?, |v| {
        let mut f = Fields::of(v, "Alphabet")?;
        let a = Alphabet {
            ascii_lo: f.u64("ascii_lo")?,
            ascii_hi: f.u64("ascii_hi")?,
            non_ascii: f.boolean("non_ascii")?,
            excl_start: f.u32("excl_start")?,
            excl_end: f.u32("excl_end")?,
        };
        f.done()?;
        Ok(a)
    })?;
    let excluded = all(take("EXCLUDED")?, |v| match v {
        V::Tuple(t) if t.len() == 2 => Ok((u32_of(&t[0])?, u32_of(&t[1])?)),
        other => Err(format!("EXCLUDED: {other:?}")),
    })?;
    drop(take);
    let bytes = match statics.remove("BYTES") {
        Some(V::Bytes(b)) => b,
        other => return Err(format!("BYTES: {other:?}")),
    };
    // PLAN refers to the tables; nothing else may be left.
    statics.remove("PLAN");
    if let Some(k) = statics.keys().next() {
        return Err(format!("unexpected static {k}"));
    }
    Ok(PlanData {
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
        delegates: Vec::new(),
    })
}
