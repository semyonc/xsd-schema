# Implementation Limits

Where the specifications leave a value space unbounded and this crate stores
values in a bounded type, and what happens at the bound. Datatypes 1.1 §5.4
allows such limits on two conditions: a value beyond them "must not be treated
as invalid", and it "must not be quietly changed to a supported value".

## 1. `xs:decimal`

### Validation is exact

The value space of `xs:decimal` is unbounded, and every value is validated
exactly: `totalDigits`, `fractionDigits`, the bound facets, `enumeration`,
fixed/default values and identity-constraint fields are decided on the exact
value, however large or precise. The same holds for the integer types derived
from `xs:decimal`.

### The typed value

The typed value (`XmlAtomicValue::Decimal`, a `rust_decimal::Decimal`) holds a
value exactly when it is `m / 10^s` for integers with

- `|m| ≤ 2^96 − 1 = 79228162514264337593543950335`, and
- `0 ≤ s ≤ 28`

(trailing fraction zeros do not count). Every value that a `totalDigits` facet
of 28 accepts qualifies: Datatypes §4.3.11.3 makes it `i / 10^n` with
`|i| < 10^28 < 2^96` and `n ≤ 28`. A count of significant digits does not
decide it — `10^−29` and `10^29` have one each and do not qualify.

A valid value beyond that is never rounded:

- its typed value is its canonical representation (Datatypes §3.3.3.2), an
  `XmlAtomicValue::String` with the `xs:decimal` type code, so
  `XmlValue::as_decimal` returns `None`;
- the validator reports a warning with code `xs-decimal-capacity` (Datatypes 1.1
  §5.4) while `ValidationFlags::REPORT_WARNINGS` is set, which it is by default.

### In XPath

A decimal held in canonical form:

- compares exactly;
- casts to `xs:string` (the canonical form), `xs:boolean`, `xs:integer`
  (truncation), `xs:double` and `xs:float` (nearest value);
- raises `FOAR0002` in arithmetic, rather than computing with an approximation.

An XSD 1.1 assertion (`xs:assert`, `xs:assertion`) whose evaluation fails only
because it computed with such a value is not counted as false: its outcome is
unknown, and the value carries the `xs-decimal-capacity` warning. Any other
error still fails the assertion (Structures §3.13.4.1), also when such a value
occurs elsewhere in the instance.

Casting a string to `xs:decimal`, or writing a decimal literal, follows F&O
§17.1.1 and §6.2:

| Value | Result |
| --- | --- |
| magnitude larger than held | `FOAR0002` |
| nonzero magnitude below `10^−28`, the smallest positive value held | `0` (underflow) |
| any other value with more precision than is held | `FOCA0006` |

