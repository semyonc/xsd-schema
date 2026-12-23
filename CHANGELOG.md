# Changelog

All notable changes to this project are documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

## [0.4.1] - 2026-12-23

This release fixes the validator where 0.4.0 refused what the specifications
allow or accepted what they refuse (*Fixed*), makes validation and XPath
operations faster without changing any result (*Performance*; the one
exception, for a host's function evaluator, is under *Changed*), makes the
validation tables of a generated module available to a program that reads its
schema when it starts, and adds a session that keeps the storage of an XPath
dynamic context from one evaluation to the next (*Added*). It removes no public
item and changes no signature. Code needs no change unless it adds an attribute
through `BufferDocumentBuilder::attribute` after the element's content, which is
now refused (*Fixed*). A schema needs one if it puts an
`xs:enumeration` on a boolean type, uses one global attribute declaration
twice in one complex type or attribute group, or declares in an extension an
attribute that its base inherited through a restriction: such a schema no
longer compiles
([Upgrading to 0.4](doc/UPGRADING_0_4.md#4-verdict-changes) shows the smallest
one of each and what to change). Two narrower cases are refused too (*Fixed*:
an `xs:redefine` that writes a QName `fixed` value with the same text under a
prefix bound to another namespace, and under XSD 1.0 a simple content value
equal to an exclusive date bound). The W3C XSD 1.0 suite passes 39,461 of
39,510 tests and the XSD 1.1 suite 2,314 of 2,319, with the same failures by
name as 0.4.0, and the XPath 2.0 tests of XQTS 8,047 of 8,047; the GAEB DA XML
3.3 and WSDL corpora give the same results.

### Added

- `plan::Plan` (feature `plan-build`): the validation tables of a generated
  module, built while a program runs, from a compiled `SchemaSet`, for a
  program that reads its schema at start-up rather than when it is built.
  `Plan::build(&set)` takes every global element declaration as a root,
  `Plan::build_for_roots(&set, &[(namespace, local)])` the ones given (`""`
  for no namespace); both return the plan and a `PlanReport`, which says what
  the tables leave to the dynamic validator (`uncovered`, `patterns_built`,
  `patterns_refused`). `plan.check(bytes, &mut scratch)` answers a `Verdict`
  as a generated module's `check` does: `Valid` only for a document the
  dynamic validator accepts over the set the plan was built from, with the
  default flags and parse limits, `Unknown` for every other, which means "ask
  the dynamic validator". `PlanError` says why no plan was built: no root
  given (`NoRoots`), roots that are no global element declaration, named in
  the order given (`RootNotFound`), an XSD 1.1 set in a build without
  `xsd11` (`NeedsXsd11`), or a set whose processing returned an error
  (`ProcessingFailed`, see *Fixed*). A plan holds the tables the generator
  builds for the same set, so it changes no verdict, at their length: 0.14 MB
  for FatturaPA 1.2, 0.73 MB for UBL 2.1 Invoice, 1.01 MB for NF-e 4.00. It
  is `Send` and `Sync`, and its `Debug` shows no tables. In 0.4.0
  `plan-build` was the generator's plan builder for this crate's tests and
  not a public API; it still brings the dependency `regex-automata`, and a
  small program built with it is about 10 % larger than the same program
  with a generated module (0.44 MB, stripped). In a release build without
  `xsd11`, building the plan took 2.7 ms for FatturaPA 1.2, 17 ms for
  UBL 2.1 Invoice and 166 ms for NF-e 4.00, and the plan had paid for
  itself after 210 to 2,613 documents the size of an invoice, or 5 to 37 large
  ones ([Generated
  Validation](doc/GENERATED_VALIDATION.md#a-plan-built-at-start-up), "What a
  plan costs", has the figures and how they were taken).
- `DomNavigator::is_nilled`, a provided method: the XDM nilled property of the
  current node alone (XDM 1.0 §5.8, `dm:nilled`). Its default is
  `matches!(self.typed_value(), TypedValue::Nilled)`, the read the XPath
  engine made before, so a navigator outside this crate answers as before and
  needs no change. `BufferDocNavigator` answers it from the node's nil flag
  (see *Performance*); `RoXmlNavigator` keeps the default.
- XPath (`xsd11`): `XPathSession`, the storage of a dynamic context kept from
  one evaluation to the next. `XPathEvaluator::run_in_session` and
  `run_in_session_with` evaluate a compiled expression in a session and give
  the result of `run_with_node` (or `run`) and of `run_with_node_and_setup`. A
  session keeps the memory of the variable store, the compiled regular
  expressions of `fn:matches`, `fn:replace` and `fn:tokenize`, and the current
  dateTime, read from the system clock when its first evaluation starts or set
  with `XPathSession::set_current_time`; `set_implicit_timezone` gives its
  evaluations their implicit timezone. Variable values, warnings and the
  caches that depend on the static context, the implicit timezone or the
  variables are cleared after each evaluation, whether it succeeds or fails. A
  session has no lifetime parameter and serves one evaluation at a time: it is
  borrowed mutably, and a host function that evaluates another expression uses
  a second session. It is `Send` and `Sync` when its navigator is. Its `Debug`
  shows what it keeps without the values: how many variable slots and
  compiled regular expressions, the current dateTime and the implicit
  timezone. What a session saves is what a context of its own builds again in
  every evaluation.
  Instructions per evaluation in a release build, through one session against
  a context of its own, for small expressions evaluated once per element of a
  document of 10,000 elements: with 200 declared variables of which two are
  bound, 10,995 instead of 13,785; with a regular expression and no declared
  variable, 15,745 instead of 59,020 (a `RegexCache` lent with
  `with_regex_cache` also compiles each pattern once, without a session); with
  no declared variable and no regular expression, 9,685 instead of 9,700, in
  5.7 % more time: such an expression gains nothing from a session. The XPath
  2.0 tests of XQTS give the same results, compared serialized (an error by
  its code), when every expression is also evaluated twice through a session
  at the same instant: 7,955 tests in 23 sessions, 7,368 values and 587
  errors.
- `DomNavigator::name_ids(&self, names: &NameTable)`, a provided method that
  gives the current node's name as ids of `names` (`namespace::QNameIds`: the
  table, the local name, the namespace URI and the prefix;
  `QNameIds::intern` makes one from strings) when the navigator keeps its
  names as ids of that very table, compared by address, and `None` otherwise,
  which means only: read the strings. The default answers `None`, which
  leaves a navigator as it was. `BufferDocNavigator` answers for elements,
  attributes and namespace nodes when it is asked with the table its document
  was built over; asked with another table it answers `None` before it reads
  anything of the node. The name test of a path step asks for the ids of each
  element, attribute or namespace node it tests, with the table of the
  expression's static context, and compares the ids it gets instead of the
  strings, with the same result; with no ids it compares the strings. In a
  release build with `xsd11`, per evaluation from the `orders` element of a
  document whose 2,000 `order` children have three `item` elements each,
  against the code before the name ids and before the steps' changes under
  *Performance* (medians of five runs), a host that keeps one name table for
  its documents and its expressions gains, `count(order/item)` executing 3.10
  million instructions instead of 3.86 million, `count(order/item/@sku)` 8.85
  million instead of 10.61 million and `count(descendant::item)` 6.48 million
  instead of 7.33 million; a navigator that gives no ids, such as
  `RoXmlNavigator`, and any `*` step run the comparison they ran before; and a
  buffer document over another table than its expressions pays the comparison
  of the tables for each named node tested: `count(order)`
  910,926 instead of 888,616 (+2.5 %), `count(order/item)` 3.95 million
  instead of 3.90 million (+1.5 %) and `count(descendant::name)` 7.45 million
  instead of 7.31 million (+1.9 %).
- `BufferDocumentBuilder::start_element_interned` and `attribute_interned`,
  which open an element and add an attribute whose name is given as ids of
  the builder's name table (a `namespace::QNameIds`, and the declarations as
  pairs of ids) instead of strings, and `BufferDocumentBuilder::names`, that
  table: the schema set's when the builder was given one, the `names` it was
  given otherwise. The document is the one `start_element` and `attribute`
  build from the ids' strings, with the same checks; ids of another table, or
  ids the table does not hold, are refused with the new
  `BufferDocumentError::ForeignNameIds`, the builder left as it was. For a
  host that keeps that table for its own names, for instance copying from a
  navigator over a document of the same table (`DomNavigator::name_ids`,
  asked with that table):
  in a release build with `xsd11`, replaying the 50,977 elements and 132,925
  attributes of a document into a builder executes 2,233 instructions per
  element through the id entries and 3,823 through the text entries (medians
  of five runs).
- XPath (`xsd11`): `XPathContext::with_early_exit(self, on: bool) -> Self` and
  `XPathContext::early_exit(&self) -> bool`, a switch of the static context,
  off by default, that lets an evaluation stop reading the nodes of a path
  once its result is decided, though a node it did not read could have raised
  an error. With it on, `fn:exists`, `fn:empty`, `fn:boolean` and `fn:not` of
  a path whose last step has a predicate may stop at the first node that
  passes it, and a step `[p][n]` may stop at the `n`th node of its run that
  passes `p` (XPath 2.0 §2.3.4). Only errors are skipped: an evaluation that
  raises no error with the switch off gives the same value, warnings and calls
  of a host's functions and collations with it on. One that raises an error
  with the switch off does one of three things with it on: it raises the same
  error; it returns the value it gives when the nodes it did not read raise
  none; or it raises another error, one that a later part of the expression
  raises (XPath 2.0 §2.3.1 leaves open which error is reported). The
  evaluation stops only at a predicate that holds no arithmetic and calls no
  function but a few built-ins that neither warn nor call a host; the stop
  needs the built-in function evaluator, the codepoint collation as the
  default collation and plain XPath 2.0 (not XPath 1.0 compatibility mode),
  and an expression compiled and evaluated with the switch on. It can change
  the outcome of an XSD 1.1 assertion or type alternative whose test raises
  (Structures §3.13.4.1), so the schema validator never turns it on.

### Changed

- `facet_applicable("boolean", "enumeration")` and
  `facet_applicable_for_type(FacetKind::Enumeration, XmlTypeCode::Boolean)`
  answer `FacetApplicability::NotApplicable` (they answered `Applicable`); see
  *Fixed*. Every other answer of the two functions is unchanged.
- The `ct-props-correct` and `ag-props-correct` messages for two attribute
  uses of one name say "two attribute uses with the same expanded name 'g'"
  (they said "two distinct attribute declarations with the same expanded
  name"), since the two may now be uses of one declaration (see *Fixed*); the
  error codes and clause references are unchanged. The `src-redefine.7.2.2`
  error for a redefined attribute group whose `fixed` value differs from the
  original's says "attribute 'a' changes the base 'fixed="1"' value to '2'"; a
  redefinition that drops the value or relaxes it to a `default` keeps the
  message "relaxes or removes the base 'fixed="…"' value constraint".
- XPath (`xsd11`): in a predicate that selects by position (`[n]`, `[last()]`,
  `[position() = n]`; see *Performance*), the engine answers `fn:last()` and
  `fn:position()` itself, without a call to the context's `FunctionEvaluator`.
  Both keep their F&O meaning, and a function library that binds `last` or
  `position` to a function of its own is still called. A host whose evaluator
  counts, intercepts or answers those two calls itself sees fewer of them, and
  in those predicates gets their F&O values.
- `drive_quick_xml` and its variants intern the names of a document in the
  name table of the schema set the runtime validates against, and no longer
  read their `schema_set` argument for it. With the validator's own set, which
  is the set to pass, nothing changes. A caller that passed another set gave
  the runtime the namespace bindings as ids of that other set's table, which
  the runtime then read in its own; the document is now validated as with the
  right set.
- The generator's report (`codegen::Configuration::emit_report`,
  `$OUT_DIR/<module>.report`) says "pattern steps: 2 with a table, 0
  without:" where it said "pattern facets", the words `PlanReport` uses for
  the same figures: they count distinct pattern steps (the patterns of one
  restriction step, taken together, counted once however many types share
  it), not `xs:pattern` facets. The figures are unchanged.
- `BufferDocumentBuilder` no longer files every element of a `Full`
  document in an index by a hash of its local name, which nothing read, and
  no longer computes the hash: an element's `QNameAtom::local_name_hash` is
  0, as an attribute's was. `document::ElementIndex` stays public; no
  document holds one. In a release build with `xsd11`, a document of 50,977
  elements and 132,925 attributes takes 8,006 instructions per element to
  parse from text instead of 8,163, 3,823 instead of 4,014 through
  `start_element` and `attribute`, and 535 bytes per element instead of 545
  (medians of five runs).
- regexml-fork 0.4.1 is the lowest version of the regular-expression engine
  that the `xsd11` feature takes (0.4.0 of this crate takes 0.4.0 of it or
  later). It gives the answers 0.4.0 of it gives, on the same Rust and with
  the same dependencies; what it changes is under *Performance*.
- `rust_decimal` is built without its default features, with `std` alone.
  The default features turn on `serde`, which this crate does not use, so
  `serde` and `serde_core` were among the dependencies of every project that
  depends on this crate; in no feature set are they now
  ([#43](https://github.com/semyonc/xsd-schema/issues/43)). Nothing in this
  crate's API changes, and the resolved version of `rust_decimal` does not.
  A project that serializes a `Decimal` it got from this crate through serde
  and does not name `rust_decimal` among its own dependencies has to name it
  there (the default features of `rust_decimal` include `serde`).

### Fixed

- An `xs:enumeration` facet on `xs:boolean`, on a simple type derived from it,
  or on a `<simpleContent>` restriction whose content type is boolean
  compiled, under XSD 1.0 and 1.1. Datatypes §4.1.5, Applicable Facets, gives
  the `boolean` row "pattern, whiteSpace, assertions", and §3.3.2.3:
  "Datatypes derived by restriction from boolean may also specify values for
  the following ·constraining facets·: pattern assertions"; XSD 1.0's
  `boolean` takes `pattern` and `whiteSpace`. **Such a schema no longer
  compiles**: it is refused with `cos-applicable-facets` ("Atomic type 't' has
  inapplicable facet(s) for primitive 'boolean': enumeration"). A list of
  `xs:boolean` and a union with a boolean member keep their `enumeration`. No
  document's verdict changes under a schema that still compiles. [Upgrading to
  0.4](doc/UPGRADING_0_4.md#4-verdict-changes) shows what to write instead.
- `TypeValidator::facet_applicable` answered from a list of facet names
  written in each of the 48 built-in validators, apart from
  `facet_applicable_for_type`: it answered `true` for `enumeration` on
  `xs:boolean` (Datatypes §4.1.5, Applicable Facets: "boolean | pattern,
  whiteSpace, assertions"), `false` for `whiteSpace` and `assertion` on every
  type, and `true` for the name `whitespace`, which is no facet's. It now
  has a provided body that answers from `facet_applicable_for_type` for the
  validator's `type_code()`, by the names `FacetKind::from_name` reads, and
  the validators no longer write their own. `facet_applicable_for_type` (and
  `facet_applicable`) now answer §4.1.5 for the built-in list types too: "If
  {variety} is list, then the applicable facets are assertions, length,
  minLength, maxLength, pattern, enumeration, and whiteSpace"; for `NMTOKENS`,
  `IDREFS` and `ENTITIES` they answered `NotApplicable` for `pattern`,
  `enumeration` and `whiteSpace`. No verdict changes: the schema compiler
  reads the table for atomic types only.
- Two `<xs:attribute ref>` to one global attribute declaration in one complex
  type's attribute uses — in the type twice, in the type and an attribute
  group it references, in two such groups, in a base type and its extension,
  and under XSD 1.1 in the type and the schema's `defaultAttributes` group —
  or twice in one attribute group, were taken as one use: the first was kept
  and the other dropped unchecked, so a `use="required"` or a `fixed` value of
  the dropped one was lost depending on order. Structures §3.2.2: such an
  `<attribute>` "maps to an Attribute Use component"; §3.4.2.4: the {attribute
  uses} of a complex type are "a union of sets of attribute uses"; §3.4.6.1
  clause 4 and §3.6.6 clause 2: "No two distinct members of the {attribute
  uses} have {attribute declaration}s with the same expanded name." **Such a
  schema no longer compiles**, also when the two uses are identical: it is
  refused with `ct-props-correct` or `ag-props-correct`, under XSD 1.0 and
  1.1. One attribute group reached along several paths still contributes its
  uses once, and a restriction may restate a use of its base. [Upgrading to
  0.4](doc/UPGRADING_0_4.md#4-verdict-changes) shows what to change.
- An attribute use that a base type inherited through a restriction was not
  compared with the uses of an extension of it, under XSD 1.0 and 1.1: the
  check followed the base types only through extensions. With `A` declaring
  `g`, `B` restricting `A` without stating `g`, and `D` extending `B` with a
  `g` of its own, `D` compiled, and its `g` replaced the inherited one: `D`
  could make a required `g` optional or give it another `fixed` value, and an
  element declared with type `A` accepted `xsi:type="t:D"` without the
  attribute `A` requires. Structures §3.4.2.4: an extension inherits "the
  attribute uses in T.{attribute uses}" of its base (clause 3.1), and so does
  a restriction, "with the exception of those with an {attribute declaration}
  whose expanded name is" one it states itself or prohibits (clause 3.2);
  §3.4.6.1 clause 4 (above). **Such a schema no longer compiles**: it is
  refused with `ct-props-correct`, also with two local declarations of one
  name, through several restrictions, with the use in an attribute group of
  the base's base, and with simple content. Under XSD 1.0 an `xs:ID`
  attribute inherited that way counts toward the one `xs:ID` attribute a type
  may have. A restriction that states or prohibits the attribute keeps its
  base's use out, as before. [Upgrading to
  0.4](doc/UPGRADING_0_4.md#4-verdict-changes) shows what to change.
- Under XSD 1.0, the error for two attribute uses with `xs:ID` types in one
  complex type cited `ct-props-correct` clause 4, the clause on two uses with
  one expanded name; it now cites clause 5, the one-`xs:ID` rule of XSD 1.0
  ("Complex type '{urn:t}D': attributes 'j' and 'i' both have xs:ID-derived
  types (ct-props-correct clause 5; XSD 1.0 only)"). The error code,
  `ct-props-correct`, is unchanged.
- An attribute of the XML Schema instance namespace other than `xsi:type`,
  `xsi:nil`, `xsi:schemaLocation` and `xsi:noNamespaceSchemaLocation`, taken
  by a `lax` or `skip` attribute wildcard, was handed to identity-constraint
  field matching twice, so a field `@*` or `@xsi:bogus` reported that it
  "matches more than one node" (`cvc-identity-constraint.4.2.1`): with
  `<xs:anyAttribute namespace="##other" processContents="lax"/>` on `a`'s
  type, `xs:unique` on `@xsi:bogus` refused `<r><a xsi:bogus="1"/></r>`.
  Structures §3.11.4, Identity-constraint Satisfied clause 3 (clause 4.2.1 in
  XSD 1.0): F "evaluates … to a sequence of nodes S. S contains zero or more
  ·skipped· nodes, at most one node whose ·governing· type definition is
  either a simple type definition or a complex type definition with {variety}
  simple, and no other nodes." Such an attribute is one node now, under XSD
  1.0 and 1.1, and such documents are valid; beside another attribute, `@*`
  still selects two nodes, unless, under XSD 1.1, one of them is skipped (next
  entry).
- Under XSD 1.1, an attribute taken by a `skip` attribute wildcard counted
  toward "field matches more than one node" (`cvc-identity-constraint.4.2.1`):
  with `<xs:anyAttribute namespace="##other" processContents="skip"/>` on
  `a`'s type and an `xs:unique` with the field `@*`, `<a k="v" o:x="1"/>` and
  `<a o:x="1" o:y="2"/>` (`o` bound to another namespace) were refused.
  Structures 1.1 §3.11.4, Identity-constraint Satisfied clause 3: S "contains
  zero or more ·skipped· nodes, at most one node whose ·governing· type
  definition is either a simple type definition or a complex type definition
  with {variety} simple, and no other nodes"; §3.10.4.1: "An element or
  attribute information item is skipped if it is ·attributed· to a skip
  wildcard or if one of its ancestor elements is." Such an attribute is no
  longer counted under XSD 1.1, and such documents are valid; the field's
  value is that of the one other attribute, or absent, which an `xs:key`
  still refuses. Under XSD 1.0 such an attribute counts as before.
- Under XSD 1.1, an abstract member of a substitution group whose head a
  complex type's content model declares, taken by the type's open content
  (`<xs:openContent>` or `<xs:defaultOpenContent>`), was governed by its
  abstract global declaration and refused (`cvc-elt.2`): with `mab` abstract,
  of type `M`, in `h`'s group, and `r`'s type declaring `h`, `<r><h/><mab
  x="1"/></r>` was invalid. A member that is not abstract was already governed
  by its ·locally declared type·. Structures 1.1 §3.8.6.3: "A list of
  particles implicitly contains an element declaration if and only if a member
  of the list contains that element declaration in its ·substitution group·";
  §3.3.6.4: "An element declaration is in the substitution group of HEAD if
  and only if it is ·substitutable· for HEAD", with no {abstract} condition;
  so the member's type is its ·locally declared type· (§3.4.4.1 clause 2) and
  its global declaration does not govern it (§3.3.4.6 clause 4.3). Such
  documents are now valid, in the validator and in the generated tables. An
  abstract member that a wildcard particle takes is still refused: its global
  declaration governs it there. XSD 1.0 is unchanged.
- Under XSD 1.1, a wildcard with `notQName="##definedSibling"` refused the
  name of every declared member of the substitution group of an element its
  content model declares, also of a member that is not substitutable for the
  head: one that the head's `block`, the head type's `block`, or a `block` on
  a type between the member's type and the head's keeps out of the group. With
  `h` of type `TB`, `TE` extending `TB` with `block="extension"`, and `m_tee`
  of a type extending `TE` in `h`'s group, `<w><h/><m_tee/></w>` under a
  sequence of `h` and a `lax` wildcard with `##definedSibling` was invalid.
  Structures 1.1 §3.10.4.1, Item Valid (Wildcard) clause 3: the expanded name
  "does not ·match· any element declaration ·contained· in the content model
  of T, whether ·directly·, ·indirectly·, or ·implicitly·"; §3.8.6.3 and
  §3.3.6.4 (above) and Substitution Group OK (Transitive), §3.3.6.3 clauses
  2.1 and 2.3, decide which members are in the group. A member that is not
  substitutable is now taken by such a wildcard, also by an open content's;
  abstract members that are substitutable stay excluded. Such documents are
  now valid. XSD 1.0 has no `##definedSibling`.
- Under XSD 1.1, a wildcard with `notQName="##definedSibling"` refused only
  the names of the element declarations of its own model group and of the
  groups that group references, not those of the whole content model of its
  type: a name declared beside the wildcard's group, in another branch of a
  choice, in an inline group, in the group that references the wildcard's
  group, in the original of a group that `xs:redefine` redefines, or in an
  extension's base type (or in the extension, for a wildcard in the base) was
  taken by the wildcard. With `r`'s content a sequence of an inner sequence
  of `a` and such a wildcard, `<r><a/><a/></r>` was valid. Structures 1.1
  §3.10.4.1, Item Valid (Wildcard) clause 3: the expanded name "does not
  ·match· any element declaration ·contained· in the content model of T,
  whether ·directly·, ·indirectly·, or ·implicitly·", T being the type that
  "contains W in its ·content model·"; §3.8.1: "A model group indirectly
  contains the particles, groups, wildcards, and element declarations which
  are ·contained· by the particles it ·directly contains·." The names are now
  those of the whole content model, an extension's base type's included,
  collected once per content model; a restriction's content model is its own
  particle. Such documents are now invalid (`cvc-complex-type.2.4`), in the
  validator and in the generated tables. [Upgrading to
  0.4](doc/UPGRADING_0_4.md#4-verdict-changes) shows the smallest case.
- `xs:redefine` of an attribute group compared a `fixed` value of the
  redefining group with the original's as text, under XSD 1.0 and 1.1. It
  refused redefinitions that keep the value: an `xs:int` `fixed="1"` written
  `fixed="01"`, an `xs:QName` `p:x` written `q:x` with `p` and `q` bound to
  one namespace, an `xs:token` `x` written `" x"`; and it accepted one that
  changes it: an `xs:QName` `p:x` written `p:x` with `p` bound to another
  namespace in the redefining document. Structures 1.1 §4.2.4, clause 7.2.2 of
  the redefinition constraints, judges the two groups as a complex type
  restriction and its base (§3.4.6.3 clause 3), where a use subsumes another
  when "5.2.2 SVC.{variety} = fixed and SVC.{value} is equal or identical to
  GVC.{value}." The values are now compared as a complex type restriction
  already compared them: in the original use's type, each literal read with
  the namespace bindings where it is written. The first three schemas now
  compile; the last one is refused (`src-redefine.7.2.2`). A redefinition that
  drops the value or relaxes it to a `default` is refused as before.
- Under XSD 1.0, a complex type with simple content compared date/time values
  in the XSD 1.1 year count, where `-0001` is 2 BCE, in two places. A
  `<simpleContent>` restriction refused an `enumeration` or a restated `fixed`
  bounding facet equal to its base's across the 1 BCE / 1 CE boundary
  (`-0001-12-31T23:00:00-01:00` and `0001-01-01T00:00:00Z`) with
  `cos-st-restricts`. And a simple content value was checked against the
  restriction's bounds and enumeration in that count: a value equal in XSD 1.0
  to an enumeration value or an inclusive bound was refused, and one equal to
  an exclusive bound accepted. XML Schema 1.0 Part 2 §3.2.7: "There is no year
  0, and '0000' is not a valid lexical representation. '-0001' is the lexical
  representation of the year 1 Before Common Era", so the two values above are
  one. Both are now read in the XSD 1.0 count, as a simple type's facets and
  values already were: such schemas compile, and such values are valid, except
  the one equal to an exclusive bound, which is now invalid. XSD 1.1 is
  unchanged, and list and union simple content already compared in the
  version's count.

- XPath: for a navigator whose `DomNavigator::compare_position` answers
  `XmlNodeOrder::Unknown` for nodes of two trees (neither navigator of this
  crate does), a document-order sort of more than 31 nodes (a path step, `|`,
  `intersect`, `except`) could stop with a panic, "Comparison method violates
  its general contract!", and a path step could keep a node twice. XPath 2.0
  §2.4.1: "The relative order of nodes in distinct trees is stable but
  implementation-dependent", all the nodes of one tree before all the nodes
  of the other, and document order "will not change during the processing of
  a given expression". The engine now orders such trees itself: each tree's
  nodes together, in the navigator's order, and the trees in the order in
  which the evaluation's sorts first meet them, kept for the whole
  evaluation (a tree is placed before one the navigator puts after it).
  `union_nodes`, `intersect_nodes` and `except_nodes` order them by their
  first node in the operands. The rustdoc of `compare_position` says this.
  The crate's TimSort (`xpath::timsort`) no longer panics on a comparator
  that is not a consistent order: the elements come back in an unspecified
  order, each once. Nothing changes with the navigators of this crate.
- `BufferDocumentBuilder::attribute` (`xsd11`) accepted an attribute once
  the open element had content (a child element, text, a comment or a
  processing instruction), or at document level after the root element. The
  attribute was stored after the content, while navigation finds an
  element's content after its last attribute, so the document then answered
  wrong nodes or panicked ("Nul and ChildValue have no DomNodeType
  equivalent"). An element's attributes come before its content, as
  `copy_attribute` already required. **Such a call is now refused** with
  `BufferDocumentError::AttributeAfterContent { name }`, a new variant
  ("attribute "k" cannot be added after the element already has content"),
  and the builder is left as it was. A document read from text, a typed
  document and a copy are not affected; reading 20,000 elements of eight
  attributes into a buffer document twenty times takes 7,260 M instructions
  instead of 7,261 M. [Upgrading to
  0.4](doc/UPGRADING_0_4.md#changes-in-041) shows the smallest call.
- `BufferDocumentBuilder::attribute` (`xsd11`) after `end_of_attributes`,
  while the element had no content yet, was accepted but not joined to the
  element's other attributes: the element did not have it, and navigation
  found it where the element's content starts. It is now the element's last
  attribute, as `copy_attribute` already made it.
- A `BufferDocument` (`xsd11`) moved into an arena leaked part of its memory.
  Its nodes and short strings were in the arena, its tables (the lists of its
  pages, strings and names, the long strings, the schema bindings, the
  namespace scopes, the source spans, the ids and idrefs, the XML
  declaration) on the heap, where only the document's destructor freed them,
  and a `bumpalo::Bump` runs no destructors. A `compose::Composer` moves every
  document it loads or builds into its arena, so the smallest kept about 2 KB
  and a larger one 1 to 5 times the length of its text, until the process
  ended; a host that calls `arena.alloc(doc)` itself lost the same. Since
  0.2.0. Finishing a document now moves every table into the arena, and the
  document has no destructor: all of it goes when the arena is reset or
  dropped. A document dropped as a value was never affected, nor was
  validation. No signature changed. The arena of a document now also holds
  what was on the heap, which counts towards a limit set with
  `Bump::set_allocation_limit`; arena and heap together, a document takes less
  than before (up to 36 % in eight shapes measured).
  `BufferDocument::xml_declaration` now lends a copy that the `NameTable`
  makes when it is first asked for a declaration and keeps, as it keeps names;
  `NameTable::heap_bytes` counts it. Building a document adds none.
- XPath (`xsd11`): `fn:id` over a `RoXmlNavigator` document selected no
  element: the navigator kept the default `DomNavigator::find_element_by_id`,
  which finds none. `RoXmlNavigator::find_element_by_id` now answers the
  first element of the navigator's document, in document order, whose
  `xml:id` has the value asked once normalized as an ID is (xml:id 1.0 §4:
  white space stripped at both ends and collapsed inside), as the id index of
  a `BufferDocument` does, so the two navigators select the same elements; a
  value that is not an NCName is never selected (F&O 1.0 §15.5.2). A
  roxmltree document has no id index: each token of `fn:id` scans the
  document. Only `xml:id` makes an element answer, since the navigator reads
  no DTD attribute type and no schema type.
- XPath (`xsd11`): a predicate that raised an error left the focus of the
  `DynamicContext` on the node it was testing: the error was returned before
  the caller's context item, position and size were put back. An evaluation
  that went on with the same dynamic context (`xpath::eval_node` called again
  after the error) started from that node and could give a value instead of
  the error. The focus is now restored before the error is returned.
- The test `tests/plan_differential.rs` (feature `plan-build`), which is in
  the published package, did not compile with Rust 1.88, the crate's
  `rust-version` (8 errors, E0277 and E0308): in four calls the element type
  of a slice was left to be inferred from the `&str` the call was to give,
  and Rust 1.88 inferred `str`. Those calls now name the element type or
  convert the element they pick; the test generates the same schemas and
  documents. Every target builds with Rust 1.88 in the default configuration
  and with `--features xsd11`, `plan-build`, `xsd11,codegen` and
  `--all-features`.
- A `SchemaSet` kept after `load_and_process_schema` (or
  `process_loaded_schemas`) answered `Err` on a circular derivation
  (`ct-props-correct.3`; Structures §3.4.6.1 clause 3: "There are no
  circular definitions, except for that of ·xs:anyType·") still held the
  type derived from itself, and `SchemaValidator::new` over it followed the
  derivation without end: the process aborted with a stack overflow. An
  error once the components of a set are being processed (the
  redefinitions, assembly, reference resolution, the schema component
  constraints) now marks the set as not compiled, for good, and the new
  `SchemaSet::processing_failed` answers `true` for it from then on. For
  such a set `SchemaValidator::new` prepares nothing
  (`content_model_failures` names every complex type,
  `describe_content_model` answers `None`), and every validation run stops
  at its first element with the operational failure
  `validation-preparation-failed`, which `end_validation` returns and the
  drivers return as `DriveError::Validation`; `Plan::build` refuses the set
  (`PlanError::ProcessingFailed`). **A program that validated with a set
  kept after such an error now gets that error instead of a verdict**
  ([Upgrading to 0.4](doc/UPGRADING_0_4.md#changes-in-041)). Other uses that
  walk the components of such a set may still not end: compile the schema
  into a new set. An error in reading or parsing a schema document, or in
  resolving its directives, comes before processing and leaves no mark; a
  set that compiled is not affected.

### Performance

Figures compare 0.4.0 with this release in a release build with `xsd11`, on
one machine. The first five entries are on validation; the fourth says how
the figures of the first four were taken, with regexml-fork 0.4.0 under both
builds, and the fifth what regexml-fork 0.4.1 adds to them. In the others,
instructions are those of the whole process that runs the
expression, building its document included (median of two runs); times are of
the evaluation alone (the lower of two runs). Every result is the same in
both, and the XPath 2.0 tests of XQTS pass 8,047 of 8,047 as before.

- Validation: matching a child element against its parent's content model costs
  less. 0.4.0 stepped the general state of the model's automaton for every
  child, which asks each particle that could come next. Now a model without
  counters (every finite occurrence bound at most 16) looks the child's name up
  in a sorted list of the names its particles accept, and gets a DFA once it
  has taken 128 steps. A model with one to four counters steps them without
  allocating and, unless it has wildcards or open content, keeps each step it
  has worked out in a table that later elements read. A `SchemaValidator` keeps
  the DFAs and these tables for the documents it validates next, so a program
  that validates many should keep one validator. Every table has a bound, and a
  model that reaches it goes on without the table. An `xs:all` group, and the
  models left over (wildcards or open content without counters, more than 64
  names from substitution groups, more than four counters, a counted loop whose
  body may be empty), are stepped as before. Every verdict and every diagnostic
  is the same; the tests step each form beside the general state, over
  hand-written and random models
  ([Validator Overview](doc/VALIDATOR_OVERVIEW.md#content-models)).
- Validation: an element's attributes and its simple content cost less. For
  every attribute an element carried, 0.4.0 walked the attribute uses of the
  element's type, its attribute groups and its base types, and walked them
  again at the end of the start tag for the required and defaulted attributes
  the element did not carry; for every value of a simple type it walked the
  base types for the built-in type and took the lock of the facet cache. Now a
  validator works these out once for each type it meets: the attribute uses of
  each derivation step as a table searched by name, whether the type has a
  required or defaulted attribute at all, and a simple type's built-in type,
  white space and facets. It keeps them for the documents it validates next,
  as it keeps the tables of the entry above.

  And the value of an element is not built where nothing reads it: the caller
  takes none (`validate_end_element_novalue`, and the drivers unless a
  handler's `wants_typed_values` is `true`), no field of an active identity
  constraint selects the element, and its declaration has no `fixed` or
  `default`. A value of `xs:string`, `xs:normalizedString`, `xs:token`,
  `xs:boolean`, `xs:date`, `xs:decimal` or an integer type, or of a type
  restricting one of them, is then checked in its lexical form, facets
  included, and what that check does not decide is validated as before. So is
  the content of an element whose type is a complex type with simple content,
  where one of these simple types decides that content: the complex type
  extends it, or restricts such a complex type without facets of its own, and,
  under XSD 1.1, neither it nor a type it derives from has an assertion. On a
  UBL 2.1 invoice of 1,000 lines, where most elements with text have such a
  type, the drivers that take no handler execute about a fifth fewer
  instructions for it, and the handler-driven ones about a seventh fewer with
  a handler that takes no values. 0.4.0 did this for strings and numbers, for
  an element of a simple type, and only with `BUILD_PSVI_TYPED_VALUES`
  cleared. With that flag cleared, a caller that does take values gets `None`
  for more of them than in 0.4.0: for `xs:boolean` and `xs:date`, for
  integers of more than 28 digits that fit 128 bits, and for the content of
  such a complex type, whose value 0.4.0 always built. Every verdict and every
  diagnostic is the same; the tests compare the prepared tables with the
  walks, and the lexical check with validation that prepares nothing, over
  hand-written types and made-up values
  ([Validator Overview](doc/VALIDATOR_OVERVIEW.md#prepared-types)).
- Validation: the streaming drivers do less for each element. The ones that
  take no handler (`drive_quick_xml`, `drive_quick_xml_in`,
  `drive_quick_xml_bytes`) were the handler-driven ones run with a handler
  whose hooks do nothing: for every element and attribute they laid out the
  view a hook would be given and built the `SchemaInfo` of every step, and an
  element's text was copied into the run before the end tag validated it. They
  now have a loop of their own, which builds neither. It has an attribute
  checked in its lexical form, as the entry above describes for the text of an
  element, where an attribute use of the element's type declares the attribute
  without a `fixed` value, no field of an active identity constraint selects
  it, and, under XSD 1.1, it is not inheritable, the element's type does not
  wait for a type alternative and no assertion is evaluated over it. And at
  `<e>text</e>` it validates the text and ends the element in one step: text
  that is the whole content of an element of a simple type, or of a complex
  type with simple content that the entry above has checked in its lexical
  form, is checked where the driver has it, in the input itself for a
  document in memory, and is not copied.

  All the streaming drivers, the handler-driven ones included, keep the id of
  a namespace name with its binding and find the id of a local name in a cache
  of 128 names, where 0.4.0 looked both up in the name table for every element
  and attribute; put an entry on their scope stack only for an element that
  declares a namespace; and search a start tag for `xsi:type` and `xsi:nil`
  only while a prefix is bound to their namespace. A run copies the bindings
  in scope into an element's state in storage that a closed element left
  behind; 0.4.0 allocated the copy for every element while a prefix was
  bound. The handler-driven drivers call the same hooks, in the same order,
  with the same views. Every verdict and every diagnostic is the same: a new
  test compares the drivers that take no handler with the handler-driven
  ones, over a buffer and over the bytes, on several hundred generated
  documents that are valid, invalid and not well-formed
  ([Validator Overview](doc/VALIDATOR_OVERVIEW.md#drivers)).
- Validation: the reader under the streaming drivers goes over a document's
  bytes once less, and a run keeps less for each open element. The drivers
  check that a document is well-formed as they read it. quick-xml hands the
  content of every event out as text it has decoded, and the reader of 0.4.0
  checked the encoding of the same bytes again before it looked for the
  characters XML refuses. It now takes the content of an event as the text it
  is, and checks the encoding itself only of an event that quick-xml refused
  for it, so that such an error has the rule, the message and the position it
  had. It looks at text and at attribute values a block of bytes at a time,
  and byte by byte only in a block that has a byte to look at more closely;
  in the same pass it notes whether a text has a carriage return and whether
  all of it is white space, which the drivers found in a pass of their own.
  A start tag that is a name alone, without a prefix and without attributes,
  is checked on a short path. And a validator keeps the emptied buffers of a
  reader for the reader of the document it validates next: at most four
  sets, none of more than 64 KiB. A plan and the tables of a generated
  module read through the same reader: `Plan::check` executes about 8 % fewer
  instructions on the NF-e, UBL and FatturaPA documents below.

  For every open element a run kept a state of 552 bytes (456 without
  `xsd11`), allocated on its own. It now keeps 160 bytes (152) in the stack
  of open elements itself, and allocates the rest only for an element that
  has it: an error code, a value that is kept, a base URI, a `schemaLocation`
  hint, a notation or, under XSD 1.1, an attribute held for a type
  alternative, an assertion or an inheritable attribute. The end of an
  element does nothing for identity constraints while none is active. A
  process that validates a document of 100,000 nested elements once takes
  48.6 MB at its highest instead of 96.6 MB, and the document takes 15.3 ms
  instead of 26.7 ms. On macOS a process that validates several documents
  nested deeper than some 10,000 levels shows more than it did, 157 MB after
  four of 100,000 levels instead of 97 MB: the stack of open elements is one
  block that grows with the depth, and the system allocator keeps the blocks
  it outgrew in its cache of large blocks (with `MallocLargeCache=0` in the
  environment the figure stays at 42 MB). Every verdict and every diagnostic
  is the same, with the same positions: new tests compare each new pass with
  the one it replaces over made-up texts, values and names, and the reader
  and the drivers on documents that differ in their white space, their line
  ends and their start tags, and a validator that has read one document
  reports of the next what a new validator reports
  ([Validator Overview](doc/VALIDATOR_OVERVIEW.md#drivers)).

  The figures of these four entries, both builds with regexml-fork 0.4.0
  (the next entry has the figures with 0.4.1): times are medians of eight
  runs of each build, alternating, over a valid document in memory
  (`drive_quick_xml_bytes`), with one validator for all documents of a run;
  instructions are per document. An NF-e 4.00 document of 990 items (762 KB)
  takes 12.7 ms instead of 30.2 ms (218 million instructions instead of 534
  million), and one of 10 items 173 µs instead of 395 µs. A UBL 2.1 invoice of
  1,000 lines (1.88 MB) takes 9.5 ms instead of 22.2 ms (169 million
  instructions instead of 383 million), a FatturaPA 1.2 invoice of 1,000 lines
  2.14 ms instead of 3.53 ms (40.6 million instead of 67.8 million), and the
  README's catalog of 100,000 records (15.56 MB) 104 ms instead of 221 ms
  (2.03 billion instead of 4.20 billion). With the first three entries alone
  the four take 13.3 ms, 10.1 ms, 2.31 ms and 116 ms. Entry by entry, in
  million instructions per document from 0.4.0 on: NF-e 534, 298, 262, 233 and
  218; FatturaPA 67.8, 64.0, 53.2, 44.7 and 40.6; the catalog 4,200, 3,942,
  2,952, 2,320 and 2,030. UBL went 383, 352, 316, 236 and 218 before the
  content of a complex type with simple content was checked in its lexical
  form, and that check, which the second and third entries describe, takes
  the last two figures to 187 and 169. The content models give most of the
  gain on NF-e, whose models are large, and the other three entries most of
  it on the other three documents. The handler-driven drivers gain less from
  the third entry: on the NF-e, UBL and catalog documents they execute 4 to
  9 % fewer instructions than with the first two entries alone, with a
  handler that does nothing, and the drivers that take no handler 10 to 25 %
  fewer (UBL without the check of such content). The fourth entry gives
  every streaming driver 5 to 13 % fewer on the four documents, with a
  handler or without. The gain of the content models grows with the number
  of names a model offers at once: 65,536 children of a repeated choice take
  8.4 ms instead of 30.0 ms for 64 names and 9.7 ms instead of 98.7 ms for
  300, and as many children in records of 300 optional elements 12.4 ms
  instead of 54.8 ms.

  One thing costs more, for the content models. `SchemaValidator::new`
  executes 3 to 5 % more instructions, so a document that gets a validator of
  its own gains less: with the validator made for each document, the NF-e
  document of 10 items takes 526 µs instead of 706 µs, and the UBL 2.1 example
  invoice (19.6 KB) 803 µs instead of 892 µs.
- Validation with `xsd11`: an `xs:pattern` facet is checked from a table.
  regexml-fork 0.4.1, the lowest version this release takes (see *Changed*),
  answers a whole-string match from a deterministic automaton, which it
  builds when a pattern is used a second time: a value is read once, byte by
  byte, without backtracking and without allocating. regexml-fork 0.4.0
  followed the positions of the pattern through a value of up to 127
  characters and backtracked on a longer one. A pattern that would need more
  than 255 character positions or 1,024 states is answered as before. Every
  verdict and every diagnostic is the same: the tests of this crate and the
  W3C suites pass as they did, and the differential tests of the validation
  plan, which compare its pattern tables with this engine, find no
  difference.

  Measured as the figures of the four entries above, in a session of its
  own, this release over the two versions of the engine: the NF-e document of
  990 items, whose schema has 74 patterns, takes 10.0 ms instead of 12.8 ms
  (163 million instructions instead of 218 million), the one of 10 items
  139 µs instead of 173 µs, and the FatturaPA invoice of 1,000 lines 1.63 ms
  instead of 2.14 ms (33.3 million instead of 40.6 million). With the
  validator made for each document, the NF-e document of 10 items takes
  494 µs instead of 526 µs. The UBL invoice and the catalog take what they
  took (their instructions within 0.2 %), and so do `SchemaValidator::new`,
  compiling a schema set, and compiling one and validating a first small
  document with it (all within 0.4 %): an automaton is built only for a
  pattern that is used again.

  A project on 0.4.0 of this crate gets regexml-fork 0.4.1 from `cargo
  update`, and that much of the gain with it: in the same session 0.4.0 took
  30.5 ms for the NF-e document of 990 items with regexml-fork 0.4.0 and
  27.6 ms with 0.4.1, and 3.52 ms and 3.04 ms for the FatturaPA invoice.
- XPath: `|`, `intersect` and `except` sort their operands once and decide
  membership in one merge pass, instead of testing every node against every
  node already taken. `count(//row | //cell)` over a document of 600,000 nodes
  takes 86 ms instead of 120,790 ms (150,000 nodes: 21 ms instead of 6,571
  ms), and `count(orders/(@*|node()))` over 100,000 children 5.3 ms instead of
  2,860 ms. A navigator that answers `XmlNodeOrder::Unknown` for two nodes
  (none in this crate does) gets the 0.4.0 computation, with its trees in the
  order *Fixed* describes.
- XPath: `fn:distinct-values` finds a value's possible duplicates through a
  hash index from nine values on, and compares it with those only, by the same
  comparison as before; shorter sequences, and sequences the index does not
  model (a collation without a sort key, among others), keep the pairwise
  loop. `count(distinct-values(1 to 20000))` takes 2.3 ms instead of 23,324
  ms, and the same over 5,000 distinct strings 2.2 ms instead of 1,320 ms. The
  same values are kept in the same order, and `FOCH0002` is raised where it
  was.
- `BufferDocNavigator::move_to_prev_sibling`, and with it the
  `preceding-sibling::` axis over a `BufferDocument`, finds the previous
  sibling from the node layout, in as many steps as the previous sibling's
  last descendant is deep, instead of walking the siblings from the first one;
  where the layout does not give it, the walk runs as before. `sum(for $e in
  /r/e return count($e/preceding-sibling::*))` over 4,000 siblings takes 319
  ms instead of 28,846 ms, and the same with `preceding-sibling::node()` over
  6,000 siblings (elements with an attribute and content three deep, text and
  comments) 225 ms instead of 39,872 ms.
- XPath: a predicate that selects by position (`[n]`, `[last()]`, `[position()
  = n]`, with an integer literal) takes that item instead of evaluating the
  predicate for every item; a step with one context node stops walking its
  axis at that position; and `$v[n]` reads the variable where it is bound
  instead of copying its value. Each evaluated 2,000 times: `/r/e[1]` over
  8,000 children takes 0.6 ms instead of 2,697 ms (47 million instructions
  instead of 61.5 billion), `/r/e[last()]` 324 ms instead of 2,290 ms, `(1 to
  100000)[last()]` 2.8 s instead of 25.7 s, and `$a[1]` with `$a` bound to
  100,000 integers 0.4 ms instead of 30.3 s. With the change to
  `preceding-sibling::` above, the nearest preceding sibling of each of 8,000
  elements (`$e/preceding-sibling::*[1]`) takes 1.8 ms instead of 230 s. A
  range still builds its items: `(1 to 100000)[1]` costs what building the
  range costs.
- An `xs:integer` or `xs:decimal` becomes an `xs:double`, and an `xs:integer`
  an `xs:decimal`, without writing and parsing its text where a direct
  conversion gives the same value by construction (an integer that fits an
  `i128`, and for `xs:decimal` one of at most 2^96 − 1; a decimal with a
  mantissa of at most 2^53 and a scale of at most 22); every other value goes
  through its text as before. This is `XmlValue::as_double` and
  `XmlValue::as_decimal`, and with them XPath's arithmetic and comparisons
  that promote to `xs:double` and its numeric predicates. `sum(for $i in 1 to
  1000000 return $i * 1.5e0)` executes 4.48 billion instructions instead of
  5.84 billion, and `count((1 to 1000000)[. = 5.0e5])` 5.88 billion instead of
  7.03 billion.
- XPath: a path step resolves the names of its name test once, when the step
  starts, instead of looking them up for every node it tests. Over a document
  of 160,000 nodes (80,000 elements), each step run 20 times, `/r/g/item/name`
  executes 1.12 billion instructions instead of 1.23 billion and `//item` 2.17
  billion instead of 2.27 billion.
- XPath: `string-length()` and `normalize-space()` of the context node, the
  candidate strings of `fn:id` and `fn:idref`, and XPath 1.0 `number()` borrow
  a node's string value where the navigator lends it
  (`DomNavigator::value_ref`) instead of copying it. Over the same document,
  run 20 times, `sum(//@id/string-length())` executes 2.59 billion
  instructions instead of 2.82 billion.
- XPath: `fn:nilled` and the nilled clause of `element(N, T)` and
  `schema-element(N)` read the nilled property with `DomNavigator::is_nilled`
  (see *Added*) instead of computing the element's typed value, which for an
  element that is not nilled validated its text against its simple type only
  to answer "not nilled". Over a typed `BufferDocument` of 80,000 elements,
  each step run 20 times, `count(//element(*, xs:decimal))` executes 4.35
  billion instructions instead of 7.01 billion, `count(//schema-element(v))`
  3.99 billion instead of 5.13 billion and `count(//*[nilled(.)])` 7.96
  billion instead of 10.76 billion.
- XPath: evaluating a small expression once per node, as a host that evaluates
  many small expressions over one document does, costs less. An expression
  that is a literal, a variable, a function call or `.` gives its value
  without copying it into a sequence and back; a path step whose node test
  reads only names (a name test, `node()`, `text()` and the other kind tests
  without a type or a schema declaration) no longer copies the static context;
  an integer literal is parsed once, when the expression is compiled; a
  general comparison of one item with one item (`@qty > 0`, `$v = 'x'`),
  outside XPath 1.0 compatibility mode, compares that pair without the
  iterators and buffers of a sequence comparison; and a general comparison no
  longer copies the values it compares, and compares two strings where they
  are stored. Every result and every error, in its order, is the same. The
  figures of this entry are taken through one `XPathSession` (see *Added*),
  which 0.4.0 does not have, and compare this release with the same code
  without these changes: per evaluation, once for each of the 29,975 elements
  of a document, with three namespace prefixes in scope (medians of five
  runs). `@qty > 0` executes 5,762 instructions and 3 allocations instead of
  12,420 and 15, `@sku = 'P0001'` 6,712 and 6 instead of 15,061 and 21,
  `position() = 1` 2,517 and none instead of 8,495 and 10, `.` 762 and none
  instead of 1,345 and one, `@sku` 3,555 and 2 instead of 4,067 and 3, and
  `sum(../item/@qty)` 20,418 instead of 22,592.
- `BufferDocumentBuilder::copy_subtree` no longer copies the name and the
  value of every attribute into strings of its own before it opens the
  copied element: it reads the attributes' names once, for the namespace
  fixup, then adds each attribute as it reads it again, its value borrowed;
  and when the source gives its names as ids of the builder's own name table
  (`DomNavigator::name_ids`, asked with that table, see *Added*), it passes
  those ids instead of looking each name up again. The copy is the same. Per
  element of a document of 50,977 elements and 132,925 attributes, the copy
  alone (medians of five runs): from a document over the builder's table,
  5,346 instructions and 3.88 allocations instead of 8,992 and 9.09; from one
  over another table, 7,103 instructions instead of 8,949, with the same
  allocations.
- XPath: a compiled expression keeps more of what every evaluation worked
  out again, and an axis step no longer copies the nodes it is given. A
  decimal or double literal (`1.5`, `2.5e1`) is converted once, when the
  expression is compiled, as an integer literal already was; a path step
  keeps with the compiled expression whether its first predicate selects by
  position, and its node test with its names resolved; and an axis step runs
  over the nodes it is given where they are instead of copying them into
  vectors of its own, so that the node a path starts from, the context node
  or the root, costs no allocation. Every result and every error is the
  same. Each figure compares the code without and with its own change,
  through one `XPathSession`, per evaluation, once for each of the 29,975
  `item` elements of a document, with three namespace prefixes in scope
  (medians of five runs): `1.5` executes 791 instructions instead of 1,049
  and `@price > 10.25` 5,781 instead of 6,173; `../item[position() = 1]`
  5,661 instead of 5,979; `@sku` 2,769 instructions and one allocation
  instead of 3,375 and two, `self::item` 2,207 and one instead of 2,816 and
  two, and `../@id` 4,445 and two instead of 5,195 and three.
- XPath: compiling an expression decides, once, what its evaluation can skip,
  and every evaluation follows that. A path that starts with `//` and then
  names elements or `node()`, with no predicate (`//item`, `//*`, `//a:*`,
  `//node()`, and paths that go on from there, as `//item/..` or
  `//item/@sku`), runs as one `descendant::` step from the document node
  instead of visiting every node for its children and sorting what that gives.
  Parentheses around one expression, and a step that is only `.` or a literal,
  are no longer evaluated as a layer of their own. A predicate on either step
  (`//item[1]`, which takes the first item of each parent), a predicate on a
  step that follows them (`//item/x[1]`, `//*/*[@a]`), and `//` anywhere but
  at the start of a path keep their evaluation, and an `AstArena` built or
  changed by hand is evaluated as before. Compiling costs about 3 % more
  instructions, and a compiled `XPathExpr` holds 32 bytes more, and 8 bytes
  more per node of its tree. The figures of this entry and of the four after
  it compare the code without and with the entry's own change, in instructions
  per evaluation over a `BufferDocument` of 10,000 orders and 29,975 items
  (medians of three runs); in all five, values, their order, node identity,
  types, errors, warnings and the calls a host's function evaluator, collation
  resolver and collations receive are the same, in XPath 2.0 and XPath 1.0
  modes. `count(//*)` takes 31 million instructions instead of 111 million
  (1.7 ms instead of 6.4 ms, and over roxmltree 1.5 ms instead of 9.7 ms),
  `count(//node())` 38 million instead of 193 million, `count(//item)` 31
  million instead of 93 million, `count(//item/..)` 51 million instead of 100
  million, and `.` alone 639 instead of 777.
- XPath: `count`, `exists` and `empty` of a path whose last step is an axis
  step without a predicate, in document order without duplicates, take their
  answer from that step as the axis gives it: no vector is built, and `exists`
  and `empty` stop at the first node. This applies with the built-in function
  evaluator in plain XPath 2.0; a host's `FunctionEvaluator` and XPath 1.0
  (compatibility mode or the 1.0 language) get the finished argument as
  before. Every axis step is drained by one loop, a step that gives one node
  passes it on without a vector of one item, and a `node()` step no longer
  runs a type test on each node. `count(//node())` takes 19 million
  instructions instead of 38 million, `count(//*)` 28 million instead of 31
  million, `count(item)` per order 3,400 instead of 5,000, and
  `exists(//item)` 0.45 million instead of 31 million; `count(//node())`,
  `count(//*)` and `count(item)` allocate nothing. `@sku` per item takes 2,279
  instructions instead of 2,766 and `../@id` 3,501 instead of 4,458.
- XPath: a general comparison of an attribute named exactly with a string or
  numeric literal, such as `@sku = 'P0001'` or `@qty > 0`, evaluated from a
  context node outside XPath 1.0 compatibility mode and under the codepoint
  default collation, finds the attribute directly and no longer goes through
  the comparison cache (under another default collation it is made as before,
  with the same calls to the host's collation). An attribute without a type
  annotation is compared as text with a string literal (`=` and `!=`) and as
  an `xs:double` with an integer or double literal; any other case is compared
  by the general comparison's own rules, and a decimal literal that does not
  fit `xs:decimal`, and so raises, leaves the comparison as it was.
  `attribute::name` (`@name`) from one node walks that node's attributes
  instead of running the attribute axis, and gives every attribute of the name
  as the axis does. Per item, `@sku = 'P0001'` takes 1,452 instructions
  instead of 5,122 and allocates nothing (4 allocations before), `@qty > 0`
  1,719 instead of 4,262 and `@sku` 1,525 instead of 2,179; `count(//item[@sku
  = 'P0001'])` takes 104 million instead of 264 million.
- XPath: a path step with one predicate that reads neither `fn:position()` nor
  `fn:last()`, calls no function that is not a built-in, and holds no
  predicate of its own evaluates it on each node as the axis gives it and
  keeps the nodes that pass, instead of collecting the step's nodes first; a
  second predicate that selects by position (`[n]`, `[last()]`, `[position() =
  n]`) keeps the node of each run it selects. `fn:count`, `fn:exists` and
  `fn:empty` of a path whose last step is such a step count or test the nodes
  that pass without collecting them. Every node's predicate is still
  evaluated, in the order it was; with a host's function evaluator, a
  predicate that calls a function is evaluated as before. `item[@qty > 10]`
  per order takes 5,937 instructions instead of 10,271, `exists(item[@qty >
  15])` 5,438 instead of 11,005 (4,499 with `XPathContext::with_early_exit`,
  see *Added*), and `count(//item[@qty > 10])` 89.7 million instead of 123.7
  million.
- XPath: `fn:boolean` and `fn:not` of a path whose last step needs no sort
  test it as `fn:exists` and `fn:empty` do, stopping at its first node when
  its last step has no predicate.

## [0.4.0] - 2026-12-05

This release raises the minimum supported Rust version, moves to
quick-xml 0.42, lalrpop 0.23 and regexml-fork 0.4, and takes quick-xml's types
out of the public API, so that a later quick-xml release no longer changes this
crate's API. The XPath engine (`xsd11`) takes UTC as the implicit timezone when
none is set, instead of the host's local offset, and the crate no longer
depends on `chrono`. Code that uses none of the items under *Breaking changes*
and builds with Rust 1.88 needs no change; [Upgrading to 0.4](doc/UPGRADING_0_4.md)
has the 0.3.x and the 0.4 code for each item. 0.3.2 stays the release for Rust
1.85 to 1.87.

The release adds validation generated at build time (*Added*) and fixes the
validator where 0.3.x accepted what the specifications refuse or refused what
they allow (*Fixed*; [Upgrading to 0.4](doc/UPGRADING_0_4.md#4-verdict-changes)
lists the verdict changes by area, and [What's New in 0.4](doc/WHATS_NEW.md)
is the short overview). The W3C XSD 1.0 suite passes 39,461 of 39,510 tests,
with the same failures by name as 0.3.2, the XSD 1.1 suite 2,314 of 2,319
(2,313 in 0.3.2: `stE053` now passes) and the XPath 2.0 tests of XQTS 8,047 of
8,047; the GAEB DA XML 3.3 and WSDL corpora give the same results.

### Breaking changes

- The minimum supported Rust version is 1.88 (was 1.85). quick-xml 0.42 and
  lalrpop 0.23 need 1.86, the ICU4X 2.4 crates behind regexml-fork 0.4 (`xsd11`)
  1.88.
- No public item carries a quick-xml type any more. These are removed or no
  longer public:
  - `parser::TrackedEvent::event`, a `quick_xml::events::Event`, is no longer
    public, nor is `TrackedEvent::new`. Use the event's kind (`is_start`,
    `is_empty`, `is_end`, `is_text`, `is_eof`) and its `span`, which stay.
  - `parser::TrackedReader::inner()`, which returned the `quick_xml::Reader`, is
    removed. The reader's position and state are `buffer_position`,
    `last_position`, `error_position` and `xml_version`.
  - `impl From<quick_xml::Error> for SchemaError` is removed, so `?` no longer
    turns a quick-xml error into a `SchemaError`. Use
    `SchemaError::xml(e.to_string(), None)`, which is what the conversion made.
  - `parser::attrs::parse_attributes` (also exported as
    `parser::parse_attributes`), which took quick-xml attributes, is removed.
    The schema-document parser keeps the step internally; code that called it
    builds `ParsedAttribute` (public fields) from the attributes it reads and
    uses `categorize_attributes` and `AttributeMap` as before.

  The validation drivers (`drive_quick_xml` and its variants),
  `BufferDocument` and the schema loaders take a `BufRead` or a byte slice, as
  before.
- XPath (`xsd11`): the implicit timezone of an evaluation that sets none is UTC
  (`Z`), no longer the host's local offset (the process's `TZ`). It is the
  timezone a date/time value without one is read in when it meets one with a
  timezone — comparisons, subtraction, the one-argument
  `fn:adjust-*-to-timezone` — and the value of `fn:implicit-timezone` and the
  zone of `fn:current-dateTime`; the functions that take no dynamic context
  (`operators::value_eq`, `eval_binary`, `general_eq`, …) use it too. Schema
  validation sets no implicit timezone, so an XSD 1.1 assertion or type
  alternative that compares a date without a timezone with one that has a
  timezone now gives the same verdict on every machine; in 0.3 it depended on
  the machine's `TZ`. F&O 1.0 §16.6 and XSD 1.1 Structures §3.13.4.2 clause 7
  leave the implicit timezone implementation-defined. A host that wants its
  local time sets the offset itself, computed with the time-zone library it
  uses — `jiff::Zoned::now().offset().seconds() / 60` (an `i32`) with `jiff`,
  `time::UtcOffset::current_local_offset()?.whole_minutes()` (an `i16`) with
  `time` and its `local-offset` feature, …:

  ```rust
  let minutes: i16 = host_offset_minutes(); // the host's offset now, east of UTC
  let ctx = XPathContext::new(&names).with_implicit_timezone(TimezoneOffset(minutes));
  ```

  (`DynamicContext::with_implicit_timezone` does the same for a dynamic context
  the host builds itself.) The W3C suites and XQTS give the same results.
- XPath (`xsd11`) on `wasm32-unknown-unknown`, whose standard library has no
  clock: `fn:current-dateTime`, `fn:current-date` and `fn:current-time` raise
  the dynamic error `XPDY0002` unless the host sets
  `DynamicContext::current_datetime` (0.3 read the browser's clock through
  `chrono`). Every other target reads `std::time::SystemTime` as before.

### Added

- Validation generated at build time, for schemas known when a project is
  created ([Generated Validation](doc/GENERATED_VALIDATION.md)).
  `codegen::Configuration` (feature `codegen`), called from a build script,
  compiles a schema, builds its validation tables and writes them as Rust
  source to `$OUT_DIR`, with every schema document it read embedded;
  `include_validator!` (feature `plan`) declares the module. The module's
  `check` answers `Verdict::Valid` from the tables alone, without a
  `SchemaSet`, only for a document the dynamic validator accepts (in a build
  that compiles the module's schema), and
  `Verdict::Unknown` for every other, which means "ask the dynamic validator";
  its `validate` runs `check` and, for a document it does not answer `Valid`,
  the dynamic validator over a `SchemaSet` compiled from the embedded documents
  once per thread that needs it, so that it accepts exactly what that validator
  accepts and returns its errors (`plan::ValidateError`); `with_schema_set`
  lends that set. A program that calls only `check` links neither the schema
  documents nor the dynamic validator. The tables are `static` and shared by
  every thread. The generated text is the same in any directory and on any
  host whose file system reads the schema's locations alike, names no path of
  the build machine unless a schema document writes one, compiles for any target, and Cargo runs the build script again when a
  document it read changes. A build script reads schemas from the file system
  only: a remote location fails the build unless
  `Configuration::map_location` maps it to a file of the crate. `codegen`
  implies `xsd11`: the generator reads a schema as the `xsd11` build does, so a
  schema error, a pattern that is not an XSD regular expression included,
  fails the build script. The crate that includes the module needs `plan`, and
  `xsd11` only for an XSD 1.1 module, whose `validate` evaluates assertions;
  the build dependency and the dependency must be the same version of this
  crate, and a module written by another version does not compile, with a
  message that says so. The feature `plan-build` is the generator's plan
  builder without the generator, with or without `xsd11`, for this crate's
  tests; a plan built while a program runs is not a public API in this
  release. With none of these features the crate is as it was.
- Readers for a document that is in memory as a whole, which read the bytes in
  place: each event borrows the input instead of being copied into a buffer
  first. `validation::drive_quick_xml_bytes` and
  `validation::drive_quick_xml_with_bytes` are `drive_quick_xml` and
  `drive_quick_xml_with` for a `&[u8]`, and
  `document::BufferDocumentBuilder::build_bytes` is `build` for a `&[u8]`.
  Over the same bytes they check, report and build exactly what the `BufRead`
  functions do: the same well-formedness rules and limits, hooks, diagnostics,
  documents and errors with their byte positions. The `BufRead` functions
  still accept a slice (`&[u8]` is a `BufRead`) and still read it through a
  buffer. See *Performance*.
- XSD 1.1 (`xsd11`): `ValidationRuntime::set_current_time` gives a validation
  run its current dateTime, the instant every assertion, assertion facet and
  type alternative of the run reports from `fn:current-dateTime` (in the
  implicit timezone, UTC). A host makes a verdict that depends on the current
  dateTime reproducible with it, and on `wasm32-unknown-unknown`, whose
  standard library has no clock, gives validation one.
- `ValidationEventHandler::wants_typed_values` and
  `ValidationEventHandler::after_end_element_values` (both defaulted), with
  the view `validation::EndElementValues`: a handler that asks is lent, at
  each element end, the element's typed value and \[schema normalized value\]
  as the run found them — in place of `after_end_element`, which carries the
  verdict only — and gets the typed value of every defaulted attribute
  (`DefaultAttribute::typed_value`) whatever `BUILD_PSVI_TYPED_VALUES` says.
  A handler that builds a typed tree or typed records needs no second
  validation of the lexical forms. A handler that does not ask is driven
  exactly as before. `TypedBuilderHandler` asks, so a typed document is the
  same whether `build_typed_document_with` or the caller's own
  `drive_quick_xml_with` drives it.
- `document::BufferDocumentBuilder::empty_text` (`xsd11`) adds a text node
  whose value is the zero-length string. `text` never makes one (text that is
  empty becomes no node, as content requires), so a host could not keep such
  a node as an item of a sequence: a text node without a parent may be empty
  (Data Model §6.7.1: "If the parent of a text node is not empty, the Text
  Node must not contain the zero-length string as its content"), and a
  language's constructors can make one. The host builds the
  node under a holder element and hands it out with
  `BufferDocNavigator::new_orphan`. It is one item to XPath, matched by
  `text()`, with the zero-length string as its value; the serializer writes
  nothing for it, a copy of it into content is no node, and a tree that holds
  one gets the verdict of the tree without it. Documents read from XML, and
  `text`, are unchanged.

### Changed

- `regex_convert::convert_xml_pattern` with `ConvertOptions::xsd()` or
  `xsd_v1_0()` (`anchor: true`) returns the branches grouped inside the
  anchors, `a|ab` as `^(?:^a|ab$)$`, and writes `^` and `$` outside a
  character class escaped, as the characters they are in an XSD pattern; with
  `ConvertOptions::xpath()` the text is unchanged. A pattern whose parentheses
  do not pair up is not grouped.
- quick-xml 0.42 (was 0.41) reads the XML text. It refuses input that is not
  UTF-8 while it reads; the readers report such input as before, with the same
  well-formedness rule, message and byte position.
- regexml-fork 0.4 (was 0.3) is the XSD 1.1 and XPath regular-expression engine
  (`xsd11`):
  - The character data behind `\p{…}`, `\P{…}`, `\d`, `\w` and their
    complements, and behind case-blind matching, is Unicode 18.0's instead of
    15.1's (ICU4X 2.4 instead of 1.5): the characters assigned since 15.1 are
    in their categories (`\p{L}` holds 158,172 code points instead of 136,726,
    `\p{Nd}` 770 instead of 680), and of those assigned in 15.1 U+0295 moves
    from `Ll` to `Lo` and U+1171E from `Mn` to `Mc`. `\s`, `\i`, `\c`, `.` and
    the block escapes (`\p{IsBasicLatin}`) do not change; XSD 1.0 patterns are
    pinned to Unicode 3.0 by this crate and do not change either.
  - `zerovec` 0.10, which the ICU4X 1.5 crates brought, is no longer in the
    dependency graph.
- lalrpop and lalrpop-util 0.23.2 (were 0.22.2) generate and run the XPath
  parser (`xsd11`); the build no longer depends on `string_cache` 0.8.
- The library has five `unsafe` blocks (was three): the two new ones let the
  well-formedness reader read the bytes quick-xml refused as not UTF-8 from its
  buffer, so that it reports them as before; see
  [`doc/UNSAFE.md`](doc/UNSAFE.md). The readers that read a slice in place,
  schema loading among them, take those bytes from the input and use neither.
- Schema documents are read in place: loading a schema from bytes no longer
  copies each event of the document into a buffer. What is loaded and every
  error are as before.
- `chrono` is no longer a dependency (`cargo audit` reported it unmaintained,
  RUSTSEC-2026-0543): the XPath engine reads the current instant from
  `std::time::SystemTime` and converts it to a date and time itself, and it
  no longer reads the host's time zone. `chrono` was a required dependency:
  every build, the default one included, no longer compiles it nor
  `iana-time-zone` and the platform crates behind them — `core-foundation-sys`
  on Apple targets, `windows-core` and four more `windows-*` crates on Windows,
  `android_system_properties` on Android, `js-sys` and `wasm-bindgen` on
  `wasm32-unknown-unknown`, `iana-time-zone-haiku` (and `cc`) on Haiku.
- The `bumpalo` requirement (`xsd11`) is 3.11.1 (was 3). Earlier 3.x versions
  have a soundness advisory for `bumpalo::collections::Vec::into_iter`
  (RUSTSEC-2022-0078). This crate does not call that function, and a build
  that does not pin `bumpalo` already resolved to a later version.

### Deprecated

- `xpath::DynamicContext::implicit_timezone_or_host` is renamed
  `effective_implicit_timezone`, since the timezone it falls back to is no
  longer the host's but UTC. The old name stays, deprecated, for 0.4.

### Fixed

- Under XSD 1.1 (with the `xsd11` feature), an element that a `lax` or
  `strict` wildcard takes and that has no global declaration, while the
  wildcard's complex type declares an element of its expanded name, is
  assessed against that declaration's type. In
  `<xs:sequence><xs:element name="a" type="xs:int"/><xs:any
  processContents="lax" maxOccurs="unbounded"/></xs:sequence>`, the content
  `<a>1</a><a>x</a>` was valid and is now invalid, and under a `strict`
  wildcard `<a>1</a><a>2</a>` was refused as undeclared and is now valid.
  Structures 1.1 §3.3.4.6 gives such an element a governing type: "6 An
  ·instance-specified type definition· which ·overrides· the ·locally
  declared type·. 7 The ·locally declared type·.", the type of an element
  declaration of that name "·contained· by CTD's content model, whether
  ·directly·, ·indirectly·, or ·implicitly·", else the base type's
  (§3.4.4.1); with one the element is strictly assessed, and an abstract
  type cannot validate it (`cvc-type.2`). XSD 1.0, which has no locally
  declared type, is unchanged, and so are `skip` wildcards and names with a
  global declaration. Every earlier release has the defect.
- Under XSD 1.1, the dynamic check of Element Declarations Consistent
  (Structures §3.4.4.2 clause 5) took a local element declaration to be in
  the schema's target namespace whatever its `form`: with
  `elementFormDefault="unqualified"`, an element `t:a` that a wildcard takes
  was compared with the type of a local, unqualified `a` and refused with
  `cvc-complex-type.5`. A local declaration is in the target namespace only
  when it is qualified; the check now compares the element with the
  declarations of its own expanded name. Every earlier release has the
  defect.
- A local element declaration without a type inside a named model group
  (`<xs:group name="g"><xs:sequence><xs:element name="r1"/>…`) has
  `xs:anyType`, as one written in a complex type always had: it takes any
  attributes, text and child elements. The declaration had no type, and its
  element children were refused ("Element 'x' is not allowed at this
  position"), so `<doc><r1><x/></r1></doc>` was invalid and is now valid; so
  are such groups used through another group, as an `xs:all`, after
  `xs:redefine`, from another namespace and through a chameleon include.
  Structures §3.3.2 maps every `<element>` to a declaration whose {type
  definition} is "The first of the following that applies: 1 The type
  definition corresponding to the <simpleType> or <complexType> element
  information item in the [children], if either is present. 2 The type
  definition ·resolved· to by the ·actual value· of the type [attribute], if
  it is present. 3 The declared {type definition} of the Element Declaration
  ·resolved· to by the first QName in the ·actual value· of the
  substitutionGroup [attribute], if present. 4 ·xs:anyType·." An attribute
  without a type in a named attribute group was already taken as
  `xs:anySimpleType`. Every earlier release has the defect.
- Under XSD 1.1, an `xsi:type` on an element with type alternatives was
  replaced by the type the alternatives select: with
  `<xs:alternative type="xs:decimal"/>`, `<b xsi:type="xs:int">5.5</b>` was
  valid. Structures 1.1 §3.3.4.1, governing type definition: "3 An
  ·instance-specified type definition· which ·overrides· the ·selected type
  definition· of E. 4 The ·selected type definition· of E."; §3.3.4.3
  clause 4: "If E has an ·instance-specified type definition· T, then T
  ·overrides· the ·selected type definition· of E." An `xsi:type` that
  overrides the selected type now governs, and the element's attributes are
  assessed against it; one that does not (`<c xsi:type="xs:int">5</c>` where
  the alternative selects an extension of `xs:int`) makes the element
  invalid (`cvc-elt.4.2`, or `cvc-elt.4.3` where a `block` stops it). Every
  earlier release has the defect.
- An attribute of the XML Schema instance namespace other than `xsi:type`,
  `xsi:nil`, `xsi:schemaLocation` and `xsi:noNamespaceSchemaLocation` was
  accepted on an element of a simple type: with `s` of type `xs:int`,
  `<s xsi:bogus="1">5</s>` was valid, also where `xsi:type` names a simple
  type. Structures §3.3.4.4 Element Locally Valid (Type) clause 3.1.1:
  "E.[attributes] is empty, except for attributes named xsi:type, xsi:nil,
  xsi:schemaLocation, or xsi:noNamespaceSchemaLocation". Such an element is
  now invalid (`cvc-complex-type.3.2.1`, as for any other attribute on a
  simple-typed element); inside skipped content nothing changes. Under XSD
  1.1, with type alternatives, such an attribute is now assessed against the
  selected type, as the other attributes are (it was assessed against the
  declared type), and where the selected type is simple every attribute but
  those four is refused: with `<xs:alternative test="@k = 'i'"
  type="xs:int"/>`, `<e k="i">5</e>` was valid and is now invalid. Every
  earlier release has the defect.
- Under XSD 1.1, an element that a complex type's open content takes
  (`<xs:openContent>`, or the schema's `<xs:defaultOpenContent>`) while the
  type declares an element of its name is governed by that local
  declaration's type, also when a global declaration of the name exists.
  With `<xs:element name="a" type="B"/>` in the type's sequence, `B` of
  empty content, a global `a` of type `xs:string` and a `lax` open content,
  the content `<a/><a>text</a>` was valid (the second `a` was assessed as
  `xs:string`) and is now invalid. Such an element is attributed to the open
  content, not to a wildcard particle (Structures 1.1 §3.4.4.4: "Other
  members of S1 are attributed to the {open content} of CT"), so the global
  declaration governs it only where no locally declared type exists
  (§3.3.4.6: "3 A declaration ·resolved· to by E's [local name] and
  [namespace name], provided that E is ·attributed· either to a strict
  ·wildcard particle· or to a lax ·wildcard particle·. 4 A declaration
  ·resolved· to by E's [local name] and [namespace name], provided that none
  of the following is true: … 4.3 a ·non-absent· ·locally declared type·
  exists for E"). An `xsi:type` that overrides the locally declared type
  governs instead, as for a wildcard particle; names the type does not
  declare, `skip` open content and wildcard particles are unchanged. Every
  earlier release has the defect.
- In the build without the `xsd11` feature, an XSD 1.1 schema set
  (`SchemaSet::xsd11()`) read `notNamespace` and `notQName` on `xs:any` and
  `xs:anyAttribute` without error and ignored them, so the wildcard took the
  names they exclude: with `<xs:any processContents="lax" notQName="t:a"/>`,
  `<t:r><t:a>1</t:a></t:r>` was valid there and invalid with `xsd11`
  (Structures 1.1 §3.10.4.2, Wildcard allows Expanded Name: "2
  C.{disallowed names} does not contain E"). Such a schema is now refused
  there (`s4s-att-not-allowed`), as the other XSD 1.1 constructs that need
  the feature are; with the feature, and under XSD 1.0, nothing changes.
  Every earlier release has the defect.
- The patterns of a `<simpleContent>` restriction were not compiled with the
  schema: a malformed one (`[a`) compiled, and every value was then refused;
  and in an XSD 1.0 schema they were read as XSD 1.1 patterns (`\d` with the
  categories of current Unicode, not Unicode 3.0 as everywhere else in a 1.0
  schema). Datatypes §4.3.4: a pattern's {value} "must be a ·regular
  expression·". They are now compiled with the schema, as patterns of its
  version, and the generated tables read them the same way. Under
  `RegexCompat::LenientMs` they now take the leniency the patterns of simple
  types take (`^abc$`, `a+?` and `(?#x)` are read as there). Every earlier
  release has the defect.
- Under XSD 1.1, a child of `<xs:override>` with an explicit empty `block`
  or `final` (`block=""`) took the overridden document's `blockDefault` or
  `finalDefault` instead, as if it had none. Structures §3.3.2.1: "If the
  EBV is the empty string, then the empty set" — the default applies only
  where the attribute is absent. An explicit empty value is now kept.
  Every earlier release has the defect.
- Under XSD 1.1, an element declaration that `xs:override` replaced kept its
  substitution group affiliation: with `m` in `head`'s group in the
  overridden document and an overriding `m` without one, the old `m` still
  stood in for `head`, and a content model holding `head` and `m` was
  refused as inconsistent. Structures §4.2.5: the overriding declaration
  takes the original's place. A replaced declaration now joins no
  substitution group. Every earlier release has the defect.
- The `xsi:` attributes of an element a `processContents="skip"` wildcard
  took, or of one inside it, were checked: `xsi:nil="maybe"` was refused
  (both versions), under XSD 1.1 an `xsi:type` naming no type was too, and
  an `xsi:schemaLocation` there had to hold pairs. Structures §3.10.1,
  skip: "No constraints at all: the item must simply be well-formed XML."
  They are now left alone, as the element's other attributes are, and
  schema location hints there are not read. Every earlier release has the
  defect.
- Under XSD 1.0, `0000-12-31T24:00:00` was accepted as an `xs:dateTime`:
  the year was checked on the value, which `24:00:00` had already moved to
  0001; and `-0001-12-31T24:00:00` was refused as being in the year 0000.
  XML Schema 1.0 Part 2 §3.2.7: "There is no year 0, and '0000' is not a
  valid lexical representation. '-0001' is the lexical representation of
  the year 1 Before Common Era"; §3.2.7.1: `24:00:00` is "the first instant
  of the following day". The year `0000` is now refused as written, and the
  end of 1 BCE is the first instant of 0001-01-01 (equal to
  `0001-01-01T00:00:00`). XSD 1.1, where `0000` is 1 BCE, is unchanged.
  Every earlier release has the defect.
- Under XSD 1.0, identity-constraint keys and key references, `fixed` values
  and the `enumeration` of a list or a union compared date/time values in the
  XSD 1.1 year count, where `-0001` is 2 BCE: `-0001-12-31T23:00:00-01:00`
  and `0001-01-01T00:00:00Z`, one instant in XSD 1.0 (§3.2.7, above), were
  two keys, and the one did not meet a `fixed` value of the other. A
  schema's own checks compared them so too, and refused a schema for it: a
  simple type's restriction whose `enumeration` keeps the one of a base
  `enumeration` that has the other, or that restates a fixed bounding facet
  (`minInclusive`, …) in the other form, and a `fixed` value of an attribute
  or an element in a restriction, or of an attribute use, written in the
  other form than the one it must equal. They are now compared in the 1.0
  count, as the bounding facets and the `enumeration` of an atomic type
  already compared an instance's values. XSD 1.1 is unchanged. Every
  earlier release has the defect.
- In the compiled model of a named model group, a local element declaration
  without a type had `xs:anyType` in `resolved_particle_types` and on the
  declaration but no type (`None`) in `resolved_particles`; it is
  `xs:anyType` there too (Structures §3.3.2), and a declaration with an
  anonymous type has that type there too.
- Under XSD 1.1, an element a wildcard took, governed by a global
  declaration whose type derives from the element's ·locally declared type·,
  was accepted even where that type's `block` (or the schema's
  `blockDefault`) prohibits the derivation: with a local `a` of a type `B`
  that has `block="extension"` and a global `a` of a type extending `B`,
  `<r><a/><a x="y"/></r>` was valid, in the validator and in the generated
  tables. Structures 1.1 §3.4.4.2 clause 5 asks that the governing type be
  ·validly substitutable· for the locally declared type ·without limitation·,
  and §3.3.4.2 counts a complex type's own {prohibited substitutions} there
  ("the union of K and T.{prohibited substitutions}"). They now count. Every
  earlier release has the defect.
- After `xs:redefine` of a model group that references its original (`g` =
  (`g`, `b`)), the walks over a content model that look for its element
  declarations followed the reference back to the redefining group instead
  of the original, until a depth limit. So under XSD 1.1 an element a
  wildcard took did not get the ·locally declared type· the original's
  declaration gives it (`<r><a>1</a><b/><a>x</a></r>` was valid with `a` of
  `xs:int` in the original), in the validator and in the generated tables;
  and under both versions two declarations of `a` with different types, one
  in the original, were not reported as inconsistent, a restriction of a type
  whose content uses the group was refused for exceeding the nesting limit,
  and an all group in the original nested by the reference was not
  reported. Structures §4.2.4 (Individual Component Redefinition, clause 2):
  the self-reference resolves to the original definition. These walks now
  follow it as the content-model compiler does, and the content-model report
  (`inspect_content_model`) shows the original under the reference rather
  than a recursive reference. Every earlier release has the defect.
- Under XSD 1.1, a complex type with `mixed="true"` and no content model of
  its own (`<xs:complexType mixed="true"/>`, or with an empty sequence) did
  not get the schema's `<xs:defaultOpenContent appliesToEmpty="false">`:
  it was taken as empty, so `<t>x<o:z/>y</t>` was refused. Structures 1.1
  §3.4.2.3.3: with `mixed` true an empty explicit content becomes an empty
  sequence (clause 3.1.1), the explicit content type is mixed, not empty
  (clause 4.1.2), and the default open content applies (clause 5.2.1). It
  now does; so does an extension without content of its own over a base
  whose content type is mixed or element-only (clause 4.2.2: it takes the
  base's content type). Every earlier release has the defect.
- The attributes of schema documents were read as written where their types
  in the schema for schema documents collapse white space: a component
  `name=" Small"` was the name `" Small"` (so `xsi:type="t:Small"` found no
  type), `block=" #all "` and `namespace=" ##other "` were refused,
  `use=" required "`, `processContents=" lax "`, `mode=" suffix "` and
  `id=" x "` likewise, `targetNamespace=" urn:t "` was the namespace
  `" urn:t "`, and under XSD 1.1 `xpathDefaultNamespace=" ##targetNamespace "`
  was read as a URI (an unprefixed selector then missed every element, and a
  duplicate key went undetected). Structures §3.1.3: a property's value is
  the attribute's ·actual value·, normalized as its type says (Datatypes
  §4.3.6: collapse). The attributes of the XSD elements are now collapsed,
  except `value`, `fixed`, `default` (normalized by the type they are values
  of) and the XPath expressions `xpath` and `test`. A local element
  declaration's `form` was not checked at all (`form="bogus"` compiled); it
  is now `qualified` or `unqualified`, as an attribute declaration's is.
  Every earlier release has the defect.
- The names in an identity constraint's `selector` and `field` were read as
  Unicode letters and digits instead of XML's name characters: a field
  `@id&#x1680;` (U+1680 is a name character) was refused as a syntax error,
  and a selector naming `&#xAA;` (no name character) was accepted. Structures
  §3.11.6.2: the names are QNames and NCNames of Namespaces in XML. They are
  now read with XML 1.0 (fifth edition) `NameStartChar` and `NameChar`.
  Every earlier release has the defect.
- Without the `xsd11` feature, the pattern escapes `\i`, `\c`, `\I` and `\C`
  were read as ASCII classes, `\s` and `\S` as Unicode white space, and `.`
  as every character but line feed: `\i\c*` refused `été`, `\S+` refused
  `a:b&#x1680;`, and `a.b` accepted `a&#xD;b`. Datatypes §G.4.2.5: `\i` and
  `\c` are the name characters of XML (`NameStartChar`, `NameChar`), `\s` is
  `[#x20\t\n\r]` and `.` is `[^\n\r]`; the translation now writes those sets
  (XML 1.0 fifth edition's name characters, as the `xsd11` engine has them).
  On the W3C XML Schema 1.0 tests without `xsd11`, 8 valid documents that
  were refused are now accepted and 4 invalid ones now refused. The limits of
  that build's patterns are listed in `doc/IMPLEMENTATION_LIMITS.md`. Every
  earlier release has the defect.
- Under XSD 1.1, `<xs:list itemType="xs:anySimpleType"/>` compiled.
  So did `<xs:union memberTypes="xs:anySimpleType"/>`. Structures 1.1
  §3.16.6.2 clause 2.1: a list's {item type definition} "is not a special
  type definition"; clause 3.1: "D.{member type definitions} does not
  contain a special type definition". Such schemas are now refused with
  `cos-list-of-atomic` and `cos-union-memberTypes`, as `xs:anyAtomicType`
  already was. XSD 1.0 is unchanged. Every earlier release has the defect.
- A restriction of a list type (also as the simple content of a complex
  type) could set `whiteSpace` to `preserve` or `replace`: such a schema
  compiled, and the list was still read collapsed. Datatypes §4.3.6: "For
  all datatypes ·constructed· by ·list· the value of whiteSpace is collapse
  and cannot be changed by a schema author" (whiteSpace valid restriction,
  §4.3.6.4). Such schemas are now refused with `cos-st-restricts`. Every
  earlier release has the defect.
- A restriction of a list or union type whose base has `restriction` in its
  {final} (`final="restriction"`, `#all`, or `finalDefault`) compiled; for
  a list, the base's `final="list"` was checked instead. Structures
  §3.16.6.2 Derivation Valid (Restriction, Simple) clauses 2.2.2.2 and
  3.2.2.2: "B.{final} does not contain restriction". Such schemas are now
  refused with `cos-st-restricts`, and `final="list"` on a list type no
  longer stops its restriction. The same holds for a complex type's
  `<simpleContent>` restriction without a `<simpleType>` of its own, of any
  variety: it restricts the simple type of its base's content (§3.4.2.2), and
  compiled even when that type was final for restriction. Every earlier
  release has the defect.
- A local attribute declaration, in a complex type or an attribute group,
  could name a complex type as its `type` (`xs:anyType`, or a complex type
  with simple content): `<xs:attribute name="a" type="xs:anyType"/>` there
  compiled, while a global one was already refused. Structures §3.2.1: an
  attribute declaration's {type definition} is "A Simple Type Definition
  component" (§3.2.6.1 clause 1). Such schemas are now refused with
  `a-props-correct`. Every earlier release has the defect.
- A `fixed` value on a reference to an attribute declared without a type
  was compared with the declaration's `fixed` value after collapsing white
  space: `<xs:attribute ref="g" fixed=" x"/>` for a global
  `<xs:attribute name="g" fixed="x"/>` was accepted. Structures §3.5.6
  Attribute Use Correct clause 3 asks that the two values be identical; the
  declaration's type is `xs:anySimpleType` (§3.2.2.1), whose values are the
  literals as written (§3.1.4, the preserve case). Such schemas are now
  refused with `au-props-correct`. The uses an attribute group contributes
  were not checked against §3.5.6 at all (a `fixed="2"` on a reference to a
  declaration fixed at `1`, or a `default` on it, compiled there), nor was a
  local declaration's `default` or `fixed` in a group checked against its
  type (§3.2.6.1 clause 2: `type="xs:int" default="x"`); they now are, as in
  a complex type. The same holds under XSD 1.0 for an attribute of type
  `xs:ID` (or derived) with a `default` or `fixed` value, which compiled in
  a group; and a group no type used was not checked for two declarations of
  one name (§3.6.6 clause 2) or, under XSD 1.0, for two `xs:ID`
  attributes. Every earlier release has the defect.
- A complex type restriction could drop an attribute's type by declaring
  the attribute without one: with a base declaring `a` of `xs:int`, a
  restriction with `<xs:attribute name="a"/>` compiled, and `a="x"` was
  then valid for it. An attribute declaration without a type has
  `xs:anySimpleType` (Structures §3.2.2.1), which is not derived from
  `xs:int`; §3.4.6.3 Derivation Valid (Restriction, Complex) clause 4 asks
  that the restriction's type be validly substitutable for the base's. Such
  schemas are now refused with `derivation-ok-restriction`, and an
  attribute group that `xs:redefine` restricts in the same way with
  `src-redefine` (its clause 7.2.2 points to the same rule). Under XSD 1.1
  the same holds for a name a restriction further up prohibited (its
  ·locally declared type· is still the one the base declares): a type that
  extends or restricts such a restriction and declares the attribute again
  with a type not derived from the base's is now refused
  (`cos-ct-extends`, `derivation-ok-restriction`; §3.4.6.2 clause 1.6).
  Every earlier release has the defect.
- Under XSD 1.1, an attribute that an attribute wildcard takes, with a
  global declaration, was not checked against the type a base type declares
  for its name: with a base type declaring `t:a` of `xs:int` and a lax
  `xs:anyAttribute`, a restriction that prohibits `t:a`, and a global `t:a`
  of `xs:string`, `<e t:a="x"/>` was valid. Structures 1.1 §3.4.4.2
  (Element Locally Valid (Complex Type)) clause 5 asks of "each attribute
  information item in E.[attributes]" as of each child that its ·governing
  type definition· be "the same as, or … ·validly substitutable· for, the
  ·locally declared type·", here `xs:int`. Such elements are now invalid
  (`cvc-complex-type.5`); the tables leave such types to the validator. XSD
  1.0 has no such clause. Every earlier release has the defect.
- A substitution group member was taken in its head's place when a complex
  type between the member's type and the head's blocked a method of the
  derivation: with the head of type `TB`, `TE` extending `TB` with
  `block="extension"`, and a member of type `TEE` extending `TE`, the member
  was accepted. Structures §3.3.6.3 Substitution Group OK (Transitive)
  clause 2.3 also excludes "the {prohibited substitutions} … of any
  intermediate declared {type definition}s in the ·derivation· of
  M.{type definition} from H.{type definition}"; such members are now
  refused there, in the validator and in the tables. Every earlier release
  has the defect.
- A `pattern` on a union type was matched against the value with its white
  space collapsed, whichever member type took the value: for a restriction
  of `xs:string xs:int` with the pattern `\d+|[a-c]+`, `" abc"` and `"12 "`
  were valid. Datatypes §4.3.6: "the normalization behavior of ·union·
  types is controlled by the value of whiteSpace on that one of the ·basic
  members· against which the ·union· is successfully validated" — here
  `xs:string`, which keeps the spaces, so neither value matches. The
  pattern is now matched against the value as that member normalizes it,
  in the validator and in the tables (which answered `Valid` for both).
  Every earlier release has the defect.
- `block="restriction"` (also `#all`, and through `blockDefault`) did not
  block an `xsi:type` naming a list or union type, a restriction of a list
  or union type, or a member of a union: for an element of a list type `I`
  with `block="restriction"`, `<i xsi:type="I2">1 2</i>` with `I2` a
  restriction of `I` was valid, and so was `<u xsi:type="xs:int">1</u>` for
  an element of a union type. The same held in substitution groups (a
  member of type `xs:int` for a head of a union type with
  `final="restriction"` was accepted). Structures §3.16.6.3, Type Derivation
  OK (Simple): of the blocking keywords "only restriction is actually
  relevant", and with restriction in the set no simple type is validly
  derived from another (clause 2.1 governs every alternative of clause 2.2,
  a union's membership included). Such `xsi:type`s are now refused with
  `cvc-elt.4.3` and such substitution groups with `e-props-correct.4`;
  `list`, `union` and `extension` in a blocking set no longer stop a simple
  type's derivation. The same holds for a complex type with simple content
  toward `xs:anyType` (its simple base must be derived given the same set,
  §3.4.6.5 clause 2.3.2.2): `xsi:type` naming one on an element declared
  without a type and with `block="restriction"` was valid. And the
  membership clause's "{facets} … is empty" (clause 2.2.4.3) now reads a
  union restriction's {facets} with those it inherits: `xsi:type="xs:int"`
  on an element whose type restricts a patterned union without adding a
  facet of its own was valid. Every earlier release has the defect.
- A member of a member of a substitution group was kept out of the head's
  place by the head's `final`: with a head `h` of type `TB` and
  `final="extension"`, `m1` of type `TB` in `h`'s group and `m2` of type `TE`
  (an extension of `TB`) in `m1`'s, `<m2/>` was refused where `h` is
  expected. A head's {substitution group exclusions} limit its direct
  members (Structures §3.3.6.1 e-props-correct.4); Substitution Group OK
  (Transitive) (§3.3.6.3 clause 2.3) is decided by the head's {disallowed
  substitutions} and the types' {prohibited substitutions} only. Such
  members are now accepted, in the validator and in the tables. Every
  earlier release has the defect.
- The literals of an `xs:enumeration` on a type derived from `xs:QName` were
  not checked when the schema was compiled, except for the empty literal: a
  schema with `<xs:enumeration value="1abc"/>`, `"a:b:c"`, `":b"` or `"zz:b"`
  with `zz` bound nowhere compiled, and a literal of U+1680 alone (a name
  character, so a QName) was refused as empty. The same held for the
  enumerations of a simple content restriction of QName or NOTATION
  content, and for the QNames inside the literals of a list of QName and of
  a union with a QName member. Datatypes §4.3.5.5
  (enumeration valid restriction): "It is an ·error· if any member of
  {value} is not in the ·value space· of {base type definition}", and a
  QName literal maps to a value only as a QName whose prefix is bound where
  it is written (§3.3.18). Such schemas are now refused with
  `enumeration-valid-restriction`. Every earlier release has the defect.
- Schema documents were read as if any Unicode white space were XML white
  space: text such as `&#xA0;` or a literal U+3000 between the children of
  element-only content (`<xs:sequence>`, `<xs:complexType>`, …) and in a
  CDATA section there was taken as white space and accepted, and the
  QName-valued attributes (`type`, `ref`, `base`, `itemType`,
  `substitutionGroup`, `refer`), the lists `memberTypes`, `namespace`,
  `notNamespace` and `notQName`, the derivation sets `block`, `final`,
  `blockDefault` and `finalDefault`, and the `vc:typeAvailable` family were
  trimmed or split at it: `type="&#xA0;xs:string"` named `xs:string`,
  `type="&#x1680;xs:string"` used the prefix `xs` (U+1680 is a name
  character, so the prefix is `&#x1680;xs`), `block="extension&#xA0;restriction"`
  was two methods, and `namespace="urn:a&#xA0;urn:b"` allowed `urn:a`. XML 1.0
  §2.3 `S` and Datatypes §4.3.6 (`whiteSpace` collapse) name four
  characters, #x20, #x9, #xA and #xD; such schema documents are now refused
  (`sch-props-correct`, `src-qname`, `src-resolve`), and a namespace list
  is separated by those four only (a CDATA section in an XML 1.1 schema
  document has its line ends normalized first, as text has). With this,
  the values of those QName-valued attributes and the items of `notQName`
  are checked as QNames — a prefix and a local part that are NCNames
  (Datatypes §3.3.18): `type="xs:1bad"` was accepted by an XSD 1.0 set
  where the declaration was not used, and `notQName="1abc"` always; both
  are now refused. Every earlier release has the defect.
- `xsi:type` values, `xs:QName` and `xs:NOTATION` values (in element
  content, in attributes, as list items and union members, and as the
  literals of their enumerations), `xsi:schemaLocation`,
  `xsi:noNamespaceSchemaLocation` and `xml:base` were trimmed or split at
  any Unicode white space, where XML Schema's white space is the four
  characters #x20, #x9, #xA and #xD (Datatypes §4.3.6, `whiteSpace`
  collapse). U+1680 is a name character, so `xsi:type="t:T&#x1680;"` named
  the type `T` instead of `T&#x1680;`, `<q>&#x1680;a:b</q>` was read with
  the prefix `a` instead of `&#x1680;a` (and accepted where only `a` is
  bound), `a="&#x1680;:b"` was accepted as having nothing to resolve, and
  `xsi:schemaLocation="urn:x&#xA0;x.xsd"` was read as two URIs. The public
  `parse_qname` and `parse_qname_with_snapshot`, XPath's reading of a
  lexical QName (`resolve-QName`, `QName`), and the `NMTOKENS`, `IDREFS` and
  `ENTITIES` validators of `VALIDATOR_REGISTRY` (`a&#xA0;b` was two
  `NMTOKEN`s) now trim and split at those four characters only. Every
  earlier release has the defect.
- A `dateTime` or `dateTimeStamp` value that ends the last day of the
  largest year the validator holds, `2147483647-12-31T24:00:00`, was read as
  the first instant of the year `-2147483648`: a release build accepted it
  under `<xs:maxInclusive value="2000-01-01T00:00:00"/>`, as equal to a
  `fixed` value or an enumeration of `-2147483648-01-01T00:00:00` and as a
  duplicate of that value in a key, and a debug build panicked (also through
  an XPath cast in an assertion, and through a generated module's
  `validate`). Datatypes 1.1 §3.3.7.2: a time of `24:00:00` is the first
  instant of the next day, whose year here is past the years the validator
  holds; the value is now refused as a larger year
  (`2147483648-01-01T00:00:00`) already was, with `cvc-datatype-valid` (an
  XPath cast raises `FODT0001`), and a schema that writes it as a facet, an
  enumeration or a value constraint is refused. Every earlier release has the defect.
- Without the `xsd11` feature, a pattern facet accepted a value when one
  branch of a `|` outside parentheses matched its start or its end, and read
  `^` and `$` as anchors: `\d{5}|\d{5}-\d{4}` accepted `12345-67`, `123456`
  and `x12345-6789`, `a|ab` accepted `abc`, and `^[A-Z]{2}$` accepted `AB`
  (the pattern is `^`, two capital letters, `$`). Documents that were valid in
  that build can now be invalid; a few go the other way (`abc$` now accepts
  the value `abc$`). A pattern matches the whole value against the whole
  regular expression, all its branches together (XSD 1.0 Part 2 Appendix F:
  "\[1\] regExp ::= branch ( '|' branch )*", "the regular expression language
  defined here implicitly anchors all regular expressions at the head and
  tail"), and `^` and `$` outside a character class are normal characters
  ("\[10\] Char ::= \[^.\\?*+()|#x5B#x5D\]"; XSD 1.1 Appendix G alike), as the
  build with `xsd11` reads them. The two engines still differ on some atoms:
  `\i`, `\c` and their complements (ASCII in the translation, the XML name
  characters with `xsd11`), `\s` and `\S`, `.`, and under XSD 1.1 `\w` and
  `\W`. With the whole value matched these differences show in more values:
  `\c+|-` used to accept `Müller` because its first letter matched, and now
  refuses it there. Under `RegexCompat::LenientMs` `^` and `$` stay anchors
  and the whole value is matched too. Every earlier release has the defect.
- `xs:base64Binary` accepts Base64 with white space between its characters,
  so a value wrapped in lines is valid. Datatypes §3.3.16.2 allows a space
  after each character but the last (`B64 ::= B64char #x20?`) and the type's
  whiteSpace is `collapse`: "Any string compatible with either RFC can occur
  in an element or attribute validated by this type". Every earlier release
  rejected such a value (`Invalid symbol 32`); a value on one line, with white
  space only around it, was always accepted. What the grammar excludes is
  still invalid: a number of characters that is not a multiple of four, `=`
  before the end, a last character with unused bits set, any other character.
  The octets, and so `length`, `enumeration`, `fixed` and identity
  constraints, do not depend on the spaces; a `pattern` sees them.
- Line ends inside a CDATA section are normalized as they are in text (XML
  1.0 and XML 1.1 §2.11, by the document's version): CR LF and a lone CR
  become LF, and in an XML 1.1 document so do U+0085, U+2028 and CR U+0085.
  A section holding `a`, CR, LF, `b` holds `a`, LF, `b`. The streaming
  readers (`drive_quick_xml` and its variants), the typed document builder
  and the document buffer (`BufferDocument`) kept the line ends as written:
  a value with the pattern `a\nb` was refused, and `length` counted one
  character more for each CR LF. Values checked by `length` now count one
  character less per CR LF, and the text a `ValidationEventHandler` receives
  in `on_text` for such a section, like the text node a `BufferDocument`
  builds from it, holds LF. A section without a line end to translate is read
  as before, without a copy. The navigator over a roxmltree tree already
  normalized CR LF and CR; roxmltree reads an XML 1.1 document as XML 1.0
  and keeps U+0085 and U+2028, in text, CDATA sections and attribute values
  (see [Implementation Limits](doc/IMPLEMENTATION_LIMITS.md)). Every earlier
  release has the defect.
- White space in a CDATA section is character content, and an element whose
  content type is empty (for example a complex type without content, with
  attributes only, or whose particle has `minOccurs="0" maxOccurs="0"`)
  takes none:
  `<doc><![CDATA[ ]]></doc>` is invalid there, as `<doc> </doc>` already was
  (XSD 1.0 cvc-complex-type clause 2.1; Structures 1.1 §3.4.4.2 clause 1.1:
  "E has no character or element information item [children]"). The
  streaming reader (`drive_quick_xml` and its variants, and the typed
  document builder) accepted it; the navigator drivers refused it. Documents
  that were valid become invalid; every earlier release has the defect.
  `ValidationRuntime::validate_text` now reports `cvc-complex-type.2.1` for
  white space under an empty content type, as `validate_whitespace` does; an
  empty CDATA section adds no character and is no error there.
- Element-only content takes XML white space only (#x20, #x9, #xD, #xA).
  Structures 1.1 §3.4.4.2 clause 1.3 allows no character information item
  "other than those whose [character code] is defined as a white space in
  [XML 1.1]", and XSD 1.0 cvc-complex-type clause 2.3 says the same with
  [XML 1.0 (Second Edition)]. Any other white space of Unicode, for example a
  no-break space, U+3000, U+2028 or U+0085, between child elements (as text,
  as a character reference or in a CDATA section) makes the document invalid;
  it was taken for white space, in every reader. In a nilled element such a
  character is now refused as any other character is (cvc-elt clause 3.2.1);
  the streaming readers and the typed document builder accepted it in a CDATA
  section. Documents that were valid become invalid; every earlier release
  has the defect. In an XML 1.1 document a literal U+0085 or U+2028 is a line
  end and becomes #xA first (XML 1.1 §2.11), in text and in CDATA sections,
  so it is still white space there; written as a character reference it is
  not. The navigator over a roxmltree tree reads an XML 1.1 document as XML
  1.0, so over it the literal ones are refused too (see
  [Implementation Limits](doc/IMPLEMENTATION_LIMITS.md)).
  `ValidationRuntime::validate_whitespace` now validates text that holds any
  other character as `validate_text` does, and `TextKind::Whitespace` is
  reported to a `ValidationEventHandler` for text of XML white space only.
- A nilled element (`xsi:nil="true"`) has no character children, white space
  included, whatever its content type (XSD 1.0 cvc-elt clause 3.2.1;
  Structures 1.1 §3.3.4.3 clause 3.2.3.1: "E has no character or element
  information item [children]"): `<doc xsi:nil="true"> </doc>` is invalid for
  an element with element-only content too, and white space in a CDATA section
  inside a nilled `xs:string` is refused by the streaming readers as by the
  navigators. Both were accepted. Documents that were valid become invalid;
  every earlier release has the defect. An empty CDATA section, a comment or a
  processing instruction is still no character. For a nilled element
  `validate_text` and `validate_whitespace` report `cvc-elt.3.2.1` for any
  character, and no content-type error: `cvc-complex-type.2.1` (empty
  content) and `cvc-complex-type.2.3` (element-only content) were reported
  for such characters besides `cvc-elt.3.2.1`, or, for white space in empty
  content, instead of it.
- An `xsi:nil` value with white space around it (`xsi:nil=" true "`, or a
  tab or line end before or after it) nils the element: the attribute is an
  `xs:boolean`, whose white space is collapsed (Datatypes §3.3.2). The value
  was compared as written, so such an element was not nilled and its content
  was checked against its type: `<doc xsi:nil=" true "/>` was refused where
  the type requires a child, and a child or a `fixed` value was taken.
  Documents that were invalid become valid and the other way round; every
  earlier release has the defect.
- A `fixed` value of a type whose values can be `xs:QName`s (also a union
  with such a member type, or a list of one) is compared with the instance by
  value, the literal read with the namespace bindings of its declaration
  (Structures §3.3.4.3 clause 5.2.2.2.2, §3.2.4.3 clause 4). The comparison
  used to accept equal spellings first, and read the literal without those
  bindings when the instance held no QName. For a union of a QName
  enumeration and `xs:string`, with `fixed="q:k"`: an instance `q:k` that is
  the other kind of value (a QName where the fixed value is the string, or
  the string where it is a QName) was accepted and is now rejected
  (`cvc-attribute.4`, `cvc-elt.5.2.2`); with `xs:token` as the member type,
  ` q:k ` with white space was rejected though it is the fixed token, and is
  now accepted. XSD 1.0 compares an element with the canonical form of the
  value, as before; under a union it now normalizes that form with the white
  space of the member type the element's value was read as, where it used to
  validate the form against the members again, without bindings (seen under
  an `xsi:type`: a fixed string ` q:k ` rejected, `q:k` accepted). A list
  with a QName and a date/time member whose seconds have more fraction digits
  than a value holds is compared with the seconds as written for an attribute
  too. A typed document (`xsd11`) gives a value of such a union the white
  space of the member type the run read it as: a string member keeps its
  spaces, a QName member written with another prefix loses them.
- Schema: an attribute use, or a restriction, that repeats the `fixed` value
  of a type with QName values is compared with the declaration's value, each
  literal read with the bindings where it is written (Attribute Use
  Properties Correct, Structures §3.5.6 clause 2). `fixed="q:k"` on a use
  that binds `q` to another namespace, making it the string member of a union
  where the declaration has the QName, was accepted and is now an error
  (`au-props-correct`).
- XSD 1.1: one validation run has one current dateTime (Structures §3.13.4.2
  clause 6: "The current dateTime is ·implementation-defined·, but is
  constant during an ·assessment· episode"). Every assertion (`xs:assert`, an
  `xs:assertion` facet of an attribute's, an element's, a list item's or a
  union member's type) and every type alternative of a run reports the run's
  instant — the host's, or the system clock read the first time one of them
  asks for it — where each used to read the clock for itself. The
  assertion's data model no longer validates a value again with another
  clock either: it files the ids and idrefs the run accepted, gives a value
  of a union whose assertions read the current dateTime the whitespace of
  the member the run took, and computes the typed values it needs (`$value`,
  `fn:data`, also of the nodes `fn:id` and `fn:idref` return) with the run's
  instant. So a verdict no longer depends on how fast the document arrives:
  an `xs:ID` type with an assertion valid until a deadline, read with a pause
  past the deadline between two ids, used to accept both ids and then fail
  `exists(id('one')) and exists(id('foo'))`. A typed build
  (`build_typed_document_with`, or a `TypedBuilderHandler` driven with
  `drive_quick_xml_with`) holds what its run found — ids, such a union's
  whitespace, defaulted attributes — with or without
  `BUILD_PSVI_TYPED_VALUES`.
- XSD 1.1: a schema set's own literals — an enumeration's values, a value
  constraint's {value}, the literals of its schema-time checks — are read at
  one instant of the set's own (the system clock, read the first time one of
  them needs it), so that a literal whose type's assertion reads the current
  dateTime has one value per schema set. It used to be read again on each use
  with the system clock: an enumeration of a simple content restriction of a
  union, or a `fixed` value checked under the declared type and under an
  `xsi:type`, could give two verdicts for one schema set and one instant.
  For a type one of whose `xs:assertion` facets calls `fn:current-dateTime`,
  `fn:current-date` or `fn:current-time` — and for no other type — a `fixed`
  value is compared by value with the {value} the schema set recorded, read
  with the bindings of its declaration, and an empty element takes the
  {lexical form} the schema set recorded (Structures §3.3.5.4 clause 1.1),
  as a defaulted attribute does. Value constraints of every other type are
  handled as before, whatever XPath expressions the schema set has.
- XSD 1.1 and XPath (`xsd11`): under the `i` flag (`fn:matches`, `fn:replace`,
  `fn:tokenize`), a repetition followed by a literal no longer rejects matches:
  `fn:matches("file.XML", ".*\.xml", "i")` is true, and so are `.*1` on "a1"
  and `\S+@\S+` on "a@b" (regexml-fork 0.4).
- With `xsd11`, a pattern (`xs:pattern` or an XPath regular expression) whose
  repetition counts are near the largest `usize` (`(ab){1,9223372036854775807}`)
  no longer gives wrong answers or panics (regexml-fork 0.4).
- Without the `xsd11` feature, a character class of a pattern means what XSD
  says where the `regex` crate's class syntax reads it otherwise, as the
  `xsd11` build always did:
  - a class or subtrahend that starts with `:` is a class of characters, not an
    ASCII class: `[a-z-[:^alpha:]]` is a–z without `:`, `^`, `a`, `l`, `p` and
    `h` (it matched all of a–z), and `[a-z-[:alpha:]]` matches `b` (it matched
    nothing);
  - `&` and `~` in a class are characters: `[a&&b]` matches `a`, `&` and `b`
    (it was an empty intersection), and `[a~~b]` matches `~` too;
  - a class with two hyphens in a row that are not a hyphen before a
    subtraction (`[a--b]`, `[--a]`), a `[` inside a class that does not start a
    subtraction (`[a[b]]`, `[[:alpha:]]`), or anything after a subtraction's
    subtrahend (`[a-z-[b]c]`) is an invalid pattern, as in the `xsd11` build
    (the `regex` crate read them as a set difference, a union and a union).
  `regex_convert::convert_xml_pattern` writes these forms out the same way.
- Values that were accepted are now rejected: `xs:integer`,
  `xs:nonNegativeInteger`, `xs:positiveInteger`, `xs:nonPositiveInteger`,
  `xs:negativeInteger` and the types restricting them took `_` between or after
  the digits (`1_000`, `1_`, `10_000_000`, `-1_0`) and read it as the number
  without it. This affected element and attribute values, `default` and
  `fixed` values, facet values, the XPath casts and constructor functions to
  every integer type (`xs:long('1_000')` too), and
  `TypeConverter::to_integer`. Datatypes 1.1 §3.4.13.1: "a finite-length
  sequence of one or more decimal digits (#x30-#x39) with an optional leading
  sign".
- Values that were accepted are now rejected: an `xs:time`, `xs:dateTime` or
  `xs:dateTimeStamp` of hour 24 with a fraction of more than 28 digits that are
  not all zero (`24:00:00.00000000000000000000000000001`). The end of the day
  is `24:00:00` with zeros only after the point (Datatypes 1.1 §D.2.2,
  `endOfDayFrag`), however many there are. Valid values whose seconds have
  more digits than the typed value holds still give the `xs-seconds-capacity`
  warning.
- Values that were accepted are now rejected: the XPath casts and constructor
  functions from `xs:string` or `xs:untypedAtomic` to the numeric types,
  `xs:boolean`, the date, time and duration types, `xs:hexBinary` and
  `xs:base64Binary` removed any Unicode white space around the value
  (U+00A0, U+3000, U+2028, U+0085, …), so `xs:integer` of a no-break space
  and `1` was 1. Only
  the XML white space #x20, #x9, #xD, #xA is removed now, as the `collapse`
  white space normalization says (F&O 1.0 §17.1.1). A cast to `xs:anyURI`
  keeps such characters in the value instead of dropping them. The same holds
  for `TypeConverter::to_integer`, `to_decimal` and `to_double`.
- Values that were accepted are now rejected: `TypeConverter::to_double` read
  an `xs:untypedAtomic` as Rust's `f64` parser does (`inf`, `infinity`, `nan`
  in any case); it now reads the `xs:double` lexical space (`INF`, `-INF`,
  `NaN`, or a numeral). `XPathEvaluator::run_number` gives `NaN` for a string
  or node result that is not an `xs:double` lexical form, as `fn:number` does
  (it gave infinity for `inf` and `Infinity`), and 1 and 0 for `true()` and
  `false()` (it gave `NaN`).
- `TypeConverter::to_integer` (and `TypeConverter::cast` to `xs:integer`) of an
  `xs:float` or `xs:double` beyond the range of `i64` gives the exact integral
  part (`1e20` is 100000000000000000000); it gave ±9223372036854775807.
- Schemas that were accepted are now rejected: a `length`, `minLength`,
  `maxLength`, `totalDigits` or `fractionDigits` value with two signs (`++5`)
  or with white space other than #x20, #x9, #xD, #xA around it.
  The other way round, `minOccurs` and `maxOccurs` now accept XML white space
  around the value (`minOccurs=" 1 "`, `maxOccurs=" unbounded "`) and a `+`
  before a number beyond `u32` (`maxOccurs="+79228162514264337593543950335"`),
  as `xs:nonNegativeInteger` does; they were schema errors.
- `vc:minVersion` and `vc:maxVersion` are `xs:decimal` values compared with
  the processor's version exactly (Structures §4.2.2): they were read as `f64`,
  so `vc:minVersion="1.1000000000000000001"` kept the element under XSD 1.1.
  Schemas that were accepted are now rejected under XSD 1.1: a value that is
  not an `xs:decimal` lexical form (`inf`, `NaN`, `1e0`) is a schema error;
  under XSD 1.0 such a value is ignored (`inf` and `NaN` excluded the element).
- An element whose `vc:maxVersion` equals the processor's version is now
  ignored; it was kept. Structures §4.2.2: "If V is less than the value of
  vc:minVersion, or if V is greater than or equal to the value of
  vc:maxVersion, then the element on which the attribute appears is to be
  ignored". Under XSD 1.1 a declaration marked `vc:maxVersion="1.1"` and its
  replacement marked `vc:minVersion="1.1"` were both kept, a duplicate
  declaration; now only the second is. Under XSD 1.0 `vc:maxVersion="1.0"`
  now removes the element.
- Without the `xsd11` feature, under XSD 1.0, a complex type that extends a
  type whose content is an empty `xs:all` (`<xs:all/>`, also with
  `minOccurs="0"`) by a reference to a named `xs:all` group made the group's
  elements optional and let one stand in for another, so instances that leave
  out a required element were accepted: `<doc/>` for W3C `mgZ003` and
  `mgO007`, `<doc><e1/><e1/></doc>` for a group of `e1` and `e2`. XSD 1.0
  §3.4.2 (clause 3.2.2: "If the type definition ·resolved· to by the ·actual
  value· of the base [attribute] has a {content type} of empty, then a pair
  as per clause 3.1.2 above"): the content type is the group, each element as
  often as the group declares it. The build with `xsd11`, and XSD 1.1 in
  either build, compiled it so; every earlier release has the defect.
- A particle with `minOccurs="0" maxOccurs="0"` takes part in neither Unique
  Particle Attribution nor Element Declarations Consistent: such an
  `<element>`, `<group ref>`, `<all>`, `<choice>`, `<sequence>` or `<any>`
  "corresponds to no component at all" (Structures §3.3.2, §3.7.2, §3.8.2,
  §3.10.2). Schemas that were refused are now accepted, in every build and
  under both versions: an `xs:all` with such an `e1` beside a live `e1`, or
  beside a live element whose substitution group it belongs to ("UPA
  violation"); a content model of any compositor, also through a group
  reference, a nested compositor or an extension, with such a declaration of
  `e1` whose type differs from a live `e1`'s (`cos-element-consistent`); under
  XSD 1.1, an `xs:all` with such a wildcard beside a wildcard it overlaps.
  With the `xsd11` feature the type-table rules of Element Declarations
  Consistent (`xs:alternative`, §3.8.6.3) leave such elements and wildcards
  out too, so a restriction that forbids by `maxOccurs="0"` an `e1` that has a
  type table in the base is accepted. A model group definition that is
  referenced only from such a particle, by a reference with
  `minOccurs="0" maxOccurs="0"` or from inside a compositor with it, is still
  checked for Element Declarations Consistent on its own. `maxOccurs="0"` with
  the default `minOccurs` is still an error (`p-props-correct`).
- XSD 1.1 (`xsd11`): an element matched by a lax or strict wildcard is checked
  against the type of a declaration of its name that the content model
  contains (cvc-complex-type clause 5, Structures §3.4.4.1), and a declaration
  in a particle with `minOccurs="0" maxOccurs="0"` is contained nowhere: it no
  longer counts. Documents that were invalid are now valid. With `<xs:element
  name="e1" type="xs:int" minOccurs="0" maxOccurs="0"/>` beside `<xs:any
  processContents="lax"/>` and a global `e1` of type `xs:string`, `<e1>x</e1>`
  was refused (`cvc-complex-type.5`); beside a live `e1` of type `xs:string`
  the verdict depended on which of the two declarations came first.
- Element Declarations Consistent (Structures §3.8.6.3) is checked for every
  model group definition on its own, whether a content model references it or
  not: a group whose two `e1` declarations have different types is refused
  (`cos-element-consistent`) when no type uses it too, and with the `xsd11`
  feature, under XSD 1.1, so is a group that breaks the type-table rule.
  Schemas that were accepted are now refused; every earlier release accepted
  them.
- With the `xsd11` feature, an XSD 1.0 schema with a wildcard inside `xs:all`
  is refused for the XSD 1.0 reason (`cos-all-limited`), as without the
  feature. The XSD 1.1 check of a restriction of an all group that keeps a
  wildcard admitting a removed element's name (W3C `wild069`) ran for XSD 1.0
  schema sets too: it named `cos-element-consistent` there, and
  `load_and_process_schema` without inline types assembled refused such a
  schema that the build without the feature accepts at that stage. It now runs
  for XSD 1.1 schema sets only.
- Under XSD 1.0 the {content type} of an extension is decided once, as §3.4.2
  says, for the derivation checks and the content model alike, and All Group
  Limited is applied to it. A base whose content is an empty `<xs:sequence/>`,
  `<xs:all/>` or `<xs:choice minOccurs="0"/>`, or a particle with
  `minOccurs="0" maxOccurs="0"`, has an empty content type (clauses 2.1.2,
  2.1.3), so an extension's own content is its content type (clause 3.2.2), an
  all group with each element as often as the group says. Before, over an
  empty `<xs:sequence/>` or `<xs:choice minOccurs="0"/>`, a reference to an all
  group made its elements optional (`<doc/>` was valid for a required `e1`)
  and, in a group of two or more, let one stand in for another
  (`<doc><e1/><e1/></doc>` was valid for a required `e1` and `e2`); an inline
  `<xs:all>` over `<xs:sequence/>`, `<xs:all/>` or a particle with
  `minOccurs="0" maxOccurs="0"`, an inline `<xs:choice>` over `<xs:all/>`, and
  a mixed extension of an empty `<xs:sequence/>` or `<xs:all/>` were refused.
  An extension that puts an all group into the sequence of clause 3.2.3 is
  now refused, where it was accepted: an all group, inline or referenced,
  extended by a non-empty sequence; a reference to an all group extended by
  one; a reference to an all group extending a base that references an empty
  all group, a mixed empty base, a base `<xs:choice/>` with the default
  `minOccurs`, or a sequence; and a mixed extension without content of its
  own (attributes only, or a particle with `minOccurs="0" maxOccurs="0"`) of
  a mixed type whose content is an all group, as its effective content is an
  empty sequence (clause 2.1.4), not empty (XSD 1.1 accepts this one,
  §3.4.2.3.3 clause 4.2.3.1). An all group extended by a particle with
  `minOccurs="0" maxOccurs="0"` that holds a defaulted element keeps the
  base's content type (clause 3.2.1); every element of the group was
  optional. Under XSD 1.1 an inline `<xs:all>` over an empty `<xs:sequence/>`
  or `<xs:choice minOccurs="0"/>` or over a particle with `minOccurs="0"
  maxOccurs="0"`, and an inline `<xs:choice>` over `<xs:all/>`, are accepted
  too (§3.4.2.3.3 clause 4.2.1); they were refused.
- Under XSD 1.0 a complex type whose content is an empty `<xs:sequence/>`,
  `<xs:all/>` or `<xs:choice minOccurs="0"/>`, and that is not mixed, has
  empty content (§3.4.2 clauses 2.1.2, 2.1.3, 2.1.5), as a type without
  content has, so white space in such an element is invalid (cvc-complex-type
  clause 2.1); it was read as element-only content and accepted. An extension
  whose own content is such an empty compositor keeps the base's content type
  (clause 3.2.1), so it is empty over an empty base. Such an element's typed
  value is the empty sequence (XPath `data()` gave FOTY0012), and
  `inspect_content_model` reports `ContentType::Empty` for its type
  (`SourceView::content_type`; it said `ElementOnly`);
  `SchemaValidator::describe_content_model` describes a model compiled on
  demand, as for every type with empty content. Under XSD 1.1 these types
  were read so already.
- Under XSD 1.1 the placement of an all group in an extension follows the
  base particle of §3.4.2.3.3 clause 4.2.3, with All Group Limited
  (§3.8.6.1): an all group reached through `<xs:group ref>` is placed as one
  written inline is; and a base without a particle, or whose particle is
  explicitly empty (an empty `<xs:sequence/>` or `<xs:all/>`, an empty
  `<xs:choice minOccurs="0"/>`, or `minOccurs="0" maxOccurs="0"`), has the
  empty sequence of clause 3.1.1 (mixed) or 6.2 (open content) as its base
  particle, no all group. Now refused, as clause 4.2.3.3 puts an all group
  into a sequence: an all group, inline or referenced, extending a mixed base
  without a particle (attributes only too), an empty base with
  `<xs:openContent>`, or a mixed base of such an explicitly empty particle; a
  reference to an all group extending a base `<xs:choice/>` with the default
  `minOccurs`, a mixed empty `<xs:sequence/>`, an empty `<xs:sequence/>` with
  `<xs:openContent>`, or a sequence with an optional element; and a base that
  references an empty all group extended by a choice or a sequence. These
  were accepted; over the mixed, open or optional bases every instance tried
  was valid, `<doc/>` and `<doc><e1/><e1/></doc>` for a required `e1`
  included. Now accepted: a mixed base `<xs:all/>`, or a mixed base whose
  `<xs:all>` has `minOccurs="0" maxOccurs="0"`, extended by a choice, which
  was refused; and, with the `xsd11` feature, a base that references an all
  group extended by an inline `<xs:all>`, the two groups merged (clause
  4.2.3.2), which was refused. Without the feature the merging matcher is not
  compiled, so a merge through a reference is refused there: an inline all
  group extended by a reference to one was accepted with the groups'
  constraints lost.
- Derivation Valid (Extension) compares the content types of an extension and
  its base (cos-ct-extends clause 1.4: a base whose content type is empty
  takes any extension, otherwise "Both {content type}s must be mixed or both
  must be element-only"), not the types' own `mixed` flags, and so does the
  check that a mixed restriction has a mixed base. Now refused: a base
  `<xs:complexType mixed="true"/>`, whose content type is mixed with an empty
  sequence, extended by an element-only sequence or choice; an element-only
  extension of a type that has a mixed content type from its own base without
  adding content; under XSD 1.0 an element-only extension of a type whose
  simple content comes through a `<complexContent>` extension without content
  (clause 1.4.1 takes the same simple content only); and under XSD 1.1 a mixed
  extension of `<xs:complexType/>` that a `<xs:defaultOpenContent
  appliesToEmpty="true">` makes element-only (§3.4.2.3.3 clause 6.2). Now
  accepted: a mixed extension, or a mixed restriction, of a type whose mixed
  content type comes from its own base; and under XSD 1.1, as under XSD 1.0,
  a mixed extension of a base whose particle is explicitly empty
  (`<xs:sequence/>`, `<xs:choice minOccurs="0"/>`, a compositor with
  `maxOccurs="0"`). Under XSD 1.1 an extension that adds only open content
  (its own `<xs:openContent>`, or a `<xs:defaultOpenContent
  appliesToEmpty="true">`) keeps the mixed content type of its base
  (clauses 4.2.2 and 6.2): text in it was refused and is now valid, and its
  content type in the PSVI is mixed, so in a typed document such an element
  has its text as typed value rather than none. A `default` or `fixed` value
  follows the content type as well (Element Default Valid (Immediate)): it is
  accepted on an element whose type extends a mixed type, or a type with
  simple content, without content of its own (clause 2.1: "its {content type}
  must be a simple type definition or mixed"; the value is checked against
  that simple content, facets included), and refused on mixed content whose
  particle is not emptiable (XSD 1.0 clause 2.2.2, Structures 1.1 clause
  2.2), which was accepted. Under XSD 1.0 it is refused too where the simple
  content of a complex type is or derives from `xs:ID` (Element Declaration
  Properties Correct: "the {type definition} or {type definition}'s {content
  type}"), which was accepted. Schemas that were accepted are now refused,
  some refused ones are accepted, and documents that were invalid become
  valid; every earlier release has the defect.
- The simple type of a complex type's simple content is read to the end of
  the type's derivation chain, and through the `<xs:simpleType>` child of a
  `<xs:simpleContent>` restriction where there is one (Structures 1.1
  §3.4.2.2 clause 1.1, XSD 1.0 §3.4.2: that type, not the base's, is what the
  content type restricts). The rules that read it gave up after 50 types and
  looked at the base only:
  - XSD 1.0, Element Declaration Properties Correct clause 5 ("If the {type
    definition} or {type definition}'s {content type} is or is derived from
    ID then there must not be a {value constraint}"): a `default` or `fixed`
    value was accepted where a restriction's inline `<xs:simpleType>`
    derives from `xs:ID` over other content (`xs:string`, a mixed base), and
    at the end of a chain of more than 50 types over `xs:ID` content. Both
    are now refused. The error of this rule names the constraint
    `e-props-correct.5`; it said `e-props-correct.4`, which is the clause on
    substitution groups and stays the name of that check.
  - Derivation Valid (Restriction, Complex), XSD 1.0 clause 5.2.2.1,
    Structures 1.1 clause 2.2.2.1: the inline `<xs:simpleType>` of a
    restriction must be derived from the simple type of the base's content.
    Only the varieties were compared, and against the type at the root of
    the base's chain: a restriction of `xs:int` content by an inline
    restriction of `xs:string` was accepted (and `<doc>x</doc>` was valid),
    as was an inline type that is derived from the root of the chain but not
    from the base's own inline type. Such schemas are now refused under
    both versions.
  - The facets of a restriction over a base whose own inline type is, say,
    a restriction of `xs:string` on top of `xs:anySimpleType` content were
    refused as not applicable to `xs:anySimpleType`; they are now accepted
    and applied.
  - XSD 1.0: a value constraint on an element whose type has the simple
    content of a restriction with an inline type through a mixed
    `<xs:complexContent>` extension is checked against that inline type; a
    value outside it was accepted.

  Every earlier release has these.
- Without the `xsd11` feature, an XSD 1.1 schema set refuses every extension
  that merges two all groups (Structures 1.1 §3.4.2.3.3 clause 4.2.3.2),
  written inline or through group references, with a
  `SchemaError::FeatureError` that names the feature: the merging matcher is
  compiled with the feature only, and without it the merged group was
  validated without the all groups' constraints (`<doc/>` was valid for
  required elements). Earlier releases accepted most such schemas in that
  build. Nothing changes with the feature or under XSD 1.0.
- Without the `xsd11` feature, an XSD 1.1 schema set keeps the all group of a
  base type under an extension whose own `<xs:sequence>`, `<xs:choice>` or
  `<xs:all>` has `maxOccurs="0"` and holds an element with a `default` or
  `fixed` value. Such an extension has no content of its own (Structures 1.1
  §3.4.2.3.3 clause 2.1.4) and its content type is its base's (clause 4.2.2),
  but the kept group was taken for content, and the base's all group was then
  validated without its constraints: for a base `<xs:all>` of two required
  elements, `<doc/>`, one of the two alone, and one of them twice were valid,
  for the validator and for a validation plan. They are now invalid, as they
  are with the feature and under XSD 1.0. In the same build an `<xs:all
  minOccurs="0" maxOccurs="0">` there whose members use XSD 1.1 (a member
  with `maxOccurs` above 1) was refused and is now accepted. With the feature,
  one schema that was accepted is now refused, as it already was over every
  other base: a `<xs:group ref>` that resolves to no group, inside such a
  `maxOccurs="0"` group in an extension of an all-group base. Every earlier
  release has the defect.
- A type at the end of a long derivation chain is read as its whole chain
  defines it. Walks along a chain of types stopped after a fixed number of
  links (64 or 100) and then answered as if the chain had ended there:
  - A simple type 100 or more restrictions away from its built-in datatype
    was validated as no datatype at all: every value was valid (`<doc>x</doc>`
    for a chain over `xs:int`), also as a list's item type or a union's
    member type; a `default` outside the type was accepted; its values were
    not entered in the ID/IDREF table (one `xs:ID` twice, an `xs:IDREF` to no
    ID were valid); and `fixed` values, the fields of identity constraints
    and XSD 1.1 assertions read the value as a string (`01` was not the
    `fixed` value `1`, two fields `1` and `01` were not one key).
  - A facet of a type more than 100 links up was not applied: three items
    were valid under a list's `maxLength` of 2, and a restriction at the end
    of the chain could widen such a facet.
  - From about 64 links, a facet that does not apply to the chain's datatype
    was accepted, as was a `<xs:simpleContent>` restriction that widens a
    bound of its base's content; from about 100, an enumeration written with
    white space on a restriction of such a complex type matched no document,
    and Element Declarations Consistent did not reach the particle of a base
    more than 100 extensions away (one element name with two types was
    accepted).
  - An XPath cast or constructor to a schema type more than 256 links from
    its built-in datatype was not found.

  The default nesting limit (`SchemaSet::max_depth`, 128) refuses longer
  chains, so by default chains of about 64 to 127 types were affected, and
  every longer one where a caller raised the limit. The walks now run to the
  end of the chain, with no work added per validated value. A simple type
  that is derived from no built-in datatype (a compiled schema set holds
  none) now has no valid value, where every value was valid. Documents that
  were valid become invalid, a few invalid ones become valid, and schemas
  that were accepted are refused; every earlier release has the defect.
- A restriction of a list or union type is a list or a union whatever the
  order of the definitions in the schema document (Datatypes 1.1 §4.1.2: a
  restriction has the {variety}, {item type definition} and {member type
  definitions} of its base). The structure reached a type whose base is
  defined after it, but not one whose base's base is. With three such
  restrictions written derived type first, the last one was validated as no
  datatype at all and every value was valid (`<doc>x</doc>` for a union of
  `xs:int` and `xs:boolean`, `1 x` for a list of `xs:int`); with two, a union
  had no member types and refused every value, and a list had no item type
  and took every value. Such types are now the list or union their chain
  defines. Documents that were valid become invalid, and some that were
  invalid valid; every earlier release has the defect.
- A union's member types are each listed once. Every type named in
  `memberTypes` was a member twice, and a `<xs:simpleType>` child beside
  them more often still, so a walk over unions nested in unions visited each
  level at least twice: refusing a value that no member accepts took 1.6 s
  for unions nested 20 deep, twice that for each level more, and it now
  takes microseconds at any depth. No verdict changes;
  `SimpleTypeDefData::resolved_member_types` is shorter for such unions.

### Performance

- The patterns of a `<simpleContent>` restriction are compiled once, with
  the schema, instead of at every value: streaming validation of 2,000 such
  values with one pattern executes 23 million instructions instead of 147
  million.
- A value of a date, time, duration, boolean or binary type with an
  `enumeration` facet is matched without parsing the enumeration's literals
  when it is written as one of them (it then has that literal's value); a
  value written otherwise is compared in the value space as before. Streaming
  validation of 2,000 `xs:date` values against an 84-value enumeration
  executes 26 million instructions instead of 211 million. The verdicts are
  unchanged.
- With `xsd11`, `xs:pattern` facets (XSD 1.0 and 1.1) are checked faster and
  without allocating: regexml-fork 0.4 answers whole-string matches of up to
  127 characters from sets of positions instead of backtracking. Streaming
  validation of a 990-item NF-e document, whose schema has 74 patterns, takes
  33 ms instead of 51 ms.
- On the README benchmark corpus, streaming validation and building a
  `BufferDocument` execute about 2 % more instructions, and validation over
  roxmltree the same number: quick-xml 0.42 checks every event for UTF-8 as it
  reads, which makes reading alone about a quarter slower than with 0.41
  ([quick-xml issue 1039](https://github.com/tafia/quick-xml/issues/1039)).
  In time the three README rows stay within run-to-run spread of
  0.3.1's (237 / 214 / 297 ms against 229 / 214 / 293 ms, measured alternately
  in one session on 2026-11-10).
- The readers that read a document in memory in place (see *Added*) skip
  quick-xml's copy of every event into a buffer. On the README benchmark
  corpus, streaming validation and building a `BufferDocument` execute about
  1.5 % fewer instructions with them than with the `BufRead` functions
  of the same build, and the well-formedness reader alone 12 % fewer; in time
  that is under 1 %, inside run-to-run spread. Streaming validation of a
  990-item NF-e document executes 0.7 % fewer. Schema documents are read the
  same way.
- The reader loop of streaming validation drops each event's payload where it
  is handled, and the type-alternative step of XSD 1.1 is kept out of the
  end-of-attributes step of elements that have no type alternatives. This
  takes back instructions that the fixes of this release add to each
  validated element: built with one codegen unit, the validator executes as
  many per document as before those fixes. The verdicts are unchanged.

## [0.3.2] - 2026-11-24

This release removes no public item and changes no signature. It has two
changes, both for schemas with substitution groups and both reported against
0.3.1 with XBRL schemas: the XBRL 2.1 instance and linkbase schemas now load,
and a schema with a large substitution group compiles in a fraction of the
time.

Conformance is unchanged against 0.3.1: the W3C XSD 1.0 suite passes 39,461
of 39,510 tests, the XSD 1.1 suite 2,313 of 2,319 and the XPath 2.0 tests of
XQTS 8,047 of 8,047, with the same failures by name; the GAEB DA XML 3.3 and
WSDL corpora give the same results.

### Fixed

- A complex-content restriction that names a member of a substitution group
  where the base names the head is no longer rejected with
  `derivation-ok-restriction` because of the member's own declaration — a type
  that extends the head's, `nillable`, a different `fixed` value or `block`
  ([#36](https://github.com/semyonc/xsd-schema/issues/36)). The check compared
  the member with the head; the declaration it answers to is the member
  itself (XSD 1.0 §3.9.6 Particle Valid (Restriction)
  clause 2.1, where the head's particle stands for a choice of the members of
  its group; XSD 1.1 §3.4.6.4 clause 2, where the governing declaration of
  such an element is the member's). What a member's type owes the head's is
  Element Declaration Properties Correct, which was and is checked. The XBRL
  2.1 linkbase schema (`link:presentationArc` for `xl:arc`, `link:loc` for
  `xl:locator`, …) loads with this.

  Under XSD 1.0 a member accepted by this rule has to occur once where it is
  written, as its particle in that choice does: `bar` with `maxOccurs="2"`
  against the head with `maxOccurs="3"` stays invalid (W3C `particlesV020`),
  while a repeated choice of `bar` is accepted. XSD 1.1 compares the element
  sequences, so it accepts both. Restrictions that were accepted before are
  accepted as before.

### Performance

- Compiling a schema with a large substitution group no longer takes time
  quadratic in the size of the group
  ([#37](https://github.com/semyonc/xsd-schema/issues/37)). Every sequence,
  choice and `xs:all` with a reference to the head collected the names of all
  the members of the group, for a wildcard with `notQName="##definedSibling"`
  to exclude, whether or not it had such a wildcard, and found the members by
  scanning every element declaration once per member. The names are now
  collected only for a group that has a wildcard to read them, through an
  index of the declarations by head. With 4,000 members and 400 types that
  refer to the head, schema compilation goes from 18.0 s to 0.52 s and the
  construction of a `SchemaValidator` from 17.3 s to 1 ms; with a
  `##definedSibling` wildcard in each type, from 16.4 s and 16.3 s to 0.50 s
  and 0.10 s. On the ESMA ESEF 2025 taxonomy (5,546 element declarations,
  most of them in the substitution group of `xbrli:item`) it is 37 ms instead
  of 110 ms, and under 1 ms instead of 72 ms. Validation results are
  unchanged. `benches/schema_compile.rs` measures the case.

## [0.3.1] - 2026-11-08

This release removes no public item and changes no signature. It is faster
(streaming validation of the README benchmark corpus: 322 → 231 ms) and uses
far less memory per small `BufferDocument`.

Conformance is unchanged against 0.3.0: the W3C XSD 1.0 suite passes 39,461
of 39,510 tests, the XSD 1.1 suite 2,313 of 2,319 and the XPath 2.0 tests of
XQTS 8,047 of 8,047, with the same failures by name; the GAEB DA XML 3.3 and
WSDL corpora give the same results. Built without the `xsd11` feature, the XSD
1.0 suite passes 39,149 tests instead of 38,698 (the regular-expression fixes
below); none fails that passed.

### Changed

- `document::PAGE_SHIFT`, `PAGE_SIZE` and `PAGE_MASK` are 8, 256 and `0xFF`
  (were 12, 4,096 and `0xFFF`); see *Performance*. Which page and slot a node
  index denotes changes with them. Code that goes through the constants or
  `page_of`, `slot_of` and `node_ref_from` is unaffected; code that assumed
  4,096 nodes per page is not.
- The repository's `Cargo.lock` moves to current releases of the dependencies
  within their existing requirements (`rust_decimal` 1.43, `futures` 0.3.34,
  `bytes`, `smallvec`, `zerocopy`, `once_cell`, …), which clears the RustSec
  and GitHub advisories reported against the old lock; `rkyv` and `pin-utils`
  are no longer in it. `Cargo.toml` is unchanged, and a crate that depends on
  `xsd-schema` resolves its own versions. The crate is tested against
  `rust_decimal` 1.43, the version a new build resolves, whose parser accepts
  scientific notation; `xs:decimal` lexical forms are checked by the crate
  itself, as before.

### Fixed

- Without the `xsd11` feature, block escapes (`\p{IsBasicLatin}`,
  `\P{IsLatin-1Supplement}`, `[\p{IsGreek}0-9]`, …) are written out as the
  code-point ranges of the block, standalone and inside character classes,
  from the block table of the `xsd11` build (Unicode 15.1, plus the Unicode 3.1
  names `Greek`, `CombiningMarksforSymbols` and `PrivateUse`). The `regex`
  crate knows no block names: a schema using one failed to load ("Unicode
  property not found"), and a block named like a script (`IsGreek`, `IsArabic`,
  `IsCyrillic`, …) matched the script instead. An unrecognized block name
  denotes every character under XSD 1.1 (Part 2 §G.4.2.4), as with the
  `xsd11` feature, and is an error that names it under XSD 1.0.
- Without the `xsd11` feature, a character class subtraction (`[a-z-[aeiou]]`,
  `[^a-z-[0-9]]`) subtracts; the `regex` crate read it as a union, so `a` and
  `-` matched `[a-z-[aeiou]]`.

### Performance

- `BufferDocument` pages are 256 nodes (4 KB) and 64 namespace bindings
  (768 bytes) instead of 4,096 of each (64 KB + 48 KB). Pages are allocated
  whole, so every document used to reserve about 115 KB of arena before its
  first element, however small it was; a host building many small trees into
  one arena paid that per tree (10,000 trivial documents: 1.2 GB). A trivial
  document now reserves about 9 KB in a fresh arena, a 2,000-element document
  58 KB instead of 160 KB, a 5,000-element one 124 KB instead of 373 KB, and
  large documents the same or less (chunk rounding). Node indices are still
  addressed by shift and mask (only the page size changes, see *Changed*);
  building and validating a 16 MB document is within measurement noise of
  before (about 1 %).
- XSD 1.1 (`xsd11`): the XPath tests of `xs:assert`, the `assertion` facet and
  `xs:alternative` are compiled once per schema set instead of at every evaluation.
- Streaming validation does less work per element and per value; no verdict,
  error or `SchemaInfo` changes:
  - the per-element validation state is boxed, so opening and closing an
    element moves a pointer instead of copying the state;
  - XSD 1.0 mode no longer copies a type's facet set for every value it checks
    (the NaN and negative-year adjustments are built only when they apply);
  - expression warnings are collected around a value's validation only when
    the schema set has an assertion, an `assertion` facet or a type
    alternative, which is checked once per `SchemaValidator` instead of per
    run (so is whether any attribute is inheritable);
  - the value-free end-element path (`drive_quick_xml`, the streaming
    drivers) no longer copies each atomic value for the `[schema normalized
    value]` it discards;
  - content models with bounded repetitions (`maxOccurs` other than 1 or
    `unbounded`) step with a faster working set and without cloning each
    configuration;
  - the streaming drivers (`drive_quick_xml`, `drive_quick_xml_with`) borrow
    each element's name, prefix and namespace URI from the tag and the
    bindings in scope instead of copying them, and rebuild the namespace
    context they hand the runtime only when an element declares namespaces
    or the scope of one that did closes.

## [0.3.0] - 2026-10-29

Conformance against 0.2.3: the W3C XSD 1.0 suite passes 39,461 of 39,510 tests
(was 39,458). Three tests now pass: `reZ001.v` (the regular-expression
engine), `addB139.i` (a schema document that undeclares a prefix,
`xmlns:f=""`, is not namespace-well-formed XML 1.0) and `addB065.i` (a nilled
element whose declaration has a fixed value is invalid); none fails that
passed. The XSD 1.1 suite (2,313 of 2,319) and the XPath 2.0 tests of XQTS
(8,047 of 8,047) are unchanged. All 32 GAEB DA XML 3.3 schemas now load in XSD
1.0 mode (9 were refused by the restriction check before).

### Breaking changes

See [Upgrading to 0.3](doc/UPGRADING_0_3.md) for every item below with the
0.2.x and the 0.3 code, and the verdict changes users will see;
[What's New in 0.3](doc/WHATS_NEW_0_3.md) is the short overview.

**Error and view types**

- `XPathError`, `FunctionId` and `ItemType` are `#[non_exhaustive]`: a `match`
  on them needs a wildcard arm, and later variants are additive. `FunctionId`
  has the new variants `Error` and `Idref`.
- `DriveError`, `DriveWithError` and `BufferDocumentError` are
  `#[non_exhaustive]`, have `NotWellFormed` and `LimitExceeded` variants, and
  report an I/O error of the source as `Io(std::io::Error)`. The variants
  `Parse(quick_xml::Error)`, `Utf8`, `UnboundPrefix` and (`DriveError`,
  `DriveWithError`) `UnexpectedEof` are removed, with their `From`
  conversions; no quick-xml type is left in these error types.
- `ValidationError` and `ValidationWarning` are `#[non_exhaustive]`.
  `ValidationError::element_path` is a method (`element_path() ->
  Option<&str>`, the same local-name path as before) instead of a field.
  `Display` is unchanged. Build warnings with `ValidationWarning::new`.
- `SchemaError` and `xpath::parser::ParseError` are `#[non_exhaustive]`; a
  `match` needs a wildcard arm. `SchemaError::location()` gives any variant's
  location.
- `TypeSource` is `#[non_exhaustive]` and has a new variant,
  `TypeSource::Stipulated`: the governing type a `ValidationRoot::Type` run
  stipulates for the validation root. A `match` on `TypeSource` needs a
  wildcard arm.
- `EndOfAttributesView` is `#[non_exhaustive]` and has a new field,
  `default_attributes`: the attributes the element's attribute uses default.
  It can no longer be built with a struct literal outside the crate.
- `EndElementInfo` is `#[non_exhaustive]` and has a new field,
  `validation_attempted`: the element's `[validation attempted]` beside its
  `[validity]`.
- `DefaultAttribute::attribute_key` is an `Option<AttributeKey>` (`None` for a
  local attribute declaration), and `DefaultAttribute` has a new field
  `type_key: Option<TypeKey>`, the declaration's type; `DefaultAttribute` is
  `#[non_exhaustive]`.
- `parser::frames::AttributeFrameResult::inheritable` is an `Option<bool>`:
  `None` when the schema document does not write `inheritable`, so that an
  attribute reference takes its declaration's `{inheritable}` (XSD 1.1
  §3.2.2.3).

**Reading XML text**

- Every reader of XML text — the quick-xml validation drivers, the typed
  build, `BufferDocument::from_reader` / `BufferDocumentBuilder::build` and
  the schema-document parser — goes through one well-formedness layer
  (`xsd_schema::xml`) and refuses a document that is not well-formed or not
  namespace-well-formed with `xml::NotWellFormed`, naming the rule
  (`xml::WellFormednessRule`) and the byte position. Newly refused: content,
  CDATA or references outside the root element; a second or missing root
  element; a misplaced or malformed XML declaration; a document type
  declaration outside the prolog or not following its grammar; `--` in a
  comment; a reserved PI target; names that are not XML names or qualified
  names; attributes not separated by white space; `<` in an attribute value;
  characters that are not XML characters, raw or as character references of
  any length; `]]>` in character data; reserved prefixes and namespace names;
  `xmlns:p=""` in XML 1.0; two attributes with the same expanded name; bytes
  that are not UTF-8 anywhere in a schema document. Namespace names are
  compared after the attribute-value normalization of the document's XML
  version, by the well-formedness checks and the validators alike.
- What was refused before is now refused as `xml::NotWellFormed` too:
  duplicate attributes, unbound prefixes, undeclared entities, bytes that are
  not UTF-8, mismatched end tags, unclosed markup and input that ends inside
  an element (which names the innermost open element and how many are open) —
  `build_typed_document` reported the last as an internal error.
- `BufferDocument::from_reader` / `BufferDocumentBuilder::build` refuse input
  that ends inside an element and input without a root element (both were
  accepted).
- A document declared `version="1.1"` — an instance or a schema document — is
  read with XML 1.1 and Namespaces in XML 1.1: character references to the
  restricted control characters are allowed and the raw characters refused,
  NEL and U+2028 are line ends in text and attribute values, and `xmlns:p=""`
  undeclares `p` (in a schema document, QName-valued attributes and the XPath
  expressions of selectors, fields, type alternatives and assertions then
  treat it as unbound). Every other document is read with XML 1.0. A NEL or
  U+2028 used as white space inside markup is not supported.
  `NamespaceContext::add_namespace` with an empty URI undeclares a prefix.
- Byte offsets — `on_element_start_offset` / `on_element_end_offset`,
  `BufferDocument` source spans, `TrackedReader` spans — count a leading
  byte-order mark (they were offsets after it), and `TrackedReader` spans
  start where their event starts.

**XPath**

- Errors identified by an error QName — what `fn:error` raises, a host's own
  codes, and the specification codes without a variant of their own — are the
  new variant `XPathError::Raised(RaisedErrorInfo)` instead of an `Internal`
  message. `XPathError::raised`, `raised_error` and `error_code` keep working;
  the `Display` of such an error is `[CODE] description`.
- `XPathError::XPDY0050` carries a message (`XPDY0050 { message }`), and
  XPST0080 is a variant of its own (`XPST0080 { type_name }`, no longer in
  `QNAMED_ERROR_CODES`). `XPathError::more_than_one_item()` returns `XPTY0004`
  (XPath 2.0 §3.1.5); `XPDY0050` is the code of `treat as` and of a leading `/`
  outside a document.
- `XPathError::FOCA0002 { qname }` is `XPathError::FOCA0002 { value }`: the
  error is also raised for the special float / double values cast to
  `xs:decimal` / `xs:integer` (see *Fixed*), so the field holds the offending
  lexical form, not only a QName. Its message is "[FOCA0002] Invalid lexical
  value: '…'".
- `XPathError` is no longer `UnwindSafe` / `RefUnwindSafe`: the payload of a
  host error (`XPathError::host`, see *Added*) is an
  `Arc<dyn Error + Send + Sync>`. Wrap an error in
  `std::panic::AssertUnwindSafe` to carry it across `catch_unwind`.
- `ItemType::Element` and `ItemType::Attribute` are struct variants,
  `Element { name, type_test, nillable }` and `Attribute { name, type_test }`,
  built with `ItemType::element` / `ItemType::attribute`. Their type is a
  `TypeTest` (`#[non_exhaustive]`): a schema type key — simple or complex —, a
  predefined `xs` type by its code, or `xs:untyped`; `TypeTest::canonical` gives
  the spelling the binder produces. `ItemType::element` without a type ignores
  `nillable`. The element and attribute tests of a host-built `ItemType` read
  the node's type annotation (complex types included) and the untyped rules
  (`xs:untyped`, `xs:untypedAtomic`).
- `xpath::ast::TypeExprNode` has a crate-private field, so it cannot be built
  with a struct literal outside the crate: use `TypeExprNode::new`. Bind a node
  again after editing it.
- `SequenceType`'s `Display` prints element, attribute, document and schema
  tests in SequenceType syntax.

**Typed values**

- `XmlAtomicValue::QName` and `XmlAtomicValue::Notation` hold a `QNameValue`
  instead of a `QualifiedName`: the expanded name (`QNameValue::name()`)
  together with its string form, so such a value converts to a string without
  a name table. Build one with `QNameValue::new(name, &name_table)`.
- `XmlValueKind::List::items` is a `Vec<XmlValue>` (it was a
  `Vec<XmlAtomicValue>`): each member carries its own type code and
  `schema_type` — the item type's or, for a list whose item type is a union,
  those of the member type that validated that member. `item_type` is the code
  of the declared item type (`xs:anySimpleType` for a union); it was the type
  of the last member. `XmlValue::to_xpath_value` takes no argument.
- The `PartialOrd` and `PartialEq` of the date/time value structs
  (`DateTimeValue`, `DateValue`, `TimeValue` and the five `g*` structs) and of
  `DurationValue`, `YearMonthDurationValue` and `DayTimeDurationValue` are now
  the XSD order and equality, computed exactly: date/time values on the time
  line, a value without a time zone offset incomparable (`None`) with one that
  has an offset unless 14 hours either way give the same order, and never
  equal to it; durations by the four reference dateTimes (`P1M` and `P30D` are
  incomparable, `P1D == PT24H`, `P400Y == P146097D`). Before, `PartialEq`
  compared fields and `PartialOrd` read a missing offset as UTC and durations
  in average months. The derived `PartialEq` of `XmlAtomicValue` and
  `XmlValue` follows. Upgrading: code that used `==` to mean "the same fields"
  compares the fields; `partial_cmp` may return `None`, so sort with your own
  total order if you need one. The structs are no longer usable as constant
  patterns in a `match` (they lost `StructuralPartialEq`).

**Schema API**

- `FacetSet::merge_with_base` takes the built-in datatype the facet values
  belong to (`merge_with_base(&base, XmlTypeCode::Decimal)`) and compares them
  in its value space: a `fixed` bound is matched by another literal of the
  same value, an enumeration value must equal a value of the base's, the
  bounds are ordered as the datatype orders them (exactly for `xs:decimal`, in
  the partial orders of the date/time and duration datatypes), every bound is
  checked against every bound of the base by the "valid restriction"
  constraints, and a `length` must equal the base's. `base` is the base type's
  facets, inherited ones included. With `XmlTypeCode::AnySimpleType` (a list
  or union type), and for `xs:QName` / `xs:NOTATION`, literals are compared as
  written. The schema compiler uses the same method. Upgrading: pass the
  nearest built-in type code of the restricted type and the base's effective
  facets.
- `types::complex::other_matches_namespace`,
  `types::complex::NamespaceConstraint::matches` and
  `schema::wildcard::NamespaceConstraint::allows` no longer take an
  `XsdVersion`: no namespace constraint depends on the version.
- The `document::namespace` module is private: `NamespaceNode`,
  `NamespacePageFactory`, `NamespaceChain`, `NsRef` and the `NS_PAGE_*`
  constants are no longer public (they were also re-exported from `document`).
  No public API handed one out or took one, so only code that named them is
  affected; the namespace bindings of a document are read through
  `BufferDocNavigator` (the namespace axis).

**Behaviour**

- `SchemaValidator::new` (and `with_substitution_groups`) honour
  `ValidationFlags::PROCESS_ASSERTIONS`: with the flag set, XSD 1.1 `xs:assert`
  is evaluated inline while streaming, as with `new_fragment_buffer`. The flag
  used to be removed silently, so assertions never ran. `new_main_document`
  still removes it; that mode evaluates no assertion at all (now documented).
- Schemas are bounded in nesting, so that a deeply nested schema is refused
  with an error instead of overflowing a 2 MiB thread stack (for XPath
  expressions: in an optimized build). `ParserConfig::max_depth` (default
  `DEFAULT_MAX_DEPTH` = 128, `0` = no limit) bounds the element nesting of
  each schema document and, as `SchemaSet::max_depth`, the nesting of
  components through references (model groups, base / item / member types,
  attribute groups, substitution group heads), checked before any pass
  recurses along it. `ResolverConfig::max_depth` (default 100) bounds the
  chain of `xs:include` / `xs:import` / `xs:redefine` / `xs:override`
  directives. XPath expressions nest at most
  `xpath::depth::MAX_EXPRESSION_DEPTH` = 256 levels — in a schema's assertions
  and type alternatives, checked when the schema is read, and in any
  expression the XPath engine parses; at that depth an optimized build
  evaluates within half a MiB of stack (an unoptimized build needs a larger
  stack near the limit). Each refusal is a `SchemaError::LimitExceeded` naming
  its setting (`SchemaLimit`), or `XPathError::LimitExceeded`. `0` turns the
  schema limits off, and with them this protection. The deepest schema of the
  W3C XSD suite nests 16 elements deep; the deepest XPath expression of the
  W3C XSD and XQuery test suites 14 levels.
- Every entry point checks a schema alike: `load_and_process_schema` and
  `load_and_process_schema_async` run the builder's directive rules and phases
  — the asynchronous pipeline used to skip UPA, the XSD 1.0 all-group rules,
  local element value constraints, type alternatives, identity-constraint
  references and the substitution-group checks, the synchronous one the local
  `targetNamespace`, `no-xsi` and substitution-group consistency checks — and
  the asynchronous directive resolution applies the synchronous rules (it
  skipped the `src-import` / `src-include` namespace checks and tried catalog
  entries first). The pipeline adds the XML catalog and records its primary
  document as loaded, like the builder.
- Schema locations are resolved as RFC 3986 URI references (§5.2) and
  normalized (§6.2.2, §6.2.3) when the location or its base has a scheme: dot
  segments are removed, scheme and host compared in lower case, `file:` URIs
  resolved and read, and one document is loaded once however its URL is
  spelled — a local `file:` URI and the path it names are one document. A
  relative location under a relative base is no longer made absolute against
  the working directory.
- A failed `xs:redefine` that redefines components is an error
  (`src-redefine`; Structures §4.2.4, clause 1: its `schemaLocation` "must
  successfully resolve").
- `xs:openContent` with a mode other than `none` and no `xs:any` child is
  refused (XSD 1.1, Complex Type Definition Representation OK, clause 3).
- A model group that contains itself is reported as `mg-props-correct.2`;
  attributes and elements the schema for schemas does not allow, and invalid
  attribute values, as `s4s-att-not-allowed` / `s4s-elt-invalid-content` /
  `s4s-att-invalid-value` (was `ct-props-correct` / `sch-props-correct`).
- A schema document of an XML Schema 1.1 set can no longer name
  `xs:untypedAtomic` — a `type`, `base`, `itemType`, `memberTypes` or type
  alternative naming it is `src-resolve`, as in an XML Schema 1.0 set. The
  type is the XPath 2.0 data model's (XML Schema 1.1 Structures §1.3.1.1: "not
  defined in this specification"); a host reaches it through
  `SchemaSet::xpath_type`. `vc:typeAvailable` / `vc:typeUnavailable` treat it
  as not available in either version.

### Added

**Validation**

- `ValidationRoot` and `ValidationRuntime::set_validation_root`: how a run
  assesses its validation root (XSD 1.1 §5.2) — by the top-level declaration
  of the root's name (the default, unchanged), against a stipulated element
  declaration (`Element`) or type definition (`Type`: "validate as this type",
  whatever the root's name), or laxly when the root is undeclared (`Lax`: no
  `cvc-elt.1`, `[validity]` notKnown). Every driver that takes the caller's
  runtime honours it, the typed build included.
- `document::build_typed_document_with`: validate and type a document in one
  pass with your own `SchemaValidator` (e.g. with assertions), your own
  `ValidationSink` (errors reported, not dropped) and your own
  `ValidationEventHandler` (also `&mut dyn`) alongside the builder; options in
  `TypedBuildOptions`. `document::TypedBuilderHandler` (public) composes the
  builder with a handler for hosts that drive `drive_quick_xml_with`
  themselves; `TypedBuild`, `TypedBuildError`. `build_typed_document` is built
  on it.
- Errors and warnings name the item they are about: `subject()`
  (`ValidationSubject::Element` / `Attribute` with an `ExpandedName`) and
  `instance_path()` — a namespace-aware, positional path in XPath 3.0 form,
  `/Q{urn:po}order[1]/Q{}item[3]/@Q{}qty` (`InstancePath`, `PathStep`),
  including for errors reported later (unresolved IDREFs, nested assertions,
  deferred keyrefs). Paths share their ancestor steps, so a diagnostic costs
  the same at any depth; the positions cost no measurable validation time.
  `with_subject` / `with_instance_path` for errors a host builds itself.
- `TypedBuildOptions::defaults_as_nodes` and
  `TypedBuilderHandler::with_defaults_as_nodes` (default `true`).
- `ValidationRuntime::take_default_attributes` and
  `EndOfAttributesView::default_attributes`: the defaulted attributes of the
  element, found by the end-of-attributes step.
- `DefaultAttribute::typed_value`: the value constraint's {value}, read with
  the namespace bindings of the schema element it is written on. It is present
  when the run keeps PSVI typed values, and always for a type whose values can
  be or hold QNames or NOTATIONs.
- `ValidationEventHandler::skip_attribute` (defaulted to `false`) lets a
  handler have an attribute that the element's type does not declare recorded
  but not validated, as if a `processContents="skip"` wildcard matched it (no
  PSVI, no error, the element's `[validation attempted]` partial); a declared
  attribute is always validated. Also
  `ValidationRuntime::skip_attribute[_by_id]`. Honoured by the quick-xml
  drivers and the typed build; the tree-walking drivers validate every
  attribute.

**Reading XML text**

- Parse limits (`xml::ParseLimits`): depth, name and namespace-URI length,
  attributes and namespace declarations per element, namespaces in scope
  (bound prefixes; undeclarations are not counted), attribute-value and text
  size, and nodes. Checked on the raw markup before anything of it is
  interned; a violation is `xml::LimitExceeded` naming the limit.
  `ValidationRuntime::set_parse_limits` for the drivers and the typed build,
  `BufferDocumentBuilder::with_parse_limits`. No limits by default; they do
  not bound the reader's memory.
- `ValidationEventHandler::on_doctype` (`DoctypeView`) and
  `ValidationEventHandler::on_xml_declaration` (`xml::XmlDeclaration`), both
  defaulted to accept: return an error to refuse documents with a document
  type declaration, or an encoding the host did not decode.
  `BufferDocument::xml_declaration`.
- `ParseLimit::description()` and `ParseLimit::unit()`: what a parse limit
  counts and its unit, the words `LimitExceeded` uses.
- `TrackedReader::error_position` and `TrackedReader::xml_version`; a schema
  document that is not well-formed gets a source location.

**Schema loading**

- `SchemaSet::directive_failures` / `CompiledSchemaSet::directive_failures`
  and `DirectiveFailure`: the directives whose schema document could not be
  read (not schema errors, Structures §4.2.3 / §4.2.6.2), with the location as
  written, the namespace, the location read and the directive's position. A
  reference that then fails to resolve names those documents.
- `LocationRewriter` / `LocationRequest`,
  `SchemaSetBuilder::set_location_rewriter`,
  `SchemaResolver::set_location_rewriter`: map the locations of directives
  (with the import's namespace) and the locations given to the builder before
  they are identified and loaded, in the style of an XML Catalog's
  `rewriteSystem` / `uri` entries. The answer is final — an absolute URI or
  file path is loaded as it is, whatever the base of the document that named
  the location; a relative path is resolved against the working directory —
  and the rewriter is asked once per location.
- `SchemaSetBuilder::with_resolver`, `SchemaResolver::{catalog, config,
  loader}`, `SchemaSet::{max_depth, set_max_depth}`,
  `parser::DEFAULT_MAX_DEPTH`, `SchemaError::LimitExceeded`, `SchemaLimit`,
  `XPathError::LimitExceeded`, `xpath::depth::{MAX_EXPRESSION_DEPTH,
  expression_depth}`, `NameTable::heap_bytes`.
- `schema::validate_assertion_xpath` (`xsd11`): the schema-time XPath Valid
  check of assertions (see *Changed*), beside the existing
  `validate_cta_xpath` of type alternatives.

**XPath**

- `fn:error` is a built-in function, with the four signatures of F&O §3; a
  host's own registration of it still takes precedence. The error object
  travels with the error (`RaisedErrorInfo::error_object`).
- `XPathError::host(namespace, local, description, payload)`: a host error with
  a code of its own and a payload of the host's own error type, read back with
  `XPathError::downcast_host_payload` / `host_payload`, or as the error's
  `source()`. `RaisedErrorInfo` implements `std::error::Error`; cloning a
  raised error shares its data. Also `XPathError::treat_mismatch` and
  `root_not_a_document`.
- XPath: `cast as`, `castable as` and constructor functions for the atomic
  simple types of the schema set attached to the static context
  (`XPathContext::with_schema_set`), XPath 2.0 §3.10.2 – §3.10.4. The value is
  cast to the type's nearest built-in type and checked against the type's
  facets with the schema validator (`FORG0001`, naming the type, when one is
  not satisfied): a string or `xs:untypedAtomic` source as given, after the
  type's whitespace normalization, any other value through its `xs:string`
  cast; when the conversion of a string changes its value (an `xs:decimal`
  below 10^-28 becomes 0), the type's digits, bounds, enumeration and XSD 1.1
  assertions are checked again on the result. A cast up the hierarchy only
  changes the annotation. The result carries the type as
  `XmlValue::schema_type`, so `instance of` and `treat as` see it. Types
  derived from `xs:QName` and `xs:NOTATION` cast as `xs:QName` does. A
  function the host registers under a user type's constructor name and arity
  takes precedence. A type in no namespace has a constructor when the default
  function namespace is none. Lists and unions have neither (`XPST0051`,
  `XPST0017`). XSD 1.1 assertions do not see these casts and constructors
  (Structures §3.13.6.2 clause 2.2.5): there they behave as before.
- `fn:idref` (F&O 1.0 §15.5.3), in its one- and two-argument forms: the
  elements and attributes with the is-idrefs property whose string value has
  one of the given IDs as a token, in document order. It is empty for a tree
  without type annotations. The is-idrefs property:
  `DomNavigator::is_idrefs` and `DomNavigator::find_nodes_by_idref` (defaults:
  `false`, none). A typed document sets it on an element or attribute whose
  typed value holds an `xs:IDREF` value (`document::Node::IS_IDREFS`);
  `BufferDocumentBuilder::register_idrefs` sets it on a node without an
  annotation.
- `xpath::RegexCache`: compiled regular expressions of `fn:matches`,
  `fn:replace` and `fn:tokenize` that a host keeps across evaluation runs.
  Lend it to a run with `XPathEvaluator::with_regex_cache`, or
  `DynamicContext::with_regex_cache` / `set_regex_cache` (inside a `run_with`
  callback). A host that evaluates the same expressions once per item — for
  example a test evaluated for every item of a loop — then compiles each
  pattern once instead of once per evaluation. Bounded (64 entries by
  default, `RegexCache::with_capacity`, least recently used dropped), `Send`
  but not `Sync`, no global state. Without one, each run keeps its own cache as
  before. `compose::Composer` keeps one such cache for all its evaluations.
- `DynamicContext::implicit_timezone_or_host`,
  `xpath::operators::eval_binary_with_timezone`.
- XPath warnings: `xpath::XPathWarning`, `XPathEvaluator::with_warnings`,
  `DynamicContext::take_warnings`. A date/time or duration result of `+`, `-`,
  `fn:sum` or `fn:avg` whose seconds have more fraction digits than the value
  holds beside the whole seconds keeps them truncated toward zero and raises
  the warning `xs-seconds-capacity` (once per evaluation and operator or
  function). During validation, such a warning from an XSD 1.1 assertion or
  type alternative is reported to the sink, as the same code is for a literal
  (with `ValidationFlags::REPORT_WARNINGS`).
- `types::QNameValue` (`new`, `name`, `prefix`, `local_name`, `lexical`): its
  `Display` is the lexical form, and its equality ignores the prefix.
- `TypeTest`, `ItemType::element`, `ItemType::attribute`, and `Display` for
  `ItemType`, `NameTest`, `TypeTest` and the AST sequence types, kind tests and
  QNames.
- `XPathValue::to_owned_string` and `XmlItem::to_owned_string`: the string of
  a single atomic item of type `xs:string` (or a type derived from it) or
  `xs:untypedAtomic`, copied; `None` for any other value. They replace
  `as_str` (deprecated, below), whose name suggests a borrow.

**Hosts of the XPath data model**

- `SchemaSet::xpath_type` / `BuiltinTypes::xpath_type`: the types the XPath
  2.0 data model adds to the XML Schema namespace (`xs:anyAtomicType`,
  `xs:untypedAtomic`, `xs:dayTimeDuration`, `xs:yearMonthDuration`) for a host
  that validates nodes against a type it names — in an XML Schema 1.0 set too,
  where they validate, annotate and take part in the type hierarchy as in a
  1.1 set. Schema documents of a 1.0 set still cannot name them.
  `ValidationFlags::XPATH_TYPES`: an `xsi:type` may name those types where the
  set's XSD version does not define them. `types::validators::UntypedAtomicValidator`
  validates `xs:untypedAtomic`.
- `SchemaSet::element_value_constraint` and
  `SchemaSet::element_value_constraint_for_type`: an element declaration's
  {value constraint} — its variety (`default` / `fixed`), its {lexical form}
  and its {value}, with `xs:QName` / `xs:NOTATION` values read with the
  namespace bindings of the schema element the value is written on (Structures
  §3.3.2.1, Datatypes §3.3.18). Under a governing type (`xsi:type`, an XSD 1.1
  type alternative) the second gives the {lexical form} read under that type —
  what validation reports as `SchemaInfo::typed_value` when an empty element
  takes the value — and whether the value constraint is a valid default for
  the type (Element Default Valid (Immediate), required for an `xsi:type`). A
  host that builds and validates an element can now declare the prefixes such
  a value needs on the start tag. New types `schema::ElementValueConstraint`,
  `schema::ValueConstraintVariety`.
- `schema::composition::CompositionEdgeKind` implements `Hash`.

### Changed

**Regular expressions**

- The regular-expression engine of the `xsd11` feature is now `regexml-fork`
  0.3, the maintained fork of `regexml` (the code keeps the name `regexml`; no
  public item exposes an engine type). It brings fixes that change results:
  captured groups are restored when the matcher backtracks (`fn:replace`'s
  `$N`); a counted repetition keeps its bounds when its operand can match the
  empty string — an `xs:pattern` such as `(\d|){2}` accepted any number of
  digits; a repetition tries every way of matching before it fails —
  `([a-z]*)+x` rejected valid values; and an expression nested more than 64
  levels deep is an error instead of a stack overflow.
- `xs:pattern` (`xsd11` feature, `RegexCompat::Strict`): `^` and `$` are
  ordinary characters, as XSD 1.0 Appendix F and XSD 1.1 Part 2 §G.3 define
  them; they were compiled as anchors, so `^abc$` matched `abc` instead of
  `^abc$`. W3C `reZ001.v` now passes. Under `RegexCompat::LenientMs` they stay
  anchors.
- XSD 1.1 patterns: a block escape with an unrecognized name denotes every
  character only when the name matches `IsBlock` (`'Is' [a-zA-Z0-9-]+`, Part 2
  §G.4.2.4); `\p{IsFoo_Bar}` is now an invalid pattern.
- `RegexCompat::LenientMs` with XSD 1.1 no longer applies the strict XSD
  grammar check, so back-references, `(?:…)` and reluctant quantifiers are
  accepted as with XSD 1.0, as documented.
- `fn:matches`, `fn:replace`, `fn:tokenize` use the engine's XPath 2.0 dialect:
  without the `s` flag `.` matches a carriage return (#xD) — F&O 1.0 §7.6.1.1
  excludes only the newline; the `x` flag removes exactly #x9, #xA, #xD and
  #x20 (a form feed now stays); a pattern that nests groups and character
  classes more than 64 levels deep raises `FORX0002`. See
  [Implementation Limits](doc/IMPLEMENTATION_LIMITS.md).
- `FacetError::InvalidPattern` messages are the engine's `Display` text
  (`invalid regular expression: …`) instead of its `Debug` form.

**XPath**

- XPath: date/time comparisons, the subtraction of two date/time values,
  `fn:adjust-*-to-timezone` (one argument), `fn:implicit-timezone` and
  `fn:current-dateTime` read the implicit timezone of the dynamic context
  (`DynamicContext::implicit_timezone`); without one, the host's local offset,
  read once per evaluation. `fn:current-dateTime()` is the current instant
  expressed in that timezone. `eq` on `xs:gYear`, `xs:gYearMonth`,
  `xs:gMonthDay`, `xs:gMonth` and `xs:gDay` compares starting instants with
  the implicit timezone (F&O §10.4.15 – §10.4.19).
- XPath: date/time and duration comparisons are exact (no rounding beyond 28
  digits) and durations compare by months and seconds; arithmetic is exact and
  raises FODT0001 / FODT0002 / FOCA0005 / FOAR0001 / FOAR0002 at the limits of
  the values instead of panicking or wrapping. An XSD 1.1 assertion or type
  alternative comparing the largest durations no longer panics.
- XPath casts: `xs:nonNegativeInteger`, `xs:positiveInteger`,
  `xs:nonPositiveInteger` and `xs:negativeInteger` have no size limit;
  `xs:float`/`xs:double` → `xs:decimal` raises FOCA0001 when too large and
  gives ±10⁻²⁸ for magnitudes in (5 × 10⁻²⁹, 10⁻²⁸); a date/time or duration
  literal beyond the value limits raises FODT0001 / FODT0002.
- XPath: a cast or constructor to `xs:QName` (or a type derived from
  `xs:QName` or `xs:NOTATION`) from anything but a string literal or a value
  of the same base type raises XPTY0004, and `castable as` is false.
- XPath: `fn:subsequence` with an empty `$startingLoc` or `$length` raises
  XPTY0004; an unclosed `(:` comment is XPST0003; `fn:base-uri` resolves
  `xml:base` per RFC 3986 (dot segments removed); the substring functions
  answer a zero-length second argument before FOCH0004.
- XPath 1.0 compatibility mode: general comparisons follow XPath 2.0 §3.5.2
  after atomization. `XPathMode::XPath10`: `number()` reads strings as XPath
  1.0 does (no exponent, `+` or `INF`).
- `DynamicContext::eval_function` calls the context's function evaluator
  without `unsafe` code (it turned the evaluator reference into a raw pointer
  and back). The library has three `unsafe` blocks left, in two places
  ([Unsafe Code](doc/UNSAFE.md)).

**Schema documents**

- The XPath of assertions and type alternatives sees only the built-in
  components (XSD 1.1). Structures 1.1 §3.13.6.2 (XPath Valid) gives the tests
  of `xs:assert`, `xs:assertion` and `xs:alternative` a static context whose
  "in-scope schema definitions are those components that are present in every
  schema by definition", and a static error makes the schema invalid
  (§3.13.6.1, §3.12.6). Each test is now checked when the schema is built: one
  that names a user-defined type or declaration — `instance of`, `treat as`,
  `cast as`, `castable as`, a constructor, `element(*, T)`, `attribute(*, T)`,
  `schema-element`, `schema-attribute` — or has another static error (an
  undeclared prefix, an undefined variable, an unknown `xs:` constructor, a
  syntax error) is refused with `as-props-correct` (assertions) or
  `src-ct-alternative` (type alternatives). The components present in every
  schema stay in scope: the built-in types and the four `xsi:` attribute
  declarations, so `schema-attribute(xsi:nil)` is fine; there is no built-in
  element declaration. Such assertions used to fail or pass on each instance;
  `instance of` / `treat as` a user type were evaluated. A function the engine
  does not know, in a namespace other than the XML Schema one, is still left
  to the evaluation (`cvc-assertion`). The schema-time check of a type
  alternative now also applies the schema document's `xpathDefaultNamespace`.
  Upgrading: an assertion such as `$value instance of my:t` or
  `@a castable as my:t` must be written against built-in types —
  `$value instance of xs:integer and $value le 10`,
  `@a castable as xs:integer and xs:integer(@a) le 10` — or the condition
  moved into facets of `my:t`; `element(*, my:T)` / `schema-element(my:e)`
  become name tests (`self::my:e`) or checks of built-in types. Node type
  annotations still count: a node of a user type derived from `xs:integer`
  matches `element(*, xs:integer)`.
- XSD 1.1 assertions: an assertion whose test is a static error now — a
  `schema-element(N)` / `schema-attribute(N)` with an undeclared `N`, or a
  union or list type in `instance of`, `treat as`, `cast` or `castable` —
  fails with `cvc-assertion`, as other static errors in assertions already
  did.
- XSD 1.1: a type alternative whose test calls the constructor of a
  user-defined atomic type is rejected with `src-ct-alternative`, as one with
  `cast as` such a type already was (Type Alternative Properties Correct, XPath
  Valid). Before, the test was accepted and never matched.
- Assertions after the attribute wildcard (XSD 1.1). `<xs:assert>` is accepted
  after `<xs:anyAttribute>` in `<complexType>` and in the `<restriction>` /
  `<extension>` of simple and complex content, as Structures 1.1 §3.4.2
  allows, and the children of these elements are checked in the order the
  content models give: an `assert` before an attribute, an attribute group,
  the attribute wildcard, a particle or an `openContent`, a second
  `openContent`, an `openContent` after the particle, and a facet after an
  `assert` are refused. An `assert` or `openContent` in a simple type's
  `<restriction>`, and an inline `<simpleType>` in a complex-content
  `<restriction>`, are refused; they were accepted and ignored.
- Schema errors are deterministic. When several independent components are
  invalid, the error reported no longer varies from run to run: types are
  checked in the order they are defined, enumeration values in sorted order.
- `cos-nonambig` (Unique Particle Attribution) names the same competing pair
  on every run: the first in content-model order. A content model with several
  competing pairs could name a different pair from run to run; the verdict and
  the constraint were already stable.
- Schema-document errors raised from an element's attributes (an undeclared
  prefix in a QName, say) carry the element's location; with error recovery,
  the first error inside an element is reported rather than a consequence of
  skipping the refused child.
- `<xs:whiteSpace value=" preserve "/>` and
  `<xs:explicitTimezone value=" required "/>` are read after whitespace
  collapse, as their `xs:NMTOKEN` type prescribes (the first was taken as
  `collapse`, the second was a schema error).

**Restriction checks**

- Complex-content restriction (`derivation-ok-restriction`) is checked against
  the base's content with its nested sequences flattened: the sequence an
  extension builds from its base's content and its own (one extension level is
  enough), nested `xs:sequence` elements, and, under XSD 1.1, model-group
  references. XSD 1.0 §3.9.6 ignores these "pointless" sequences and XSD 1.1
  §3.4.6.4 compares languages; a restriction that lists the elements of an
  all-optional base one after another was rejected. For example Exchange Web
  Services' `WellKnownResponseObjectType` now loads.
- The restriction check counts occurrences exactly, on both sides: a group
  that repeats a particle needing two or more occurrences admits counts with
  gaps (`sequence{1,2}(b{2,2})` admits two or four `b`s, never three), and the
  check no longer fills them in. Restrictions whose content admits child
  sequences their base rejects are now rejected in both versions — a choice
  branch that needs two or more occurrences restricted to fewer, a
  single-branch choice or a sequence repeating such a branch (W3C
  `particlesHa147` under XSD 1.1), a repeated group branch, a repeated choice
  whose iterations mix its branches in an order the base rejects
  (`choice{0,2}(a, b)` admits `(b, a)`), and a base sequence repeated more
  than once matched by a single iteration's worth of the restriction
  (`sequence(sequence{2,2}(b, c), d?)` restricted to `sequence(b, c)`). Valid
  restrictions with such counts load in both versions, an identical
  restriction among them.
- The restriction check's occurrence arithmetic is exact far beyond any schema
  (products of nested bounds up to 2¹²⁰) and every comparison is bounded: a
  restriction whose bounds multiply past 64 bits — for example
  `choice{3000000,∞}(choice{3000000,∞}(a{3000000}))` restricted by itself — no
  longer hangs.
- A particle with `minOccurs="0" maxOccurs="0"` maps to no component: under
  XSD 1.1 a choice whose branches are all such particles accepts nothing when
  it must occur, and repeating it does not make it admit anything
  (`choice{1,unbounded}(a{0,0})` no longer admits `a`).
- XSD 1.1: a repeated choice restricting a base sequence is accepted when one
  child of the sequence accepts the whole choice and the other children are
  emptiable (`sequence(choice{0,2}(a, b), c?)` restricted to `choice{0,2}(a,
  b)`); a restriction to an optional element is accepted when a sibling branch
  of the base choice is emptiable (`choice(a, b?)` restricted to `a?`). XSD
  1.0 keeps §3.9.6's rule that a choice cannot restrict a sequence.
- XSD 1.0: a single-child sequence or choice that is not pointless (its
  occurrence range is not 1..1) is compared as written, child ranges included,
  against the base as written (`choice?(a?)` does not restrict `choice?(a,
  b)`; `sequence(a, sequence?(b))` restricts `sequence(a, sequence?(b, c?))`).
  All GAEB DA XML 3.3 schemas now load under XSD 1.0.

**Values, facets and value constraints**

- XSD 1.0 mode compares `fixed` values by value too (see *Fixed*). That
  departs from the letter of two XSD 1.0 clauses that compare strings —
  Attribute Locally Valid (Use), "its normalized value must match the
  canonical lexical representation of the attribute use's {value constraint}
  value", and derivation-ok-restriction 2.1.3.2, "fixed with the same string"
  — so in 1.0 mode values that are equal but spelled differently are accepted
  there (`13:00:00+01:00` against `fixed="12:00:00Z"`). See
  [Overview](doc/OVERVIEW.md).
- An enumeration value is normalized with the base type's whiteSpace: its
  values are values of the base type (Datatypes 1.1 §4.3.5), so
  `<xs:enumeration value=" red "/>` restricting `xs:token` — or `xs:language`,
  `xs:Name`, `xs:NCName`, `xs:NMTOKEN`, `xs:ID`, `xs:anyURI`, `xs:QName`,
  `xs:NOTATION`, a `normalizedString` value with a tab, a list, a union member
  with its own `whiteSpace`, a simple content restriction — now admits `red`
  (it admitted no value before), and so do the restrictions inheriting it,
  their defaults, fixed values, casts and further enumerations. An enumeration
  value of an `xs:string` type keeps its white space, also under a restriction
  that collapses.
- A `default` or `fixed` value of type `xs:QName` or `xs:NOTATION` (also in a
  list, or as a union's member) is read with the namespace bindings of the
  schema element it is written on (Datatypes §3.3.18). An empty element that
  takes such a value is validated and typed with it, also where the instance
  binds the prefix elsewhere or not at all, and a defaulted attribute's value
  joins identity constraints as that value.
- The attribute wildcard of an extension that declares one of its own takes
  that wildcard's {process contents} (Structures §3.4.2.5; it took the weaker
  of the two), so some attributes the combined wildcard admitted laxly or
  skipped before are validated strictly now.
- Facet verdicts follow the specification text where Xerces-J 2.12.2 (XSD 1.0)
  differs: it reports a minimum and a maximum bound that are incomparable
  (date/time values with and without a time zone offset, durations such as
  `P1M` and `P30D`) as out of order, where the text forbids only "greater
  than"; it keeps a base's `fixed` facet after a restriction step restates it
  without `fixed` and does not check a facet against an inclusive bound a
  later step replaced; and it compares `fixed` `g*` values as strings.
- The date/time and duration values hold a year in `i32`, the other duration
  fields in `u32` and the seconds in a 96-bit decimal; literals beyond those
  are refused (unchanged; now documented in `types::value`). A seconds number
  with more fraction digits than the typed value holds (28) is valid: the
  typed value holds it truncated toward zero (it was rounded, and `…59.999…`
  with 29 nines became an invalid second 60); the facets, value constraints
  and identity constraints compare the literal as written, and the validator
  reports the warning `xs-seconds-capacity`.

**Identity constraints and the PSVI**

- Keyrefs see only their own element's keys. A `keyref` is checked against the
  identity-constraint table of the element that declares it — its own keys and
  uniques and those of its descendants (Structures §3.11.4 clause 4.3,
  §3.11.5). A key declared on a sibling or an ancestor of that element no
  longer satisfies it; such instances were accepted and are now invalid
  (`cvc-identity-constraint.4.3`).
- `refer` may name a key declared later. A keyref's `refer` is resolved once
  every identity constraint of the schema is known, so a key or unique
  declared later in the document, on a local element, or in another schema
  document of the namespace is found. Such schemas were refused with
  `src-identity-constraint`.
- The end-of-element `SchemaInfo::is_nil` is the [nil] property (Structures
  §3.3.5.3): `false` for an element with `xsi:nil="true"` that has character
  or element children (`cvc-elt.3.2.1`, still reported). The start-of-element
  value still says whether the element is nilled.

**Typed documents**

- A typed document (`build_typed_document`, `build_typed_document_with`,
  `TypedBuilderHandler`) is the XDM instance of the PSVI in two more ways
  (XDM 1.0 §6.2.4, §6.7.4):
  - each defaulted attribute is an attribute node, and a valid empty element
    that takes its `default` / `fixed` value has a text node with it. A QName
    in such a value is written with a prefix the instance binds to its
    namespace; a prefix is declared on the element when none is (a QName in
    no namespace where a default namespace is in scope keeps its lexical
    form). `with_defaults_as_nodes(false)` restores the old behaviour for
    defaults;
  - a text node that is all white space is not built in element-only
    content.
- In a typed document (`build_typed_document`, `build_typed_document_with`), a
  valid attribute and a valid element of a simple type or with simple content
  have their [schema normalized value] as their string value (XDM 1.0 §6.2.4,
  §6.3.4): an `xs:token` value read as `"  a   b "` is `"a b"`. Such an
  element keeps one text node, none for an empty value, beside its comments
  and processing instructions; invalid nodes and mixed or element-only content
  keep their text as read. XSD 1.1 assertions see the same string values.

**Documentation**

- Documented: `SchemaInfo::typed_value` is kept whatever
  `ValidationFlags::BUILD_PSVI_TYPED_VALUES` says for an element that took its
  declaration's `default` / `fixed` value and for elements and attributes
  whose type is or can hold `xs:ID`, `xs:IDREF`, `xs:QName` or `xs:NOTATION`
  values.
- The guides in `doc/` are compiled and run with the crate's doctests, and
  two are new: [What's New in 0.3](doc/WHATS_NEW_0_3.md) and
  [Upgrading to 0.3](doc/UPGRADING_0_3.md).
- docs.rs builds the documentation with every feature (`all-features = true`),
  so the asynchronous loading API (`async`: `AsyncSchemaLoader`,
  `SchemaSetBuilder::compile_async`, `load_and_process_schema_async`, …) is
  documented there too; it was left out. The crate documentation lists the
  Cargo features and what each adds.

### Deprecated

- `ValidationFlags::PROCESS_IDENTITY_CONSTRAINTS`. Identity constraints are
  always enforced — they are part of an element's validity (Structures
  §3.3.4.3 clause 6) — and the bit never had an effect; remove it.
- `XPathValue::as_str` and `XmlItem::as_str`: they return an owned
  `Option<String>`, not the borrow the name suggests. Use `to_owned_string`,
  which returns the same.

### Fixed

**XPath**

- Casting an `xs:QName` or `xs:NOTATION` to `xs:string` or `xs:untypedAtomic`
  (`xs:string($q)`, `$q cast as xs:string`) raised `XPTY0004`; it gives
  `prefix:local`, or the local name (F&O §17.1.2). Every other string
  conversion of such a value — `fn:string`, `concat`, `string-join`,
  `XmlValue::to_string_value`, `Display` — gave an internal debug form
  (`QName(Some(NameId(…)):…)`) and now gives the same lexical form.
- `schema-element(N)` / `schema-attribute(N)` with an `N` that is not declared
  is the static error XPST0008 (XPath 2.0 §2.5.4.4, §2.5.4.6), also when no
  schema set is attached.
- A union or list type as the type of `instance of`, `treat as`, `cast` or
  `castable` is the static error XPST0051 (XPath 2.0 §2.5.4.2).
- `instance of` / `treat as` a user-defined atomic type match by derivation
  (XPath 2.0 §2.5.4.2); they were always false.
- `instance of` / `treat as` `element(N)` expand an unprefixed `N` with the
  default element namespace, as a path step does (XPath 2.0 §2.5.4).
- `element(*, xs:anyAtomicType)` / `attribute(*, xs:anyAtomicType)` match
  annotated atomic nodes with an XSD 1.0 schema set too.
- `document-node(E)` matches a document with exactly one element child and
  otherwise only comments and processing instructions (XPath 2.0 §2.5.4.2), in
  every form of the test.
- `xs:NOTATION(…)` and `xs:anyAtomicType(…)` name no function (XPST0017, XPath
  2.0 §3.10.4); they were XPST0051 and a dynamic `XPTY0004`.
- A failed `treat as` says which sequence type was expected and what the
  operand was.
- XPath SequenceType matching (`instance of`, `treat as`, `element(N, T)`,
  `attribute(N, T)`, `schema-element`, `schema-attribute`,
  `ItemType::matches_item`) no longer treats a member type of a union as
  derived from the union; XPath 2.0's derives-from is restriction and
  extension only. Validation is unchanged.
- XPath: a cast to a built-in type no longer keeps the user-defined
  `schema_type` of a value whose type code already matches (F&O §17.3: the
  result has a new type annotation).
- XPath: an unprefixed constructor function call is expanded with the default
  function namespace, not the default element/type namespace (`integer('1')`
  with the XML Schema namespace as default function namespace was `XPST0051`).
- XPath: casting `NaN`, `INF` or `-INF` to `xs:decimal`, `xs:integer` or a type
  derived from them raises `FOCA0002` (F&O §17.1.3.3, §17.1.3.4), not
  `FORG0001`.
- XPath: casts between `xs:QName` and `xs:NOTATION` (and types derived from
  them) raise `XPTY0004`, as the casting table of F&O §17.1 requires.
- XPath: `fn:ceiling`, `fn:floor`, `fn:round` and `fn:round-half-to-even` of a
  value of a type derived from `xs:integer` return an `xs:integer` (F&O §6.4).
- `fn:resolve-uri` resolves a reference that contains characters `xs:anyURI`
  allows but a URI holds only escaped (a space, for example) instead of
  raising FORG0002, and returns it unescaped.
- `fn:local-name-from-QName` and `fn:prefix-from-QName` return `xs:NCName`,
  and `fn:in-scope-prefixes` returns its prefixes as `xs:NCName`, as F&O
  specifies.
- The typed value of a union-typed element or attribute is, for XPath, the
  value of the member type that validated it (XDM 1.0 §3.3.1.2):
  `data($n) instance of my:member` is true for a user-defined member type.
- A year `-2147483648` is written as itself (was `--2147483648`).
- `fn:adjust-dateTime-to-timezone` and `fn:adjust-date-to-timezone` raise
  FODT0001 when the adjusted year is out of range (a debug build panicked, a
  release build wrapped the year).
- XSD 1.1 type alternatives: a test that calls an XML Schema constructor
  function that does not exist (`xs:anyAtomicType('a')`, `xs:NOTATION('a')`)
  or casts to `xs:NOTATION` / `xs:anyAtomicType` makes the schema invalid
  (`src-ct-alternative`, Structures §3.12.6); the alternative was skipped.

**Facets and the value space**

- A restriction of an enumerated simple type that adds no `enumeration` of its
  own (`<xs:restriction base="t:color"/>`, or one adding only `maxLength`,
  `pattern`, a bound, …) keeps its base type's enumeration (Structures 1.1
  §3.16.6.4): instance validation, `cast as` / `castable as` and the
  constructor functions accepted any value of the primitive type before, in
  both XSD versions. A further restriction enumerating values outside the
  inherited enumeration, and a default or fixed value outside it, are now
  schema errors (QName and NOTATION enumeration values are compared by their
  lexical form).
- `NaN` no longer satisfies `minInclusive`, `maxInclusive`, `minExclusive` or
  `maxExclusive` of a simple type derived from `xs:float` or `xs:double` (it
  is incomparable with every other value). A `NaN` bound admits no value in
  XSD 1.1; in XSD 1.0 mode an inclusive `NaN` bound admits `NaN` alone (XSD
  1.0 §3.2.4). A bound written with surrounding whitespace is no longer
  ignored.
- A date/time value without a time zone offset no longer equals an enumerated
  value with one, or the reverse (`2000-01-01` against `2000-01-01Z`), and it
  satisfies a bound with an offset — or a value with an offset a bound without
  one — only when it does so with both +14:00 and −14:00 imputed (Datatypes
  1.1 §D.2.1). This tightens bounds: `2000-01-01T00:00:00` no longer satisfies
  `minInclusive="2000-01-01T00:00:00Z"`, `2000-01-01Z` no longer satisfies
  `minInclusive="2000-01-01"`, and `12:00:00` no longer satisfies
  `minInclusive="00:30:00Z"`.
- `xs:gMonth` values are ordered as months on the 1972 time line (Datatypes
  1.1 §E.3.4): with offsets of ten hours and more, bounds accepted values
  outside them (`--07+14:00` under `maxInclusive="--06-14:00"`) and rejected
  values inside them (`--07+14:00` under `minInclusive="--06-14:00"`).
- `enumeration` of `xs:hexBinary` and `xs:base64Binary` types compares octet
  sequences (`0A` is `0a`), and of the `xs:gYearMonth`, `xs:gYear`,
  `xs:gMonthDay`, `xs:gDay` and `xs:gMonth` types values (`--02Z` is
  `--02+00:00`, `---16+13:00` is `---15-11:00`).
- A complex type with simple content checks the facets of its `xs:restriction`
  as a simple type's: bounds and digits were ignored (a 0–100 `xs:double`
  content accepted `101` and `NaN`), enumerations compared strings, a list's
  `length` counted characters, and XSD 1.1 `xs:assertion` facets were not
  evaluated. A `whiteSpace` facet of the restriction now normalizes the value
  before every facet of the type — the base type's length, pattern and
  enumeration included — and before its assertions (`$value`, `xs:assert`
  too), and the `[schema normalized value]` and the typed value are the
  normalized string. An element's `default` or `fixed` value must satisfy
  these facets as well.
- `xs:QName` and `xs:NOTATION` values are validated in their value space
  (Datatypes §3.3.18): `enumeration` compares expanded names — each enumerated
  value read with the namespace bindings in scope where it is written, an
  instance value with its element's — so `e:Sender` with `e` bound to the
  right namespace matches `tns:Sender`, and `tns:Sender` with `tns` bound
  elsewhere does not; `pattern` still constrains the lexical form. The same
  holds for lists and unions of them, `fixed` values, the typed values of a
  typed document, simple-content restrictions of complex types (which rejected
  every value), and casts and constructor functions for types derived from
  them. An XSD 1.1 assertion's `$value` is the QName value, and an element's
  typed value (`SchemaInfo::typed_value`) is the QName value too. Schema
  checks compare QName and NOTATION enumeration and fixed values by expanded
  name: a restriction may write its base's values with another prefix.
- A union type's `enumeration` compares values as the union defines them: each
  enumerated literal is the value of the first member type that accepts it,
  and values of different primitive types never match (Datatypes §4.3.5,
  §2.4.1.3). A QName no longer matches a literal that an earlier string member
  reads as a string, nor an integer a literal that an earlier token member
  reads as a token.
- `-0` (and `-00`, …) is a valid `xs:unsignedLong`, `unsignedInt`,
  `unsignedShort` and `unsignedByte` value with every driver, as a default,
  enumeration value or bound, and in casts to derived types; it is also
  accepted as the value of `length`, `minLength`, `maxLength`,
  `fractionDigits`, `minOccurs` and `maxOccurs`.
- A restriction may set `minExclusive` equal to `maxExclusive`; an exclusive
  bound may equal the base's of the same kind also when the base inherited it;
  every bound is checked against the base's bounds of the other kinds
  (`minExclusive="0" maxExclusive="0"` on `xs:unsignedLong` is an error).
- Date/time bounds that are incomparable are no longer reported as out of
  order; in XSD 1.0 the year `-0001` is 1 BCE, directly before `0001`.
- Duration bounds use the partial order of the four reference dateTimes:
  `maxInclusive="P1M"` no longer admits `P28D` – `P31D`, and
  `minInclusive="P1M"` with `maxInclusive="P30D"` compiles; durations whose
  four sums agree are equal (`P400Y` and `P146097D`).
- Durations, `xs:dayTimeDuration` and the date/time time line are compared
  exactly: a fraction of a second added to a large timestamp or duration no
  longer rounds away (`PT0.00000000000000000001S` is above `PT0S`), and the
  largest values no longer overflow (a panic) or compare unequal to
  themselves. The canonical form of a duration with very large fields no
  longer overflows.
- The `g*` types are equal on the time line for `fixed` values, identity
  constraints and (XSD 1.0) attribute-use value constraints; a union's
  `enumeration` compares its member values the same way.
- The `pattern` of the `g*` types constrains the lexical form, not the
  canonical one.
- Facet derivation compares values and checks the facets of every ancestor,
  `length` included; a `whiteSpace` value other than `preserve`, `replace` or
  `collapse` is a schema error; a simple-content restriction's facets are
  checked against its base content type (value space and applicability).
- A QName value whose prefix is bound nowhere is invalid on attributes
  admitted by a `strict` or `lax` attribute wildcard and on elements of a
  union type with a QName member — unless a later member of the union accepts
  the literal (`xs:QName xs:string`), which is then the value; declared
  attributes, list items and identity-constraint fields follow the same rule.
- `xs:untypedAtomic` had no validator ("No validator for type code
  UntypedAtomic"): every string is now a valid, unnormalized value. Without
  `ValidationFlags::XPATH_TYPES` an `xsi:type` naming it is `cvc-elt.4.1`.
- `xs:dayTimeDuration` and `xs:yearMonthDuration` accepted literals that are
  not durations (`PT`, `P1DT`, `P+1D`, `P+1Y`) and, for the constructor
  functions, the same.
- `xs:duration` refuses fields out of order (`P1M1Y`, `PT1M1H`), in schema
  validation and in XPath casts and constructor functions (Datatypes
  §3.3.6.2).

**Lists and unions**

- The typed value of an `xs:NOTATION`-typed node was an `xs:QName` value, and a
  member of a list of `xs:QName` was a string under the QName type code, so
  `eq` and `namespace-uri-from-QName` failed on it.
- The members of a list whose item type is a union are typed with the member
  type that validated each of them (XPath 2.0 §2.5.2) — in `fn:data` and in
  `$value` of an assertion on a simple type and on a complex type with simple
  content: `data(@a)[2] + 1` on `x 1` (a union of `xs:integer` and
  `xs:string`) is `2` (it raised `XPTY0004`), and `$value` of a complex type
  with simple content no longer types every member with the last member's type
  (`abc` was an `xs:decimal`). A member that the union's `xs:decimal` member
  type validated beyond `rust_decimal`'s capacity is an `xs:decimal` with the
  capacity warning, as any other such value.
- `xs:ENTITY` values inside a union value — a union with an `xs:ENTITIES` or
  `xs:ENTITY` member, also as the item type of a list — are checked against the
  document's unparsed entities (Structures §3.16.4); an undeclared entity was
  accepted. The `xs:ENTITY`, `xs:ID` and `xs:IDREF` members of a list of a
  union are recognized by their own member type: an integer member was checked
  as an entity name when the list's last member was an ENTITY, and an ENTITY
  member was not checked otherwise.
- An `xs:QName` or `xs:NOTATION` member of a list whose prefix is not declared
  is invalid (`cvc-datatype-valid.1.2.1`), as an atomic value already was — in
  a list of `xs:QName` with more than one member, in a list of a union with a
  QName member, and in any such list as element content, none of which was
  checked.
- A list type's `enumeration` compares the instance with each enumerated list
  member for member in value space (Datatypes §4.3.5.4, §2.4.1.2): `01 2`
  matches `enumeration="1 2"` on a list of `xs:integer`, and `1 x` matches
  `1.0 x` on a list of a union of `xs:decimal` and `xs:string`. `pattern` still
  constrains the lexical form. A union whose chosen member type is a list
  compares its enumeration the same way (an enumerated list never matched).
- Identity constraints compare list values member for member, each member in
  its own value space (Structures §3.11.4, Datatypes §2.2.1): a list of
  `xs:integer` `1 2` and a list of `xs:decimal` `1.0 2` are equal keys, and an
  integer member of a list of a union no longer equals the string `1` of a
  list of `xs:string`.

**Value constraints**

- `fixed` values compare "equal or identical" (Structures 1.1 cvc-elt
  5.2.2.2.2, Attribute Locally Valid (Use)) instead of structurally: `NaN`
  matches `NaN`, `0` matches `-0`, an `xs:dateTime` or `xs:time` on the same
  instant in another time zone matches, `PT60S` matches `PT1M`, and a union
  value matches whichever member type each spelling chose. A value with a time
  zone never matches one without, and values of different primitive types
  (`xs:float` against `xs:double`) never match. The restriction checks of a
  `fixed` element particle or attribute use compare the same way.
- The schema check of an attribute use against its declaration
  (`au-props-correct`) compares values instead of whitespace-collapsed
  strings: `1.0` against `1` is accepted, and `a  b` against `a b` for
  `xs:string` (which keeps whitespace) is an error. With XSD 1.1, whose
  clause 3 requires identity, `-0` against `0` and one instant in two time
  zones are errors.
- Identity constraints compare durations exactly, by months and seconds:
  `P1M` and `P30DT10H29M6S` are different keys (they compared equal through
  30.436875-day months), and a value of a type derived from `xs:duration`
  matches an `xs:duration` key with the same value.
- `SchemaInfo::is_default` is set when an empty element takes its `fixed`
  value, as for a `default`.
- An empty element that takes its declaration's `default` / `fixed` value
  under an `xsi:type` or a type alternative is validated with the value
  constraint's {lexical form} (Structures §3.3.4.3 clause 5.1.2), as under the
  declared type: a union whose accepting member collapses white space no
  longer hands the overriding type the value as written. Its
  `SchemaInfo::normalized_value` is the {lexical form}, also for
  `xs:anySimpleType`, and the typed document writes it.
- Clause 5.1.1 is checked: an empty element whose `xsi:type` has empty or
  element-only content, or reads the default as another value than the
  declaration's, is invalid (`cvc-elt.5.1.1`).
- An element with `xsi:nil="true"` whose declaration has a `fixed` value is
  invalid (`cvc-elt.3.2.2`, Structures §3.3.4.3 clause 3.2.3.2), and its [nil]
  property is false.
- Under an `xsi:type` or an XSD 1.1 type alternative, an element's content is
  compared by value with the declaration's fixed {value} (Structures 1.1
  §3.3.4.3 clause 5.2.2.2.2: equal or identical), not with the fixed literal
  read under the governing type. In XSD 1.0 mode a {value} of another
  primitive datatype, a string {value}, or a list against an atomic value
  matches through its canonical lexical representation (XSD 1.0 §3.3.4 clause
  5.2.2.2.2; Datatypes 1.0 §2.5.1 and §3.2.x.2, a dateTime in `Z`, the seconds
  as written) read with the element type's white space; no facet of the
  element's type is applied to that form.
- A QName or NOTATION `default` / `fixed` value whose prefix the declaration
  does not bind is a schema error (`e-props-correct.2`, `a-props-correct`), as
  it already was at validation.

**Attribute uses and wildcards**

- A restriction of a complex type that got its attribute wildcard by extension
  is no longer rejected as adding a wildcard (derivation-ok-restriction): the
  base's {attribute wildcard} is the one it has through extension (Structures
  §3.4.2.5), the one its instances are validated with.
- An explicit restriction of `xs:anyType`
  (`<xs:restriction base="xs:anyType">`) may declare an attribute wildcard
  with any `processContents`, as the shorthand `<xs:complexType>` can; it was
  rejected as adding a wildcard. An extension of `xs:anyType` has anyType's
  attribute wildcard (any namespace, `lax`, Structures §3.4.7): attributes it
  does not declare are validated laxly instead of rejected, and a restriction
  of it may keep a wildcard.
- `ValidationRuntime::get_default_attributes` reports every defaulted
  attribute (Structures §3.4.4.2): uses of local declarations, `fixed` as well
  as `default` value constraints, attribute-group uses, and uses inherited
  from base types — a restriction's redeclared or prohibited attributes
  excepted. It used to report only `default` values of global declarations
  used directly or through a group.
- A required attribute inherited from a base type is reported missing when an
  extension or an attribute group marks it `use="prohibited"` — a prohibition
  only stops a restriction's inheritance (Structures §3.4.2.4); such an
  attribute is also accepted on the element instead of being refused as
  prohibited. A `use="prohibited"` attribute beside an attribute group no
  longer hides the group's attribute of the same name.
- Default and fixed attribute values from attribute groups and base types take
  part in identity constraints and in ID/IDREF checks (Structures §3.11.4);
  under XSD 1.1 an inheritable defaulted attribute from a base type is
  inherited by descendant elements. A defaulted value is compared in its
  type's value space, as an attribute the instance carries (an integer default
  `1` and a string default `"1"` are different key values).
- An attribute reference's own `default` or `fixed` value in an attribute
  group wins over its declaration's (`get_default_attributes`, identity
  constraints, ID/IDREF, inherited attributes), as it already did for a
  reference in a complex type.
- Restrictions of complex types read the {attribute uses} as Structures
  §3.4.2.4 builds them, on both sides of the comparison. Newly accepted: a
  restriction whose attribute group marks a required base attribute
  `use="prohibited"` (the group's prohibition is no attribute use, so the
  attribute is inherited, still required); a restriction with its own
  `use="prohibited"` attribute beside an attribute group's required use of the
  same attribute. Newly refused: a restriction that weakens, retypes or
  changes the `fixed` value of an attribute its base still has — the base side
  is the base's complete {attribute uses}, so an extension's or an attribute
  group's "prohibition" further up the base chain no longer hides the base's
  use of it.
- XSD 1.1: an attribute reference without `inheritable` inherits its
  declaration's `{inheritable}`; an explicit `inheritable="false"` on such a
  reference is honoured, also by the restriction check (a restriction that
  turns an inherited `true` into `false` this way is refused; it was
  accepted).
- `get_expected_attributes` lists the attribute uses inherited from base
  types.
- Defaulted attributes whose types are derived from `xs:ID`, `xs:IDREF` or
  `xs:ENTITY` — by restriction, list or union — take part in the ID/IDREF and
  ENTITY checks.

**PSVI, nil and ID/IDREF**

- `fn:id` and the id index find an element whose typed value is a single
  `xs:ID` (a simple type or simple content), in typed documents, annotated
  copies and trees a host binds itself (XDM 1.0 §6.2.4, F&O 1.0 §15.5.2).
- In a typed document, whether a union-typed element or attribute is an ID or
  has the is-idrefs property is decided by the member type its value has with
  the node's in-scope namespaces, as `fn:data` gives it: a value of a QName
  member is no longer filed as an `xs:ID` or `xs:IDREF`.
- An element assessed laxly (matched by a lax wildcard, or the undeclared root
  of a `ValidationRoot::Lax` run, with no usable `xsi:type`) has `[validity]`
  notKnown, also when one of its attributes or descendants is invalid (which
  is still reported).
- An element is nilled only when its declaration is nillable: with no
  governing element declaration, or with a non-nillable one (where `xsi:nil`
  is still reported, `cvc-elt.3.1`), `xsi:nil="true"` neither suppresses the
  check of the content against the element's type nor makes content an error.
  In a typed document only a valid element is nilled.
- XSD 1.1: an `xsi:type` attribute that resolves to no type definition is
  invalid (Structures 1.1 §3.2.4.1 clause 5, `cvc-attribute.5`); the problem
  is still reported once, as `cvc-elt.4.1`, when the element event carries the
  `xsi:type`.
- In a typed document, an element no declaration or type governs is typed
  `xs:anyType` when one of its attributes or descendants was assessed (XDM 1.0
  §3.3.1.1), and stays untyped otherwise.
- XSD 1.1 type alternatives see all of the element's attributes, `xsi:type`,
  `xsi:nil` and the schema location hints included (Structures §3.12.4 clause
  1.1.2), and `xml:` attributes accepted under `ALLOW_XML_ATTRIBUTES`.

**Deep instance trees**

- `drive_navigator` and `drive_buffer_document` validate a tree of any depth:
  the walk is iterative, so an open element costs heap (the runtime's element
  stack, as in the streaming drivers), not stack. They recursed once per
  element level, and a tree about 4,800 levels deep overflowed a 2 MiB thread
  stack in an optimized build (about 2,700 in an unoptimized one) — an abort.
  A tree a host builds itself is bounded by no parse limit. The runtime sees
  the same calls in the same order, so diagnostics are unchanged.
- `fn:deep-equal` and `TreeComparer::deep_equal` / `deep_equal_iter` compare
  trees of any depth the same way (they overflowed a 2 MiB stack at about
  1,500 to 2,800 levels in an optimized build); the result and the order of
  the comparison are unchanged.

**Content models and schema documents**

- XSD 1.1: All Group Limited is enforced — an `xs:all` group (or a reference
  to one) as the content type's particle must have `maxOccurs` 0 or 1, and a
  reference to an all group may not appear in a sequence or choice
  (`cos-all-limited`). In both versions a reference with
  `minOccurs="0" maxOccurs="0"` is no component and places no all group
  anywhere (XSD 1.0 refused one inside a sequence or choice, and as the
  content type); in XSD 1.0 a type whose only particle has
  `minOccurs="0" maxOccurs="0"` has empty content, so white space is refused
  there too.
- An extension of a type without content by an `xs:all` group (inline or
  referenced) is validated as that all group: required members are required
  and each member occurs at most its `maxOccurs` (both versions). XSD 1.1: an
  extension of a base whose content is an empty `<xs:all/>` takes its own
  content (`<xs:group ref>` to an all group, an inline all group, a sequence),
  a mixed one keeps its empty sequence, and an `<xs:group ref>` to an all
  group extends an all-group base by merging (§3.4.2.3.3 clauses 4.2.1,
  4.2.3.2).
- XSD 1.1: `<xs:import>` of the enclosing schema document's own target
  namespace is an error (`src-import`, §4.2.6.2 clause 1.1).
- A simple-content restriction may restrict a built-in member type of the
  base's union content (Type Derivation OK (Simple) clause 2.2.4).
- `SchemaSetBuilder::compile_async` overflowed the stack on a cycle of
  includes.
- The content model of an extension chain was compiled in time exponential in
  the chain's length (25 levels took seconds); the base content model is
  compiled once.
- Recursion bounds of the derivation and compilation passes no longer cut
  legal schemas short (attribute inheritance stopped after 50 derivation
  levels, attribute groups after 20 levels, group references after about 50).
- "Unexpected element" errors in schema documents carry their location.
- The embedded schema for the XML namespace is the current W3C edition: it
  declares `xml:id` and allows an empty `xml:lang`. `assets/NOTICE.md` records
  its source and the W3C licence that applies to it.
- The embedded schema for the XLink namespace (`XLINK_XSD`,
  `embedded://xlink.xsd`) is byte-identical to the W3C original,
  `http://www.w3.org/XML/2008/06/xlink.xsd`: the shipped copy had LF line ends
  and three blank lines without their trailing space. Nothing it declares
  changes. `assets/NOTICE.md` records its source and the W3C licence that
  applies to it.
- An attribute that `xs:schema` does not allow (or an invalid value of one it
  does) is reported with its name and location instead of the internal error
  "Root frame did not produce a schema result".

### Performance

- Unique Particle Attribution: the epsilon closure of each content-model state
  reuses its working storage instead of building a hash set per state. Large
  WSDL schema sets compile up to 2.7 times faster (NetSuite 0.47 s → 0.24 s,
  0.36 s → 0.13 s under XSD 1.1; vSphere 66 → 53 ms; Workday Human Resources
  25 → 20 ms).
- Key, unique and keyref tables are indexed: validating a document with
  100,000 keys and 100,000 keyrefs takes under half a second instead of over
  five minutes.
- Each `xs:pattern` is compiled once: XSD 1.1 patterns were compiled two to
  eighteen times (a retry per unknown block name, then a second, anchored
  program), XSD 1.0 patterns twice. A first compile of a pattern-heavy XSD 1.1
  schema takes about a third less time.
- With the new engine each Unicode category set is built once per process
  instead of at every compile: compiling 400 distinct XSD 1.1 patterns took
  163 ms and takes 4.4 ms.
- `fn:translate` with a long `$mapString` is linear instead of
  `|$arg| × |$mapString|` (a map of a whole Unicode category took minutes).
- Validating list values is about 5–10 % faster: the members of a list of a
  union are no longer converted to strings and validated again.
- A path step with a named kind test (`element(c)`) compares names without
  allocating, about twice as fast; `instance of` / `treat as` resolve their
  type once per expression.
- A `BufferDocument` finds the namespaces in scope at an element without
  visiting its ancestors. Validating a deep document (`drive_buffer_document`,
  `drive_navigator`), serializing it, or reading its `namespace::` axis or
  `fn:in-scope-prefixes` took time quadratic in its depth, about 9 s each for
  100,000 levels. Where every element declares the default namespace again, as
  some generators write, it was cubic: 2,000 levels took 9.5 s. 100,000 levels
  now take 0.01–0.06 s. Every answer is unchanged. The document keeps 4 more
  bytes per namespace declaration and up to 16 per element that declares one.

## [0.2.3] - 2026-10-15

### Behaviour changes

This release removes no public item and changes no signature. It fixes panics
and validation defects — three of which accepted invalid instances — so some
results change. Those changes are listed here; the remaining fixes are under
*Fixed* and *Performance*.

- **Wildcards across namespaces.** `##other` and `##targetNamespace` in a
  wildcard now always refer to the target namespace of the schema document
  that declares the wildcard (Structures §3.10.2.2), also when the wildcard is
  inherited by an extension in another namespace or comes from a model group
  of another namespace. Such wildcards were read in the deriving type's
  namespace, so valid instances were rejected and **invalid instances were
  accepted**. Unique Particle Attribution (`cos-nonambig`) is now decided with
  each wildcard's own namespace too: schemas that were falsely rejected compile,
  and conflicts through a model group of another namespace — a wildcard and an
  element, or two wildcards — are now found (as Xerces-J); likewise the XSD 1.1
  wildcard type-table check (§3.8.6.3).
- **`##other` attribute wildcards (XSD 1.1).** `<xs:anyAttribute
  namespace="##other"/>` no longer admits unqualified attributes in XSD 1.1
  mode: `##other` excludes ·absent· as well as the target namespace (Structures
  §3.10.2.2), as it already did in XSD 1.0 and for `<xs:any>`. Such attributes
  were **accepted**. Attribute-wildcard intersections, extension unions and
  restriction checks use the corrected set, so restricting an `##other`
  attribute wildcard to `##local` or to `notNamespace="##targetNamespace"`, or
  adding an unqualified attribute the base wildcard does not allow, is now
  rejected (`derivation-ok-restriction`), and restricting
  `notNamespace="##targetNamespace ##local"` by `##other` is now accepted.
- **Empty extension content.** A `complexContent` extension whose explicit
  content is empty — `<xs:sequence/>`, `<xs:all/>`, `<xs:choice minOccurs="0"/>`
  or a model group with `maxOccurs="0"` — now has its base type's content type
  (Structures §3.4.2.3.3 clause 4.2.2), as with no particle at all. Such
  extensions were rejected; the compiled content model (and the
  `compiler::inspect` view) is now the base's.
- **`xs:decimal` beyond `rust_decimal`.** Every `xs:decimal` value is validated
  exactly, at any size and precision. A valid value that `rust_decimal::Decimal`
  cannot hold exactly (a magnitude above 79228162514264337593543950335, or more
  than 28 fraction digits) is no longer rejected
  ([#25](https://github.com/semyonc/xsd-schema/issues/25)) nor rounded: its typed
  value is its canonical representation (Datatypes §3.3.3.2: no `+`, no leading
  or trailing zeros, no decimal point for an integer), an `XmlAtomicValue::String`
  with the `xs:decimal` type code (`XmlValue::as_decimal` returns `None`), and
  the validator reports a warning with code `xs-decimal-capacity` (Datatypes
  §5.4). `XmlAtomicValue::Decimal` is unchanged. See
  [Implementation Limits](doc/IMPLEMENTATION_LIMITS.md).
- **Decimal facets on the exact value.** `totalDigits`, `fractionDigits` and the
  bound facets of `xs:decimal` and the integer types are decided on the exact
  value: values with more than 28 fraction digits are no longer checked after
  rounding (`fractionDigits="28"` accepted 29 fraction digits), bound literals
  larger or more precise than `rust_decimal` holds are enforced instead of
  rejected when the schema is compiled, integer values above
  79228162514264337593543950335 are checked against their facets (they were
  not), and `totalDigits` counts leading fraction zeros as Datatypes §4.3.11.3
  defines (`0.05` needs two digits). `enumeration` on these types compares
  values: `1.00` matches `1.0`, and `+1` and `01` match `1`.
- **XPath decimals.** Casting a string to `xs:decimal`, and a decimal literal,
  follows F&O §17.1.1: a value too large to be held raises `FOAR0002` (was
  `FORG0001`), a nonzero value whose magnitude is below 10⁻²⁸ underflows to `0`
  (F&O §6.2), and any other value with more digits than are held raises
  `FOCA0006` instead of being rounded. A decimal held as a string compares
  exactly and casts to `xs:string` (its canonical form, F&O §17.1.2),
  `xs:boolean`, `xs:integer` (truncation), `xs:double` and `xs:float` (nearest
  value); arithmetic on it raises `FOAR0002`.
- **XSD 1.1 assertions on such values.** An assertion (`xs:assert`,
  `xs:assertion`) whose evaluation fails only because it computed with an
  `xs:decimal` beyond `rust_decimal`'s capacity is not counted as false: its
  outcome is unknown, and the value carries the `xs-decimal-capacity` warning
  (Datatypes §5.4). Any other error still fails the assertion (Structures
  §3.13.4.1), also when such a value occurs elsewhere in the instance — an
  overflow of values that are held, a division by zero, a literal that cannot
  be cast.
- **All-groups (XSD 1.1).** An element that both an element particle and a
  wildcard of an `xs:all` group can take is now attributed to the element
  particle (Structures §3.8.4.1.3); it went to whichever came first in
  declaration order. A wildcard declared before the element, or inherited from
  the base type of an all-group extension, captured the element, so valid
  instances were rejected, and an element taken by a `processContents="skip"`
  wildcard was not validated against its declaration. Once the element
  particle's `maxOccurs` is used up, further matching elements go to the
  wildcard, as before. Verdicts change in both directions: for example
  `<xs:all><xs:any/><xs:element name="a" maxOccurs="2"/></xs:all>` now rejects
  `<a/><a/>` and accepts `<a/><x/><a/>`.
- **Conversion API.** `TypeConverter::to_decimal` (and `promote_to` with
  `xs:decimal`) of an `xs:untypedAtomic` follows F&O §17.1.1 like the XPath
  cast: a nonzero magnitude below 10⁻²⁸ gives `0` (it was rounded, sometimes
  to ±10⁻²⁸), a value too large gives `Err(ConversionError::Overflow)` (it was
  `InvalidValue`), and one more precise than `rust_decimal` holds gives
  `Overflow` too (it was rounded); a decimal held in lexical form gives
  `Overflow`;
  `TypeConverter::cast` of such a string to `xs:decimal` now succeeds, with the
  canonical form as the value; `XmlValue::as_double` returns the nearest double for a decimal
  held in lexical form; `xpath::error::QNAMED_ERROR_CODES` includes `FOCA0006`.
  `compiler::inspect` shows a wildcard used in another namespace's content
  model with its namespaces resolved (`Not([…])`, `List([…])`) rather than as
  `##other` or `##targetNamespace`.

### Fixed

- A schema document that fails to assemble (for example on a duplicate
  declaration, `sch-props-correct`) made the next document load panic with an
  index out of bounds. The error is now reported, and the failed document leaves
  nothing in the schema set — none of its components, name bindings, source map
  or deferred parsing errors. Before, its declarations could also replace
  earlier ones of the same name.
- Extending `xs:anyType` or a mixed type with empty explicit content was rejected
  with `cos-ct-extends`; see *Behaviour changes*. Under XSD 1.0 a
  `<xs:sequence/>` extension of a simple-content base is accepted as the base's
  content type, and `maxOccurs="0"` explicit content whose declarations would
  conflict with the base's no longer counts (Element Declarations Consistent
  applies only to components that exist, §3.8.2). XSD 1.1 still rejects complex
  content over a simple-content base.
- An XSD 1.1 extension inheriting the base's open content was rejected with
  `cos-ct-extends` when the base's wildcard used `##other` or
  `##targetNamespace` from another namespace.
- XPath `xs:decimal` arithmetic that overflowed `rust_decimal` (`+`, `-`, `*`,
  `div`, `idiv`, `mod`, and `xs:dayTimeDuration` multiplied or divided by a
  decimal) panicked; it now raises `FOAR0002` (`FODT0002` for the duration).
- `fn:round-half-to-even` on an `xs:decimal` with a precision of −19 or less
  overflowed `i64` computing its scale (a panic in debug builds); it is now
  exact, or `FOAR0002` when the result exceeds the range (5 × 10²⁸ with
  precision −29 rounds to the even multiple, 0). A decimal just above a
  midpoint is no longer rounded as the midpoint
  (`round-half-to-even(5.0000000000000000000000000001, -1)` gave 0; it gives
  10), and an `xs:integer` with a very large negative precision (such as
  −2147483647) no longer computes 10^k for minutes.
- An `xs:integer` beyond `rust_decimal`'s range compared with, or promoted to,
  `xs:decimal` raised an internal error; comparisons are now exact and
  arithmetic raises `FOAR0002`. `fn:distinct-values` and `fn:index-of` never
  found two such integers equal.
- XPath `div`, `idiv` and `mod` of an `xs:decimal` or `xs:integer` by zero
  raise `FOAR0001` (F&O §6.2.4–§6.2.6) also when the dividend is beyond
  `rust_decimal`'s range; they raised `FOAR0002`.
- An `xs:decimal` zero is never negative: `-0.0`, unary minus on a decimal
  zero, `fn:ceiling` of a decimal between −1 and 0,
  `fn:seconds-from-duration` of a negative duration without seconds, and a tiny
  negative `xs:float` or `xs:double` cast to `xs:decimal` (in XPath and through
  `TypeConverter`) gave `-0`; they give `0`, and a decimal zero always displays
  as `0`. `xs:float` and `xs:double` keep IEEE negative zero.
- Bound consistency (a lower bound not above an upper bound, Datatypes
  §4.3.7–§4.3.10) is decided in the type's value space: exactly for
  `xs:decimal` and the integer types, on float values for `xs:float`. An
  `xs:float` restriction whose bounds are the same float but different doubles
  (`0.1000000001` and `0.1`) was rejected with `cos-st-restricts`.
  `FacetSet::merge_with_base`, which does not know the type, compares the bounds
  as doubles as before.
- After `SchemaSet::source_maps.drop_all()`, every schema document parsed
  afterwards got document id 0, so whatever is looked up by document — the
  target namespace that a wildcard's `##other` and `##targetNamespace` refer
  to, an assertion's `xpathDefaultNamespace` — was read from the first
  document. A document's id is now its index in `SchemaSet::documents`.
- Identity-constraint fields, fixed and default values and union enumerations
  compare decimals by exact value, and a union with an `xs:decimal` member no
  longer validates a large decimal against a later member such as `xs:string`.
  An item of a list whose item type is a union reports the
  `xs-decimal-capacity` warning when its decimal member holds it.

### Performance

- Schema compilation, Unique Particle Attribution: the `cos-nonambig` check
  rebuilt the substitution-group map for every complex type and compared every
  pair of element particles reachable from each content-model state. It now
  builds the map once per schema set and finds competing particles through an
  index from expanded name (own and substitutable names) to the first particle
  carrying it. Verdicts and reported errors are unchanged — a differential test
  compares the check with the previous one on generated content models, and
  both W3C suites give the same results. Large WSDL schema sets compile one to
  two orders of magnitude faster (vSphere 10.4 s → 0.09 s, NetSuite 5.0 s →
  0.5 s, Workday Financial Management 2.1 s → 0.04 s), with unchanged peak
  memory. `check_upa` and `check_all_group_upa` are unchanged.

## [0.2.2] - 2026-10-10

### Behaviour changes

This release removes no public item and changes no signature. It fixes
validation defects, and validation is stricter as a result: some schemas and
instances that 0.2.1 accepted are now rejected. Each point is detailed under
*Changed* or *Fixed*.

- **Content models.** Children that an optional or repeated group forbids are
  now invalid — `(X, Y*)?, Z` accepted `<Y/><Z/>` although `Y` may only
  follow `X` — and so is empty content for a choice whose other branches have
  `maxOccurs="0"`. `NfaFragment::repeat_star` and `repeat_plus` now wrap the
  loop in a fresh entry and exit state, two states more; code that inspects a
  fragment's structure, rather than the language it accepts, sees that, and
  state numbers in `inspect_content_model` reports shift. In debug builds
  `NfaFragment::concat`, `alternate`, `optional` and `fragment_to_table` now
  assert that nothing inside a fragment re-enters its start state or leaves
  its end state, so a hand-built fragment that breaks this panics there.
- **Date and time lexical forms.** A timezone offset must match `timezoneFrag`
  exactly (two-digit hours and minutes, minutes below 60, at most `14:00`),
  month and day fields are exactly two digits, and nothing may follow a
  negative-year date. Such values are invalid, XPath casts from them raise
  `FORG0001`, and `castable as` returns `false` for them.
- **XSD 1.0 restriction.** An element declared directly in a restriction no
  longer restricts a base choice whose `minOccurs` is 2 or more. The other way
  round, an element restricting an optional choice through an optional branch
  — UBL 2.1's XAdES `XAdESTimeStampType` — is now accepted.

### Changed

- Under XSD 1.0, an element declared directly in a restriction no longer
  restricts a base choice whose `minOccurs` is 2 or more: `a{2,2}` against
  `choice{2,2}(a, b)` is now rejected. RecurseAsIfGroup fixes the implicit
  group's occurrence range at 1..1, which fails Occurrence Range OK against
  the base choice. That is the letter of the 1.0 Recommendation, unchanged by
  any erratum, and what Xerces-J and .NET implement; processors that accept it
  (XSV, Saxon) deliberately depart from 1.0 towards the 1.1 rule. A repeated
  group that particle normalization folds into the same range, such as
  `sequence{2,2}(a)`, is still checked as a group and accepted. Against a
  repeated choice with `minOccurs` 0 or 1 the previous, laxer result is kept,
  as W3C `particlesZ001`'s schema test expects. XSD 1.1 restriction is
  language subsumption (§3.4.6.4) and accepts all of these.

### Fixed

- Under XSD 1.0, `derivation-ok-restriction` rejected an element restricting
  an optional choice through a branch that is itself optional — for example
  `XAdESTimeStampType` in the XAdES 1.3.2 schema used by UBL 2.1, which
  restricts `choice{0,1}(Include{0,unbounded}, ReferenceInfo{1,unbounded})`
  to `Include{0,unbounded}`. A base choice was checked by folding its
  occurrence range into each branch, never by the XSD 1.0 §3.9.6 rule, and a guard
  that keeps this shortcut from accepting an optional element against a
  *required* branch (W3C `particlesHa161`, invalid for 1.0) tested the derived
  element's `minOccurs` rather than the branch it maps to. For a base choice,
  Particle Derivation OK (Elt:All/Choice/Sequence -- RecurseAsIfGroup) is now
  applied first: the
  element, wrapped in an implicit `choice{1,1}`, is checked with RecurseLax,
  and the guard and the folding fallback apply only when that fails. XSD 1.1
  already accepted the schema. Both W3C suites are unchanged (identical
  failure sets), and so is the GAEB DA XML 3.3 corpus.
- The timezone offset of the date/time types was parsed as two integers
  around a `:`, so malformed and out-of-range offsets were accepted —
  `+1:30`, `+01:60`, `+14:01`, `+15:00`, and `+01:-30`, which read as
  `+00:30` — and `09:15:00+15:00`
  was a valid `xs:time` with a 15-hour offset (found with UBL invoice
  fixtures). The offset must now match `timezoneFrag` (Datatypes §D.2.2)
  exactly: two-digit hours and minutes, minutes below 60, and at most `14:00`
  either way. In XPath, a cast from such a string — `cast as`, an `xs:*`
  constructor function, or a comparison that casts an untyped value — now
  raises `FORG0001`, and `castable as` returns `false`.
- The month and day fields of `xs:date`, `xs:dateTime`, `xs:gYearMonth`,
  `xs:gMonthDay`, `xs:gDay` and `xs:gMonth` were parsed as integers and only
  range-checked, so `2002-002-15`, `2002-2-15`, `---001` and `--+2` were
  accepted. They must now be exactly two digits (`monthFrag`, `dayFrag`).
  And with a negative year, `xs:date` and `xs:gYearMonth` ignored anything
  after the last field: `-2024-01-15-junk` was a valid date, and
  `-2024-01-15-15:00` was accepted with a `-15:00` offset. Such values are
  now invalid, and XPath casts from them raise `FORG0001`.
- Instance validation accepted children that an optional or repeated group
  forbids when the group starts or ends with an unbounded particle:
  `(X, Y*)?, Z` accepted `<Y/><Z/>` although `Y` may only follow `X`, and
  so did `(X, Y+)?`, `(Y*, X)?`, `(X, Y*){0,3}`, `(X, Y*)*` and
  `choice{0,1}(sequence(X, Y*))` (found with GAEB DA XML 3.3, where DA85
  `tgItem` accepted `QtySplit` without `Qty`). The content-model compiler drew
  the loop edge of `*` and `+` between the repeated particle's own boundary
  states, so the bypass of the enclosing optional group, or the link to its
  next particle, ran into or out of the loop. Loops now get their own entry
  and exit states. Present in every release since 0.1.0. Both W3C suites are unchanged
  (identical failure sets), and so is the GAEB corpus.
- A particle with `minOccurs="0" maxOccurs="0"` inside an `xs:choice` made the
  choice accept empty content: `choice(e1{0,0}, e2)` accepted no children
  although `e2` is required. Such a particle maps to no component at all
  (Structures §3.3.2, §3.7.2, §3.8.2, §3.10.2), and it is now left out of
  the choice; a choice left with no particles accepts nothing unless it is
  itself optional. It is also no longer a sibling for `notQName="##definedSibling"`.

## [0.2.1] - 2026-10-03

### Behaviour changes

This release removes no public item and changes no signature, but it fixes a
large number of XPath 2.0 conformance defects, and some expressions now give a
different, correct answer or raise an error where they used to return one.
This list names them by theme; each point is detailed under *Fixed*, or under
*Added* where it says so.

- **Validation outcome.** An element's PSVI `[validity]`, and so
  `DriveOutcome::root_validity` and the validity an end-element event reports,
  now reflects its children, attributes and identity constraints and, for the
  validation root, the ID/IDREF table. An instance with an invalid descendant
  — a bad value, a failing assertion, a duplicate key, a dangling IDREF and so
  on — used to report the error but leave the root `Valid`; the root is now
  `Invalid`. Errors inside a laxly assessed subtree still leave it as it was.
  Which errors are reported is unchanged.
- **Paths and axes.** `/` evaluates its right-hand operand once per node, so
  results come in document order without duplicates and `//t[1]` selects the
  first `t` child of each parent rather than the first `t` in the document. An
  abbreviated `attribute(…)` step uses the attribute axis; `following::` no
  longer skips subtrees; `preceding::` is delivered in reverse document order,
  and the root has none; a name test selects only nodes of its axis's
  principal node kind, and works on the `namespace::` axis; in a step, the
  name of `element(N)` / `attribute(N)` and the type of `element(N, T)` /
  `attribute(N, T)` are honoured and `schema-element(N)` /
  `schema-attribute(N)` are declaration-aware; `xmlns=""` is no longer exposed
  as a namespace node. A leading `/` or `//` raises `XPDY0050` when the root of
  the context node's tree is not a document node.
- **New static errors** — the expression no longer compiles: a QName used as
  an `AtomicType` that is not an atomic type (`XPST0051`); `xs:NOTATION` or
  `xs:anyAtomicType` as the target of `cast as` or `castable as` (`XPST0080`);
  a `TypeName` in `element(N, T)` / `attribute(N, T)` that is neither a
  built-in type nor a type of the static context's schema set (`XPST0008`),
  which without a schema set is any name outside the XML Schema namespace; an
  unbound prefix inside a kind test (`XPST0081`); a numeric literal whose
  exponent has no digits, such as `1e` (`XPST0003`).
- **New dynamic and type errors.** An operator applied to operand types XPath
  2.0 does not define raises `XPTY0004`, and a general comparison no longer
  reports `false` for such a pair; unary `+` on a non-numeric operand, which
  returned it unchanged, raises `XPTY0004` too. An operand or built-in
  function argument of more than one item where at most one is allowed, and an
  operand of `is`, `<<` or `>>` holding more than one node, raise `XPTY0004`
  instead of `XPDY0050`; `fn:name`, `fn:root` and the other functions with a
  `node()?` parameter raise `XPTY0004` for several nodes or an atomic value
  instead of using the first node or answering as for the empty sequence.
  `treat as` raises `XPDY0050` on every failure. `inf`, `Infinity` and `nan`
  are no longer numbers (`FORG0001` in a cast, `NaN` from `fn:number`).
  `fn:sum` and `fn:avg` of a number and a duration, or of the two duration
  types, raise `FORG0006`; `idiv` raises `FOAR0002` for a NaN operand or an
  infinite dividend. A `$collation` the host does not supply raises `FOCH0002`
  instead of being ignored; `fn:tokenize` and `fn:replace` report an invalid
  pattern, flags or replacement whatever the input; `fn:matches`,
  `fn:replace` and `fn:tokenize` reject `(?` and the `q` flag;
  `fn:resolve-uri` raises `FORG0002` for more unusable base URIs. In the other
  direction, an `xs:untypedAtomic` operand of `to` is cast to `xs:integer`
  instead of raising `XPTY0004`, and `() treat as empty-sequence()` succeeds.
- **Atomization.** A list-typed node atomizes to one item per member, through
  `compose::Value` as well; a namespace node to `xs:string`; an element of
  mixed complex content (including `xs:anyType`) to `xs:untypedAtomic`, and
  one of empty content to the empty sequence; a nilled element makes a value
  comparison or arithmetic return the empty sequence; built-in functions
  atomize their arguments instead of reading the string value.
- **Functions.** `fn:index-of` and `fn:distinct-values` compare with `eq`
  (`index-of(xs:token('a'), 'a')` is now `1`); `fn:tokenize` keeps
  zero-length tokens; `fn:sum` keeps `xs:integer`, and `sum((), ())` is the
  empty sequence; `fn:min` and `fn:max` accept every ordered type and return
  NaN in the numbers' common type; `fn:round-half-to-even` decides a tie on
  the exact value and no longer returns NaN for a large precision;
  `fn:namespace-uri-for-prefix` returns the empty sequence for an unbound
  prefix; `fn:id` follows F&O §15.5.2 (normalized values, XML-whitespace
  tokens, `xs:ID`-typed attributes, `FODC0001` outside a document);
  `fn:deep-equal` follows F&O §15.3.1; `fn:nilled` reads the PSVI property;
  `fn:base-uri` of namespace and parentless attribute nodes, the error codes
  of `fn:resolve-QName` and `fn:subsequence` with infinite or NaN arguments
  are corrected.
- **SequenceType matching.** `xs:untypedAtomic` is no longer an `xs:string`,
  and `xs:dayTimeDuration` and `xs:yearMonthDuration` are `xs:duration`s; the
  `TypeName` of `element(N, T)` / `attribute(N, T)` is matched in
  `instance of` and `treat as`, so an untyped node no longer matches an
  ordinary schema type.
- **Lexer.** String literals are no longer entity-decoded a second time;
  `for`, `some` and `every` are ordinary names where the grammar allows one;
  `p:*` and `5.` are accepted; `NCName` follows the XML 1.0 name productions.
- **XSD 1.1 validation.** In an assertion the data model instance is cut at
  the asserted element: `parent::`, `ancestor::`, `following::` and the
  sibling axes no longer reach outside it, and `fn:id` finds the elements
  inside it, where it used to find nothing. In the test of a type alternative,
  whose data model instance is rooted at the element itself, a leading `/` or
  `//` and `fn:id` now raise an error, so the test is false. Each can change
  which type is selected or whether an instance is valid.
- **Schema loading.** A relative schema location that starts with `..` keeps
  it, so a different file may be read.
- **XPath 1.0 compatibility.** `XPathMode::XPath10` applies XPath 1.0's
  first-item rule to arithmetic: `1 + /doc/a` over two `a` elements adds the
  first instead of raising `XPDY0050`.
- **Documents and ids.** `xml:id` is indexed in a document built through the
  push API and in a `Fragment` buffer too; `BufferDocument::get_element_by_id`
  normalizes its argument, ignores values that are not NCNames and also finds
  `xs:ID`-typed attributes; text parsing reports `DuplicateId` for values that
  are equal after normalization (`"a"` and `" a"`) and no longer for repeated
  values that are not NCNames; `BufferDocumentBuilder::register_xml_id`
  accepts a repeat for the same element, works in a `Fragment` buffer and
  panics on a node reference outside the document; `copy_attribute` keeps the
  annotation, or lack of one, of the attribute that replaces another.
- **Public helpers.** `xpath::functions::atomize_to_single_opt` and the
  `atomize_to_*` helpers built on it raise `XPTY0004` instead of `XPDY0050`
  for more than one item; `xpath::atomize::to_number` no longer accepts `inf`,
  `Infinity` or `nan`; `BufferDocNavigator::typed_value` returns
  `TypedValue::Untyped` for mixed and an empty value for empty complex content
  instead of `TypedValue::Absent`; `RoXmlNavigator::name` returns the
  qualified name; `XPathValue::as_slice` returns a one-element slice for a
  single item.

### Added

- Collations. The module `xpath::collation` with the trait `Collation`, the
  trait `CollationResolver` and the constant `CODEPOINT_COLLATION_URI`, plus
  `XPathContext::with_collation_resolver`,
  `XPathContext::with_default_collation` and
  `XPathContext::default_collation`. The Unicode codepoint collation is
  implemented here and is still the default; every other collation is supplied
  by the host through the resolver callback, so the crate takes no dependency
  for collation data. A `Collation` need only implement `compare`; an optional
  `equals` (by default `compare(a, b).is_eq()`) decides equality where that is
  cheaper than ordering, an optional `sort_key` lets the engine keep answering
  a general comparison with a hash index instead of comparing every pair, and
  an optional `find` (with the provided `starts_with` and `ends_with`)
  supplies the collation units that `fn:contains`, `fn:starts-with`,
  `fn:ends-with`, `fn:substring-before` and `fn:substring-after` are defined
  over — without it they raise `FOCH0004`.
  The `$collation` argument of `fn:compare`, `fn:contains`, `fn:starts-with`,
  `fn:ends-with`, `fn:substring-before`, `fn:substring-after`, `fn:index-of`,
  `fn:distinct-values`, `fn:deep-equal`, `fn:min` and `fn:max`, and the static
  context's default collation for the value and general comparisons (`eq`,
  `lt`, `=`, `<`, …, including `=` and `!=` between strings in XPath 1.0
  compatibility mode, which XPath 2.0 §3.5.2 evaluates with `eq` and `ne`),
  now go through it; `fn:default-collation()` returns the
  property rather than a constant. A relative collation URI is resolved
  against the static base URI (F&O §7.3.1). Nothing changes under the
  codepoint collation: it is answered without consulting the resolver, on the
  same code path and at the same speed as before. `XPathError::error_code`
  reports `FOCH0004` for the new error, which travels as an error QName;
  `XPathError::collation_no_units` builds it. A comparison operator asks the
  resolver for the default collation only when it actually compares two
  strings — never for an evaluation that compares only numbers, dates or other
  non-string values — and a function that takes a `$collation` argument asks
  when it is called; within one evaluation run the answer is memoised. The
  public `operators::general_eq_iter` and its siblings, which see only the
  static context, ask at most once per call.
- `XPathContext::with_xpath10_compatibility(bool)` and
  `XPathContext::xpath10_compatibility()`. This is the static-context property
  XPath 2.0 calls *XPath 1.0 compatibility mode*, and it is distinct from
  `XPathMode::XPath10`, which is a *language* mode whose lexer and parser
  reject XPath 2.0 syntax. The flag keeps the full 2.0 syntax and switches
  only the semantics 2.0 itself defines differently when the property is
  true: the 1.0 conversions in arithmetic (§3.4); the 1.0 rules in general
  comparisons — an operand compared with a single boolean is converted, as a
  whole, to its effective boolean value (§3.5.2), `<`, `<=`, `>` and `>=`
  compare numbers, and `=` and `!=` compare numbers when either side is a
  number and strings otherwise; and the first-item, `fn:string` and
  `fn:number` conversions of a function argument whose declared type is a
  single item (§3.1.5). The effective boolean value itself is not affected: a
  sequence of two or more atomic values is `FORG0006` in `and`, `or`, a
  predicate, `fn:boolean` or `fn:not` with the flag as without it (§2.4.3).
  Hosts embedding the XPath engine need this when they run expressions
  written for a 1.0-era host language while still accepting 2.0 syntax in the
  same document. `XPathMode::XPath10` implies the property.
- `BufferDocNavigator::new_orphan(doc, node)` — a navigator under which `node`
  has **no parent**: `move_to_parent` returns `false` there, `move_to_root`
  and `move_to_visible_root` land on it, and it has no siblings; its
  descendants are unaffected. A `BufferDocument` always has a document node at
  the root of its tree, but the XDM allows a parentless element, attribute,
  comment, processing instruction or text node, and a host that constructs
  such nodes has to build them somewhere. Under it `parent::`, `ancestor::`,
  the sibling axes, `following::` and `preceding::` stop at `node`,
  `fn:root()` lands on it, a leading `/` or `//` raises `XPDY0050` because the
  root is not a document node, and `find_element_by_id` searches the subtree
  of `node` only (`fn:id` itself raises `FODC0001` there, for the same
  reason).
  `new_assertion` cuts the same links at the asserted element, but keeps
  `fn:root()` and the absolute paths on the hidden document node. The cut
  applies to the node itself only: its attribute and namespace nodes keep it
  as their parent, and the parentless view travels with `move_to`. On the
  document node `new_orphan` is the ordinary navigator; it panics when `node`
  is not a node of `doc`.
- `BufferDocument::set_document_base_uri(uri)` and
  `BufferDocument::document_base_uri()` — the **document-level base URI**, the
  base URI a node reports once the walk up its `xml:base` ancestors reaches
  the document node without finding one. A parser is handed bytes and cannot
  know the URI a document was retrieved from, so a document built by
  `from_reader` or by a `BufferDocumentBuilder` still starts with none and
  `fn:base-uri` still falls back to the static base URI of the expression; a
  host that does know records it here, and `fn:base-uri` and
  `fn:document-uri` then report it, with any `xml:base` attribute on the node
  or an ancestor still taking precedence and being resolved against it.
- `BufferDocument::source_span(node_ref)` and
  `BufferDocument::has_source_spans()`. The per-node byte ranges a document
  records under `BufferDocumentOptions::track_source_locations` were only
  reachable from inside the crate; a host that parses a document and wants to
  report an error at a line and column of its own copy of the source text can
  now read them.
- `xpath::functions::special::error` — an implementation of `fn:error` for
  arities 0 to 3, which raises a dynamic error identified by the supplied
  QName, defaulting to `err:FOER0000`, and accepts and ignores
  `$error-object`. The four declared signatures are enforced by the
  implementation itself, because the engine does not check a registered
  function's declared parameter types at evaluation time and a host may
  register the function loosely: `$error` is one `xs:QName` in the
  one-argument form and `xs:QName?` in the other two, and `$description` is
  one `xs:string` — so `error(())`, `error((), 42)` and `error((), ())` are
  `XPTY0004`, while `error((), 'why')` raises `FOER0000`. It is **opt-in**: the
  built-in catalog does not contain it, so `error()` in an expression is still
  `XPST0017` until a host registers the function with `FunctionSet::register`,
  for which its documentation carries a worked example that declares one
  signature per arity.
- `XPathError::raised`, `XPathError::raised_error` and the `RaisedError` type,
  which carry a dynamic error identified by an arbitrary error QName — the one
  `fn:error` raises, and the spec-defined codes that have no variant of their
  own. `XPathError::error_code` resolves the codes listed in
  `QNAMED_ERROR_CODES` — `FOER0000`, `FOCH0004`, `FODC0001`, `FONS0004`,
  `FORG0002` and `XPST0080` — back to their `'static` string, and
  `XPathError::no_namespace_for_prefix` builds `FONS0004`. The namespace and
  the default local name are exposed as `XQT_ERRORS_NAMESPACE` and
  `DEFAULT_RAISED_ERROR`. `RaisedError` is `#[non_exhaustive]`: a host reads
  its fields but does not build one.
- `BufferDocument::has_type_annotations` — a constant-time, exact answer to
  "does any element or attribute of this document carry a schema type
  annotation?", maintained where bindings are attached instead of computed by
  walking the tree. It is `true` exactly when some node would report
  `DomNavigator::type_annotation() == Some(_)`, and follows the annotation
  mode of a copy.
- `BufferDocument::get_element_by_id_in_tree(node, id)`, the id lookup scoped
  to the tree containing `node`, answering with the first such element in
  document order. A `DocumentKind::Full` document is one tree — every
  top-level node, a comment or processing instruction before the document
  element included, sits under its document node — so there it answers as
  `get_element_by_id` does; in a `DocumentKind::Fragment` buffer each child of
  the document node is a tree of its own. Passing the document node searches
  the whole buffer, and a `node` that is not a node of the document answers
  `None`.
- An attribute whose typed value is a single `xs:ID` is now an is-id node,
  found by `fn:id` and `BufferDocument::get_element_by_id`, not only `xml:id`
  (XDM §6.3.4): its type is `xs:ID` or
  derived from it, or a union whose value is of such a member, or a list of
  `xs:ID` of length one — and the value is valid. That holds wherever the
  attribute is annotated: in a document built by `build_typed_document`
  (including a type chosen by XSD 1.1 conditional type assignment), in a
  copy made with `Annotations::Preserve`, and wherever
  `BufferDocumentBuilder::set_node_binding` binds an attribute. Binding it
  again replaces what the earlier binding filed.
- Five small public helpers that come with the path, node-test and URI fixes
  below:
  - `xpath::ast::default_forward_axis` — the axis an abbreviated forward step
    runs on: `attribute` for an `attribute(…)` or `schema-attribute(…)` test,
    `child` otherwise (XPath 2.0 §3.2.4);
  - `xpath::ast::PathStepNode::abbrev_forward` — builds an abbreviated
    forward step on that axis;
  - `xpath::node_test::principal_node_kind` — the principal node kind of an
    axis: attribute for `attribute::`, namespace for `namespace::`, element
    for every other axis (§3.2.1.1);
  - `xpath::node_test::name_test_for_principal_kind` — the runtime node test
    for a name test that selects only nodes of that principal kind
    (§3.2.1.2);
  - `XPathError::invalid_uri_argument` — builds `FORG0002` for an argument
    that is not a valid URI reference, carried as an error QName.

### Fixed

- An element's `[validity]` now reflects its children, its attributes, its
  identity constraints and — for the validation root — the ID/IDREF table, as
  Structures §3.3.5.1 requires ("Neither its [children] nor its [attributes]
  contains an information item … whose [validity] is invalid"). Before, an
  error anywhere below the root was reported but `DriveOutcome::root_validity`
  and every ancestor's end-element validity stayed `Valid`: an invalid child
  value or attribute, a failing `xs:assert` or assertion facet on a nested
  element, a type selected by a type alternative, a duplicate key or an
  unmatched keyref (even one declared on the root), a duplicate ID or an
  unresolved IDREF, text in element-only or empty content, content in a nilled
  element, an abstract element declaration, an invalid `xsi:` attribute value,
  an undeclared ENTITY value. Each now makes the element it judges invalid, and
  an invalid element makes its parent invalid. An element that is only laxly
  assessed (no declaration and no type, e.g. matched by a `lax` wildcard)
  stays `notKnown` and does not pass invalidity on, so errors inside such a
  subtree are still reported while the root can remain `Valid`. Which errors
  are reported is unchanged.
- Relative schema locations keep a leading `..`. Path normalization let every
  `..` remove the component before it, and on a relative path with nothing
  left to remove the `..` was silently dropped, so
  `SchemaSetBuilder::add("", "../xsd/a.xsd")` read `xsd/a.xsd` below the
  current directory, and an `include`, `import`, `redefine` or `override` with
  `schemaLocation="../../common.xsd"` resolved against the relative base URI
  `schemas/a.xsd` read `common.xsd` instead of `../common.xsd`. A `..` now
  cancels only a preceding directory name; it is kept at the start of a
  relative path and, as before, dropped at the root of an absolute one.
- `fn:contains`, `fn:starts-with`, `fn:ends-with`, `fn:substring-before` and
  `fn:substring-after` no longer ignore their `$collation` argument. They
  atomized it and dropped it, so a call naming any collation at all was
  answered under the codepoint collation and a collation the implementation
  does not support went unreported. They now use the collation, and a URI the
  implementation does not support raises `FOCH0002` as F&O §7.3.1 requires.
  `fn:index-of`, `fn:distinct-values`, `fn:min` and `fn:max` ignored theirs in
  the same way and likewise use it now — `fn:min` and `fn:max` only for
  `xs:string` items, since F&O §15.4.3 ignores the collation for every other
  type.
- A name test on the `namespace::` axis now selects namespace nodes. The
  principal node kind of that axis is namespace, and a namespace node's name is
  its prefix, in no namespace — but the name-test matcher rejected every node
  that was not an element or an attribute, so `namespace::*` and
  `namespace::p` always returned the empty sequence.
- The lexer now accepts `NCName ":" "*"`, the second alternative of the
  Wildcard production. `*:NCName` already lexed and the grammar already had the
  production, but `p:*` failed with a lexer error in every position.
- `TimSort::merge_hi` no longer panics in a debug build. The algorithm walks
  its cursors backwards and deliberately lets two of them step one position
  past the front of the array, which is the reference implementation's `-1`
  sentinel; with `usize` indices that is wrapping arithmetic, and a plain
  subtraction panicked under `cargo test` without `--release` while the
  release build was already correct. Sorting a node sequence in a debug build
  could hit it.
- `for`, `some` and `every` are no longer treated as reserved words. They are
  keywords only when a variable follows, so `@for`, `some:a` and an element
  named `every` now lex as ordinary names instead of failing to parse.
- The operands of the `to` operator now follow the function conversion rules
  (XPath 2.0 §3.3.1): an `xs:untypedAtomic` operand is cast to `xs:integer`
  instead of raising `XPTY0004`, which matters for a range whose bound comes
  from an untyped node.
- An abbreviated forward step whose node test is an `attribute(...)` or
  `schema-attribute(...)` test now runs on the **attribute** axis. XPath 2.0
  §3.2.4: "If the axis name is omitted from an axis step, the default axis is
  `child` unless the axis step contains an AttributeTest or
  SchemaAttributeTest; in that case, the default axis is `attribute`." Such a
  step was given the child axis, so `/doc/attribute()` and `//attribute()`
  always selected nothing.
- The name of an `element(N)` or `attribute(N)` test used as a step's node
  test is now matched instead of ignored, so `child::element(p)` selects only
  `p` children. Previously the name was parsed and dropped and the test
  behaved as bare `element()` / `attribute()`. (Reachable for attribute names
  only since the previous entry.)
- A name test now selects only nodes of the **principal node kind** of its
  axis (XPath 2.0 §3.2.1.1, §3.2.1.2: "A name test is true if and only if the
  kind of the node is the principal node kind for the step axis and the
  expanded QName of the node is equal ... to the expanded QName specified by
  the name test"). `self::*` and `ancestor-or-self::*` used to select
  attribute nodes.
- An unprefixed QName in a step's name test picks up the default
  element/type namespace only on an axis whose principal node kind is element
  (§3.2.1.2); on the `attribute::` and `namespace::` axes it is in no
  namespace. Binding already applied this rule, but the unbound fallback path
  did not.
- The `following::` axis no longer skips the subtrees of the nodes it
  reaches. Only the *context node's* descendants are off the axis
  (§3.2.1.1), so the subtree escape now happens once, at the start, and the
  walk continues in plain document order. From an attribute or namespace
  node the axis now starts at the owner element's first child, which is the
  first node after the context node in document order.
- The `preceding::` axis is now delivered in **reverse document order**, the
  order a positional predicate's focus counts in on a reverse axis, so
  `preceding::x[1]` selects the nearest preceding `x` rather than the
  furthest. The sequence returned by a path expression is still in document
  order.
- The `preceding::` axis of the root of a tree is now the empty sequence
  instead of the whole tree: every node of the tree is a descendant of the
  root and therefore follows it in document order.
- A namespace **undeclaration** (`xmlns=""`, or `xmlns:p=""` under Namespaces
  1.1) is no longer exposed as a namespace node with a zero-length URI. It is
  the absence of a binding, so it disappears from the `namespace::` axis and
  from `fn:in-scope-prefixes` while still shadowing the outer binding for
  that prefix. The declaration remains visible to serialization, to shallow
  copy, and to the namespace context that resolves QNames during validation,
  which all model declarations rather than namespace nodes.
- The `/` operator now evaluates its right-hand operand once per node of its
  left-hand operand, with the inner focus XPath 2.0 §3.2 and §2.1.2 prescribe.
  The whole operation was applied to the concatenated left-hand sequence, with
  three consequences, all fixed: a step's predicates saw that concatenation
  instead of the sequence the step produced for one context node, so
  `a/b[last()]` returned only the last `b` of the last `a` and `a/b[1]` only
  the first `b` of the first `a`; `fn:position()` and `fn:last()` in a
  non-predicate right-hand operand reported 1 instead of the item's position in
  the left-hand sequence and that sequence's size; and the per-operation
  "returned in document order" / "duplicate nodes are eliminated" rules were
  applied at most once, at the end of the whole path, so
  `(item[5],item[3])/@val` came back in the order written and
  `(a,a)/b` returned every `b` twice. A right-hand operand whose evaluations
  return both a node and an atomic value now raises `XPTY0018`, and a
  non-node left-hand operand raises `XPTY0019` for every kind of right-hand
  operand rather than only for axis steps. Note that `//x[1]` is, as the
  specification defines it, the first `x` child of *each* node — not
  `(//x)[1]`.
- A leading `/` or `//` raises `XPDY0050` when the root of the tree that
  contains the context node is not a document node, as XPath 2.0 §3.2
  requires: "At evaluation time, if the root node above the context node is
  not a document node, a dynamic error is raised [err:XPDY0050]". That is the
  case under `BufferDocNavigator::new_orphan` for any node but the document
  node, and in the test of an XSD 1.1 type alternative, whose data model
  instance is rooted at the element itself (Structures §3.12.4). There `/`
  used to select the element, so `/@kind = 'a'` could select a type; a test
  that uses a leading `/` or `//` is now false, which is how §3.12.4 treats a
  dynamic error. Assertion navigators are unaffected: their root is the
  document node.
- An operator applied to an operand combination that XPath 2.0 Appendix B.2
  does not define now reports the specification's type error code. §3.4 and
  §3.5.1 both say "a type error is raised [err:XPTY0004]", but
  `XPathError::error_code()` returned `None` for
  `BinaryOperatorNotDefined`/`UnaryOperatorNotDefined`, and the arithmetic path
  raised an internal error instead of either, so `3 + '2'`,
  `xs:gYear("2000") gt xs:gYear("2001")` and `xs:date("2000-01-01") * 2`
  surfaced without a code. The two error variants and their `Display` text now
  carry `XPTY0004`.
- Unary `+` is `op:numeric-unary-plus`: an `xs:untypedAtomic` operand is cast
  to `xs:double` (`FORG0001` when it cannot be), a non-numeric operand is
  `XPTY0004`, and the result is an `xs:integer`, `xs:decimal`, `xs:float` or
  `xs:double` (XPath 2.0 §3.4, F&O §6.2.7). It returned its operand unchanged,
  so `+'3'` was the string `'3'`.
- A general comparison no longer reports `false` (or, for `!=`, `true`) when a
  pair of operands cannot be compared. `'001' = 1` and `'001' != 1` both raise
  `XPTY0004`: §3.5.2 defers each pair to the corresponding value comparison and
  §3.5.1 makes an operand combination outside B.2 a type error. The
  specification's freedom to "return true as soon as it finds an item in the
  first operand and an item in the second operand that have the required
  magnitude relationship" is kept — the type error is only reported when no pair
  compares true, so `(1,'a') = 1` is still `true`.
- An operand of an arithmetic operator, a value comparison, `to` or `cast as`
  that atomizes to more than one item now raises `XPTY0004` instead of the
  generic "more than one item" dynamic error. All four sections state the same
  rule: "If the atomized operand is a sequence of length greater than one, a
  type error is raised [err:XPTY0004]" (§3.4, §3.5.1, §3.3.1 via the function
  conversion rules, §3.10.2). `(2,3,4) eq (2,3)` reported `XPDY0050`.
- A built-in function argument of more than one item where the parameter
  allows at most one is `XPTY0004` (XPath 2.0 §3.1.5), and so is an operand of
  `is`, `<<` or `>>` holding more than one node (§3.5.3): "Each operand must
  be either a single node or an empty sequence; otherwise a type error is
  raised [err:XPTY0004]". Both reported `XPDY0050`, which the evaluator now
  raises only for `treat as` and a leading `/` or `//`: `string(('a','b'))`
  and `upper-case(('a','b'))` are `XPTY0004`. `fn:name`, `fn:local-name`,
  `fn:namespace-uri`, `fn:node-name`, `fn:nilled`, `fn:base-uri`,
  `fn:document-uri` and `fn:root` raise `XPTY0004` for more than one node, for
  an atomic argument and, called without an argument, for an atomic context
  item, where they used the first node or answered as for the empty sequence:
  `name(/doc/a)` over two `a` elements returned `a`, and `local-name(1)` the
  empty string. The public helper `xpath::functions::atomize_to_single_opt`,
  and the `atomize_to_*` helpers built on it, report `XPTY0004` for more than
  one item as well.
- `treat as` now raises `XPDY0050` on every failure path, not `XPTY0004`.
  §3.10.5: "If `expr1` matches `type1`, using the rules for SequenceType
  matching, the `treat` expression returns the value of `expr1`; otherwise, it
  raises a dynamic error [err:XPDY0050]" — which covers the wrong cardinality
  as much as the wrong item type. `() treat as empty-sequence()` also stopped
  failing: `empty-sequence()` carries no occurrence indicator of its own, so it
  is no longer run through the cardinality check first.
- A QName used as an `AtomicType` that does not name an atomic type in the
  in-scope schema types is now the static error `XPST0051` (§2.5.4.2, §3.10.2,
  §3.10.3) instead of silently yielding `false` from `instance of` and
  `castable as`, or a run-time type error from `cast as`. This covers an unknown
  name (`instance of nosuchtype`), an unprefixed name with no default
  element/type namespace in scope (`castable as double`), the non-atomic
  built-ins the specification's own note calls out (`xs:IDREFS`, `xs:NMTOKENS`,
  `xs:ENTITIES`, `xs:anyType`, `xs:anySimpleType`, `xs:error`), and a name that
  a schema set in the static context does not define as a simple type.
  `xs:anyAtomicType` and `xs:NOTATION` are atomic types and remain accepted in
  `instance of` and `treat as`; as the target of `cast as` or `castable as`
  they are the static error `XPST0080` (§3.10.2, §3.10.3), which
  `XPathError::error_code` reports for an error carried as an error QName —
  `'a' castable as xs:NOTATION` was `true`, and `1 cast as xs:NOTATION` failed
  at run time with `FORG0001`. A user-defined simple type of the schema set
  passes the `XPST0051` check but is not yet supported as an `AtomicType`: as
  in 0.2.0, `instance of` and `castable as` answer `false` for it, `treat as`
  fails and `cast as` raises `XPST0051` when it is evaluated, and a list or
  union type is not rejected at compile time.
- The `TypeName` of an `element(N, T)` or `attribute(N, T)` test is now matched
  instead of ignored — in `instance of` and `treat as`, and as the node test of
  a path step, inside `document-node(…)` too — so
  `/doc instance of element(*, xs:integer)` is no longer `true` for a document
  that was never validated, and `/doc/element(*, xs:integer)` no longer selects
  every child. §2.5.4.3 and §2.5.4.5 require
  `derives-from(AT, TypeName)`, `AT` being the node's type annotation; an
  untyped element's annotation is `xs:untyped` and an untyped attribute's is
  `xs:untypedAtomic`, which derive from none of the ordinary schema types (but
  do derive from `xs:anyType`, and the latter also from `xs:anySimpleType` and
  `xs:anyAtomicType`). For an annotated node the comparison uses the schema
  set's derivation relation, so a user-defined type name works as well.
  `element(N, T)` now also requires the node's nilled property to be false,
  which only `element(N, T?)` relaxes. A step applies the whole test before its
  predicates, so `element(*, T)[1]` is the first child that matches it. A
  `TypeName` that is not in the in-scope schema types — the built-in types of
  the XML Schema namespace, `xs:untyped` included, and the named types of the
  static context's schema set — is the static error `XPST0008` (§2.5.4.3,
  §2.5.4.5); it used to be accepted and ignored, so without a schema set a type
  name outside the XML Schema namespace now fails to compile.
- In XPath 1.0 compatibility mode — `XPathContext::with_xpath10_compatibility`
  (see *Added*), or `XPathMode::XPath10`, which implies it — the conversions
  XPath 2.0 adds in that mode are applied. §3.1.5: if an
  argument **is not of the expected type**, and that type is a single or optional
  single item, the argument is replaced by its first item, an argument whose
  expected type is `xs:string`/`xs:string?` by `fn:string` of it, and one whose
  expected type is `xs:double`/`xs:double?` (the declared type of every `numeric`
  parameter) by `fn:number` of it — so `round(concat('20','.7'))` is `21` instead
  of a type error, while `compare((), '')` and `round(())`, whose argument
  already is of the expected type, keep returning the empty sequence. The
  condition is about the argument's *static* type, which §2.2.3.1 leaves
  implementation-dependent without the Static Typing Feature: an argument that
  evaluates to the empty sequence counts as being of an optional expected type
  only when the argument expression is the literal `()`, the one expression
  §2.3.4 allows the static type `empty-sequence()`, so a path expression that
  selects no nodes is still converted and `round(doc/none)` is `NaN`. §3.4: an
  arithmetic
  operand is likewise reduced to its first item and converted with `fn:number`,
  and an empty operand makes the whole expression `NaN` rather than the empty
  sequence — so `1 + (6 to 10)` is `7` and `1 + ()` is `NaN`. The same first-item
  rule applies to the operands of `to` (§3.3.1), whose expected type is
  `xs:integer?`. The date, time and duration types are outside §3.4's conversion
  list, so arithmetic over them keeps the XPath 2.0 operator mapping in
  compatibility mode, and `idiv`, which XPath 1.0 does not have, keeps its
  integer result. None of this changes anything when the flag is off and the
  language mode is XPath 2.0. In `XPathMode::XPath10`, `1 + /doc/a` over two
  `a` elements therefore adds the first one, where it raised `XPDY0050`.
- `fn:matches`, `fn:replace` and `fn:tokenize` now reject regular-expression
  syntax that XPath 2.0 does not define. The backing engine implements a later
  dialect, which added the `(?…)` group forms and the `q` flag; an XPath 2.0
  `(` always opens a capturing group and can never be followed by `?`, and the
  only defined flags are `s`, `m`, `i` and `x`. `(?:a)` now raises `FORX0002`
  and `q` raises `FORX0001`. An escaped `\(?` and a `?` inside a character
  class, including a subtracted one such as `[a-z-[(?]]`, are unaffected, and
  so are `xs:pattern` facets, which compile through a separate path. With the
  `x` flag the check reads the pattern after whitespace has been removed, so
  `\ (?` is the escaped `\(?` and is accepted, as F&O §7.6.1.1 requires.
- `fn:tokenize` no longer drops zero-length tokens. Every gap between two
  matches of the separator is a token, so a leading separator produces an empty
  first token, a trailing separator an empty last token, and two adjacent
  separators an empty token between them: `tokenize("a,,b", ",")` now returns
  three tokens and `tokenize(",a,", ",")` returns `("", "a", "")`.
- String literals are no longer re-decoded by the lexer. XPath 2.0 §3.1.1 makes
  a literal's value the characters between the delimiters, a doubled delimiter
  standing for one; XML un-escaping belongs to the host language and has already
  happened by the time the expression text arrives. The lexer used to expand XML
  entity and character references a second time and fold CR/CRLF to LF, so
  `concat('a&b','!')` failed to compile, `string-length('&#13;')` was 1 instead
  of 5, and a literal carriage return became a line feed.
- A `DecimalLiteral` may now end with its period. XPath 2.0 §A.2.1 gives
  `DecimalLiteral ::= ("." Digits) | (Digits "." [0-9]*)`, so `5.` is a valid
  literal; it previously failed to lex.
- A numeric literal whose exponent has no digits — `1e`, `5.0e`, `1e+` — is a
  syntax error (`XPST0003`), as the `DoubleLiteral` production of XPath 2.0
  §A.2.1 requires; it lexed as a double literal and evaluated to NaN.
- The lexer's `NCName` predicates now implement the XML 1.0 §2.3
  `NameStartChar` / `NameChar` productions (minus `":"`) instead of Rust's
  Unicode `Alphabetic` / `Alphanumeric` properties, which admitted characters
  such as U+00B5 MICRO SIGN that the productions exclude.
- Only the XML Schema lexical forms convert to `xs:double` and `xs:float`. A
  string or `xs:untypedAtomic` value was converted with Rust's own float
  parser — in `cast as`, `castable as` and the constructor functions, in
  arithmetic and comparisons, in `fn:number`, `fn:sum`, `fn:avg`, `fn:min` and
  `fn:max` — which also accepts `inf`, `infinity` and `nan` in any case and
  trims Unicode whitespace. Those spellings are now not numbers (XPath 2.0
  Appendix I.1): `xs:double('inf')` raises `FORG0001`, as does an
  `xs:untypedAtomic` `inf` in arithmetic, a comparison or an aggregate,
  `'inf' castable as xs:double` is `false`, and `number('Infinity')` is `NaN`;
  and only XML whitespace around a number is ignored. `INF`, `+INF`, `-INF`
  and `NaN` are unchanged. `xpath::atomize::to_number`, the public helper
  behind `fn:number`, follows the same rule.
- SequenceType matching now follows the whole built-in atomic type hierarchy
  instead of a hand-written table covering only the string and numeric
  branches. Two results change: `xs:untypedAtomic` is no longer an `xs:string`
  (it derives from `xs:anyAtomicType`), and `xs:dayTimeDuration` and
  `xs:yearMonthDuration` now are `xs:duration`s. The other branches —
  `xs:dateTimeStamp` under `xs:dateTime`, the `xs:ID`/`xs:IDREF`/`xs:ENTITY`
  leaves of the string branch — are now modelled as well.
- `fn:min` and `fn:max` accept every type that has an ordering, not only the
  numeric and string ones: `xs:date`, `xs:time`, `xs:dateTime`, `xs:boolean`
  and the two ordered duration types used to raise `FORG0006`. A sequence that
  mixes primitive types still raises `FORG0006`, which it did not always do
  before. NaN is returned as a value of the numbers' least common type, so
  `max((xs:float('NaN'), 1))` is an `xs:float`; it was always an `xs:double`.
- `fn:index-of` and `fn:distinct-values` compare with the `eq` operator, as
  F&O §15.1.5 and §15.1.6 require. They compared the type as well as the
  value, so an `xs:token`, an `xs:ID` or an `xs:NMTOKEN` never equalled the
  `xs:string` it spells: `index-of(xs:token('a'), 'a')` was the empty
  sequence, and so was F&O's own example, `index-of(@a, "blue")` over an
  `xs:NMTOKENS` attribute `red green blue`. Dates and times now also compare
  on the timeline, durations by value across their subtypes (`P12M` and `P1Y`
  are one distinct value) and QNames by expanded name; a pair `eq` cannot
  compare is still distinct, and `fn:distinct-values` still treats NaN as
  equal to NaN.
- `fn:sum` no longer widens integers: it accumulates with `op:numeric-add`, so
  `sum((1, 2, 3))` is an `xs:integer` rather than an `xs:decimal`. `fn:avg`
  keeps returning an `xs:decimal` for an integer input, because dividing two
  integers yields one.
- `fn:sum` and `fn:avg` raise `FORG0006` for a mixture of individually
  summable types — a number and a duration, or an `xs:yearMonthDuration` and
  an `xs:dayTimeDuration` — as F&O §15.4.5 and §15.4.2 require. Such a sum
  failed with an error that carried no code.
- `fn:sum`'s `$zero` argument is honoured when it is itself the empty sequence:
  `sum((), ())` is now the empty sequence instead of the integer 0. Omitting
  the argument still gives 0.
- `fn:round-half-to-even` decides a tie on the exact value of its argument
  rather than on a scaled binary product, and a zero result keeps the sign of
  the argument. `round-half-to-even(250.0250e0, 2)` is now `250.03`,
  `round-half-to-even(xs:float(150.0150e0), 2)` is `150.01`, and
  `round-half-to-even(-3.0e0, -2)` is `-0`. A large precision no longer gives
  NaN: `round-half-to-even(1234.5678e0, 400)` and
  `round-half-to-even(5e-324, 400)` return their argument.
- `fn:subsequence` now evaluates its two position comparisons in `xs:double`
  arithmetic as the specification defines them, so infinite and NaN arguments
  behave: `subsequence(1 to 20, -INF, INF)` is the empty sequence, because the
  two bounds sum to NaN.
- `idiv` on `xs:float` and `xs:double` operands raises `FOAR0002`, not
  `FOAR0001`, when an operand is NaN or the dividend is infinite (F&O
  §6.2.5); `FOAR0001` remains the code for a zero divisor. A quotient beyond
  the 64-bit range is now exact — `1e20 idiv 1` is `100000000000000000000` —
  where it saturated at `9223372036854775807`.
- `fn:nilled` reports the post-schema-validation property instead of looking
  for an `xsi:nil` attribute, so an element that was never validated is not
  nilled.
- `fn:resolve-QName` reports the specified error codes: `FOCA0002` for a value
  that is not a lexical QName (it raised `FORG0001`, the code for a failed
  `cast as xs:QName`) and `FONS0004` for a prefix the element does not bind (it
  raised the static error `XPST0081`).
- `fn:base-uri` follows the XDM accessor rules for the remaining node kinds: a
  namespace node has no base URI, and an attribute node has its parent
  element's or none at all when it has no parent. A namespace node used to
  report its owner element's base URI, and a parentless attribute the
  document's.
- `fn:resolve-uri` validates both arguments and reports `FORG0002` for one that
  is not a valid URI reference — including a base URI that is not absolute —
  keeping `FORG0009` for a resolution that fails. The validation also rejects
  more than one `#` and the characters no URI production allows, which it let
  through before. A base URI that has a fragment identifier or is not
  hierarchic (`mailto:…`, `urn:…`) is `FORG0002` as well, and so is a
  zero-length base when `$relative` is relative, which raised `FORG0009`
  (F&O §8.1).
- `RoXmlNavigator::name` returns the qualified name as the document writes it,
  for elements and for attributes. It returned the local name, dropping the
  prefix, which also affected `fn:name` and serialization through that
  navigator. The name is read back out of the document's source text, and the
  scan ends at XML's whitespace — the four characters of XML 1.0 §2.3 production
  `S` — and not at Unicode's, so a name containing U+1680 OGHAM SPACE MARK or
  another character that is a legal XML `NameChar` in `[#x37F-#x1FFF]` is
  returned whole.
- `fn:deep-equal` compares namespace nodes. A namespace node has no children,
  so the generic child-sequence comparison reported every pair of them as
  equal; two namespace nodes are now deep-equal only when their names — the
  prefix, absent for a default-namespace binding — and their string values, the
  bound namespace URI, both match.
- `schema-element(N)` and `schema-attribute(N)` used as **step** node tests are
  the declaration-aware tests of XPath 2.0 §2.5.4.4 and §2.5.4.6. As a step
  they matched every node on the axis. Both tests, in every spelling — a step,
  `instance of`, `treat as`, a function signature — are now decided by one
  implementation, which also gained the substitution-group clause and the
  nilled clause and accepts a complex-typed declaration. A name that is not
  declared matches nothing — §2.5.4.4 and §2.5.4.6 make it the static error
  `XPST0008`, which this release does not raise — and without a schema set in
  the static context the tests remain name-only, as before.
- Atomizing a namespace node yields `xs:string`, not `xs:untypedAtomic` — the
  rule that already applied to comments and processing instructions.
- `fn:namespace-uri-for-prefix` returns the empty sequence, not
  `xs:anyURI("")`, when the prefix has no binding — including the empty prefix
  on an element with no default namespace.
- A namespace prefix with no binding inside a kind test — `element(p:x)`,
  `attribute(p:a)`, `element(*, p:T)`, `schema-element(p:x)`, the same inside
  `document-node(...)` or a SequenceType — is the static error `XPST0081`. It
  silently resolved to no namespace.
- Under XSD 1.1 assertion scope the data model instance is cut at the asserted
  element, as §3.13.4.1 clause 1.3 constructs it: `parent::`, `ancestor::`,
  `following::`, `following-sibling::` and `preceding-sibling::` no longer
  reach outside it (`preceding::` and the downward axes never did). As the
  specification's note says, such a reference is not an error, it selects
  nothing. `/` and `fn:root()` are unchanged: they still answer a document
  node whose children are hidden, so `//x` inside an assertion is empty, which
  is what the W3C test suite expects.
- Inside an XSD 1.1 assertion `fn:id` finds the elements inside the asserted
  element, and only those, as §3.13.4.1 clause 1.3 constructs the data model
  instance. It found nothing at all in an assertion, because the buffer the
  validator builds to evaluate assertions indexed no ids: now
  `exists(id('y'))` holds on an element with a descendant `xml:id="y"`, while
  an element outside the asserted one — a sibling, say — is never found, even
  when it claims the value first.
- `fn:deep-equal` no longer looks at comment and processing-instruction
  **children**. F&O §15.3.1 compares a document or element node's
  `$i/(*|text())`, a sequence that holds neither kind, so
  `deep-equal(<a>x<!--c--></a>, <a>x</a>)` is now true where it was false.
  Such a child still *splits* the text around it and text nodes are never
  merged, so `<a>x<!--c-->y</a>` has two text children and remains different
  from `<a>xy</a>`; and a comment or PI that is itself an item of the two
  compared sequences is still compared, by string value and, for a PI, by
  target. `TreeComparer` is unchanged: its `deep_equal` and `deep_equal_iter`
  keep comparing every child, which is what a serialization round-trip check
  needs.
- `fn:deep-equal` compares two elements according to their **content**, as
  F&O §15.3.1 clauses (2) and (4) prescribe, instead of always comparing their
  children. Two elements annotated as having simple content — a simple type,
  or a complex type whose content is text-only — are compared by their typed
  values, so a validated `<a>1</a>` and `<a>01</a>` of type `xs:integer` are
  now deep-equal. With element-only content only the child elements are
  compared, so whitespace between them no longer counts; with mixed content
  the `(*|text())` sequences are compared, as before. An element annotated as
  having simple content is never deep-equal to one with complex content.
  Without a schema set in the static context the content kind of a complex
  type is not read: the element's typed value decides between simple and
  complex content, complex content is compared as mixed, and a nilled element
  of a complex type is compared as having the other element's content kind.
- `fn:deep-equal` compares two attributes' typed values with `eq` semantics,
  the same rule it applies to a free-standing atomic item, instead of plain
  value equality. The two answers could differ for schema-validated
  attributes: an `xs:integer` `1` and an `xs:decimal` `1.0` were reported
  different as attributes and equal as items. Untyped attributes are
  `xs:untypedAtomic` and compare as strings either way, so nothing changes for
  an unvalidated document.
- `fn:tokenize` reports an invalid `$pattern` (FORX0002), invalid `$flags`
  (FORX0001) and a `$pattern` that matches the zero-length string (FORX0003)
  when `$input` is the empty sequence or a zero-length string. It returned the
  empty sequence for such an input before looking at the pattern at all, so
  `tokenize("", "[")` and `tokenize((), "a*")` silently succeeded. F&O §7.6.4
  states the three errors with no exemption for any input, and states the
  empty-sequence result separately; that result is unchanged for a pattern
  that raises nothing, so `tokenize("", "\s+")` is still the empty sequence.
- `fn:replace` reports a malformed `$replacement` (FORX0004) even when nothing
  is replaced — when `$input` is empty, or when `$pattern` matches nowhere in
  it. The replacement string was only validated while the matches were walked,
  so `replace("", "a", "$")` and `replace("abc", "z", "$")` returned a string
  instead of raising. The two rules are unchanged: a `\` must be followed by a
  `\` or a `$`, and a `$` that is not part of such a pair must be followed by
  a digit.
- `fn:id` found an element by its `xml:id` only in a `DocumentKind::Full`
  document read from text (`from_reader` or `build_typed_document`), and only
  when the attribute value had no surrounding whitespace. The id index is now
  filled from `BufferDocumentBuilder::attribute` for an attribute of an
  element, the one place an attribute node is created, so a document built
  through the push API, a `Fragment` buffer and a copied subtree carry their
  ids too; and the index key is the value with XML whitespace stripped and
  collapsed, so `xml:id="d "` answers to `id(' d')`. Only the key is
  normalized — the attribute keeps its own value.
  `BufferDocument::get_element_by_id` reads the same index: it normalizes its
  argument the same way, never answers for a value that is not an NCName
  (`xml:id="a b"` and `xml:id="1x"` used to be found by their literal value),
  and finds `xs:ID`-typed attributes too (see *Added*).
- `fn:id` tokenized its argument on Unicode whitespace and looked up
  every token. It now follows F&O §15.5.2: the candidate IDREFs are
  `tokenize(normalize-space($s), ' ')` — XML whitespace only — and a
  token that is not a lexical NCName is ignored instead of looked up.
  An `xml:id` whose value is not an NCName is never selected.
- `fn:id` returned an empty sequence where the specification requires an
  error: it now raises `FODC0001` when the node it is given is in a tree
  whose root is not a document node. In the test of an XSD 1.1 type
  alternative, whose data model instance is rooted at the element itself
  (Structures §3.12.4), `fn:id` therefore makes the test false, as any
  dynamic error there does; it used to see the empty sequence.
- A `Fragment` buffer — whose document node holds parentless trees — now
  indexes the ids of each of its trees, and
  `BufferDocumentBuilder::register_xml_id`, which did nothing at all for a
  `Fragment` buffer, files them there too. When two elements of one tree share
  an id, the first in document order is the one selected, as F&O §15.5.2
  requires, and a tree built through the push API is not refused for it.
  Reading a `Full` document from text — with `from_reader` or
  `build_typed_document` — still reports `BufferDocumentError::DuplicateId`,
  now comparing the normalized values, so `xml:id="a"` and `xml:id=" a"`
  collide where they used to be accepted, and ignoring values that are not
  NCNames, which are never ids, so two `xml:id="1x"` are no longer reported.
  `register_xml_id` normalizes its value the same way, refuses one that
  another element of the same tree already has (in a `Full` document, any
  other element), accepts a repeat for the same element, which used to be
  `DuplicateId`, ignores a node that is not an element, and panics on a node
  reference that is not a node of the document being built, where it used to
  accept any reference unchecked.
- `XPathValue::as_slice` returns a one-element slice for a single item. It
  returned an empty slice for the `Item` variant, so a caller that borrowed a
  one-item value as a slice saw no items while `len()` said 1. The slice now
  always has `len()` elements, in sequence order, and is borrowed without
  cloning; the signature is unchanged, and a caller that matched the `Item`
  variant to work around it keeps working.
- `BufferDocumentBuilder::copy_attribute`, replacing an attribute of the
  same expanded name with one that carries no type annotation — a copy with
  `Annotations::Strip`, or of an untyped attribute — left the earlier
  attribute's annotation on the node, so the new value was reported with the
  old type. The later attribute now wins with its annotation or the lack of
  one, and `BufferDocument::has_type_annotations` stays exact.
- Atomizing a node whose type is a list type now yields one atomic value per
  list member, each typed with the list's item type (XDM §3.3.1.2, XPath 2.0
  §2.5.2). It yielded the whole list as a single value, so `data(@refs)` of an
  `xs:IDREFS` attribute holding `a b` had one item, and every operator and
  function saw that one value. This changes answers that a schema-aware host
  can observe: `@refs = 'b'` is now true where it was false (or raised
  `XPTY0004` for a built-in list type such as `xs:NMTOKENS` or `xs:IDREFS`),
  and `@refs = 'a b'` is now false where it was true; `@refs eq 'b'`,
  arithmetic on a list of several members and `xs:string(@refs)` now raise
  `XPTY0004` instead of answering (or failing with an error that had no code);
  `sum()`, `avg()`, `min()` and `max()` of a list of numbers add and compare
  the members instead of returning the list's text; `count(data(@refs))`,
  `distinct-values()`, `index-of()`, `string-join()` and `deep-equal()` see
  the members; a list with no members atomizes to the empty sequence. XPath
  1.0 compatibility mode applies its conversions to each member. The string
  value of such a node, and `fn:string`, are unchanged: still the whole text.
  `atomize::atomize_node` still returns the typed value as it is stored, one
  value of kind `XmlValueKind::List`. For a list whose item type is a union,
  the member type the validator actually chose is not recorded per member:
  each member is typed with the list's recorded item type, or `xs:string`
  when it holds a lexical form that type cannot hold.
  `compose::Value::atomics` likewise yields one value per member, and
  `Value::number` and `Value::key` raise `XPTY0004` for a single node whose
  list-typed value has several members and treat one with no members as the
  empty sequence (`NaN`, `None`); they used to see the whole list as one
  value.
- A nilled element, whose typed value is the empty sequence, now makes a value
  comparison, an arithmetic expression or a unary `+`/`-` return the empty
  sequence, as XPath 2.0 §3.4 and §3.5.1 require, instead of raising
  `XPTY0004`; `castable as T?` of it is true and `castable as T` false.
- The arguments of the built-in functions are now atomized as the function
  conversion rules require (XPath 2.0 §3.1.5): a node contributes its typed
  value, not its string value. A schema-aware host sees the difference:
  `fn:number(@flag)` of an `xs:boolean` attribute `true` is now `1` instead of
  `NaN`, `concat(@n, '')` of an `xs:integer` attribute ` 5 ` is `5`, a string
  argument whose typed value has several members raises `XPTY0004`, an empty
  typed value is the empty sequence (so `compare(@empty, 'a')` is the empty
  sequence), and an element with element-only content passed where a string or
  number is expected raises `FOTY0012`, because it has no typed value.
  `fn:string`, the zero-argument string functions (`string-length()`,
  `normalize-space()`), and the `fn:string(V)` step of XPath 1.0
  compatibility mode keep reading the string value. Untyped nodes are
  unaffected: their typed value is their string value.
- An element whose complex type has mixed content — `xs:anyType` included — now
  has its string value as an `xs:untypedAtomic` typed value, and one whose
  complex type has empty content has the empty sequence, as XDM §6.2.4
  requires. `BufferDocNavigator::typed_value` reported both as having no typed
  value (`TypedValue::Absent`), so atomizing such an element — in a
  comparison, in `fn:data`, in an XSD 1.1 assertion — raised `FOTY0012`. It now
  returns `TypedValue::Untyped` for mixed content and an empty list value for
  empty content; element-only content is still `Absent`.
- `fn:deep-equal` compares two typed values item by item, as F&O §15.3.1
  requires of the typed values of two simple-content elements or two
  attributes: same length, and each pair equal under `eq`, with `NaN` equal to
  `NaN`. A list-typed value was compared as one value, so two lists whose
  members include `NaN`, or an `xs:IDREFS` value and a list-of-`xs:IDREF`
  value with the same members, were reported different. `TreeComparer` is
  unchanged.

### Performance

- The general comparison operators `=` and `!=` no longer walk the whole
  Cartesian product of their operands. XPath 2.0 §3.5.2 makes `A = B` an
  existential test over every pair of atomized items, which the evaluator
  answered with a nested loop — `O(|A| · |B|)`, and unusable once both
  operands hold more than a few thousand items. The comparison now walks a
  bounded prefix of the product, so that a small comparison or an early match
  still costs exactly what it did, and then decides the rest with a hash index
  over the comparison classes of §3.5.2 in `O(|A| + |B|)`: numeric (keyed at
  the type the pair promotes to), string-like (including `xs:untypedAtomic`
  compared as a string, and `xs:untypedAtomic` cast to `xs:double` against a
  numeric), boolean, `xs:dateTime`/`xs:date`/`xs:time` keyed at the instant the
  comparison normalizes them to, the durations keyed at their (months, seconds)
  pair, `xs:QName`, and the types whose equality is structural. Every candidate
  the index finds is confirmed with the ordinary value comparison, and any
  input the index does not model — a conversion that fails, a union-typed
  value, `xs:untypedAtomic` against a type that is neither numeric nor
  string-like — falls back to the original loop, so results and errors,
  including which error a comparison raises and when, are unchanged. Two
  disjoint sequences of 100,000 items now compare in ~25 ms; before, 10,000
  items already took ~16 s.
- A `=` or `!=` comparison that is evaluated over and over — the predicate of
  `$big[. = $c]`, the body of a `for` or a quantified expression — now reuses
  the index of the operand that does not change during the evaluation, instead
  of rebuilding it every time. An operand counts as unchanging only if a
  conservative static analysis says so: it must read no part of the focus, call
  no function, and reference no variable bound by a `for`, `some` or `every`;
  on top of that, every reuse re-checks that the variables it was built from
  have not been rebound. The index lives in the dynamic context of the one
  evaluation run and is dropped with it, nothing is built before the second
  evaluation of the same comparison, and the index only answers a comparison
  when it can prove both the answer and the absence of an error for that pair
  of operands, so results and errors are unchanged. An index is keyed by a
  serial number of the expression's syntax tree, not by its address, so a host
  function that compiles and evaluates expressions of its own on the caller's
  `DynamicContext` is never answered from another expression's index, and
  replacing `DynamicContext::variables` with another store is detected as a
  rebinding. A host function registered
  through `FunctionSet` receives `&mut DynamicContext` and may rebind a
  variable while the other operand of the same comparison is being evaluated;
  such a write is detected, and the comparison then answers exactly what it
  would have answered without an index, with both operands evaluated in source
  order. Filtering 1,000,000 items
  against a 100,000-item sequence goes from days to ~0.4 s; the same filter
  against a one-item sequence is about twice as fast as before.
- `fn:matches`, `fn:replace` and `fn:tokenize` compile each regular expression
  once per evaluation run. They recompiled their `$pattern` argument on every
  call, so a constant pattern inside a predicate —
  `$items[matches(., '\p{Ll}')]` — paid for a full compile, including the
  expansion of any Unicode category it names, once per item. The compiled
  programs of one run are kept in its dynamic context, keyed by
  `(pattern, flags)`, bounded at 32 entries with least-recently-used eviction,
  and dropped when the run ends. A pattern that fails to compile is remembered
  too, and raises the same error every time. Answers, error codes and error
  messages are unchanged. On a 100,000-item filter `matches(., '\p{Ll}')` goes
  from 6.6 s to 67 ms; `replace()` in a loop is 23× faster and `tokenize()`
  39×; a single call, and a pattern computed afresh for every item, cost what
  they did.

## [0.2.0] - 2026-09-13

A breaking release, in three parts:

- **Exact occurrence bounds.** Every finite `maxOccurs` is enforced exactly.
  Execution limits keep pathological counted models finite, and hitting one
  is an operational failure, never a validity verdict. The release also adds
  a content-model inspector and precomputed successor closures on the
  validation hot path.
- **Hosts working with more than one document.** Additive extensions for
  hosts that embed the XPath engine: node identity that includes the
  document, `DomNavigator::type_annotation`, `XPathExpr` dependency
  metadata, the `DynamicContext` extension slot and `set_function_evaluator`,
  an owned default function namespace, and `BufferDocument::serial()`.
- **"XQuery without XQuery".** An XML serializer for any `DomNavigator`
  (`document::serialize`, compact or indented), a subtree copy with
  constructor semantics (`document::copy`), and a `compose` feature with
  `xpath!` and `form!` for building XML from query results in Rust — proven
  against the eighteen queries of the XQuery test suite's relational use
  case.

XPath built-in functions now apply the function conversion rules to
`xs:untypedAtomic` arguments, and `fn:round`, `fn:subsequence` and
`fn:codepoints-to-string` follow F&O to the letter.

Both W3C XSD suites fail exactly the tests 0.1.5 failed (XSD 1.0
39458/39510, XSD 1.1 2313/2319), the XQTS XPath 2.0 selection passes
8047/8047, and the GAEB DA XML 3.3 corpus loads as it did in 0.1.5 (all 32
schemas under XSD 1.1, 23 under XSD 1.0). The crate still builds and tests on
rustc 1.85.0.

### Upgrading from 0.1.x

Source changes, only where you use the item:

- Exhaustive `match`es on `compiler::ContentModelMatcher`,
  `validation::CompiledContentModel` or `validation::ContentValidatorState`
  lose their `AllGroupExtension` arm, and `validation::content::AllGroupExtPhase`
  is gone. No compile path ever constructed them (see *Removed*).
- `compiler::NfaTable` has a private field: build one with `NfaTable::new` or
  `NfaTable::with_counters` instead of a struct literal, and after a table has
  been executed mutate its states through `get_state_mut`.
- `XPathEvaluator::run_with` and `run_with_node_and_setup` require `N: 'ctx`;
  existing call sites satisfy it without change.
- `MaxOccurs::is_effectively_unbounded` is deprecated in favour of
  `is_unbounded`.

Behaviour you may observe without changing code:

- A finite `maxOccurs` above 10 000 is no longer treated as `unbounded`, so an
  instance with more occurrences than the bound is now invalid.
- The drivers (`drive_quick_xml`, `drive_navigator`, `drive_buffer_document`)
  return `Err` when validation cannot complete — an execution limit, or a
  complex type whose content model failed to prepare, which used to be
  validated silently as empty content.
- PSVI `[validity]` is `Invalid` on a parent whose child the content model
  rejected, and on the start event of an element with `xsi:nil` that is not
  nillable. Sink diagnostics are unchanged.
- Schema error locations point at the element's `<`, so line and column
  numbers in messages move.
- XPath: `round(-2.5)` is `-2`; `codepoints-to-string` raises `XPTY0004` for
  an `xs:decimal`, `xs:float` or `xs:double` argument, even a whole-valued
  one; an untyped argument now casts to the expected type, and one whose value
  is not in that type's lexical space raises `FORG0001` where it used to raise
  `XPTY0004`.
- Processing-instruction data is kept verbatim instead of trimmed, and
  `RoXmlNavigator` returns a PI's data as its string value.

### Added

- **Execution limits for counted content models** —
  `compiler::MAX_ACTIVE_CONFIGS` (live counter configurations per frontier)
  and `compiler::MAX_CLOSURE_WORK` (work per epsilon closure). Removing the
  10 000 cutoff means a pathological nested-nullable model such as
  `((a?){0,1000000}){0,1000000}` would otherwise grow its configuration set
  with the bound; the limits keep memory and per-child work finite. Exceeding
  one is an **operational failure**, never an acceptance decision:
  `compiler::ContentModelLimitExceeded` (with `ContentModelLimit`) at the
  automaton level, and a terminal `validation-resource-limit` diagnostic in
  the runtime. Every shape the old cutoff admitted still fits.
- **Dominance pruning for scalar counter configurations.** With exact bounds,
  nested non-nullable counted loops such as the W3C `particlesZ036` models —
  `choice{1,100000}(sequence{1,100000000}(a+), b)` — keep one configuration
  per way of partitioning the input into iterations, O(k²) after k children;
  the 16 660-child instance hit the new execution limit after several seconds
  where the old star approximation finished in a millisecond. A configuration
  whose counters are all equal to, or below-but-past-the-minimum of, another
  configuration at the same state accepts a superset of inputs through the
  same states, so the dominated one is dropped after every closure. Exact by
  construction (a differential test checks every string up to length 8
  against the unrolled automaton), and the frontier for those models is now
  constant; the three affected W3C tests pass again.
- `ValidationRuntime::operational_failure()` — the terminal failure recorded
  for a run. Once set, every push call is inert and `end_validation` returns
  the failure, so `drive_quick_xml` / `drive_navigator` /
  `drive_buffer_document` return `Err` instead of a `DriveOutcome`. A validity
  field without a successful completion is not a result.
- Fallible automaton entry points: `ActiveStates::{try_from_nfa,
  try_epsilon_closure, try_advance, try_advance_with_priority}`,
  `CompiledContentModel::try_from_matcher`,
  `ContentValidatorState::{try_advance_element, try_is_complete}`. The
  existing infallible methods keep their signatures and now panic with a
  clear message if a limit is exceeded (they are no longer used by the
  runtime).
- Regression tests: `tests/occurrence_bounds.rs` (10 001/10 002, a boundary
  matrix around 16 and 10 000, huge literals, both failure contracts on both
  drivers) and `compiler::nfa::exact_bounds_tests` (counter arithmetic at
  `u32::MAX`, limit behaviour).
- **Content-model inspector** (`compiler::inspect`): a readable,
  source-attributed description of what the validator compiled for a complex
  type, in three views — *Source* (type, document, location, content type,
  open content), *Authored particles* (the resolved particle tree with
  occurrence ranges, whether each range is unrolled or counted, declaration
  and type bindings, source locations) and *Compiled* (matcher kind, states,
  transitions including counter operations, counters, the initial frontier
  variant, an exposure line for models that can hit the execution limits, and
  substitution-group expansions). `inspect_content_model(&SchemaSet,
  ComplexTypeKey)` compiles through the validator's own path so the report
  is exactly what validation executes; `SchemaValidator::describe_content_model`
  reuses the prepared model and names a preparation failure;
  `find_complex_type` looks a type up by expanded name. Example:
  `cargo run --example inspect_content_model -- schema.xsd TypeName [ns]`.
- **`DomNavigator::type_annotation() -> Option<TypeKey>`**, with a default body
  returning `None`. The node's XDM type-name property: complex or simple for
  element and attribute nodes, `None` for untyped nodes and for every other
  node kind. `schema_type()` is unchanged and remains its simple-type
  projection. This is the half of `element(*, T)` / `schema-element(x)`
  matching with a complex `T` that can be added without breaking the public
  `ItemType`; `BufferDocNavigator` overrides it, `RoXmlNavigator` keeps the
  default.
- **`BufferDocument::serial()`** — the document's creation ordinal from a
  process-wide counter: unique within the process, strictly increasing in
  creation order. Intended for reproducible cross-document ordering and
  `generate-id()`-style identifiers.
- **`XPathExpr` dependency metadata**, computed once in a post-bind walk
  (nothing on the evaluation path changes):
  `referenced_external_vars()` — the declared externals the expression
  actually references, a subset of the unchanged `external_vars()`, which
  still lists every name supplied to `compile_with_vars`;
  `references_external_var(slot)`, O(1) and bitset-backed;
  `uses_focus()`, `uses_position()`, `uses_last()` — whether evaluation reads
  the *initial* focus (context item, `fn:position()`, `fn:last()`). Foci
  created inside the expression do not count: "Certain language constructs,
  notably the path expression `E1/E2` and the predicate `E1[E2]`, create a new
  focus for the evaluation of a sub-expression" (XPath 2.0 §2.1.2), so
  `$x[position() = 1]` uses neither the focus nor the position, while
  `a[position() = 1]` uses the focus (its first step is relative) but not the
  position; `for`, quantified and `if` expressions keep the enclosing focus.
  Functions that default to the context item (`string()`, `number()`,
  `name()`, `local-name()`, `namespace-uri()`, `base-uri()`, `root()`,
  `string-length()`, `normalize-space()`, `lang($l)`, `id($x)`) count as
  focus uses at the arity that reads it; calls this crate cannot inspect are
  conservatively counted.
  `function_calls() -> &[FunctionCallRef]` — the distinct (namespace, local
  name, arity) triples of every function called anywhere in the expression,
  nested foci included, so a host language can detect its impure calls
  (`doc`, `document`, `key`, `unparsed-text`, `collection`) itself. The
  namespace is the one the call *bound* to, so `fn:` names are reported
  identically in XPath 1.0 and 2.0 mode and the `FN_2010_NAMESPACE` alias is
  normalized. `FunctionCallRef` is re-exported at the crate root and from
  `xpath` under the `xsd11` feature.
- **`DynamicContext::with_extension` / `set_extension` / `extension::<T>()`** — a
  `&dyn Any` slot for host or engine state that extension functions can read
  during evaluation without changing the `FunctionEvaluator::eval(&self, …)`
  contract. One `DynamicContext` serves a whole expression (sub-expressions
  only save and restore the focus in place), so the slot is visible from every
  function call: predicates, path steps, `for` and quantified bodies, nested
  calls.
- **`DynamicContext::set_function_evaluator`** — the mutable counterpart of
  `with_function_evaluator`, so a custom `FunctionEvaluator` can be installed
  from an `XPathEvaluator::run_with` setup callback. Custom functions were
  reachable only through `parse` / `bind_node` / `eval_node` before; they now
  work through the high-level API.
- **`XPathContext::with_default_function_ns_owned(impl Into<String>)`** — the
  default function namespace from a runtime-built `String`, with no
  `&'static str` to leak per host context. `default_function_namespace()`
  prefers it over the public `default_function_ns` field; XPath 1.0 mode still
  yields `""`.
- **`document::serialize` — a `BufferDocument` can be written back out.** Three
  entry points, `serialize_document`, `serialize_node` and `to_string`, plus
  `SerializeOptions` (an optional XML declaration with `standalone`, and
  `indent`) and `SerializeError`. Generic over `DomNavigator` rather than over
  `BufferDocument`, so the same code writes a `BufferDocNavigator`, a
  `RoXmlNavigator` and whatever navigator a host embedding the engine brings,
  using only navigation, names and `value_ref()`. Escaping follows Canonical
  XML 1.0 §2.3 — the rules under which a re-parse cannot change the value back,
  since XML 1.0's end-of-line handling (§2.11) and attribute-value
  normalization (§3.3.3) would otherwise rewrite literal carriage returns and
  attribute whitespace. Namespace declarations are written where they are
  introduced, diffed against an in-scope stack: redundant re-declarations are
  dropped, an element leaving an inherited default namespace gets `xmlns=""`,
  the `xml` prefix and prefixed undeclarations are never written, and a
  subtree written on its own gains the declarations it inherits. Content XML
  cannot express is refused, never dropped: a character outside the XML 1.0
  `Char` production, a comment containing `--`, a PI target `xml` or data
  containing `?>`, and a name whose prefix is not bound to its namespace URI
  in the output scope. Output is compact by default — no layout whitespace
  added and none removed, which is what makes it an exact text round trip —
  while `indent: Some(n)` opts into formatted output (a line break plus `n`
  spaces per level, `Some(0)` the breaks alone) from the same traversal with
  no second tree and no pretty-print pass. Layout is added conservatively
  because it becomes text nodes when parsed again: every existing text
  character survives, any text child of a container suppresses added layout
  throughout that container's subtree (so mixed content such as
  `<p>Hello <b>world</b>!</p>` stays on one line and existing indentation is
  never reindented), a break lands only at a child boundary next to an
  element, `xml:space` is honoured per XML 1.0 §2.10 including for a subtree
  that reads its ancestors for the inherited value, and no leading blank line
  or final newline is invented. All 26,307 comparable instance documents of
  the W3C XSD test suite round-trip (`tests/serialize_roundtrip.rs`); the
  XQTS driver's private comparison serializer is gone in favour of this one,
  with its pass count unchanged. Other encodings, CDATA sections and a
  doctype are out of scope.
- **`document::copy` — copying existing nodes into a document under
  construction, with constructor semantics.** Four additive methods on
  `BufferDocumentBuilder`: `copy_subtree` (element, text, comment, PI,
  document node, attribute — new node identities, nothing shared with the
  source), `copy_attribute`, `append_content` and `append_atomic`; plus
  `CopyOptions` (`CopyNamespaces::{Preserve, NoPreserve}`, `inherit`,
  `Annotations::{Strip, Preserve}`), `CopyError`, the `CopySource` trait
  (every `DomNavigator` is one with nothing to preserve; `BufferDocNavigator`
  reports its schema bindings) and `NamespaceFixup`. Content sequences follow
  the constructor content rules (XQuery 1.0 §3.7.1.3): consecutive atomic
  values joined with a single space, document nodes flattened, zero-length
  text dropped, an attribute after a child refused (XQTY0024) — a duplicate
  attribute name keeps the later value. A copied element carries the
  namespace declarations its names need (XQuery 1.0 §3.7.4), with generated
  `ns0`, `ns1`, … prefixes on a conflict and `xmlns=""` where an inherited
  default namespace would otherwise apply, which is the invariant that lets
  `document::serialize` refuse an unbound name. Type annotations are stripped
  by default and can be preserved within one `SchemaSet`.
- **XQuery-style composition from Rust** (`compose` feature, implies `xsd11`):
  a `compose` module for hosts that build XML from query results without a
  query processor. `Composer` owns one arena, one name table, one namespace
  context and a cache of compiled expressions keyed by expression text plus
  external variable names, so an expression inside a loop is parsed once;
  every method takes `&self`, so it works inside iterator closures. `Doc` is a
  `Copy` handle on a document in that arena — loaded with
  `load_str`/`load_reader`/`load_file` or built with `build`/`build_sequence`
  — and every navigator, `Value` and `Form` shares its lifetime, so a node of
  one document splices into another with no lifetime work. `Value` exposes a
  result as the XDM sequence it is, with `nodes`/`atomics`/`boolean`/`string`/
  `number`/`key` on top, each refusing rather than guessing.
  `Form`/`Content`/`AttrValue`/`Name` describe a result element as an owned,
  closure-free tree; the emitter resolves prefixes, computes the namespace
  declarations each element must carry, atomizes and space-joins attribute
  sequences, and splices nodes with the constructor content rules, so an
  empty sequence leaves an empty element. `compose::order` implements
  `order by` with XDM comparison, stable sorting and one key evaluation per
  row; `compose::pipe` turns the FLWOR clauses into fallible iterator
  adapters (`try_filter`, `try_map`, `try_flat_map`, `order_by`) that keep the
  `Result` and fuse after the first error. `IntoXPathValue` and `IntoContent`
  convert Rust values, navigators, documents and sequences into bindings and
  content. The module uses only the crate's public API and adds no
  dependencies.
- **`xpath!` and `form!`** (`compose` feature): the composition written as
  macros. `xpath!(c, "expr", node, name = value)` evaluates a cached
  expression with an optional context node and named bindings;
  `form! { (result :id "b1" ^{ value } ..?^{ rows }) }` describes a result
  element — attributes, namespace declarations, literal and `Display` text,
  copied content, spliced sequences, and fallible splices whose first failure
  propagates with `?`. Both are exported at the crate root
  (`use xsd_schema::{form, xpath};`). A prefixed element name is written
  `p::local`: one colon after the element name is always the attribute
  marker, so nothing is ever reinterpreted silently. Element and attribute
  names are checked when the document is built (`ComposeError::InvalidName`).
  Braces are the documented spelling of a form invocation because a form's
  tokens also parse as a Rust expression, which rustfmt would reflow; all
  three delimiters expand identically. `Composer::new` predeclares the `xs`,
  `xsi` and `fn` prefixes, as every XQuery processor does, so `xs:date(…)` in
  an expression and `:xsi:type "…"` in a form need no declaration of their
  own; `with_namespace` rebinds any of them, the last declaration winning, and
  a predeclared prefix a form does not use is not written to the output.
  The eighteen queries of the XQTS "relational" use case, rewritten in this
  style, reproduce their expected results (`tests/compose_usecase_r.rs`);
  `examples/xquery_without_xquery.rs` runs three of them end to end, and
  `doc/COMPOSE.md` is the guide.

### Changed

- Counter increments use checked arithmetic on every counted path.
- Structural refactors, all behaviour-neutral (both W3C suites byte-identical,
  no public signature changed):
  - `src/schema/derivation.rs` (10,817 lines) is now the `schema::derivation`
    module directory: `simple`, `complex`, `normalize`, `particle`,
    `wildcard`, `attributes`, `constraints`, `type_table`, `redefine`,
    `tests`, with the entry point and shared helpers in `mod.rs`. Every
    previously reachable path is re-exported unchanged.
  - The four oversized functions in `validation/runtime.rs` —
    `start_element_by_id` (700 → 136 lines), `end_of_attributes_inner`
    (305 → 110), `validate_attribute_by_id` (291 → 130) and
    `validate_attribute_against_type` (293 → 45) — are entry-point sequences
    over 25 single-responsibility helpers, with no new allocation on the
    per-element path.
  - `compile_content_model_matcher_impl` (267 → 46 lines) dispatches to
    `compile_all_group_matcher`, `compile_all_group_extension_matcher`
    (xsd11), `compile_nfa_matcher` and `attach_own_open_content`.
- **Cross-document document order is reproducible.**
  `BufferDocNavigator::compare_position` orders nodes of distinct trees by
  `BufferDocument::serial()` instead of the document's heap address, which
  XPath 2.0 §2.4.1 permits and constrains: "The relative order of nodes in
  distinct trees is stable but implementation-dependent, subject to the
  following constraint: If any node in a given tree T1 is before any node in
  a different tree T2, then all nodes in tree T1 are before all nodes in tree
  T2." `RoXmlNavigator` keeps address ordering (there is no serial to attach
  to a foreign `roxmltree::Document`), which stays stable for the duration of
  an expression.
- **`XPathEvaluator::run_with` / `run_with_node_and_setup` accept callbacks over
  caller-frame state.** The callback bound is now
  `for<'d> FnOnce(&mut TypedEvaluator<'expr, 'ctx, 'd, N>)`: only the borrow
  of the evaluator stays higher-ranked, and the expression and static-context
  lifetimes are the evaluator's own. A setup callback can therefore install a
  reference to a local (`set_extension`, `set_function_evaluator`) instead of
  `'static` data only. The bound is strictly wider than before; the one new
  requirement is `N: 'ctx` (the navigator outlives the static-context borrow),
  which every existing call site satisfies through variance without change.

### Deprecated

- `MaxOccurs::is_effectively_unbounded` is deprecated; it now equals
  `is_unbounded` because no finite bound is approximated any more.

### Removed

- **The never-constructed all-group-extension composite matcher.**
  `ContentModelMatcher::AllGroupExtension`, `CompiledContentModel::AllGroupExtension`,
  `ContentValidatorState::AllGroupExtension` and
  `validation::content::AllGroupExtPhase` modelled an all-group base followed
  by an NFA extension. No compile path ever built one:
  Structures §3.4.2.3.3 clause 4.2.3 gives an extension of an all-group base a
  `{particle}` that is the base particle itself (4.2.3.1), one merged all group
  — "a model group whose {compositor} is all and whose {particles} are the
  {particles} of the {term} of the ·base particle· followed by the {particles}
  of the {term} of the ·effective content·" (4.2.3.2) — or, in the "otherwise"
  case 4.2.3.3, a sequence containing the base's all group, which All Group
  Limited (§3.8.6.2) clause 1 forbids. The compiler already produced the merged
  all group and rejected the third case, so the composite was unreachable in
  every configuration. These are public enum variants, so this is a breaking
  change for exhaustive `match`es on them. No validation verdict, diagnostic
  or W3C conformance outcome changes. With the arm gone,
  `ContentValidatorState::try_is_complete` always returns `Ok` and
  `is_complete` never panics: the one execution limit completion could hit
  lived there.

### Fixed

- **`fn:round` takes a half towards positive infinity, not away from zero.**
  F&O §6.4.4: "Returns the number with no fractional part that is closest to the
  argument. If there are two such numbers, then the one that is closest to
  positive infinity is returned", with the example "round(-2.5) returns -2 (not
  the possible alternative, -3)". Halves of a negative argument were rounded
  away from zero, so `round(-2.5)` answered -3 and `round(-3.5)` answered -4.
  All four numeric types now round the same way, and the floating-point special
  cases of §6.4.4 are explicit: NaN, both infinities and both zeroes come back
  unchanged, and an `xs:double` or `xs:float` argument "less than zero, but
  greater than or equal to -0.5" returns negative zero (`round(-0.3)` is `-0`,
  while the `xs:decimal` `-0.3` rounds to plain `0`). The rounding is computed
  from `floor(x)` and an exact fractional part instead of `(x + 0.5).floor()`,
  which for the largest `xs:double` below a half would have answered 1.
  `fn:round-half-to-even` is a different function and is unchanged; so are all
  W3C XSD and XQTS results.
  `fn:subsequence` rounds `$startingLoc` and `$length` through the same helper:
  F&O §15.1.10 defines its result as the items whose position `p` satisfies
  `p >= fn:round($startingLoc)` and `p < fn:round($startingLoc) +
  fn:round($length)`, and it kept a second, half-away-from-zero copy of the
  rounding (whose comment claimed `fn:round-half-to-even`), so
  `subsequence((1,2,3,4,5), -1.5, 4.5)` started at -2 and yielded `(1, 2)`
  instead of the specified `(1, 2, 3)`. Integral positions, NaN and the
  infinities are unaffected.
- **`fn:codepoints-to-string` rejects a non-integer numeric argument.** Its
  declared parameter type is `xs:integer*`, and the function conversion rules of
  XPath 2.0 §3.1.5 cast only an `xs:untypedAtomic` item to it: numeric promotion
  goes the other way, promoting `xs:decimal` and `xs:float` *to* `xs:double`
  (§B.1), never a numeric item down to `xs:integer`. A whole-valued
  `xs:decimal`, `xs:float` or `xs:double` therefore reaches the closing rule —
  "If, after the above conversions, the resulting value does not match the
  expected type according to the rules for SequenceType Matching, a type error
  is raised [err:XPTY0004]" — where it used to be accepted as a codepoint. So
  `codepoints-to-string(65.0)` and `codepoints-to-string(xs:double(65))` are now
  `XPTY0004`, while `xs:integer`, every type derived from it and an untyped node
  still work.
- **Built-in functions apply the function conversion rules to `xs:untypedAtomic`
  arguments.** XPath 2.0 §3.1.5: "Each item in the atomic sequence that is of
  type xs:untypedAtomic is cast to the expected atomic type. For built-in
  functions where the expected type is specified as numeric, arguments of type
  xs:untypedAtomic are cast to xs:double." Functions whose parameter is a
  specific atomic type checked the exact variant instead, so
  `month-from-date(end_date)` over a document with no schema raised `XPTY0004`
  where a general comparison on the same node cast and compared. The whole
  `*-from-date` / `*-from-dateTime` / `*-from-time` / `*-from-duration` /
  `timezone-from-*` / `adjust-*-to-timezone` family, `fn:dateTime`, the
  `xs:integer` parameters of `fn:remove`, `fn:insert-before` and
  `fn:round-half-to-even`, `fn:codepoints-to-string` (which also now atomizes
  its argument) and the `numeric` parameters of `fn:abs`, `fn:ceiling`,
  `fn:floor` and `fn:round` now cast through one shared helper
  (`functions::convert`). An untyped value whose lexical form is invalid for
  the expected type is the dynamic error `FORG0001`; a type that
  `xs:untypedAtomic` cannot be cast to at all still raises `XPTY0004`, so
  `fn:prefix-from-QName` keeps rejecting an untyped node (casting to
  `xs:QName` requires a string literal, §2.3.4). No central signature-driven
  conversion was introduced. W3C XSD and XQTS results are unchanged.
- **A schema element's reported location is now its `<`, not the end of the
  markup before it.** `SourceRef.span.start` was taken from quick-xml's
  `buffer_position()` before the read, which is where the *previous* event
  ended — the same read also consumes the whitespace in front of the tag. A
  declaration was therefore reported on the line above itself and at the
  column just past the preceding `>` (`examples/books.xsd`'s `BookForm` came
  out as 14:21 instead of 16:3). The markup start is now recovered from the
  tag's own length in `parser::reader::TrackedReader::read_event`, so every
  span, every error location and every inspector row points at the `<`. Spans
  stay stable per element, so `compiler::upa`'s `same_particle_origin`, which
  compares `(doc_id, span)`, is unaffected.
- **Epsilon states now carry a source location.** About half the rows of the
  inspector's state table read `(no origin)`: branch and merge states are
  invented by composition and `FragmentBuilder` left them without one. The new
  `compiler::NfaFragment::fill_missing_origin` gives every origin-less epsilon
  state the location of the construct that created it — applied after each
  model group's composition and after each particle's occurrence wrapper, so
  the innermost known construct wins. Term-bearing states are never touched,
  keeping `same_particle_origin` exact. Diagnostics-only; no verdict moves.
- **UPA compilation no longer compiles the base type uncapped.**
  `compile_base_all_group` called the public, non-UPA
  `compile_content_model_matcher`, so when an XSD 1.1 extension type was
  compiled for schema-time UPA checking (`compile_content_model_for_upa`) the
  base type's content model was built with exact occurrence bounds while the
  rest of the same compilation was capped by `cap_for_upa`. The mode is now
  threaded through, so both halves are capped (Sperberg-McQueen 2005: for
  determinism testing `F{n,m}` can be replaced by `F{min(n,1), min(m,2)}`) and
  the counted construction is not run for a model the UPA check discards. No
  UPA verdict changes: an all-group model carries its member bounds in either
  mode and `check_all_group_upa` does not read them.
- **`xsi:nil` on a non-nillable element is now invalid at the start event.**
  The pushed element state was `Invalid` and `cvc-elt.3.1` was reported, but
  the `SchemaInfo` returned by `validate_element` / `validate_element_by_id`
  for the *start* event still said `Valid`, so a streaming consumer reading
  per-element `[validity]` saw the violation only at end-of-element. Element
  Locally Valid (Element) (§3.3.4.2) clause 3.1 — "D . {nillable} = false, and
  E has no xsi:nil attribute" — is a verdict on the element itself, so both now
  report `Invalid`. Diagnostics, their order and every driver outcome are
  unchanged.
- **An unresolved `<xs:group ref="…"/>` now names the group.** The error read
  `unresolved group reference: NameId(42):17` — the raw interned ids — instead
  of the QName. Both group-reference resolution sites (`compile_group_ref` and
  the XSD 1.1 `flatten_all_group_ref_into`) now format the name with
  `schema::resolver::format_resolved_qname`, the helper every sibling error
  site already uses, giving `unresolved group reference:
  {http://example.com/tns}missing`.
- **Finite `maxOccurs` above 10 000 is now enforced exactly.** The compiler
  treated any finite maximum larger than `MAX_COUNTED_OCCURS = 10_000` as
  `unbounded`, so `a{0,10001}` accepted 10 002 children. Structures §3.9.4.3
  clause 2.2 requires the sequence length to be "less than or equal to the
  {max occurs}" whenever it is a number. Every finite bound now compiles to an
  exact counted loop up to the representable maximum `u32::MAX`. Occurrence
  literals beyond `u32` (schema-valid — `nonNegativeInteger` has no bound)
  saturate to `u32::MAX` and stay finite; this is documented on
  `parse_occurs` and only observable past 4 294 967 295 sibling occurrences.
- **A child rejected by the content model now makes its parent invalid.**
  `cvc-complex-type.2.4` was reported to the sink, but the parent's PSVI
  `[validity]` — and therefore `DriveOutcome::root_validity` — stayed
  `Valid`. Clause 2.4 of Element Locally Valid (Complex Type) (§3.4.4) is a
  constraint on the parent, so it is now `Invalid`. Sink diagnostics are
  unchanged; only the validity field moves.
- **A content model that cannot be prepared is no longer treated as empty
  content.** `SchemaValidator::new` silently dropped any complex type whose
  content model failed to compile, and the first element it governed was then
  validated as if the type were empty. The failure is now recorded
  (`SchemaValidator::content_model_failures`) and raised as an operational
  failure (`validation-preparation-failed`) when such a type is first used.
- **Node identity now includes the document.**
  `BufferDocNavigator::is_same_position` compared `current`, `virtual_parent`,
  `current_ns` and `attr_index` — each an index into *one* `BufferDocument` —
  but not the document itself, and `RoXmlNavigator::is_same_position` compared
  roxmltree `NodeId`s, which are per `Document`. Two navigators on the same
  node index of two different documents therefore compared equal. XPath 2.0
  §3.5.3: "A comparison with the `is` operator is true if the two operand
  nodes have the same identity, and are thus the same node; otherwise it is
  `false`." `is`, `<<` and `>>` were unaffected (they go through
  `compare_position`, which already compared the document); the reachable
  consequence was in `union`, `intersect` and `except`, which "eliminate
  duplicate nodes from their result sequences based on node identity"
  (§3.3.3) — `$a/root/x | $b/root/x` over two same-shaped documents yielded 2
  nodes instead of 4 — and in the adjacent-duplicate check of
  `DocumentOrderNodeIterator` at a tree boundary. Both navigators' `move_to`
  also copied the cursor but not the document, so moving onto a node of
  another tree landed on this tree's node of the same index; `RoXmlNavigator`
  now carries the document's base URI over as well. New integration test
  `tests/multi_document.rs` pins identity, `is`, the three set operators and
  block order across two documents for both navigators.
- **Processing-instruction data is kept verbatim.** `PI ::= '<?' PITarget (S
  (Char* - (Char* '?>')))? '?>'` (XML 1.0 §2.6) makes only the `S` between
  target and data a separator, but both quick-xml adapters — the
  `BufferDocument` builder's and the streaming validator's — trimmed the raw
  content first, so a PI ending in whitespace (Microsoft InfoPath writes
  `<?mso-application progid="…" ?>`) reached the tree, and any host hook, a
  character short.
- **A processing instruction's string value through `RoXmlNavigator` is its
  data.** `value()` / `value_ref()` asked roxmltree's `Node::text()`, which
  answers only for text and comments — a PI's data lives in `Node::pi()` — so
  they returned an empty string where `BufferDocNavigator` returned the data,
  and XDM asks for the data.

### Performance

- **Precomputed successor closures for counter-free content models**
  (`NfaTable::successor_closure`, `StateSet::union_with`). Each NFA state's
  epsilon closure of its consuming successors is computed once per table
  (lazily, shared through the `Arc`), so one child step is the OR of a few
  4-word bitsets over the matching frontier states instead of a depth-first
  epsilon search per child, exact because the epsilon closure distributes
  over unions. Paired A/B on a 47 MiB synthetic catalog against the preceding
  revision: validate-only 67.4 → 72.4 MiB/s (roxmltree),
  64.1 → 68.6 (BufferDoc), streaming 47.2 → 50.0, streaming without PSVI
  52.4 → 55.5; libxml2 control flat. A differential test compares the step
  with the previous algorithm on every string up to length 5–7 over unrolled,
  nullable epsilon-cycle, wildcard-priority and substitution-group models in
  both XSD versions. Counted models are unchanged. `NfaTable` gained a private
  cache field: it can no longer be built with a struct literal (use `new` /
  `with_counters`), and code that mutates `states` directly after a table has
  been executed must go through `get_state_mut`, which invalidates the cache.
- Two per-element allocation gates in the validation runtime: the element
  path and location are no longer cloned at every element end, and the
  attribute typed value is no longer cloned at every attribute, unless an
  identity constraint is actually active. Both W3C suites are unchanged.

## [0.1.5] - 2026-08-31

Composition and complex-type restriction fixes, prompted by the official GAEB
DA XML 3.3 schema corpus (<https://www.gaeb.de>) — 32 schemas built on chained,
chameleon `xs:redefine`. All 32 now load with every check enabled when the
schema set is XSD 1.1 — no opt-out, and none was added. Under XSD 1.0 nine
still fail, all on the "intensional restriction" class that the W3C suite
itself accepts only for 1.1. Both W3C suites are unchanged by this work (XSD 1.0 39458/39510, XSD 1.1
2313/2319, byte-identical failure sets).

### Fixed

- `xs:redefine` now resolves the component it redefines through the *effective
  view* of the redefined document — its transitive `include` and `redefine`
  edges — instead of only that document's own component index. A schema whose
  original is declared one hop below the redefine target failed to load with
  `src-redefine: Original ... not found`, which rejected valid chained and
  chameleon redefine graphs (six files of the GAEB corpus).
- Eight defects in `derivation-ok-restriction` (§3.4.6.3 / §3.9.6), each of
  which rejected valid restrictions or accepted invalid ones:
  - `Choice:Choice` (RecurseLax) folded the parent choice's occurrence range
    into every branch. An optional choice therefore made each derived branch
    optional, so it could no longer map onto a base branch whose first child is
    required — and, in the other direction, an optional choice was accepted as a
    restriction of a required one whenever every branch happened to be optional.
    The two choices' own ranges are now compared directly and the mapping runs
    over their raw `{particles}`.
  - Particles whose term is an empty model group were not removed as pointless,
    so `<xs:choice minOccurs="0"/>` still had to map onto something in the base.
    A required empty `choice` is still kept: it accepts no sequence at all.
  - Attribute uses with `use="prohibited"` were run through the attribute-type,
    `fixed`-value and (XSD 1.1) `{inheritable}` checks. Per §3.4.2.4 such an
    `<attribute>` corresponds to no component — it only suppresses the base's
    use — so its declared type no longer takes part in the derivation.
    Prohibiting a *required* base attribute remains an error.
  - Restricting a type derived by extension was checked against the extension's
    own particle alone. §3.4.2.3 makes the content type
    `sequence(inherited-particle, own-particle)`; without the inherited half,
    every element the base contributed looked like one the restriction invented.
  - The base side of a restriction reported only the attribute uses the type
    declares itself, never the ones it inherits, with the same consequence for
    inherited attributes.
  - Under XSD 1.1, a single-child group folded away by particle normalization
    (`<C minOccurs="m" maxOccurs="n">X</C>` → `X{m,n}`) is now also offered to
    the base in its original shape. XSD 1.1 restriction is language subsumption
    (§3.4.6.4), so the folded and unfolded spellings must be treated alike.
    XSD 1.0 is deliberately unchanged here: there the fold is what makes a
    single-branch `<choice>` restricting a multi-branch base choice invalid
    (W3C `msData` `groupH021v`, `particlesZ024`, both marked invalid for 1.0 and
    valid for 1.1).

- Three `cargo doc` intra-doc-link warnings: the Datatypes 1.1 production
  numbers in `is_valid_xsd_decimal_lexical` were read as item links, and
  `SubstitutionGroupMap` linked to a `pub(crate)` item absent from the
  rendered docs. `cargo doc --no-deps` is now warning-free with and without
  `--features xsd11`.

### Changed

- Replaced the two uses of `usize::is_multiple_of`, stabilized in Rust 1.87,
  with the equivalent modulo, so the crate builds on older toolchains. Verified
  against rustc 1.85.0 with `--all-features`. No `rust-version` is declared: the
  crate does not commit to a minimum supported version.

## [0.1.4] - 2026-08-22

Security release. Upgrades `quick-xml` past two denial-of-service advisories
and adopts the XML attribute-value and line-end normalization that the newer
parser performs. No public API change. W3C XSD 1.0 suite failures 19 → 18;
XSD 1.1 suite and the XQTS XPath suite are unchanged, as is instance-validation
throughput (within run-to-run measurement noise).

### Security

- Upgrade `quick-xml` from 0.31 to 0.41, which fixes two denial-of-service
  advisories that affected every parse of untrusted XML through this crate
  (the schema parser, the streaming validation driver and `BufferDocument`
  all read through `quick-xml`):
  - [RUSTSEC-2026-0194] — quadratic run time when checking a start tag for
    duplicate attribute names.
  - [RUSTSEC-2026-0195] — unbounded namespace-declaration allocation in
    `NsReader`.

### Fixed

- Attribute values are now normalized as XML 1.0 §3.3.3 requires before they
  reach the validator: a literal tab, carriage return or line feed inside an
  attribute value becomes a space. Previously the raw character was validated,
  so patterns and facets saw content no conforming XML processor would produce
  (W3C XSD 1.0 suite: `RegexTest_63.i`; suite failures 19 → 18).

### Changed

- Character data containing general references (`&amp;`, `&#65;`) is reported
  by `quick-xml` 0.38+ as separate `Text` and `GeneralRef` events. The schema
  parser, the streaming driver and the `BufferDocument` builder rejoin the run
  before validating it, so a reference no longer splits one text run into
  several validator events. Only the five predefined entities and character
  references are resolved; any other entity is a parse error, as before.
- Line endings in character data are normalized (`\r\n` and `\r` → `\n`)
  per XML 1.0 §2.11, which `quick-xml` 0.31 did not do for text events.

## [0.1.3] - 2026-07-21

### Fixed

- Defer the `cvc-type.2` abstract-type check for XSD 1.1 element
  declarations carrying `xs:alternative` (conditional type assignment).
  The governing type is not known until after attribute processing, so
  the check now runs against the final CTA-selected type in
  `end_of_attributes_inner` rather than the declared type at element
  start. This removes false-positive errors on elements whose *declared*
  type is abstract but whose CTA always resolves to a concrete
  alternative (e.g. OpenDRIVE 1.8 `<junction>`). A genuinely abstract
  governing type still errors.

## [0.1.2] - 2026-07-04

Conformance sweep: W3C XSD 1.0 suite failures reduced 47 → 19 (99.95%);
every remaining failure in both suites is a documented W3C dispute or an
intra-suite contradiction. Per-element allocation cleanup on the validation
hot path (+6–8% pure-validation throughput on the synthetic corpus; both
W3C suites byte-identical). API-additive only.

### Performance

- Build the element path without a per-element `String` (zero-alloc
  interned-name lookup in `push_element`).
- Skip XSD 1.1 inherited-attribute propagation and default recording
  entirely when the schema declares no `inheritable` attribute (every
  XSD 1.0 schema, most XSD 1.1 schemas).
- Prune trivial self-match entries from the substitution-group map and
  drop the map altogether for substitution-free, abstract-free schemas,
  so content-model term matching does no hash probes per child in the
  common case. Abstract-head entries are kept — their self-name omission
  is what blocks abstract elements from matching in instances.
- Precompute each content model's initial NFA state set once per compiled
  complex type instead of re-running the epsilon closure per element.
- Pool `ElementValidationState` shells across elements, retaining
  collection capacity (`text_content`, `seen_attributes`, …); a
  drift-guard test keeps `reset()` equivalent to a fresh state.
- Key the per-type content-model map and the outer substitution-group map
  with `ahash` instead of SipHash (interned keys, hot-path probes).

### Added

- Value-free push-API twins for throughput drivers that discard
  per-element PSVI: `validate_element_novalue`,
  `validate_element_by_id_novalue`, `validate_end_of_attributes_novalue`,
  and `validate_end_element_novalue` (returns `SchemaValidity`). The DOM
  driver uses all of them; the existing value-returning methods are
  unchanged.

### Fixed

- Identity constraints: duplicate names across schema documents of one
  namespace are now a compile error (§3.11 symbol space); NaN compares
  identical to NaN in key/unique fields (W3C bug 9196); a field matching an
  element with an attribute-only (empty) complex type violates
  cvc-identity-constraint clause 3.
- NOTATION: enumeration values must resolve to declared notations
  (Datatypes §3.3.20); `public` is optional when `system` is present under
  XSD 1.0 (errata).
- Facets: `length` may coexist with `minLength`/`maxLength` when inherited
  per Datatypes §4.3.1.4 (W3C bug 6446); facet elements are rejected inside
  complexContent restrictions; `anyAttribute`/attributes/particles are
  rejected inside simpleType restrictions.
- Derivation: user restrictions of `xs:anySimpleType` are rejected
  (cos-st-restricts.1.1); simpleContent restriction of a mixed base
  requires an inline `<simpleType>` (src-ct.2.2); restriction-declared
  attributes must be admitted by the base's attribute wildcard
  (derivation-ok-restriction.2); constraining facets on anySimpleType
  content are rejected; Element Declarations Consistent is enforced across
  extension merges.
- Substitution groups: the head type's `{prohibited substitutions}`
  (`complexType/@block`) now participates in Substitution Group OK
  (Transitive) clause 2.3.
- Wildcards: XSD 1.0 attribute-wildcard unions that are not expressible
  (§3.10.6) are rejected at compile time; XSD 1.1 unaffected.
- Content models: an empty `<xs:choice/>` with `minOccurs ≥ 1` is
  unsatisfiable instead of matching empty content.
- QNames: prefixed QName attribute values with undeclared prefixes are
  rejected (src-qname); dangling element `ref`s are rejected in
  non-chameleon documents (src-resolve).
- anyURI (XSD 1.0): enumeration facet values are checked against RFC 2396
  lexical rules (malformed scheme, incomplete `%`-escape, `\`, `^`).
- Schema loading: file locations are canonicalized, so case variants on
  case-insensitive filesystems and symlinked paths identify one schema
  document.

## [0.1.1] - 2026-06-27

Performance-focused release. No breaking changes to the public API.

### Performance

- Compile content models once at schema load time and share them across
  validations via `Arc`, instead of recompiling per element.
- Avoid cloning `ActiveStates` on the content-model hot path.
- Represent NFA states as a bitset with fused epsilon-closure computation, and
  use keyed `ahash` for name interning.
- Materialize PSVI typed values lazily / opt-out, avoiding allocation when the
  typed value is not consumed.
- Add an allocation-free `i128` fast path for numeric value parsing.

### Fixed

- Gate arena mutations so that mutating an existing entry invalidates the
  effective-facets cache (prevents stale derived facets).
- Resolve all `rustdoc` warnings.

### Changed

- Decompose `validate_end_element` into smaller units for maintainability
  (internal refactor; no behavioral change).

## [0.1.0] - 2026-06-09

Initial release: XML Schema (XSD 1.0/1.1) validator with PSVI and a built-in
XPath 2.0 engine.

[Unreleased]: https://github.com/semyonc/xsd-schema/compare/v0.4.1...HEAD
[0.4.1]: https://github.com/semyonc/xsd-schema/compare/v0.4.0...v0.4.1
[0.4.0]: https://github.com/semyonc/xsd-schema/compare/v0.3.2...v0.4.0
[0.3.2]: https://github.com/semyonc/xsd-schema/compare/v0.3.1...v0.3.2
[0.3.1]: https://github.com/semyonc/xsd-schema/compare/v0.3.0...v0.3.1
[0.3.0]: https://github.com/semyonc/xsd-schema/compare/v0.2.3...v0.3.0
[0.2.3]: https://github.com/semyonc/xsd-schema/compare/v0.2.2...v0.2.3
[0.2.2]: https://github.com/semyonc/xsd-schema/compare/v0.2.1...v0.2.2
[0.2.1]: https://github.com/semyonc/xsd-schema/compare/v0.2.0...v0.2.1
[0.2.0]: https://github.com/semyonc/xsd-schema/compare/v0.1.5...v0.2.0
[0.1.5]: https://github.com/semyonc/xsd-schema/compare/v0.1.4...v0.1.5
[0.1.4]: https://github.com/semyonc/xsd-schema/compare/v0.1.3...v0.1.4
[0.1.3]: https://github.com/semyonc/xsd-schema/compare/v0.1.2...v0.1.3
[0.1.2]: https://github.com/semyonc/xsd-schema/compare/v0.1.1...v0.1.2
[0.1.1]: https://github.com/semyonc/xsd-schema/compare/v0.1.0...v0.1.1
[0.1.0]: https://github.com/semyonc/xsd-schema/releases/tag/v0.1.0
[RUSTSEC-2026-0194]: https://rustsec.org/advisories/RUSTSEC-2026-0194
[RUSTSEC-2026-0195]: https://rustsec.org/advisories/RUSTSEC-2026-0195
