//! A particle with minOccurs = maxOccurs = 0 is no component, in every
//! compositor, under both `SchemaSet` versions and in every build.
//!
//! XSD 1.0 §3.3.2, of a local `<element>` and of one with `ref`: "(unless
//! minOccurs=maxOccurs=0, in which case the item corresponds to no component
//! at all)"; the same words for `<group ref>` (§3.7.2), `<all>`, `<choice>`,
//! `<sequence>` (§3.8.2) and `<any>` (§3.10.2). XSD 1.1 §3.3.2: "If the
//! <element> element information item has minOccurs=maxOccurs=0, then it
//! maps to no component at all." Unique Particle Attribution and Element
//! Declarations Consistent are constraints on the particles and declarations
//! of a content model, so such an item breaks neither: a zero-occurrence `e1`
//! beside a live one, of the same type, of another type or a member of its
//! substitution group, is a valid schema, and the live declaration alone
//! types the instance. A particle with `maxOccurs="0"` and the default
//! minimum is still an error (p-props-correct), and two live particles still
//! conflict.

use xsd_schema::validation::{
    drive_navigator, drive_quick_xml, CollectingValidationSink, SchemaValidator, SchemaValidity,
    ValidationFlags,
};
use xsd_schema::{RoXmlNavigator, SchemaSet, SchemaSetBuilder, XsdVersion};

const XS: &str = r#"xmlns:xs="http://www.w3.org/2001/XMLSchema""#;
const Z: &str = r#"minOccurs="0" maxOccurs="0""#;

/// Global declarations every schema carries: `h` and `m`, a member of `h`'s
/// substitution group, and the group `gi` a reference can name.
const GLOBALS: &str = r#"<xs:element name="h"/><xs:element name="m" substitutionGroup="h"/>
  <xs:group name="gi"><xs:sequence><xs:element name="e1" type="xs:int"/></xs:sequence></xs:group>"#;

/// Where the particles of a case are placed; `doc` has type `T`.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Placement {
    /// `T`'s content is an inline `xs:all`.
    AllInline,
    /// `T`'s content is a reference to the named all group `g`.
    AllGroup,
    /// `T` extends a type whose content is `<xs:all/>` by a reference to `g`.
    AllOverEmptyAll,
    /// `T` extends a type with no content by a reference to `g`.
    AllOverEmptyType,
    Sequence,
    Choice,
}

const ALL_PLACEMENTS: [Placement; 6] = [
    Placement::AllInline,
    Placement::AllGroup,
    Placement::AllOverEmptyAll,
    Placement::AllOverEmptyType,
    Placement::Sequence,
    Placement::Choice,
];

