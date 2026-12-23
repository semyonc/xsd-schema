//! A plan built in a running program (feature `plan-build`): [`Plan`], over
//! the builder and the interpreter a generated module uses.

use std::fmt;

use crate::schema::model::XsdVersion;
use crate::schema::SchemaSet;

use super::builder::{build, build_roots, missing_roots, BuildReport};
use super::interp::{check, Scratch, Verdict};
use super::model::PlanData;

/// Validation tables built in a running program from a compiled
/// [`SchemaSet`], for a program that reads its schema at start-up (feature
/// `plan-build`).
///
/// [`check`](Self::check) runs the tables over a document and nothing else,
/// as a generated module's `check` does; on [`Verdict::Unknown`] the program
/// asks the dynamic validator,
/// [`SchemaValidator`](crate::validation::SchemaValidator), over the same set.
/// The plan does not borrow the set it was built from, so nothing stops a
/// program from pairing it with another one: `Valid` holds for the set the
/// plan was built from, and only for it.
///
/// A plan is `Send` and `Sync`: build it once and share it by reference or
/// in an [`Arc`](std::sync::Arc); each thread or task keeps its own
/// [`Scratch`].
///
/// ```
/// use xsd_schema::plan::{Plan, Scratch, Verdict};
/// use xsd_schema::SchemaSetBuilder;
///
/// let set = SchemaSetBuilder::new()
///     .add_source(
///         r#"<xs:schema xmlns:xs="http://www.w3.org/2001/XMLSchema">
///              <xs:element name="qty" type="xs:positiveInteger"/>
///            </xs:schema>"#,
///         "qty.xsd",
///     )?
///     .compile()?
///     .into_schema_set();
/// let (plan, report) = Plan::build(&set)?;
/// assert!(report.uncovered().is_empty());
///
/// let mut scratch = Scratch::new();
/// assert_eq!(plan.check(b"<qty>3</qty>", &mut scratch), Verdict::Valid);
/// // Not "invalid": ask the dynamic validator.
/// assert!(matches!(plan.check(b"<qty>0</qty>", &mut scratch), Verdict::Unknown(_)));
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
pub struct Plan {
    data: PlanData,
}

// A plan is shared between threads: a change of the tables that loses `Send`
// or `Sync` fails here, not in a program's build.
const _: () = {
    const fn send_sync<T: Send + Sync>() {}
    send_sync::<Plan>();
};

impl Plan {
    /// Builds the tables of every global element declaration of `set`.
    ///
    /// `set` is a set that compiled without error
    /// ([`SchemaSetBuilder::compile`](crate::SchemaSetBuilder::compile)).
    /// The plan does not borrow it and cannot notice a change: a set changed
    /// afterwards is another set.
    ///
    /// Building costs time and memory at start-up, which each document the
    /// tables answer pays back in part (it costs `check` instead of the
    /// dynamic validator). For the three real schemas the guide *Generated
    /// Validation* measures (section "A plan built at start-up"), in a
    /// release build, it took from half the set's compile time to more than
    /// ten times it (2.7 ms for FatturaPA 1.2, 17 ms for UBL 2.1 Invoice,
    /// 166 ms for NF-e 4.00), the plan held 0.14 to 1.01 MB, and it had paid
    /// for itself after 210 to 2,613 documents the size of an invoice, or 5 to
    /// 37 large ones. [`build_for_roots`](Self::build_for_roots) of one root cost
    /// the same there.
    ///
    /// # Errors
    ///
    /// - [`PlanError::ProcessingFailed`]: the processing of `set` returned an
    ///   error (a set kept after a failed
    ///   [`load_and_process_schema`](crate::pipeline::load_and_process_schema)):
    ///   it is not a compiled set;
    /// - [`PlanError::NeedsXsd11`]: `set` is an XSD 1.1 set and this build has
    ///   no `xsd11` feature.
    pub fn build(set: &SchemaSet) -> Result<(Plan, PlanReport), PlanError> {
        supported(set)?;
        Ok(Plan::wrap(build(set)))
    }

