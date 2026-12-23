# Validator Overview

The dynamic validator checks an XML instance against a compiled `SchemaSet`
while the instance is read. It lives in `src/validation/` and is compiled in
every configuration; assertions and type alternatives need the `xsd11` feature.

This document describes how the validator is built and why. The calls a host
makes are in [`INTRODUCTION.md`](INTRODUCTION.md) (§2), the place of the
validator in the crate is in [`OVERVIEW.md`](OVERVIEW.md) (*Validation
Architecture*), and the tables that answer before it in a generated module are
in [`GENERATED_VALIDATION.md`](GENERATED_VALIDATION.md).

Many of the types named here are private to the crate. The text says which; the
others are public.

---

## Why It Exists

A schema set describes components: types, declarations, particles, constraints.
Checking an instance against them asks the same few questions for every element
(may it stand here, which declaration and type govern it, is its value valid),
and the answers have to come from one pass over events, without a tree of the
instance. Four requirements shape the code:

- **Push events, no source.** The validator does not read XML. A driver, or the
  host itself, calls one method per event, so the same engine serves a text
  reader, a tree walk and a program that produces the document.
- **Preparation is separate from execution.** What follows from the schema alone
  is worked out once and shared by every document. What depends on the document
  is thrown away with it.
- **Nothing recurses along the instance.** An open element costs heap in the
  validator's stack and no stack frame, so the depth of a document is bounded by
  memory or by the limits the host sets.
- **One verdict on every path.** Where a cheaper way to compute a step exists it
  must give the same declaration, the same error and the same expected elements
  as the general way. The general way stays in the crate, and the tests compare
  the two.

---

## Two Objects

```text
SchemaSet (compiled)
    |  borrowed
    v
SchemaValidator                     one per schema set and set of flags
    substitution groups
    content models, one per complex type
    facts about the schema
    step tables and prepared types, learned from documents
    |  start_run(sink)
    v
ValidationRuntime                   one per document
    element stack, content-model states
    identity-constraint, ID and IDREF tables
    current location and path
    sink
```

### `SchemaValidator`

`SchemaValidator::new` (`src/validation/validator.rs`) does the work that every
document would repeat:

- **Substitution groups.** The map from a head to the names that may stand for
  it (`build_substitution_group_map`). A schema without substitutable members or
  abstract elements has no map, and the content-model step then compares names
  only.
- **Content models.** Every complex type with element-only or mixed content is
  compiled to its automaton, and the automaton is classified for execution (see
  *Content Models* below). The result is the private `PreparedContentModels`. For
  every complex type it also holds the content type, found by the type's key
  without hashing.
- **Facts.** With `xsd11`, three questions about the whole set: does it declare
  an inheritable attribute, does it hold an XPath expression that validation
  evaluates, does an `assertion` facet read the current dateTime. Where the
  answer is no, a run skips the bookkeeping that only such a schema needs.

A type whose model cannot be prepared is not treated as empty content.
`content_model_failures` lists such types with the reason, and the first element
that one of them governs stops the run (see *Diagnostics*).

The validator is configuration for its callers: no method changes it, and any
number of runs may start from it. Behind that it keeps three things that
documents teach it: the automata of busy models, the step tables of counted
ones, and what its runs prepared of the types they met (see *Prepared Types*).
All three follow from the schema alone, so they change how long a step takes
and never what it answers. It also keeps the emptied buffers of the XML reader
of a text driver for the reader of the next document (see *Drivers*). A program
that validates many documents should therefore keep one validator, not make one
per document.

### `ValidationRuntime`

`start_run` creates a `ValidationRuntime` (`src/validation/runtime.rs`), which
holds everything that belongs to one document. It is empty when it starts, apart
from the references to the validator and the sink. It is dropped after
`end_validation`, or kept for as long as the host reads its results
(`identity_constraint_tables`, `schema_location_hints`).

Settings that belong to a document are set on the run before its first event:
the validation root (`set_validation_root`), the parse limits for the text
drivers (`set_parse_limits`), the base URI, the unparsed entities a document type
declaration named, and with `xsd11` the current dateTime.

---

## Life Of A Run

The order of calls is a state machine, `ValidatorState` in
`src/validation/context.rs`. A call that is out of order is reported as an error
and not acted on.