Casting an `xs:float` or `xs:double` to `xs:decimal` follows F&O §17.1.3.3 ("the
xs:decimal value … that is numerically closest to SV"):

| Value | Result |
| --- | --- |
| magnitude larger than held | `FOCA0001` |
| `NaN`, `INF`, `-INF` | `FOCA0002` |
| nonzero magnitude below `10^−28` | `±10^−28` above `5 × 10^−29`, else `0` |
| any other value | the shortest decimal that converts back to the same binary value |

## 2. `xs:integer`

`xs:integer` values have no size limit (`BigInt`), and neither have the four
types derived from it whose value space is unbounded on one side:
`xs:nonNegativeInteger`, `xs:positiveInteger`, `xs:nonPositiveInteger` and
`xs:negativeInteger`.

## 3. Regular expressions

Groups and character classes may be nested 64 levels deep (`(`…`)` and
`[`…`]`, a subtracted class `[a-z-[aeiou]]` included, counted together). The
regular-expression engine compiles and matches by recursion, one level of the
stack per level of nesting, so a deeper expression is refused rather than
allowed to overflow the stack: an `xs:pattern` facet is an invalid pattern
(the message names the limit), and `fn:matches`, `fn:replace` and
`fn:tokenize` raise `FORX0002`. Real expressions nest a few levels; the
deepest in the W3C XML Schema test suite nests 15.

In an XSD 1.0 schema, in either build, a character outside the Basic
Multilingual Plane (beyond U+FFFF) matches neither `\d` nor `\D`, and neither
`\w` nor `\W`; an unassigned character of the plane matches neither `\w` nor
`\W`. The four escapes read the Unicode 3.0 categories of the plane, as the
W3C XSD 1.0 tests expect, while Datatypes 1.0 defines `\D` as `[^\d]` and `\W`
as `[^\w]`, which hold every character the other leaves out.

### Without the `xsd11` feature

The build without `xsd11` has no checker for the syntax of XSD regular
expressions: it accepts schemas with a malformed `xs:pattern` that the
Recommendation refuses (292 schemas of the W3C XML Schema test suite), and
reads them as the `regex` crate reads their translation. Patterns are
translated for the `regex` crate: `\i`, `\c`, `\I`, `\C` as XML's name
characters, `\s`, `\S` as the four XML white-space characters, `.` as every
character but line feed and carriage return, and the category escapes of an
XSD 1.0 schema as Unicode 3.0 ranges; `\w`, `\W`, `\d`, `\D` and `\p{…}` of
an XSD 1.1 schema keep the `regex` crate's own Unicode data. The compiled
form of a pattern is bounded by the `regex` crate's size limit, and a
schema whose pattern exceeds it is refused: a counted repetition of a large
class, such as `\w{1000}`, or `\c{1,5000}` (XML's name characters are some
hundreds of ranges, so a few thousand repetitions of `\i` or `\c` reach
it). For conformance-grade patterns (the Recommendation's syntax and
character classes), build with `xsd11`.

An XSD 1.1 schema set (`SchemaSet::xsd11()`) in the build without `xsd11`
refuses the schema components that need it (`xs:assert`, `xs:assertion`,
`xs:alternative`, `xs:explicitTimezone`, `xs:openContent`,
`xs:defaultOpenContent`, `xs:override`, `xpathDefaultNamespace`, `notNamespace`
and `notQName` on `xs:any` and `xs:anyAttribute`, and an `xs:all` extension of
an `xs:all`). It also refuses an `xs:all` that holds an
`<xs:group ref>` to a named `xs:all` group, which Structures 1.1 §3.8.6.2 (All
Group Limited, clause 1.3) allows, with `cos-nonambig` and the message "xs:all
group can only contain element particles in XSD 1.0". One difference is silent
there: it does not give an element a
wildcard takes its ·locally declared type· (Structures 1.1 §3.4.4.1) nor
check it against a declaration of its name in the content model (§3.4.4.2
clause 5): with a local `a` of `xs:int` followed by a lax wildcard,
`<r><a>1</a><a>x</a></r>` is valid there and invalid with `xsd11`. (An
attribute's locally declared type is applied in both builds.) For XSD 1.1,
build with `xsd11`.

## 4. XML input

Every reader of XML text in the crate — the streaming validation driver, the
typed build, `BufferDocument::from_reader` and the schema-document parser —
reads through one well-formedness layer (`xsd_schema::xml`). A document that
is not well-formed is refused with `xml::NotWellFormed`, naming the rule and
the byte position (XML 1.0 §1.2: a fatal error); the checks are always on.

### Versions

- A document declared `version="1.1"` is read with XML 1.1 (Second Edition)
  and Namespaces in XML 1.1 (Second Edition): character references to the
  restricted control characters are allowed and the characters themselves
  refused raw, NEL and LINE SEPARATOR are line ends in character data and
  attribute values, and a prefix may be undeclared (`xmlns:p=""`).
- Every other document is read with XML 1.0 (Fifth Edition) and Namespaces in
  XML 1.0 (Third Edition): no declaration (XML 1.1 §4.3.4: "treated as if
  labeled as version 1.0"), `version="1.0"`, and any other `1.x` (XML 1.0
  §2.8: "it will process it as a 1.0 document").
- Not supported: a NEL or LINE SEPARATOR used as white space *inside markup*
  of an XML 1.1 document (between attributes, in an end tag, in a declaration)
  is refused (`WellFormednessRule::Xml11LineEndInMarkup`), although XML 1.1
  reads it as a line feed; the optional XML 1.1 normalization checks (§2.13)
  are not made.

### Encodings

- The readers read UTF-8. A UTF-8 byte-order mark is skipped. Bytes that are
  not well-formed UTF-8 are refused (XML 1.0 §4.3.3).
- The XML declaration's `encoding` does not change how the bytes are read: a
  host that decodes another encoding first (UTF-16 with `decode_xml_bytes`,
  say) passes UTF-8 text that keeps its original declaration. The
  declaration is reported to `ValidationEventHandler::on_xml_declaration` and
  kept by `BufferDocument::xml_declaration`; a host that receives bytes it did
  not decode refuses an `encoding` other than UTF-8 there.
- UTF-16 or another encoding passed undecoded is not read correctly: most such
  input is refused as ill-formed UTF-8, but bytes of a single-byte encoding
  can happen to form valid UTF-8.

### Document type declarations

- A document type declaration is accepted only in the prolog, once; its name,
  external identifier and internal subset are checked for well-formedness to
  the extent that the subset's markup is balanced (literals, comments,
  processing instructions, markup declarations, parameter-entity references).
- It is reported to `ValidationEventHandler::on_doctype`; a host refuses DTDs
  there.
- Its declarations are not processed — not yet supported: the external subset
  is never read, a reference to an entity the internal subset declares is
  refused (only `amp`, `lt`, `gt`, `apos` and `quot` are known), and
  attribute defaults and types declared in it are not applied.
- So the validator knows no unparsed entity: an `xs:ENTITY` or `xs:ENTITIES`
  value is checked for its lexical form only (an NCName, a list of them), not
  for naming an unparsed entity the document declares. Structures §3.16.4,
  String Valid, clause 3 ("Every ·ENTITY value· in V is a ·declared entity
  name·") is not enforced. The generated tables do not decide such values
  (`Unknown`).

### Parse limits

- `ParseLimits` (no limits by default): element depth, name length,
  namespace-URI length, attributes and namespace declarations per element,
  namespaces in scope, attribute-value size, text size (also white space
  outside the root element and the document type declaration) and the node
  count (attributes and namespace declarations included). Set on the
  validation runtime (`set_parse_limits`) or the document builder
  (`with_parse_limits`).
- Each is checked on the raw markup before anything of it is interned or
  built: nothing of the construct that breaks a limit — or a well-formedness
  rule — reaches the name table. What came before it in the document was read
  normally.
- They do not bound peak memory: the underlying reader holds a whole tag, text
  run, comment, processing instruction or document type declaration in its
  buffer before it is checked, and a text run is gathered before validation.
  Bound the size of the input as well.

### Known gaps

- Line ends inside comments and processing instructions are passed as
  written: a carriage return (CR LF, or a lone CR) is not normalized to a
  line feed, and in an XML 1.1 document NEL and LINE SEPARATOR stay as they
  are there. Character data, CDATA sections and attribute values are
  normalized.
- `RoXmlNavigator` walks the tree roxmltree 0.19 parsed, and roxmltree reads
  every document as XML 1.0: in a document declared `version="1.1"` a NEL or
  LINE SEPARATOR is not a line end for it but the character itself, in text,
  in CDATA sections and in attribute values, where the crate's own readers
  see a line feed (in an attribute value, a space). A
  host that validates XML 1.1 documents over that navigator gets the
  verdicts of the XML 1.0 reading of them.

## 5. Dates, times and durations

### The typed values

A year is held in `i32` (`xs:dateTime`, `xs:date`, `xs:gYearMonth`,
`xs:gYear`), the year, month, day, hour and minute numbers of a duration in
`u32`, and seconds in a `rust_decimal::Decimal` (whole seconds below `2^96`, at
most 28 fraction digits). A literal beyond the integer limits is not a value
here; one with more fraction digits than a `Decimal` holds is valid and its
typed value keeps the fraction truncated toward zero — not rounded, which could
make `…59.999…` an invalid second 60 — while the facets, value constraints and
identity constraints compare the literal as written. The validator reports the
warning `xs-seconds-capacity` for such a value (Datatypes 1.1 §5.4), while
`ValidationFlags::REPORT_WARNINGS` is set; the `types::value` module
documentation has the details.

### In XPath

- **Comparison** (`eq`, `lt`, …, the general comparisons, `min`, `max`,
  `distinct-values`, `index-of`, `deep-equal`) is exact for every value held:
  whole seconds in `i128` and the fraction apart, so no comparison rounds or
  overflows. Durations compare by their months and seconds (F&O §10.4.5).
- **Arithmetic** is exact up to the limits of the result's value struct; beyond
  them it raises the F&O error rather than wrapping or panicking (F&O §10.1.1):
  `FODT0001` for a date/time result whose year leaves `i32` and for the
  difference of two date/time values beyond `2^32 − 1` days, `FODT0002` for a
  duration result beyond `2^32 − 1` days or years. A result's seconds field
  holds at most the digits a `Decimal` holds next to its whole seconds; more
  fraction digits are truncated toward zero, and the evaluation raises the
  warning `xs-seconds-capacity` (an `xpath::XPathWarning`, once per evaluation
  and operator or function: `XPathEvaluator::with_warnings` collects it). During
  validation such a warning from an XSD 1.1 assertion or type alternative is
  reported to the sink, as the same code is for a literal.
- **Casts** of a literal beyond the integer limits raise `FODT0001` (date/time
  types) or `FODT0002` (durations), F&O §17.1.1.
- **Year numbering**: as XSD 1.0, `-0001` is the year before `0001`; a year
  `0000`, which the XSD 1.1 lexical space admits (as 1 BCE, Datatypes 1.1
  §3.3.7.1), is read as `0001` by every XPath comparison and arithmetic
  operation: in an assertion, `xs:date('0000-01-01') eq
  xs:date('0001-01-01')` is true and `xs:date('0000-02-29') +
  xs:dayTimeDuration('P1D')` is `0001-03-02`, while the facets, `fixed`
  values and identity constraints order and compare these values in the XSD
  1.1 numbering (F&O §10.1.1: "The results of operations on dates that cross
  the year 0000 are implementation-defined").
- **The implicit timezone** comes from the dynamic context
  (`DynamicContext::implicit_timezone`, F&O §10.4). A context without one
  uses UTC (`Z`), whatever the `TZ` of the process; so do the functions that
  take no dynamic context (`operators::value_eq`, `eval_binary`, …), and so
  does schema validation, which sets none. A host that wants its local time
  sets the offset itself (`XPathContext::with_implicit_timezone`);
  `operators::eval_binary_with_timezone` takes the timezone explicitly. F&O
  §16.6 and XSD 1.1 Structures §3.13.4.2 clause 7 leave the implicit timezone
  implementation-defined.
- **The current dateTime** is `DynamicContext::current_datetime` when the host
  sets it; otherwise the system clock (`std::time::SystemTime`), read the
  first time `fn:current-dateTime`, `fn:current-date` or `fn:current-time` is
  called in a dynamic context and kept for the rest of its evaluation (F&O
  §16.3, ·stable·), with the clock's fractional seconds, in the implicit
  timezone. On `wasm32-unknown-unknown`, whose standard library has no clock,
  these functions raise `XPDY0002` unless the host sets `current_datetime`.
- **The current dateTime of a validation run** (XSD 1.1) is one instant for
  the whole run (Structures §3.13.4.2 clause 6): the host's
  (`ValidationRuntime::set_current_time`), or the system clock read the first
  time an expression of the run asks for it — a run that evaluates no
  `fn:current-dateTime` reads no clock. Every assertion, assertion facet and
  type alternative of the run reports it, and so do the typed values the
  assertion's data model computes (`$value`, `fn:data`, also of the nodes
  `fn:id` and `fn:idref` return); its ids, idrefs and union whitespace are
  those the run found. A typed build holds what its run found as well — ids,
  defaulted values, the whitespace of a union that reads the current dateTime
  — whatever the retention flags (`BUILD_PSVI_TYPED_VALUES`) say and whichever
  entry point drives it (`document::build_typed_document_with`, or a
  `TypedBuilderHandler` driven with `drive_quick_xml_with`): the driver lends
  the handler the run's values at each element end
  (`ValidationEventHandler::wants_typed_values`).
- **A schema set's own literals** — the values of an `enumeration`, the
  {value} of a `default` or `fixed` value constraint, the literals the
  schema-time checks compare — are schema properties, read at one instant of
  the schema set's own: the system clock, read the first time one of them
  needs it (an XSD 1.1 assertion of the literal's type that calls
  `fn:current-dateTime`), then kept. Within one schema set a literal reads the
  same on every path and in every run, whatever the wall clock; a run compares
  its instance values, read at its own instant, with them. Only a type that
  reads the current dateTime can tell the two instants apart — a type one of
  whose `xs:assertion` facets (its own, a base type's, a list item type's, a
  union member type's, a simple content's) names `fn:current-dateTime`,
  `fn:current-date` or `fn:current-time` — and only for such a type are value
  constraints handled otherwise than they always were: a fixed value is
  compared by value with the recorded {value} (the literal read with its
  declaration's bindings), also where the instance is written as the literal
  is, and an empty element takes the recorded {lexical form}. Two schema sets
  built at different times can read such a literal differently. A host cannot
  give a schema set its instant; on `wasm32-unknown-unknown` such a literal
  raises `XPDY0002` and is not valid.
- **Outside a run** each evaluation reads the clock for itself, as a
  standalone XPath evaluation does: a typed value a navigator computes over a
  typed document after its build or over a host's own bindings,
  `validation::validate_simple_type`, `fixed_values_equal` and
  `fixed_matches_typed`. A handler that wraps a `TypedBuilderHandler` and
  forwards neither `wants_typed_values` nor `after_end_element_values` hides
  the builder's request from the driver: the builder then gets element ends
  without the run's values and validates each element's content again, with
  the system clock, so that for a type that reads the current dateTime the
  document can hold another member's whitespace or miss an id that the run
  accepted — the run's verdict is not affected.

## 6. Nesting

The schema-time passes, the XPath binder and evaluator, and the parsers of
the crate recurse along the structures they read. So that a deeply nested
input is refused with an error rather than overflowing the thread's stack —
an abort, not a recoverable error — every such structure is bounded:

| Limit | Default | Bounds | Refusal |
| --- | --- | --- | --- |
| `ParserConfig::max_depth` | 128 (`parser::DEFAULT_MAX_DEPTH`) | the element nesting of each schema document (`xs:schema` is 1), checked on the raw markup | `SchemaError::LimitExceeded`, `SchemaLimit::ElementDepth`, at the element |
| `SchemaSet::max_depth` | the same value, set by `SchemaSetBuilder::compile` and `load_and_process_schema` | the longest chain of components nested through references — model groups in model groups (inline or by `<xs:group ref>`), a type in its base, item or member types, an attribute group in the groups it references, an element in its substitution group's head — measured once, without recursion, before any pass recurses along it | `SchemaError::LimitExceeded`, `SchemaLimit::ComponentDepth`, at the component |
| `ResolverConfig::max_depth` | 100 | the chain of `xs:include` / `xs:import` / `xs:redefine` / `xs:override` directives, counted along the shortest chain that reaches a document | `SchemaError::LimitExceeded`, `SchemaLimit::DirectiveDepth`, at the directive |
| `xpath::MAX_EXPRESSION_DEPTH` | 256 (fixed) | the nesting of every XPath expression the engine parses — a host's, and the tests of a schema's `xs:assert`, `xs:assertion` and `xs:alternative` (checked when the schema document is read) | `XPathError::LimitExceeded` (`ParseError::LimitExceeded` from the parser); in a schema `SchemaLimit::XPathDepth` |

`0` turns a schema limit off, and with it the protection: the passes' own
recursion bounds then refuse only some shapes, and a deep enough schema
overflows the stack. Identity-constraint selectors and fields need no limit:
their grammar is a union of paths, parsed by a loop.

**Headroom.** The deepest schema of the W3C XSD test suite nests 16 elements
(its deepest component chain 9 levels); the deepest real schema of a corpus of
1,691 WSDL and XSD files 25. 128 is five times that, and every shape at the
limit compiles on a 2 MiB thread in an unoptimized build too (the worst, a
chain of group references, uses about 830 KiB). XPath expressions of the XQuery
1.0 test suite and of the W3C XSD 1.1 suite nest at most 14 levels. 256 counts
tree levels — a parenthesized expression is two, a predicate three, so 126
nested parentheses or 84 nested predicates fit, and a chain of `or`, `+` or
`if … else` nests one level per operator. At the limit an optimized build
evaluates within about half a MiB of stack (344–479 KiB measured, for every
shape and entry point); an unoptimized build needs about 40 KiB a level, so a
larger thread near the limit. A tree a host builds into an `AstArena` itself is
not checked; `xpath::expression_depth` measures one.

Instance documents are not bounded by default, and need no bound for the
stack: every walk over an instance keeps its depth on the heap. The streaming
drivers keep their element stack there; the tree-walk drivers
(`drive_navigator`, `drive_buffer_document`) and the tree comparison
(`fn:deep-equal`, `TreeComparer`) walk iteratively, with an explicit stack, as
do `BufferDocumentBuilder::copy_subtree` and the serializer
(`document::serialize`). A tree of any depth —
one a host builds with `BufferDocumentBuilder` included, which no parse limit
covers — is validated and compared on an ordinary 2 MiB thread. The time of
these walks grows linearly with the depth as well: an element of a
`BufferDocument` finds the namespaces in scope without visiting its ancestors
(*Namespace scope* in `BUFFER_DOCUMENT_OVERVIEW.md`), so 100,000 nested levels
are validated in about 0.05 s and serialized in about 0.015 s in an optimized
build, whether one element declares the namespaces or every element declares
the default namespace again. Two shapes still cost more. When each level adds
a prefix, every element has that many namespace nodes, and the walks that read
them (validation, serialization, the `namespace::` axis) take time quadratic in
the depth. When the levels rebind two prefixes in turn, the walks are quadratic
too (20,000 levels, about 1.4 s). A host that
reads documents of untrusted depth sets `ParseLimits::max_depth` on the runtime
or the document builder (§4), which bounds the depth of the text it reads and
so of the trees it builds. The parser of a third-party tree is its own: roxmltree
0.19, behind `RoXmlNavigator`, recurses once per element level as it parses
(about 3,000 levels fit in 2 MiB in an optimized build).


## 7. Where the W3C tests and the text read differently

In three places the wording of the Recommendation and the result a test of
the W3C XML Schema test suite expects point different ways. In each the crate
gives the result the test expects.

- **XSD 1.0: `xs:anySimpleType` as an item type or a member type.**
  Structures 1.1 §3.16.6.2 forbids it (clause 2.1: a list's {item type
  definition} "is not a special type definition"; clause 3.1:
  "D.{member type definitions} does not contain a special type definition"),
  and under XSD 1.1 such a schema is refused. Structures 1.0 has no such
  clause, and the W3C XSD 1.0 test `stE053`
  (`<xs:union memberTypes="xs:anySimpleType"/>`) expects the schema to be
  valid. Under XSD 1.0 the schema compiles.
- **XSD 1.0: an `xsi:type` that names a member of a union with facets.**
  Structures 1.1 lets a member type stand for a union only under a condition
  on the union's facets (§3.16.6.3, Type Derivation OK (Simple), clause
  2.2.4.3: "The {facets} property of B and of any intervening union
  datatypes is empty"). The constraint of Structures
  1.0 has no such condition: by its letter, `xsi:type="xs:integer"` is
  allowed on an element whose type restricts a union of `xs:integer` and
  `xs:string` with an `enumeration`, and the value then escapes the
  enumeration. The W3C XSD 1.0 test `stZ073b` expects such a document
  (`stZ073b.i`) to be invalid. The crate applies the condition under both
  versions, so the document is invalid.
- **XSD 1.1: an `xsi:type` that does not override a locally declared type.**
  For an element that a wildcard takes while its parent's type declares an
  element of the same name, §3.3.4.6 lists as the governing type definition
  "An ·instance-specified type definition· which ·overrides· the ·locally
  declared type·" (clause 6) and then "The ·locally declared type·" (clause
  7). Read by the letter, an `xsi:type` that names a type not derived from
  the locally declared one is passed over, and the locally declared type
  governs. The W3C XSD 1.1 test `wild062` expects such a document
  (`wild062.n3.xml`: a second `f` with `xsi:type="xs:time"` beside a local
  `f` of type `xs:string`) to be invalid. The crate reports the element
  invalid.

The first reading accepts a schema that the text gives no meaning; the other
two refuse a document that the text, read by the letter, could accept.