    /// Builds the tables of the global element declarations `roots` of
    /// `set`, each given as (namespace URI, local name), `""` for no
    /// namespace. A document whose root is another element answers
    /// [`Verdict::Unknown`].
    ///
    /// `set` is as for [`build`](Self::build).
    ///
    /// # Errors
    ///
    /// - [`PlanError::NoRoots`]: `roots` is empty;
    /// - [`PlanError::ProcessingFailed`] and [`PlanError::NeedsXsd11`]: as
    ///   for [`build`](Self::build);
    /// - [`PlanError::RootNotFound`]: a root is no global element
    ///   declaration of `set`; the error names each such root.
    pub fn build_for_roots(
        set: &SchemaSet,
        roots: &[(&str, &str)],
    ) -> Result<(Plan, PlanReport), PlanError> {
        if roots.is_empty() {
            return Err(PlanError::NoRoots);
        }
        supported(set)?;
        let names = missing_roots(set, roots);
        if !names.is_empty() {
            return Err(PlanError::RootNotFound { names });
        }
        let roots: Vec<(String, String)> = roots
            .iter()
            .map(|&(uri, name)| (uri.to_string(), name.to_string()))
            .collect();
        match build_roots(set, &roots) {
            Ok(built) => Ok(Plan::wrap(built)),
            // The builder tests its roots with `missing_roots` too.
            Err(e) => {
                debug_assert!(false, "a root missing_roots let through: {e}");
                Err(PlanError::RootNotFound { names })
            }
        }
    }

    /// Runs the tables over `document`, and nothing else: no
    /// [`SchemaSet`] is touched.
    ///
    /// [`Verdict::Valid`] means what it means for a generated module's
    /// `check`, with the set this plan was built from in place of the
    /// module's schema: see [What `Valid` means](crate::plan#what-valid-means)
    /// in the module documentation, and the guide *Generated Validation*.
    /// That text names the validation flags and the parse limits (the
    /// default [`ParseLimits`](crate::xml::ParseLimits)) the verdict is for:
    /// a program that validates with other flags or other limits does not
    /// take `Valid` as its own verdict. [`Verdict::Unknown`] does not mean
    /// that the document is invalid: ask the dynamic validator.
    ///
    /// One [`Scratch`] per thread or task serves every plan and every
    /// generated module.
    pub fn check(&self, document: &[u8], scratch: &mut Scratch) -> Verdict {
        check(self.data.as_ref(), document, scratch)
    }

    fn wrap((mut data, report): (PlanData, BuildReport)) -> (Plan, PlanReport) {
        // The plan keeps what `check` reads (`PlanData::as_ref`), at its
        // length: not the harness's `delegates`, and not the spare capacity
        // of the builder's appends, which would make the plan of one root
        // hold more than the plan of every global element. The builder's
        // working tables are gone by now, so the build's peak is unchanged.
        data.delegates = Vec::new();
        data.shrink_to_fit();
        let report = PlanReport {
            uncovered: report.uncovered,
            patterns_refused: report.patterns_refused,
            patterns_built: report.patterns_built,
        };
        (Plan { data }, report)
    }
}

impl fmt::Debug for Plan {
    /// `Plan { .. }`: the tables' layout is not part of the API.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Plan").finish_non_exhaustive()
    }
}

/// A set whose processing returned an error is not walked: its types may be
/// derived from themselves. A plan for an XSD 1.1 set needs the `xsd11`
/// feature, as a generated module does: without it the dynamic validator is
/// not the XSD 1.1 one (`doc/IMPLEMENTATION_LIMITS.md`, "Without the `xsd11`
/// feature").
fn supported(set: &SchemaSet) -> Result<(), PlanError> {
    if set.processing_failed() {
        Err(PlanError::ProcessingFailed)
    } else if cfg!(feature = "xsd11") || set.xsd_version != XsdVersion::V1_1 {
        Ok(())
    } else {
        Err(PlanError::NeedsXsd11)
    }
}

/// What the builder left to the dynamic validator, as text for people: a
/// document that needs one of these answers [`Verdict::Unknown`]. The
/// wording of a line may change from one release to the next.
#[derive(Clone, Debug)]
pub struct PlanReport {
    uncovered: Vec<String>,
    patterns_refused: Vec<String>,
    patterns_built: usize,
}

impl PlanReport {
    /// One line per type, element declaration or value check the tables do
    /// not cover, with the reason.
    pub fn uncovered(&self) -> &[String] {
        &self.uncovered
    }