| Event | What the runtime does |
| --- | --- |
| `validate_element` | Advances the parent's content model by the child's name. Finds the child's declaration and type: from the matched particle, from a global declaration for a wildcard, or as the validation root's mode says for the root. Applies `xsi:type` and `xsi:nil`. Pushes the child's state and its initial content-model state, then moves the active identity constraints and starts the child's own. |
| `validate_attribute` | Finds the attribute use or the attribute wildcard that takes the attribute, validates the value, and hands it to identity constraints and to the ID/IDREF tables. |
| `validate_end_of_attributes` | Evaluates type alternatives. Walks the attribute uses once for the required attributes that are missing and the defaulted ones that are absent. |
| `validate_text`, `validate_whitespace` | Checks that the content type admits the characters and adds them to the element's text. |
| `validate_end_element` | Pops the element and completes it, in this order: content model complete, simple content and value constraint, assertions, identity constraints, ID/IDREF. Passes the outcome to the parent. |
| `end_validation` | Reports each IDREF without an ID and closes the run. |

Each event method returns a `SchemaInfo` with what the run found out about the
item. The variants whose names end in `_novalue` take the same step and only
leave out building that struct; the drivers use them where nobody reads it.

A child that the parent's content model refuses makes the parent invalid
(`cvc-complex-type.2.4`), and the parent's state stays where it was. The child
itself is still validated, against the global declaration of its name if there is
one, so a misplaced element does not hide the errors inside it.

```rust
use xsd_schema::namespace::NamespaceContextSnapshot;
use xsd_schema::validation::{
    CollectingValidationSink, SchemaValidator, SchemaValidity, ValidationFlags,
};
use xsd_schema::SchemaSetBuilder;

let xsd = r#"<xs:schema xmlns:xs="http://www.w3.org/2001/XMLSchema">
  <xs:element name="order">
    <xs:complexType>
      <xs:sequence>
        <xs:element name="date" type="xs:date"/>
        <xs:element name="item" type="xs:string" maxOccurs="unbounded"/>
      </xs:sequence>
    </xs:complexType>
  </xs:element>
</xs:schema>"#;
let set = SchemaSetBuilder::new()
    .add_source(xsd, "file:///order.xsd")?
    .compile()?
    .into_schema_set();

// Prepared once, for any number of documents.
let validator = SchemaValidator::new(&set, ValidationFlags::default());
assert!(validator.content_model_failures().is_empty());

let (mut errors, mut warnings) = (Vec::new(), Vec::new());
let mut run = validator.start_run(CollectingValidationSink {
    errors: &mut errors,
    warnings: &mut warnings,
});
let no_prefixes = NamespaceContextSnapshot::default();

// <order><date>2026-01-15</date></order>, one event at a time.
run.validate_element("order", "", None, None, &no_prefixes);
run.validate_end_of_attributes();
run.validate_element("date", "", None, None, &no_prefixes);
run.validate_end_of_attributes();
run.validate_text("2026-01-15");
let date = run.validate_end_element();
assert_eq!(date.validity, SchemaValidity::Valid);
assert!(date.typed_value.is_some());

// The content model of the open element says what may come next.
let next = run.get_expected_elements();
assert_eq!(next.len(), 1);
assert_eq!(set.name_table.resolve(next[0].local_name), "item");

// Closed too early: the content is incomplete.
let order = run.validate_end_element();
assert_eq!(order.validity, SchemaValidity::Invalid);
run.end_validation()?;
drop(run);
assert_eq!(errors.len(), 1);
assert_eq!(errors[0].constraint, "cvc-complex-type.2.4");
# Ok::<(), Box<dyn std::error::Error>>(())
```

---

## Drivers

A driver turns a source into the calls above. The crate has two:

- **Text** (`src/validation/quick_xml_driver.rs`): `drive_quick_xml` and its
  variants, over the well-formedness layer in `src/xml/`. The driver keeps the
  namespace scope, finds `xsi:type` and `xsi:nil` before it reports the element,
  joins a run of character data that references split, and calls the hooks of a
  `ValidationEventHandler` between the events. `drive_quick_xml_bytes` reads a
  document in memory without copying its events.
- **Tree** (`src/validation/navigator_driver.rs`): `drive_navigator` over any
  `DomNavigator`, and with `xsd11` `drive_buffer_document`. The walk keeps one
  cursor and does not recurse.

Both end at the same runtime methods. A driver makes no decision about validity,
and anything that must hold for every source belongs in the runtime.