fn schema(placement: Placement, inner: &str, extra: &str) -> String {
    let body = match placement {
        Placement::AllInline => {
            format!(r#"<xs:complexType name="T"><xs:all>{inner}</xs:all></xs:complexType>"#)
        }
        Placement::AllGroup => format!(
            r#"<xs:group name="g"><xs:all>{inner}</xs:all></xs:group>
  <xs:complexType name="T"><xs:group ref="g"/></xs:complexType>"#
        ),
        Placement::AllOverEmptyAll | Placement::AllOverEmptyType => {
            let base = if placement == Placement::AllOverEmptyAll {
                "<xs:all/>"
            } else {
                ""
            };
            format!(
                r#"<xs:group name="g"><xs:all>{inner}</xs:all></xs:group>
  <xs:complexType name="B">{base}</xs:complexType>
  <xs:complexType name="T"><xs:complexContent><xs:extension base="B"><xs:group ref="g"/></xs:extension></xs:complexContent></xs:complexType>"#
            )
        }
        Placement::Sequence => format!(
            r#"<xs:complexType name="T"><xs:sequence>{inner}</xs:sequence></xs:complexType>"#
        ),
        Placement::Choice => {
            format!(r#"<xs:complexType name="T"><xs:choice>{inner}</xs:choice></xs:complexType>"#)
        }
    };
    format!(
        "<xs:schema {XS}>\n  {body}\n  <xs:element name=\"doc\" type=\"T\"/>\n  {GLOBALS}\n  {extra}\n</xs:schema>"
    )
}

struct Case {
    label: String,
    /// One schema document, or schema documents written to a directory (the
    /// first is loaded).
    text: String,
    /// The schema is valid under XSD 1.0 and under XSD 1.1.
    valid: (bool, bool),
    /// Documents and whether each is valid (under every version that accepts
    /// the schema).
    instances: Vec<(&'static str, bool)>,
    /// For a schema that must be refused: the constraint the error names,
    /// under XSD 1.0 and under XSD 1.1.
    refusal: (Option<&'static str>, Option<&'static str>),
}

fn case(
    label: String,
    text: String,
    valid: (bool, bool),
    instances: &[(&'static str, bool)],
) -> Case {
    Case {
        label,
        text,
        valid,
        instances: instances.to_vec(),
        refusal: (None, None),
    }
}

/// A schema refused under both versions, by `constraint`.
fn refused(label: String, text: String, constraint: &'static str) -> Case {
    Case {
        refusal: (Some(constraint), Some(constraint)),
        ..case(label, text, (false, false), &[])
    }
}

/// `e1` required, once.
const E1_ONCE: &[(&str, bool)] = &[
    ("<doc/>", false),
    ("<doc><e1/></doc>", true),
    ("<doc><e1/><e1/></doc>", false),
];

fn cases() -> Vec<Case> {
    let mut out = Vec::new();
    let both = |a: &str, b: &str| {
        [
            (format!("{a}{b}"), "live first"),
            (format!("{b}{a}"), "zero first"),
        ]
    };

    // The table: a zero-occurrence e1 beside a live one, of the same type, a
    // member of its substitution group, or another type, in every placement
    // and both orders.
    for placement in ALL_PLACEMENTS {
        for (inner, order) in both(
            r#"<xs:element name="e1"/>"#,
            &format!(r#"<xs:element name="e1" {Z}/>"#),
        ) {
            out.push(case(
                format!("{placement:?}: a zero-occurrence e1 beside a live one, {order}"),
                schema(placement, &inner, ""),
                (true, true),
                E1_ONCE,
            ));
        }
        for (inner, order) in both(
            r#"<xs:element ref="h"/>"#,
            &format!(r#"<xs:element ref="m" {Z}/>"#),
        ) {
            out.push(case(
                format!("{placement:?}: a zero-occurrence member of the live head's substitution group, {order}"),
                schema(placement, &inner, ""),
                (true, true),
                &[
                    ("<doc><h/></doc>", true),
                    ("<doc><m/></doc>", true),
                    ("<doc/>", false),
                    ("<doc><h/><m/></doc>", false),
                ],
            ));
        }
        for (inner, order) in both(
            r#"<xs:element name="e1" type="xs:string"/>"#,
            &format!(r#"<xs:element name="e1" type="xs:int" {Z}/>"#),
        ) {
            out.push(case(
                format!("{placement:?}: a zero-occurrence e1 of another type, {order}"),
                schema(placement, &inner, ""),
                (true, true),
                &[
                    ("<doc><e1>x</e1></doc>", true),
                    ("<doc/>", false),
                    ("<doc><e1>x</e1><e1>x</e1></doc>", false),
                ],
            ));
        }
        // The live e1 and a following e2 keep their own types (the declarations
        // are found by their positions among the particles).
        for (inner, order) in [
            (
                format!(
                    r#"<xs:element name="e1" type="xs:int" {Z}/><xs:element name="e1" type="xs:string"/><xs:element name="e2" type="xs:int"/>"#
                ),
                "zero first",
            ),
            (
                format!(
                    r#"<xs:element name="e1" type="xs:string"/><xs:element name="e2" type="xs:int"/><xs:element name="e1" type="xs:int" {Z}/>"#
                ),
                "zero last",
            ),
        ] {
            let instances: &[(&str, bool)] = match placement {
                Placement::Choice => &[
                    ("<doc><e1>x</e1></doc>", true),
                    ("<doc><e2>1</e2></doc>", true),
                    ("<doc><e2>x</e2></doc>", false),
                    ("<doc><e1>x</e1><e2>1</e2></doc>", false),
                ],
                Placement::Sequence => &[
                    ("<doc><e1>x</e1><e2>1</e2></doc>", true),
                    ("<doc><e1>x</e1><e2>x</e2></doc>", false),
                    ("<doc><e2>1</e2><e1>x</e1></doc>", false),
                ],
                _ => &[
                    ("<doc><e1>x</e1><e2>1</e2></doc>", true),
                    ("<doc><e2>1</e2><e1>x</e1></doc>", true),
                    ("<doc><e1>x</e1><e2>x</e2></doc>", false),
                    ("<doc><e1>x</e1></doc>", false),
                ],
            };
            out.push(case(
                format!("{placement:?}: a zero-occurrence e1 of another type and an e2, {order}"),
                schema(placement, &inner, ""),
                (true, true),
                instances,
            ));
        }
        // Controls: two live particles of the same name conflict in an all
        // group and a choice, two live declarations of different types are
        // inconsistent everywhere, and maxOccurs="0" with the default minimum
        // is an error.
        let same_name_ok = placement == Placement::Sequence;
        let code = (!same_name_ok).then_some("cos-nonambig");
        out.push(Case {
            refusal: (code, code),
            ..case(
                format!("{placement:?}: control, two live e1"),
                schema(
                    placement,
                    r#"<xs:element name="e1"/><xs:element name="e1" minOccurs="0"/>"#,
                    "",
                ),
                (same_name_ok, same_name_ok),
                &[
                    ("<doc><e1/></doc>", true),
                    ("<doc><e1/><e1/></doc>", true),
                    ("<doc/>", false),
                ],
            )
        });
        out.push(refused(
            format!("{placement:?}: control, two live e1 of different types"),
            schema(
                placement,
                r#"<xs:element name="e1" type="xs:string"/><xs:element name="e1" type="xs:int" minOccurs="0"/>"#,
                "",
            ),
            "cos-element-consistent",
        ));
        out.push(refused(
            format!("{placement:?}: control, maxOccurs=\"0\" with the default minOccurs"),
            schema(
                placement,
                r#"<xs:element name="e1"/><xs:element name="e1" maxOccurs="0"/>"#,
                "",
            ),
            "p-props-correct",
        ));
    }

    // Zero-occurrence groups and group references holding a clashing
    // declaration, before or after the live one, with an e2 after them.
    let e1s = r#"<xs:element name="e1" type="xs:string"/>"#;
    let e2 = r#"<xs:element name="e2" type="xs:int"/>"#;
    let held = [
        (
            format!(
                r#"<xs:sequence {Z}><xs:element name="e1" type="xs:int"/><xs:element name="e3"/></xs:sequence>"#
            ),
            "a zero-occurrence sequence",
        ),
        (
            format!(
                r#"<xs:choice {Z}><xs:element name="e1" type="xs:int"/><xs:element name="e3"/></xs:choice>"#
            ),
            "a zero-occurrence choice",
        ),
        (
            format!(r#"<xs:group ref="gi" {Z}/>"#),
            "a zero-occurrence group reference",
        ),
        (
            format!(r#"<xs:sequence><xs:element name="e1" type="xs:int" {Z}/></xs:sequence>"#),
            "a sequence holding a zero-occurrence e1",
        ),
    ];
    let seq_instances: &[(&str, bool)] = &[
        ("<doc><e1>x</e1><e2>1</e2></doc>", true),
        ("<doc><e1>x</e1><e2>x</e2></doc>", false),
        ("<doc><e1>x</e1><e3/><e2>1</e2></doc>", false),
        ("<doc><e1>x</e1></doc>", false),
    ];
    for (group, what) in &held {
        out.push(case(
            format!("sequence: {what} after the live e1"),
            schema(Placement::Sequence, &format!("{e1s}{group}{e2}"), ""),
            (true, true),
            seq_instances,
        ));
        out.push(case(
            format!("sequence: {what} before the live e1"),
            schema(Placement::Sequence, &format!("{group}{e1s}{e2}"), ""),
            (true, true),
            seq_instances,
        ));
        // A live sequence that holds only a zero-occurrence element is an
        // empty sequence: as a branch of the choice it admits no children.
        let empty_branch = what.starts_with("a sequence holding");
        out.push(case(
            format!("choice: {what} beside the live e1"),
            schema(Placement::Choice, &format!("{group}{e1s}"), ""),
            (true, true),
            if empty_branch {
                &[
                    ("<doc><e1>x</e1></doc>", true),
                    ("<doc/>", true),
                    ("<doc><e3/></doc>", false),
                ]
            } else {
                &[
                    ("<doc><e1>x</e1></doc>", true),
                    ("<doc/>", false),
                    ("<doc><e3/></doc>", false),
                ]
            },
        ));
    }
    // A model group definition reached only through zero-occurrence
    // references is still a model group of the schema, and Element
    // Declarations Consistent holds for it (XSD 1.0 §3.8.6, 1.1 §3.8.6.3).
    for (compositor, what) in [("sequence", "a sequence"), ("all", "an all group")] {
        out.push(refused(
            format!("control: {what} with two declarations of e1 of different types, referenced only with minOccurs = maxOccurs = 0"),
            format!(
                r#"<xs:schema {XS}>
  <xs:group name="gx"><xs:{compositor}><xs:element name="e1" type="xs:int"/><xs:element name="e1" type="xs:string"/></xs:{compositor}></xs:group>
  <xs:complexType name="T"><xs:sequence><xs:group ref="gx" {Z}/><xs:element name="e2"/></xs:sequence></xs:complexType>
  <xs:element name="doc" type="T"/>
</xs:schema>"#
            ),
            "cos-element-consistent",
        ));
    }
    // An extension that adds a zero-occurrence declaration of another type to
    // its base's (Element Declarations Consistent spans the extension).
    out.push(case(
        "an extension adding a zero-occurrence e1 of another type".into(),
        format!(
            r#"<xs:schema {XS}>
  <xs:complexType name="B"><xs:sequence>{e1s}</xs:sequence></xs:complexType>
  <xs:complexType name="T"><xs:complexContent><xs:extension base="B"><xs:sequence><xs:element name="e1" type="xs:int" {Z}/>{e2}</xs:sequence></xs:extension></xs:complexContent></xs:complexType>
  <xs:element name="doc" type="T"/>
</xs:schema>"#
        ),
        (true, true),
        &[
            ("<doc><e1>x</e1><e2>1</e2></doc>", true),
            ("<doc><e1>x</e1><e2>x</e2></doc>", false),
        ],
    ));

    // A zero-occurrence wildcard beside an element or a wildcard it would
    // overlap: sequence and choice (both versions), an all group (XSD 1.1
    // only: XSD 1.0 allows no wildcard in xs:all).
    let any0 = format!(r#"<xs:any {Z}/>"#);
    for (inner, order) in both(r#"<xs:element name="e1"/>"#, &any0) {
        out.push(case(
            format!("Sequence: a zero-occurrence wildcard beside e1, {order}"),
            schema(Placement::Sequence, &inner, ""),
            (true, true),
            &[
                ("<doc><e1/></doc>", true),
                ("<doc/>", false),
                ("<doc><x/></doc>", false),
                ("<doc><e1/><x/></doc>", false),
            ],
        ));
        out.push(case(
            format!("Choice: a zero-occurrence wildcard beside e1, {order}"),
            schema(Placement::Choice, &inner, ""),
            (true, true),
            &[
                ("<doc><e1/></doc>", true),
                ("<doc/>", false),
                ("<doc><x/></doc>", false),
            ],
        ));
    }
    let other = r###"<xs:any namespace="##other" processContents="skip"/>"###;
    let any0_skip = format!(r#"<xs:any processContents="skip" {Z}/>"#);
    for placement in [Placement::AllInline, Placement::AllGroup] {
        for (inner, order) in both(other, &any0_skip) {
            out.push(case(
                format!("{placement:?}: a zero-occurrence wildcard beside a wildcard it overlaps, {order}"),
                schema(placement, &inner, ""),
                (false, true),
                &[
                    (r#"<doc><o:x xmlns:o="urn:o"/></doc>"#, true),
                    ("<doc/>", false),
                    ("<doc><x/></doc>", false),
                ],
            ));
        }
        // XSD 1.0 allows no wildcard in xs:all at all.
        out.push(Case {
            refusal: (Some("cos-all-limited"), Some("cos-nonambig")),
            ..case(
                format!("{placement:?}: control, two live wildcards that overlap"),
                schema(
                    placement,
                    &format!(r#"{other}<xs:any processContents="skip" minOccurs="0"/>"#),
                    "",
                ),
                (false, false),
                &[],
            )
        });
    }

    // XSD 1.1 type tables (Element Declarations Consistent, §3.8.6.3, with
    // `xs:alternative`), a construct of the `xsd11` feature.
    if cfg!(feature = "xsd11") {
        let alt = r#"<xs:alternative test="@a" type="xs:token"/>"#;
        out.push(case(
            "1.1: a zero-occurrence e1 with a type table beside a lax wildcard".into(),
            format!(
                r#"<xs:schema {XS}>
  <xs:element name="e1" type="xs:string"/>
  <xs:complexType name="T"><xs:sequence><xs:element name="e1" type="xs:string" {Z}>{alt}</xs:element><xs:any processContents="lax"/></xs:sequence></xs:complexType>
  <xs:element name="doc" type="T"/>
</xs:schema>"#
            ),
            (false, true),
            &[("<doc><e1>x</e1></doc>", true), ("<doc/>", false)],
        ));
        for (any, valid) in [
            (format!(r#"<xs:any processContents="lax" {Z}/>"#), true),
            (
                r#"<xs:any processContents="lax" minOccurs="0"/>"#.to_string(),
                false,
            ),
        ] {
            out.push(case(
                format!("1.1: a live e1 beside a lax wildcard ({}) matching a global e1 with a type table", if valid { "zero-occurrence" } else { "control, live" }),
                format!(
                    r#"<xs:schema {XS}>
  <xs:element name="e1" type="xs:string">{alt}</xs:element>
  <xs:complexType name="T"><xs:sequence><xs:element name="e1" type="xs:string"/>{any}</xs:sequence></xs:complexType>
  <xs:element name="doc" type="T"/>
</xs:schema>"#
                ),
                (false, valid),
                &[("<doc><e1>x</e1></doc>", true), ("<doc/>", false)],
            ));
        }
        for (second, valid) in [
            (
                format!(r#"<xs:element name="e1" type="xs:string" {Z}>{alt}</xs:element>"#),
                true,
            ),
            (
                format!(
                    r#"<xs:element name="e1" type="xs:string" minOccurs="0">{alt}</xs:element>"#
                ),
                false,
            ),
        ] {
            out.push(case(
                format!("1.1: a live e1 beside {} e1 with a type table", if valid { "a zero-occurrence" } else { "a live (control)" }),
                format!(
                    r#"<xs:schema {XS}>
  <xs:complexType name="T"><xs:sequence><xs:element name="e1" type="xs:string"/>{second}</xs:sequence></xs:complexType>
  <xs:element name="doc" type="T"/>
</xs:schema>"#
                ),
                (false, valid),
                &[("<doc><e1>x</e1></doc>", true), ("<doc/>", false)],
            ));
        }
        out.push(Case {
            refusal: (Some("Feature not supported"), Some("cos-element-consistent")),
            ..case(
                "1.1: control, a group of an e1 with a type table and a lax wildcard, referenced only with minOccurs = maxOccurs = 0".into(),
                format!(
                    r#"<xs:schema {XS}>
  <xs:element name="e1" type="xs:string"/>
  <xs:group name="gw"><xs:sequence><xs:element name="e1" type="xs:string">{alt}</xs:element><xs:any processContents="lax"/></xs:sequence></xs:group>
  <xs:complexType name="T"><xs:sequence><xs:group ref="gw" {Z}/><xs:element name="e2"/></xs:sequence></xs:complexType>
  <xs:element name="doc" type="T"/>
</xs:schema>"#
                ),
                (false, false),
                &[],
            )
        });
        for compositor in ["sequence", "all"] {
            out.push(case(
                format!("1.1: a restriction ({compositor}) that forbids an e1 with a type table by maxOccurs=\"0\""),
                format!(
                    r#"<xs:schema {XS}>
  <xs:complexType name="B"><xs:{compositor}><xs:element name="e1" type="xs:string" minOccurs="0">{alt}</xs:element><xs:element name="e2"/></xs:{compositor}></xs:complexType>
  <xs:complexType name="T"><xs:complexContent><xs:restriction base="B"><xs:{compositor}><xs:element name="e1" type="xs:string" {Z}/><xs:element name="e2"/></xs:{compositor}></xs:restriction></xs:complexContent></xs:complexType>
  <xs:element name="doc" type="T"/>
</xs:schema>"#
                ),
                (false, true),
                &[("<doc><e2/></doc>", true), ("<doc><e1/><e2/></doc>", false)],
            ));
        }
    }

    // The restriction idiom: an element of the base forbidden by
    // maxOccurs="0" in a restriction (W3C mgA015 restricts xs:anyType so).
    for (compositor, base) in [
        (
            "sequence",
            r#"<xs:sequence><xs:element name="e1"/><xs:element name="e2" minOccurs="0"/></xs:sequence>"#,
        ),
        (
            "all",
            r#"<xs:all><xs:element name="e1"/><xs:element name="e2" minOccurs="0"/></xs:all>"#,
        ),
    ] {
        out.push(case(
            format!("control: a restriction ({compositor}) that forbids e2 by maxOccurs=\"0\""),
            format!(
                r#"<xs:schema {XS}>
  <xs:complexType name="B">{base}</xs:complexType>
  <xs:complexType name="T"><xs:complexContent><xs:restriction base="B"><xs:{compositor}><xs:element name="e1"/><xs:element name="e2" {Z}/></xs:{compositor}></xs:restriction></xs:complexContent></xs:complexType>
  <xs:element name="doc" type="T"/>
</xs:schema>"#
            ),
            (true, true),
            &[
                ("<doc><e1/></doc>", true),
                ("<doc><e1/><e2/></doc>", false),
                ("<doc/>", false),
            ],
        ));
    }
    out.push(case(
        "control: W3C mgA015, an all group of one zero-occurrence element".into(),
        format!(
            r#"<xs:schema {XS}><xs:element name="doc" type="foo"/><xs:complexType name="foo"><xs:complexContent><xs:restriction base="xs:anyType"><xs:all><xs:element name="e1" {Z}/></xs:all></xs:restriction></xs:complexContent></xs:complexType></xs:schema>"#
        ),
        (true, true),
        &[("<doc/>", true), ("<doc><e1/></doc>", false)],
    ));
    out
}

fn compile(version: XsdVersion, text: &str) -> Result<SchemaSet, String> {
    SchemaSetBuilder::with_version(version)
        .add_source(text, "file:///zero_occurrence_particles.xsd")
        .map_err(|e| e.to_string())?
        .compile()
        .map(|c| c.into_schema_set())
        .map_err(|e| e.to_string())
}

/// The root validity and the number of errors, on the streaming driver
/// (with and without PSVI typed values) and the navigator driver.
fn verdicts(ss: &SchemaSet, xml: &str) -> Vec<(&'static str, Option<SchemaValidity>, usize)> {
    let mut out = Vec::new();
    for psvi in [true, false] {
        let mut flags = ValidationFlags::default();
        if !psvi {
            flags &= !ValidationFlags::BUILD_PSVI_TYPED_VALUES;
        }
        let v = SchemaValidator::new(ss, flags);
        let (mut errors, mut warnings) = (Vec::new(), Vec::new());
        let mut rt = v.start_run(CollectingValidationSink {
            errors: &mut errors,
            warnings: &mut warnings,
        });
        let root = drive_quick_xml(xml.as_bytes(), &mut rt, ss)
            .expect("drive")
            .root_validity;
        drop(rt);
        out.push((
            if psvi { "stream" } else { "stream/no-psvi" },
            root,
            errors.len(),
        ));
    }
    let v = SchemaValidator::new(ss, ValidationFlags::default());
    let doc = roxmltree::Document::parse(xml).expect("well-formed");
    let nav = RoXmlNavigator::new(&doc);
    let (mut errors, mut warnings) = (Vec::new(), Vec::new());
    let mut rt = v.start_run(CollectingValidationSink {
        errors: &mut errors,
        warnings: &mut warnings,
    });
    let root = drive_navigator(&nav, &mut rt, ss)
        .expect("drive")
        .root_validity;
    drop(rt);
    out.push(("navigator", root, errors.len()));
    out
}

/// A plan built from the schema set answers `Valid` only for a document the
/// dynamic validator accepts.
#[cfg(feature = "plan-build")]
fn plan_check(ss: &SchemaSet, case: &Case, version: XsdVersion, wrong: &mut Vec<String>) {
    use xsd_schema::plan;
    let (data, _) = plan::build(ss);
    let mut scratch = plan::Scratch::new();
    for &(xml, valid) in &case.instances {
        let verdict = plan::check(data.as_ref(), xml.as_bytes(), &mut scratch);
        if verdict == plan::Verdict::Valid && !valid {
            wrong.push(format!("{version:?} {} {xml} (plan): Valid", case.label));
        }
    }
}

#[test]
fn a_zero_occurrence_particle_is_no_component() {
    let cases = cases();
    let mut labels: Vec<&str> = cases.iter().map(|c| c.label.as_str()).collect();
    labels.sort_unstable();
    labels.dedup();
    assert_eq!(labels.len(), cases.len(), "case labels repeat");
    let mut wrong = Vec::new();
    for version in [XsdVersion::V1_0, XsdVersion::V1_1] {
        for case in &cases {
            let want_valid = if version == XsdVersion::V1_0 {
                case.valid.0
            } else {
                case.valid.1
            };
            let ss = match (compile(version, &case.text), want_valid) {
                (Ok(ss), true) => ss,
                (Err(e), false) => {
                    let code = if version == XsdVersion::V1_0 {
                        case.refusal.0
                    } else {
                        case.refusal.1
                    };
                    if let Some(code) = code {
                        if !e.contains(code) {
                            wrong.push(format!(
                                "{version:?} {}: refused, but not by {code}: {e}",
                                case.label
                            ));
                        }
                    }
                    continue;
                }
                (Ok(_), false) => {
                    wrong.push(format!("{version:?} {}: compiles", case.label));
                    continue;
                }
                (Err(e), true) => {
                    wrong.push(format!("{version:?} {}: refused: {e}", case.label));
                    continue;
                }
            };
            for &(xml, valid) in &case.instances {
                let want = if valid {
                    SchemaValidity::Valid
                } else {
                    SchemaValidity::Invalid
                };
                for (driver, root, errors) in verdicts(&ss, xml) {
                    if root != Some(want) || (errors == 0) != valid {
                        wrong.push(format!(
                            "{version:?} {} {xml} ({driver}): {root:?}, {errors} errors",
                            case.label
                        ));
                    }
                }
            }
            #[cfg(feature = "plan-build")]
            plan_check(&ss, case, version, &mut wrong);
        }
    }
    assert!(
        wrong.is_empty(),
        "{} wrong:\n{}",
        wrong.len(),
        wrong.join("\n")
    );
}