    /// The number of distinct pattern steps with a table: the patterns of
    /// one restriction step, taken together, are one step, counted once
    /// however many types share it.
    pub fn patterns_built(&self) -> usize {
        self.patterns_built
    }

    /// One line per distinct pattern step without a table (counted as in
    /// [`patterns_built`](Self::patterns_built)), with the reason: a value
    /// such a step checks is left to the dynamic validator.
    pub fn patterns_refused(&self) -> &[String] {
        &self.patterns_refused
    }
}

impl fmt::Display for PlanReport {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        writeln!(
            f,
            "not covered ({}): a document that needs one of these is left to the dynamic validator",
            self.uncovered.len()
        )?;
        for line in &self.uncovered {
            writeln!(f, "  {line}")?;
        }
        writeln!(
            f,
            "pattern steps: {} with a table, {} without:",
            self.patterns_built,
            self.patterns_refused.len()
        )?;
        for line in &self.patterns_refused {
            writeln!(f, "  {line}")?;
        }
        Ok(())
    }
}

/// Why a [`Plan`] could not be built.
#[derive(Clone, Debug)]
#[non_exhaustive]
pub enum PlanError {
    /// [`Plan::build_for_roots`] was given no root ([`Plan::build`] takes
    /// every global element).
    NoRoots,
    /// These roots, in the order given, are no global element declaration
    /// of the set: (namespace URI, `""` for none, local name).
    #[non_exhaustive]
    RootNotFound {
        /// The roots not found.
        names: Vec<(String, String)>,
    },
    /// The set is an XSD 1.1 set
    /// ([`SchemaSet::xsd11`](crate::SchemaSet::xsd11)), and this build has
    /// no `xsd11` feature.
    NeedsXsd11,
    /// The processing of the set returned an error
    /// ([`load_and_process_schema`](crate::pipeline::load_and_process_schema)
    /// or [`process_loaded_schemas`](crate::pipeline::process_loaded_schemas)
    /// answered `Err` for it, and the set was kept;
    /// [`SchemaSet::processing_failed`](crate::SchemaSet::processing_failed)):
    /// it is not a compiled set, and its components may be left half
    /// processed.
    ProcessingFailed,
}

impl fmt::Display for PlanError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            PlanError::NoRoots => write!(
                f,
                "no root was given (`Plan::build` takes every global element)"
            ),
            PlanError::RootNotFound { names } => {
                write!(f, "no global element declaration for ")?;
                for (i, (uri, name)) in names.iter().enumerate() {
                    if i > 0 {
                        write!(f, ", ")?;
                    }
                    write!(f, "{{{uri}}}{name}")?;
                }
                Ok(())
            }
            PlanError::NeedsXsd11 => write!(
                f,
                "the schema set is XSD 1.1, and this build of xsd-schema has no `xsd11` feature"
            ),
            PlanError::ProcessingFailed => write!(
                f,
                "the processing of the schema set returned an error: it is not a compiled set"
            ),
        }
    }
}