**The two loops of the text driver.** The functions that take a handler
(`drive_quick_xml_with` and its variants) call its hooks around every step and
hand it the `SchemaInfo` of each. The functions that take none
(`drive_quick_xml`, `drive_quick_xml_in`, `drive_quick_xml_bytes`) report to the
sink and nothing else, and they do not run the first loop with a handler that
does nothing. Their loop is the same function, `drive_events`, compiled a second
time for a constant that removes what only a handler can observe: it lays out no
view of an element or an attribute, calls the steps that build no `SchemaInfo`,
and uses two steps the runtime has for it:

- `validate_attribute_by_id_novalue` has an attribute checked in its lexical
  form (*Simple Types And Facets*) and builds no value;
- `validate_text_and_end_element_verdict` takes the text before an end tag and
  the end of the element together. Where that text is the whole content of an
  element of a simple type, or of a complex type with simple content, it is
  checked where the driver has it, in the input itself for a document in memory,
  and is not copied into the element's state.

Each of the two gives an item it does not decide to the full step, and every
error is reported by the full step, so both loops report the same.

What a run of either loop keeps, so that an element costs no lookup of a name
the document has used before:

- each namespace binding with the id of its namespace name, and an entry on the
  scope stack only for an element that declares a binding;
- a cache of 128 local names with their ids, in front of the name table;
- the bindings in scope as the runtime takes them, rebuilt after a start tag
  that declares one and after the end of its element; the runtime copies them
  into the element's state, into storage that a closed element left behind;
- a count of the prefixes bound to the `xsi` namespace: while it is zero, a
  start tag is not searched for `xsi:type` and `xsi:nil`.

The ids are those of the name table of the set the run validates against,
whichever set the caller passed to the driver.

**The reader under the text driver.** The well-formedness layer checks every
event that quick-xml returns, and three things keep that from being a second
full pass:

- quick-xml returns the content of an event as text, so its UTF-8 is already
  checked, and the layer looks only for what XML itself refuses: a character
  that is not a `Char`, `]]>` in character data, `<` in an attribute value. Bytes
  that are not UTF-8 never come as an event; the layer reports them from the
  error quick-xml gives, at the place and with the rule it reports them with
  everywhere else.
- The scan of a text also notes whether the text has a carriage return and
  whether all of it is white space. The driver asks the reader for both and
  does not scan the text again. A text without a carriage return, in an XML 1.0
  document, needs no line-end normalization and is used where it lies.
- The reader's buffers (the namespace scope, the attributes of a start tag,
  the names of the open elements) are taken from the validator when a driver
  starts and given back emptied when it returns, also when it returns an error.
  The validator keeps at most four sets, and none that holds more than 64 KiB:
  what a very deep document made its reader allocate is freed with that reader.

Rules for a change here:

- The loop without a handler leaves out only what nobody can observe. Its
  diagnostics and its `DriveOutcome` are those of the other loop with
  `NoopHandler`; `tests/driver_layers.rs` compares the two, over a buffer and
  over the bytes, on generated documents that are valid, invalid and not
  well-formed. The W3C suites are run through the loop with a handler, so they
  do not cover the other.
- When a lexical step may be taken is decided in the runtime step, beside the
  list of what reads the value, and not in the driver.
- A check of the well-formedness layer may take the bytes of an event for
  UTF-8, because quick-xml hands them out as text (`Raw::of` takes them through
  a `&str`, so this does not compile with a quick-xml that hands out bytes).
  The checks of what quick-xml refused to decode may not, and have scans of
  their own; the tests in `src/xml/reader.rs` compare the two kinds of scan on
  made-up text.
- What the reader tells the driver of a text, a carriage return and white
  space alone, must be true of the whole text. For a text of an XML 1.1
  document it says that the text has a carriage return and is not white space,
  whatever the text holds, and the driver then finds out for itself.

---

## The Element Stack

Two stacks grow and shrink together:

- `validation_stack` holds the state of each open element, one after the other
  in the vector: name, declaration, governing type, content type, `xsi:nil`, the
  attributes seen, the text so far, the namespace bindings, the validity so far,
  and the flags from which `[validation attempted]` is computed.
- `content_stack` holds the content-model state of the same element, the private
  `FastContentState`: an index into the validator's models and, for most models,
  one or two integers.

The state (the private `RuntimeElementState`) takes about 160 bytes on a 64-bit
target, and a test bounds it at 192. What few elements write is kept apart,
behind one pointer of the state, and allocated when an element first writes one
of them: the codes of its errors, a typed or normalized value that is kept, the
base URI, a notation, and with `xsd11` what type alternatives, assertions and
inheritable attributes need. An element that is valid, has no value to keep and
is under no `xml:base` writes none of them.