impl std::error::Error for PlanError {}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::plan::emit::first_difference;
    use crate::SchemaSetBuilder;

    const SCHEMA: &str = r###"<xs:schema xmlns:xs="http://www.w3.org/2001/XMLSchema"
        xmlns:t="urn:t" targetNamespace="urn:t" elementFormDefault="qualified">
      <xs:element name="a">
        <xs:complexType>
          <xs:sequence>
            <xs:element name="code" type="t:Code" maxOccurs="3"/>
            <xs:any namespace="##other" processContents="lax" minOccurs="0"/>
          </xs:sequence>
          <xs:attribute name="n" type="xs:decimal"/>
        </xs:complexType>
      </xs:element>
      <xs:element name="b" type="t:Code"/>
      <xs:simpleType name="Code">
        <xs:restriction base="xs:token">
          <xs:pattern value="[A-Z]{2}\d{3}"/>
          <xs:enumeration value="AB123"/>
          <xs:enumeration value="CD456"/>
        </xs:restriction>
      </xs:simpleType>
    </xs:schema>"###;

    fn set() -> SchemaSet {
        SchemaSetBuilder::new()
            .add_source(SCHEMA, "file:///load/t.xsd")
            .expect("document")
            .compile()
            .expect("schema")
            .into_schema_set()
    }

    /// The wrapper holds the builder's tables, every one `check` reads,
    /// whole: the wrapper changes no verdict.
    #[test]
    fn the_tables_are_the_builders() {
        let set = set();
        let (plan, report) = Plan::build(&set).expect("plan");
        let (data, hidden) = build(&set);
        assert!(
            plan.data.as_ref() == data.as_ref(),
            "{:?}",
            first_difference(&plan.data.as_ref(), &data.as_ref())
        );
        assert_eq!(report.uncovered, hidden.uncovered);
        assert_eq!(report.patterns_refused, hidden.patterns_refused);
        assert_eq!(report.patterns_built, hidden.patterns_built);

        let (plan, _) = Plan::build_for_roots(&set, &[("urn:t", "b")]).expect("plan");
        let (data, _) = build_roots(&set, &[("urn:t".to_string(), "b".to_string())]).expect("plan");
        assert!(
            plan.data.as_ref() == data.as_ref(),
            "{:?}",
            first_difference(&plan.data.as_ref(), &data.as_ref())
        );
    }

    /// The bytes of a plan's tables: (in use, allocated).
    fn table_bytes(data: &PlanData) -> (usize, usize) {
        fn add<T>(sum: &mut (usize, usize), v: &Vec<T>) {
            sum.0 += v.len() * std::mem::size_of::<T>();
            sum.1 += v.capacity() * std::mem::size_of::<T>();
        }
        let mut sum = (0, 0);
        let d = data;
        add(&mut sum, &d.namespaces);
        add(&mut sum, &d.names);
        add(&mut sum, &d.name_table);
        add(&mut sum, &d.roots);
        add(&mut sum, &d.globals);
        add(&mut sum, &d.global_attrs);
        add(&mut sum, &d.types);
        add(&mut sum, &d.children);
        add(&mut sum, &d.states);
        add(&mut sum, &d.transitions);
        add(&mut sum, &d.wilds);
        add(&mut sum, &d.attr_wilds);
        add(&mut sum, &d.wild_ns);
        add(&mut sum, &d.attrs);
        add(&mut sum, &d.uniques);
        add(&mut sum, &d.xsi_sets);
        add(&mut sum, &d.xsi_types);
        add(&mut sum, &d.checks);
        add(&mut sum, &d.bounds);
        add(&mut sum, &d.enum_literals);
        add(&mut sum, &d.members);
        add(&mut sum, &d.literals);
        add(&mut sum, &d.pattern_steps);
        add(&mut sum, &d.patterns);
        add(&mut sum, &d.pattern_trans);
        add(&mut sum, &d.alphabets);
        add(&mut sum, &d.excluded);
        add(&mut sum, &d.bytes);
        add(&mut sum, &d.delegates);
        sum
    }

    /// A plan holds its tables at their length, and nothing `check` does
    /// not read; so the plan of one root holds no more than the plan of
    /// every global element, whose tables hold the root's.
    #[test]
    fn a_plan_holds_its_tables_and_no_spare_capacity() {
        let set = set();
        let (all, _) = Plan::build(&set).expect("plan");
        let (one, _) = Plan::build_for_roots(&set, &[("urn:t", "a")]).expect("plan");
        for plan in [&all, &one] {
            let (used, allocated) = table_bytes(&plan.data);
            assert_eq!(used, allocated);
            assert!(plan.data.delegates.is_empty());
        }
        let (data, _) = build(&set);
        assert!(
            table_bytes(&data).0 < table_bytes(&data).1,
            "the builder leaves spare capacity"
        );
        assert!(table_bytes(&one.data).1 <= table_bytes(&all.data).1);
    }

    /// The hidden builder's error text is what it was before the root test
    /// was shared.
    #[test]
    fn the_hidden_builder_names_missing_roots_as_before() {
        let roots = [
            ("urn:t".to_string(), "a".to_string()),
            ("urn:t".to_string(), "code".to_string()),
            (String::new(), "b".to_string()),
        ];
        let error = build_roots(&set(), &roots).expect_err("missing roots");
        assert_eq!(error, "no global element declaration for {urn:t}code, {}b");
        assert_eq!(
            missing_roots(&set(), &[("urn:t", "a"), ("urn:t", "code"), ("", "b")]),
            vec![
                ("urn:t".to_string(), "code".to_string()),
                (String::new(), "b".to_string())
            ]
        );
    }
}