A closed element's state returns to a pool with its buffers emptied and their
capacity kept, the part behind the pointer included, so the next element to open
allocates nothing. The pool keeps 256 states at most, however deep the document
was.

`ElementValidationState` is a public type with the same fields in one struct.
No run uses it and no method of the runtime hands one out; what a host may read
of an element comes in `SchemaInfo`.

**Validity.** An element's own failures set its state to invalid. When it closes,
an invalid element that was strictly assessed makes a strictly assessed parent
invalid (Structures 1.1 §3.3.5.1, `[validity]` clause 1.1.2). A laxly assessed
element is *notKnown* and stays so, which is also why the flags above are kept
apart from the validity.

---

## Content Models

### The reference

The compiler (`src/compiler/`) turns a particle into an `NfaTable`, and an
`xs:all` group into an `AllGroupModel`. Occurrence bounds up to 16, and
`unbounded`, are written out in the automaton; a larger finite bound becomes a
loop with a counter, which is enforced exactly.

`ContentValidatorState` (`src/validation/content.rs`) executes those forms in the
direct way. It holds the set of states the automaton can be in (`ActiveStates`)
and, for each child, asks every state of the set whether its term accepts the
name. A counted model carries configurations instead of states: a state with the
values of its counters. This type is public, it defines what a step means, and
two other parts of the crate rely on it: the builder of generated tables
determinizes a model by stepping it, and the tests of the faster forms compare
themselves with it. The validation runtime does not execute it.

### What a run executes

`src/validation/content_fast.rs` holds the forms the runtime uses. All of its
types are private. Each prepared model becomes one `FastContentModel`, and an
open element refers to it by index:

| Model | Execution |
| --- | --- |
| No counters, element terms only, no open content, at most 64 names from substitution groups | By name, then a DFA |
| 1 to 4 counters, element terms only, no open content | Inline counters, with a table of the steps already taken |
| 1 to 4 counters, with wildcards or open content | Inline counters |
| `xs:all` | The all-group matcher, with the model borrowed |
| Every other model: wildcards without counters, more names from substitution groups, open content without counters, more than 4 counters, and nullable counted loops kept as ranges | The reference step, with the automaton borrowed |

**By name.** The reference step asks each state about the child. In a type with
two hundred optional elements that is up to two hundred questions per child. The
private `TermNames` goes the other way: a sorted list of the names the model's
terms accept, each with its state. A step finds the child's name by binary search
and keeps the few entries whose state is in the current set. The list is made
when the first child of the model arrives.

**DFA.** After 128 such steps a model is busy, and it gets a `ContentDfa`: a state
per set of NFA states, and per state the names that leave it, sorted, in dense
arrays. A step is then a scan of at most 16 names, or a binary search among more,
and one integer to store. An element that is open at that moment moves to the DFA
at its next step. Two sets that offer the same element terms and agree on
completeness are one DFA state, so `(a | b | c)*` has one state and not one per
branch. A validator that meets a type a few times never builds a DFA for it, and
`SchemaValidator::new` builds none.

**Inline counters.** A configuration of a model with at most four counters is a
20-byte value (`InlineConfig`), and the step works in buffers that belong to the
run, so it allocates nothing once they have grown. The rules for passing a
counter, for dropping a configuration that another one covers, and for the
execution limits are the functions of `src/compiler/nfa.rs` that the reference
uses.

**Table of counted steps.** For a counted model without wildcards or open content
the run also keeps a `LazyDfa`. A state of it is a set of configurations, an edge
is a step that was computed once, and an element that takes the same step again
reads the edge. The table fills as documents need it and holds nothing that did
not occur.

**Tables between runs.** Most of what a small document pays for a counted model is
filling that table, and the next document of its kind would fill it with the same
states. So the validator keeps the tables. A run takes a `LazyDfaCache` from the
validator's `LazyDfaPool` when it starts and gives it back when it is dropped.
Two runs that are alive together never share one: the second takes another idle
cache or an empty one.

### Bounds

Every table has a bound, and at the bound the model goes on in a slower form with
the same answers. Only the last row ends a run.

| Bound | Value | At the bound |
| --- | --- | --- |
| Names from substitution groups in one model (`MAX_DFA_SUBST_NAMES`) | 64 | The model uses the reference step, where a group is one hash lookup. |
| DFA of one model: states, edges, term visits of the build (`MAX_DFA_STATES`, `MAX_DFA_EDGES`, `MAX_DFA_TERM_VISITS`) | 512, 4,096, 8,192 | The build stops. The model has no DFA and goes on by name. |
| Counters of an inline configuration (`MAX_INLINE_COUNTERS`) | 4 | The model uses the reference step. |
| Table of counted steps during a run: states, configurations (`MAX_LAZY_DFA_STATES`, `MAX_LAZY_DFA_CONFIGS`) | 512, 8,192 | The element that needed one more leaves the table and goes on with inline counters. |
| Edges of one state of that table during a run | 64 | Further steps from the state are computed each time. |
| The same table when it is kept for the next run: states, configurations, edges of one state | 256, 4,096, 32 | The table is dropped, as is one that met a bound of the run, and the next run starts with an empty one. |
| Caches a validator keeps, and the size of each | 4, 1 MiB | A cache above either is dropped. |
| Live configurations of a counted model, and work of one step (`MAX_ACTIVE_CONFIGS`, `MAX_CLOSURE_WORK`) | 262,144, 4,194,304 | Operational failure: no verdict (see *Diagnostics*). |

What is kept between runs is half of what one run may use. A run that inherits a
table therefore has at least as much room left as a new table with the kept
bounds would give it, and a long list, which has one state for each count, does
not fill the memory of a validator that lives long.

### Keeping the forms equal

Rules for a change in this area:

- `ContentValidatorState` is the definition. A change of meaning starts there and
  in `src/compiler/`.
- A faster form reports the same match (declaration, type, `processContents`,
  and whether the open content took the child), the same completeness, the same
  expected elements and the same limit. A refused child leaves its state as it
  was.
- The tests in `content_fast.rs` step each form beside the reference, one child
  at a time, over hand-written models and over randomly generated ones, and
  compare all of that after every step. A new form needs its place there.
- What a table remembers may depend only on the model, the substitution groups
  and the XSD version. A validator never changes these, which is what makes a
  table of one run true for the next.

---

## Attributes

An attribute is matched against the {attribute uses} of the governing type, then
against its attribute wildcard (Structures 1.1 §3.4.4.2 clause 2). The rules are
in `src/schema/attribute_uses.rs`, internal to the crate: `find_attribute_in_type`
looks one name up, and `for_each_attribute_use` walks all uses, with attribute
groups, inheritance and the prohibitions of a restriction applied, so that every
part of the crate reads them alike. The end of the attributes makes that walk
once for the required attributes that are missing and the defaulted ones that are
absent. A defaulted value takes part in identity constraints and in the ID/IDREF
tables like one the instance carries.

A run does not ask these two for every element. It looks an attribute up in a
table of the type, and it makes the walk only for a type that has a required
use or a use with a value constraint; both are described in *Prepared Types*.

The four `xsi:` attributes are validated against their built-in declarations.
`xsi:type` and `xsi:nil` have taken effect before that, since the driver passes
them with the element.

`skip_attribute` records an attribute that the type does not declare without
validating it, for hosts whose documents carry attributes the schema does not
know. An attribute the type does declare is validated all the same.

When the element's declaration has type alternatives, the governing type is not
known until all attributes are. The attributes are then collected, and validated
at the end of the attributes against the selected type. Their results come from
`take_deferred_attribute_results`.

---

## Simple Types And Facets

`src/validation/simple.rs` validates the text of an element or an attribute
against a simple type, or against the simple content of a complex type. Atomic
types go through the datatype layer in `src/types/`: white space, the lexical
form, the typed value, then the facets of the whole derivation chain, which are
merged once per type and kept in the schema set. Lists and unions are validated
member by member, and each member keeps the type that accepted it. The result is
an `XmlValue`, the same representation XPath uses.

Not every caller reads that value. The drivers end an element on the run's
verdict-only path (`validate_end_element_novalue`), which hands out a validity
and no value, and a caller that clears `BUILD_PSVI_TYPED_VALUES` has said that it
wants none. For such a caller the run checks the lexical form alone
(`PreparedSimpleType::validate_lexical_only`, see *Prepared Types*) and builds
no value, where nothing in the run reads it either:

- for an element on the verdict-only path, with or without
  `BUILD_PSVI_TYPED_VALUES`: no field of an active identity constraint selects
  the element, and its declaration has no `fixed` or `default` value. Where the
  text and the end of the element are taken together
  (`validate_text_and_end_element_verdict`), a `default` does not matter: the
  text is known not to be empty, so the element does not take it;
- for an attribute where the driver takes no handler
  (`validate_attribute_by_id_novalue`), with or without the flag: an attribute
  use of the element's type declares it, the use has no `fixed` value and is not
  inheritable, no field of an active identity constraint selects the attribute,
  the element's type does not wait for a type alternative, and the attribute is
  not part of a fragment that an assertion is evaluated on;
- for an element whose value the caller takes (`validate_end_element`, a handler
  with `wants_typed_values`) and for an attribute otherwise:
  `BUILD_PSVI_TYPED_VALUES` is cleared, no identity constraint is active, and
  there is no `fixed` or `default` value.

The check covers the types whose lexical form decides their validity:
`xs:string`, `xs:normalizedString` and `xs:token`, `xs:boolean`, `xs:date`,
`xs:decimal` and the integer types, and the types restricted from them, with
their facets. A type with an assertion facet, a list, a union and every other
primitive type take the full path, and so do the types whose value the run
reads itself (`xs:ID`, `xs:IDREF`, `xs:ENTITY`, `xs:QName`, `xs:NOTATION`),
which have their own primitive or built-in type here.

An element of a complex type with simple content is checked like an element of a
simple type, under the same conditions, where one such simple type alone decides
its content. An extension adds attributes and leaves the content as it is, and
so does a restriction that changes only the attributes; a restriction with a
`<simpleType>` of its own has that type for its content. These complex types take
the full path:

- a type that restricts simple content with facets, or derives from one that
  does. Full validation checks the base type first and then the facets of each
  step, and reports the first that is violated;
- a type with an assertion, its own or an inherited one, because the assertion
  reads the value of the element;
- a type whose content is one of the simple types that the check does not cover.

The attributes of the element play no part in this. They have been dealt with
before the text, the missing and the defaulted ones included, and a type
alternative has by then given the element its type.

---

## Prepared Types

Validating a value against a simple type starts with questions about the type:
which primitive type it restricts, which white space applies, what the merged
facets are. Looking an attribute up asks the type for its uses, level by level
along the base types. The answers are the same for every value and every
element of the type, so a run prepares them once per type, when it first meets
the type (`src/validation/type_plan.rs`, private):

- **`PreparedSimpleType`.** The primitive type, the white space, the merged
  facets, and what follows from them: whether any facet applies, whether an
  XSD 1.0 adjustment of year or `NaN` bounds can apply, and for an integer type
  its range and `totalDigits` as plain numbers. Full validation of an atomic
  type starts from it (`validate_atomic_type_prepared`), and so does the check
  of the lexical form alone.
- **The simple content of a complex type.** Which `PreparedSimpleType` decides
  the content of the complex type by the lexical check, or that none does and
  the full path is taken (`get_simple_content`). The record is a copy of the
  simple type's own, with the same facets, so nothing is worked out twice and
  the end of an element finds it in one lookup. It is made when the content of
  an element of the complex type is first checked.
- **`PreparedAttrTable`.** The attribute uses a complex type itself declares,
  by name, with a pointer to the table of its base type, which all types
  derived from that base share. A lookup goes level by level, as
  `find_attribute_in_type` does, and gives the same answer: the declaration,
  its type, its `fixed` value, or the prohibition of a restriction. The table
  is built when an element of the type first carries an attribute.
- **`ComplexAttrSummary`.** Two flags for a complex type: whether its uses hold
  a required one or one with a `default` or `fixed` value, and with `xsd11`
  whether they hold an inheritable one with a value. For a type without, the
  end of the attributes has nothing to report and nothing to default, and the
  walk of the uses is skipped. The summary of a type is computed from that of
  its base type and the type's own uses.

Building a validator prepares none of this, so a document pays for the types it
uses and not for the size of the schema set. What a run prepared stays true for
the next one, because the validator borrows the schema set for its whole life.
So the validator keeps it: a run takes a `PreparedTypeCache` from the
validator's `TypePlanPool` when it starts and gives it back when it is dropped,
as it does with the step tables of counted models. A validator keeps at most
four such caches, and a cache holds at most one entry per type and one table
entry per attribute use of the schema set.

**The lexical check.** `validate_lexical_only` answers in one of three ways.
It accepts a value when full validation accepts it. For the string types it
also reports the facet a value violates, with the error full validation
reports. Everything else it leaves undecided, and the value then goes through
full validation: a number or a date that is not valid, a value with more digits
than are computed exactly, an enumeration that has to be compared by value, a
date outside the years 0001 to 9999. So an error of a number or a date is
worded in one place, and a notice about precision is never skipped.

Rules for a change in this area:

- `src/schema/attribute_uses.rs` and the validators of `src/types/` are the
  definition. A table or a summary repeats their answer for one type and may
  depend on nothing but the schema set.
- A summary flag may be set for a type whose walk finds no such use; the walk
  then runs and finds nothing. It is never clear for a type whose walk finds
  one.
- A complex type has a record for its simple content only if the lexical check
  of that one simple type gives the verdict, and the error, that
  `validate_simple_type` gives for the complex type. When in doubt it has none:
  the full path is always right.
- A type is added to the lexical check only if nothing in the run reads its
  typed value: the readers are listed at `try_fast_simple_content`, and for an
  attribute at `try_fast_attribute_novalue`.
- The tests in `type_plan.rs` compare each of these with its reference: the
  tables and summaries with the walks, over hand-written types and a chain of a
  hundred derivation steps; the lexical check and the prepared full validation
  with validation that prepares nothing, over types of every kind the check
  covers, complex types with that content, and made-up values near their
  boundaries. They also compare the errors of a second run of a validator with
  those of a first. A type or a facet added to the check is added to these
  tests.
- `tests/driver_layers.rs` holds a schema with every way to make simple content.
  Its documents are driven with and without a handler, and all drives must
  report the same. A list of leaf elements there states the verdict of each.

---

## Identity Constraints

`xs:key`, `xs:unique` and `xs:keyref` are checked while the document streams, by
`src/validation/identity.rs` and `active_axis.rs`:

1. When an element opens whose declaration carries constraints, each one becomes
   active. Its selector and fields are parsed the first time a run meets it.
2. An `ActiveAxis` follows each selector and field along the start and end
   events, with a small state per level of depth. An element the selector matches
   opens a frame of fields. The fields collect typed values as attributes arrive
   and elements close.
3. When the matched element closes, its key sequence goes into the constraint's
   table. The tables of keys and uniques are indexed by hash, so a duplicate is
   found without a scan. Values compare in their value space, with the string as
   the fallback for untyped ones.
4. When the element that carries the constraint closes, its keyrefs are looked up
   in the tables of that element and those its descendants passed up (Structures
   1.1 §3.11.4 clause 4.3, §3.11.5).

An element without constraints in scope pays only for the check that there are
none. The tables of the root stay readable after the run through
`identity_constraint_tables`.

---

## ID And IDREF

Every value whose type is or contains `xs:ID` or `xs:IDREF`, through a list or a
union as well, is recorded as it is validated. An ID maps to the serial number of
the element it identifies: the element that carries the attribute, or the parent
of an element with ID content (§3.17.5.2). A second use is `cvc-id.2`, except on
the same element under XSD 1.1.

An IDREF may point forward, so it waits, with its location and its path. The
root's validity takes both checks into account when the root closes. The error
for an IDREF without a target (`cvc-id.1`) is reported by `end_validation`, which
is why a host has to call it.

`xs:ENTITY` values are checked against the names given with
`set_unparsed_entities`, and not at all when none were given.

---

## XSD 1.1: Type Alternatives And Assertions

Both evaluate XPath over a small `BufferDocument` and need the `xsd11` feature.
Their expressions are compiled on first use and kept in the schema set. All
evaluations of a run report one current dateTime, read from the clock when the
first of them asks.

**Type alternatives** (`src/validation/alternatives.rs`) are decided at the end of
the attributes. A fragment with the element and its attributes, inherited ones
included, is built for the test, and the first alternative whose test is true
gives the type. If the type changes, the element's content-model state is replaced
by the initial state of the new type; no child has arrived yet, so nothing is
lost.

**Assertions** (`src/validation/assertions.rs`) need the element's subtree:

1. When an element opens whose type has an assertion, its own or inherited, the
   run starts a `BufferDocumentBuilder` in fragment mode over an arena of the run.
2. Every event below it goes to the validator and to the builder. An asserted
   element inside it records a frame and shares the builder.
3. When the outermost asserted element closes, the fragment is finished. The
   frames of the nested elements are evaluated first, then its own. A nested
   element has closed by then, with the outcome `NotEvaluated`, so its failure is
   reported with the path and the location that it had, and makes the outermost
   element invalid if every element between the two was strictly assessed.
4. The arena is reset and serves the next asserted element.

Only subtrees with assertions are buffered, and only with `PROCESS_ASSERTIONS`.
The fragment is described in
[`BUFFER_DOCUMENT_OVERVIEW.md`](BUFFER_DOCUMENT_OVERVIEW.md#fragment-mode-and-assertions)
and its borrowed arena in [`UNSAFE.md`](UNSAFE.md).

The `assertion` facet of a simple type is part of value validation. It sees the
value and no document, and it is evaluated whatever the flag says.

---

## Diagnostics

Errors and warnings go to the run's `ValidationSink` when they are found. An error
carries the code of the violated constraint, a message, the location the driver
set last, the item it is about, and the path to it.

The path is not kept as text. The run stores a name and a position per open
element and turns them into an `InstancePath` when the first diagnostic below that
element needs it. Diagnostics share the steps of common ancestors, so an error
costs the same at any depth and a valid document builds no path.

Codes are also collected per element for `SchemaInfo::schema_error_codes`. A few
errors are found before their element is on the stack, a wrong `xsi:type` for
example. They are held back until it is, so that they are attributed to it and
not to its parent.

**Operational failures** are not verdicts. There are three:

- `validation-preparation-failed`: the content model of a type could not be
  prepared, or the processing of the schema set had failed.
- `validation-resource-limit`: a counted model exceeded an execution limit.
- `validation-root-unknown`: the declaration or type set as the validation root
  is not in the schema set.

Such a failure is reported and stops the run. Later events do nothing,
`operational_failure` returns it, and `end_validation` fails with it, so that no
driver can return an outcome for a document that was not assessed.

---

## What Is Shared

| Lives with | What | Built |
| --- | --- | --- |
| The process | Compiled patterns, in a table of fixed size (`xsd11`; `clear_pattern_cache` empties it) | When a pattern is first compiled |
| The schema set | Merged facets, enumeration indexes, value constraints; with `xsd11` the compiled XPath of assertions and alternatives | On first use; dropped when a component of the set is changed |
| The validator | Substitution groups, content models, facts | By `SchemaValidator::new` |
| The validator | Name lists and DFAs of counter-free models, step tables of counted ones | By the documents it validates, within the bounds above |
| The validator | Prepared simple types, attribute tables and summaries of complex types | By the documents it validates, one entry per type they use |
| The validator | The emptied buffers of the XML readers of the text drivers: four sets at most, none over 64 KiB | By the documents it validates |
| The run | Both stacks, the pool of element states, compiled identity constraints, all tables of keys, IDs and IDREFs, paths, the assertion arena | As the document needs them |

What the schema set keeps for validation follows from its components, whichever
document asked first. The one thing it takes from an instance is names: the name
table interns them beside those of the schema.

**Threads.** The name table is also why a `SchemaSet` is `Send` but not `Sync`. A
`SchemaValidator` borrows its set, so it is neither, and a `ValidationRuntime` is
marked the same way. A program that validates on several threads has a set and a
validator on each of them, as a generated module has for its fallback.

---

## Where Things Live

| Concern | Path |
| --- | --- |
| Configuration, sinks, assertion mode | `src/validation/validator.rs` |
| The run: events, both stacks, completion, tables, diagnostics | `src/validation/runtime.rs` |
| Element state, order of calls | `src/validation/context.rs` |
| Flags, `SchemaInfo`, validation root, expected and defaulted items | `src/validation/info.rs` |
| Errors, subjects, instance paths | `src/validation/errors.rs` |
| Reference content-model state | `src/validation/content.rs` |
| Content-model execution of a run, its bounds and its tests | `src/validation/content_fast.rs` |
| Automata, counters, execution limits | `src/compiler/nfa.rs`, `particle.rs`, `all_group.rs` |
| Attribute uses and wildcards of a type | `src/schema/attribute_uses.rs` |
| What a run prepares per type: simple type, attribute table, summary; the lexical check | `src/validation/type_plan.rs` |
| Substitution groups, open content | `src/compiler/substitution.rs`, `open_content.rs` |
| Simple types, facets, fixed values | `src/validation/simple.rs`, `src/types/` |
| Identity constraints: tables, matching, XPath subset | `src/validation/identity.rs`, `active_axis.rs`, `asttree.rs`, `identity_parser.rs` |
| Type alternatives, assertions, compiled tests | `src/validation/alternatives.rs`, `assertions.rs`, `compiled_xpath.rs` |
| Drivers | `src/validation/quick_xml_driver.rs`, `navigator_driver.rs` |
| Schema location hints | `src/validation/hint_loader.rs` |
