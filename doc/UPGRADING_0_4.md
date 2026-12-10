# Upgrading from 0.3.x to 0.4

0.4.0 raises the minimum supported Rust version, moves to quick-xml 0.42,
lalrpop 0.23 and regexml-fork 0.4, takes quick-xml's types out of the
public API, and drops `chrono`: the XPath engine's implicit timezone is UTC
when none is set. It also fixes cases where 0.3.x accepted what the
specifications refuse, or refused what they allow. Code that names none of the
items in section 2 and builds with Rust 1.88 needs no change. This guide has,
in that order:

1. [The minimum Rust version](#1-minimum-rust-version);
2. [Code changes](#2-code-changes): the public items that carried quick-xml
   types, each with the 0.3.x code and the 0.4 code, and one renamed method;
3. [Behaviour changes](#3-behaviour-changes): what the new dependencies change
   in matching and what they do not, and the implicit timezone;
4. [Verdict changes](#4-verdict-changes): the schemas and documents that
   0.3.x accepted and 0.4 refuses, and the reverse, by area, and what 0.4.1
   changes against 0.4.0.

0.4 also adds validation generated at build time (features `plan` and
`codegen`), which changes nothing for code that does not use it:
[Generated Validation](GENERATED_VALIDATION.md).
[What's New in 0.4](WHATS_NEW.md) is the short overview of the release.

The [CHANGELOG](../CHANGELOG.md) lists every change. In the examples below, a
block marked as 0.3.x code is not compiled (it no longer builds); every other
block is compiled and run with the crate.

## 1. Minimum Rust version

0.4 needs Rust 1.88 or later (0.3.x: 1.85). quick-xml 0.42 and lalrpop 0.23
need 1.86, and the ICU4X 2.4 crates behind regexml-fork 0.4 (the `xsd11`
feature) need 1.88. 0.3.2 stays the release for Rust 1.85 to 1.87: a project on
those toolchains keeps `xsd-schema = "0.3"`.

## 2. Code changes

No public item names a quick-xml type any more, so a later quick-xml release
does not change this crate's API. In 0.3 five did; all five are gone or no
longer public:

| 0.3.x | 0.4 |
| --- | --- |
| `parser::TrackedEvent::event` (a public `quick_xml::events::Event`) | not public; the event's kind (`is_start`, `is_empty`, `is_end`, `is_text`, `is_eof`) and `span` stay |
| `parser::TrackedEvent::new` | not public (only the reader creates events) |
| `parser::TrackedReader::inner()` (a `&quick_xml::Reader`) | removed; the reader's state is `buffer_position`, `last_position`, `error_position`, `xml_version` |
| `impl From<quick_xml::Error> for SchemaError` | removed; build the error with `SchemaError::xml` |
| `parser::attrs::parse_attributes` (also `parser::parse_attributes`), which took quick-xml attributes | removed |

The validation drivers (`drive_quick_xml` and its variants), `BufferDocument`
and the schema loaders take a `BufRead` or a byte slice, as before.

### 2.1 `TrackedReader` and `TrackedEvent`

`TrackedReader` reads a schema document through the crate's well-formedness
layer and gives each event's kind and byte span; what an event contains is the
schema-document parser's business. Code that matched on the quick-xml event
asks for its kind instead, and reads the content with quick-xml itself, at the
span, if it needs it.

```rust,ignore
// 0.3.x
let ev = reader.read_event(&mut buf)?;
if let quick_xml::events::Event::Start(e) = &ev.event {
    starts.push((ev.span.start, e.name().as_ref().to_vec()));
}
```

```rust
use xsd_schema::parser::TrackedReader;

let xml = br#"<xs:schema xmlns:xs="http://www.w3.org/2001/XMLSchema"><xs:element name="a"/></xs:schema>"#;
let mut reader = TrackedReader::from_bytes(xml);
let mut buf = Vec::new();
let mut starts = Vec::new();
loop {
    let ev = reader.read_event(&mut buf).expect("well-formed");
    if ev.is_eof() {
        break;
    }
    if ev.is_start() || ev.is_empty() {
        starts.push(ev.span.start);
    }
}
assert_eq!(starts, [0, 55]);
assert_eq!(&xml[55..66], b"<xs:element");
```

### 2.2 `SchemaError` from a quick-xml error

`SchemaError` no longer converts from `quick_xml::Error`, so `?` on a quick-xml
result in a function that returns `SchemaResult` does not compile. The
conversion made an `XmlError` with the error's message and no location; write
that.

```rust,ignore
// 0.3.x
fn next(reader: &mut quick_xml::Reader<&[u8]>, buf: &mut Vec<u8>) -> xsd_schema::error::SchemaResult<()> {
    reader.read_event_into(buf)?;
    Ok(())
}
```

```rust
use xsd_schema::SchemaError;

/// What `From<quick_xml::Error>` gave in 0.3.
fn xml_error(e: impl std::fmt::Display) -> SchemaError {
    SchemaError::xml(e.to_string(), None)
}

let e = xml_error("ill-formed document: closing tag `b` does not match `a`");
assert!(matches!(e, SchemaError::XmlError { location: None, .. }));
```

### 2.3 `parse_attributes`

`parse_attributes` was the schema-document parser's step from quick-xml's
attributes to `ParsedAttribute`s; the parser keeps it internally. Code that
called it reads the attributes with quick-xml (0.42: `Attribute::normalized_value`
normalizes the value) and builds `ParsedAttribute` itself — its fields are
public — then uses `categorize_attributes` and `AttributeMap` as before.

### 2.4 `DynamicContext::implicit_timezone_or_host`

Renamed `effective_implicit_timezone` (the default it falls back to is no
longer the host's offset but UTC, section 3). The old name still compiles, with
a deprecation warning, in 0.4.

```rust
# #[cfg(feature = "xsd11")] {
use xsd_schema::namespace::table::NameTable;
use xsd_schema::types::value::TimezoneOffset;
use xsd_schema::xpath::{DynamicContext, RoXmlNavigator, XPathContext};

let names = NameTable::new();
let ctx = XPathContext::new(&names);
let dynamic = DynamicContext::<RoXmlNavigator<'static>>::new(&ctx, 0);
// 0.3: dynamic.implicit_timezone_or_host()
assert_eq!(dynamic.effective_implicit_timezone(), TimezoneOffset::UTC);
# }
```

## 3. Behaviour changes

This section has what the new dependencies and the clock change. By
themselves they change no result of the W3C XSD 1.0 and 1.1 suites, of the
XPath 2.0 tests of XQTS or of the GAEB and WSDL corpora. The verdicts that
change because 0.3.x was wrong are in [section 4](#4-verdict-changes).

- **The implicit timezone (`xsd11`)** of an XPath evaluation that sets none is
  UTC, no longer the host's local offset (the process's `TZ`). A date/time
  value without a timezone is read in it when it is compared with or
  subtracted from one that has a timezone; it is `fn:implicit-timezone()` and
  the zone of `fn:current-dateTime()`; the functions without a dynamic context
  (`operators::value_eq`, `eval_binary`, …) use it as well. Schema validation
  sets none, so an XSD 1.1 assertion or type alternative such as
  `@date lt xs:date('2026-01-01Z')` on a date without a timezone gives the same
  verdict on every machine — in 0.3 it followed the machine's `TZ`. A host that
  wants its local time computes the offset with the time-zone library it uses
  and sets it:

  ```rust
  # #[cfg(feature = "xsd11")] {
  use xsd_schema::namespace::table::NameTable;
  use xsd_schema::types::value::TimezoneOffset;
  use xsd_schema::xpath::{RoXmlNavigator, XPathContext, XPathExpr};

  // The host's offset now, in minutes east of UTC, from its own time-zone
  // library: `jiff::Zoned::now().offset().seconds() / 60` (an `i32`),
  // `time::UtcOffset::current_local_offset()?.whole_minutes()` (an `i16`,
  // `time`'s `local-offset` feature), … Here a fixed +01:00.
  let minutes: i16 = 60;
  let names = NameTable::new();
  let local = XPathContext::new(&names).with_implicit_timezone(TimezoneOffset(minutes));
  let utc = XPathContext::new(&names);
  let xpath = "string(implicit-timezone())";
  let run = |ctx: &XPathContext| -> Result<String, Box<dyn std::error::Error>> {
      let expr = XPathExpr::compile(xpath, ctx)?;
      Ok(expr.evaluator(ctx).run_string::<RoXmlNavigator<'static>>()?)
  };
  assert_eq!(run(&local)?, "PT1H");
  assert_eq!(run(&utc)?, "PT0S"); // in 0.3: the offset of the machine's `TZ`
  # }
  # Ok::<(), Box<dyn std::error::Error>>(())
  ```

  `DynamicContext::with_implicit_timezone` does the same for a dynamic context
  the host builds itself.
- **The current dateTime** comes from `std::time::SystemTime`, read once per
  dynamic context as before. On `wasm32-unknown-unknown`, whose standard
  library has no clock, `fn:current-dateTime` without
  `DynamicContext::current_datetime` raises `XPDY0002` (0.3 read the
  browser's clock through `chrono`).
- **One current dateTime per validation run (XSD 1.1).** Every assertion,
  assertion facet and type alternative of a run reports one instant — read
  from the system clock the first time one of them asks, or given by the host
  with the new `ValidationRuntime::set_current_time` (also the way to give
  validation a clock on `wasm32-unknown-unknown`). In 0.3 each evaluation
  read the clock, so a schema whose assertions call `fn:current-dateTime`
  could get a verdict that depended on how fast the document arrived. A
  schema set's own literals (enumeration values, `default` and `fixed`
  values) are schema properties, read at one instant of the set's own, the
  same in every run. Nothing changes for a schema without an `xs:assertion`
  facet that calls `fn:current-dateTime`, `fn:current-date` or
  `fn:current-time`.
- **A handler that wraps a `TypedBuilderHandler`** in a
  `ValidationEventHandler` of its own forwards the two new methods of the
  trait to it, `wants_typed_values` and `after_end_element_values`, as it
  forwards the others; `after_end_element` is then no longer called for it.
  Without them the tree is built as in 0.3 (each element's content validated
  a second time at its end). A handler passed to `TypedBuilderHandler` as
  its inner handler, or to `build_typed_document_with`, needs no change.

- **Input that is not UTF-8** is refused by quick-xml 0.42 while it reads; the
  readers report it as in 0.3, with the same well-formedness rule, message and
  byte position.
- **XSD 1.1 patterns and XPath regular expressions (`xsd11`)** use the
  character data of Unicode 18.0 instead of 15.1 (regexml-fork 0.4 with ICU4X
  2.4): `\p{…}`, `\P{…}`, `\d`, `\w` and their complements, and case-blind
  matching, see the characters assigned since 15.1 — `\p{L}` holds 158,172
  code points instead of 136,726, `\p{Nd}` 770 instead of 680. Of the
  characters assigned in 15.1 two change category: U+0295 from `Ll` to `Lo`
  and U+1171E from `Mn` to `Mc`. `\s`, `\i`, `\c`, `.` and the block escapes
  (`\p{IsBasicLatin}`) do not change. XSD 1.0 patterns are pinned to Unicode
  3.0 by this crate and do not change either.
- **Case-blind matching** (the `i` flag of `fn:matches`, `fn:replace` and
  `fn:tokenize`) no longer rejects matches after a repetition followed by a
  literal: `fn:matches("file.XML", ".*\.xml", "i")` is true (it was false), so
  are `.*1` on "a1" and `\S+@\S+` on "a@b".
- A pattern whose repetition counts are near the largest `usize`
  (`(ab){1,9223372036854775807}`) no longer gives wrong answers or panics: the
  lengths computed from the counts saturate instead of wrapping around.

```rust
# #[cfg(feature = "xsd11")] {
use xsd_schema::namespace::table::NameTable;
use xsd_schema::xpath::{RoXmlNavigator, XPathContext, XPathExpr};

let names = NameTable::new();
let ctx = XPathContext::new(&names);
let run = |xpath: &str| -> Result<String, Box<dyn std::error::Error>> {
    let expr = XPathExpr::compile(xpath, &ctx)?;
    Ok(expr.evaluator(&ctx).run_string::<RoXmlNavigator<'static>>()?)
};
// false in 0.3: the repetition took the ".XML" the literal needed
assert_eq!(run(r#"string(matches("file.XML", ".*\.xml", "i"))"#)?, "true");
// U+1C89 CYRILLIC CAPITAL LETTER TJE, assigned after Unicode 15.1: false in 0.3
assert_eq!(run("string(matches(\"\u{1C89}\", '^\\p{Lu}$'))")?, "true");
# }
# Ok::<(), Box<dyn std::error::Error>>(())
```

## 4. Verdict changes

0.4 fixes cases where 0.3.x accepted what the specifications refuse, or
refused what they allow. A document or schema that changes verdict is listed
here by area; the [CHANGELOG](../CHANGELOG.md) has the clause of each, with
the error code. Unless an item says otherwise it holds in both builds (with
and without the `xsd11` feature) and under both versions.

Most of these cases are far from everyday schemas. With `xsd11`, one test of
the W3C suites changes its result (an XSD 1.1 test that now passes: 2,314 of
2,319), and the GAEB DA XML 3.3 schemas and the WSDL corpus of the README load
exactly as with 0.3.2. The changes most likely to be seen with real
documents: an `xs:base64Binary` value wrapped in lines and the children of an
element declared without a type in a named group are accepted
([Values](#values), [Content models](#content-models-extension-and-substitution-groups));
and in [the build without `xsd11`](#the-build-without-xsd11) a pattern
matches the whole value.

### White space

XML Schema's white space is four characters: #x20, #x9, #xA and #xD. 0.3.x
took any Unicode white space (a no-break space, U+3000, U+2028, U+0085, …)
for it in several places, and in others did not collapse XML white space
where a type says to.

- **Schema documents, newly refused:** a character such as `&#xA0;` between
  the children of an XSD element (or in a CDATA section there); such a
  character in a QName-valued attribute (`type`, `ref`, `base`, `itemType`,
  `substitutionGroup`, `refer`), in `memberTypes`, `namespace`, `notNamespace`,
  `notQName`, `block`, `final` and their defaults; a QName-valued attribute
  that is no lexical QName (`type="xs:1bad"` in an unused XSD 1.0 declaration,
  `notQName="1abc"`); a `length`, `minLength`, `maxLength`, `totalDigits` or
  `fractionDigits` with two signs (`++5`) or with such a character around it.
- **Schema documents, newly accepted:** XML white space around an attribute
  value whose type collapses it: `block=" #all "`, `namespace=" ##other "`,
  `use=" required "`, `processContents=" lax "`, `minOccurs=" 1 "`. A
  component `name=" Small"` is the name `Small` (it was `" Small"`, which no
  `xsi:type` could name), and `targetNamespace=" urn:t "` is `urn:t`; two
  components whose names differ in such white space only are now duplicates.
- **Element-only content** takes XML white space only: any other Unicode
  white space between child elements, as text, as a character reference or
  in a CDATA section, makes the document invalid.
- **Empty content and nilled elements:** white space in a CDATA section is
  character content, so `<doc><![CDATA[ ]]></doc>` is invalid for an element
  whose content type is empty, as `<doc> </doc>` was; a nilled element
  (`xsi:nil="true"`) has no character children at all, white space included,
  whatever its content type. The streaming readers accepted both.
- **`xsi:nil=" true "`** nils the element (the attribute is an `xs:boolean`,
  whose white space is collapsed); the value was compared as written.
- **`xsi:type`, `xs:QName` and `xs:NOTATION` values, `xsi:schemaLocation`,
  `xs:NMTOKENS`, `xs:IDREFS` and `xs:ENTITIES`** are trimmed and split at the
  four characters only. U+1680 is a name character: `<q>&#x1680;a:b</q>` has
  the prefix `&#x1680;a`, and was read with the prefix `a`.
- **Line ends in a CDATA section** are normalized as in text (CR LF and a
  lone CR become LF; in an XML 1.1 document U+0085 and U+2028 too): `length`
  counts one character less for each CR LF, and a handler's `on_text` and a
  `BufferDocument` hold LF.

### Wildcards, open content and `xsi:` attributes

- **XSD 1.1, locally declared types (`xsd11`).** An element that a `lax` or
  `strict` wildcard takes, without a global declaration of its name, while
  the wildcard's complex type declares an element of that name, is assessed
  against that declaration's type. With a local `a` of `xs:int` followed by
  a lax `xs:any`, `<a>1</a><a>x</a>` was valid and is invalid; under a strict
  wildcard `<a>1</a><a>2</a>` was refused as undeclared and is valid. The
  same type is found through an `xs:redefine` of a group that references its
  original, and a declaration with `minOccurs="0" maxOccurs="0"` gives none.
- **XSD 1.1, open content.** An element that `xs:openContent` or
  `xs:defaultOpenContent` takes while the type declares its name is governed
  by the local declaration, also when a global declaration exists: documents
  valid against the global one only become invalid, and the reverse.
- **XSD 1.1, a global declaration under a wildcard** must have a type validly
  substitutable for the locally declared one, and a `block` on that type now
  counts; the same check no longer takes an unqualified local declaration for
  one in the target namespace (it refused `t:a` beside a local, unqualified
  `a`). An attribute that an attribute wildcard takes is checked against the
  type a base type declares for its name.
- **XSD 1.1, `xsi:type` with type alternatives.** An `xsi:type` was replaced
  by the type the alternatives select: with `<xs:alternative
  type="xs:decimal"/>`, `<b xsi:type="xs:int">5.5</b>` was valid. An
  `xsi:type` that overrides the selected type now governs, and one that does
  not makes the element invalid.
- **`xsi:` attributes on simple types.** An attribute of the XML Schema
  instance namespace other than `xsi:type`, `xsi:nil`, `xsi:schemaLocation`
  and `xsi:noNamespaceSchemaLocation` on an element of a simple type is
  invalid (`<s xsi:bogus="1">5</s>` was valid). Under XSD 1.1, where a type
  alternative selects a simple type, every attribute but those four is
  refused.
- **Skipped content, newly accepted.** The `xsi:` attributes of an element a
  `processContents="skip"` wildcard takes, and of the elements inside it, are
  not checked: `xsi:nil="maybe"` there was refused.
- **XSD 1.1:** a complex type with `mixed="true"` and no content of its own
  gets the schema's `xs:defaultOpenContent` (`appliesToEmpty="false"`
  included), so `<t>x<o:z/>y</t>` is valid; it was taken as empty.

### Simple types and facets

- **Schemas newly refused:**
  - XSD 1.1: `<xs:list itemType="xs:anySimpleType"/>` and
    `<xs:union memberTypes="xs:anySimpleType"/>`;
  - `whiteSpace="preserve"` or `"replace"` on a restriction of a list;
  - a restriction of a list or union whose base is final for restriction
    (`final="restriction"`, `#all`, `finalDefault`), also as a
    `<simpleContent>` restriction;
  - an `xs:enumeration` literal of a type derived from `xs:QName` or
    `xs:NOTATION` that is no QName or whose prefix is not bound (`1abc`,
    `a:b:c`, `zz:b`), also in lists and unions with such members;
  - a malformed pattern in a `<simpleContent>` restriction (`[a`): it
    compiled, and every value was then refused;
  - a `<simpleContent>` restriction whose inline `<xs:simpleType>` is not
    derived from the simple type of the base's content (an inline
    restriction of `xs:string` over `xs:int` content).
- **Schemas newly accepted:** a restriction of a list whose base has
  `final="list"`; facets on a `<simpleContent>` restriction over a base whose
  own inline type restricts `xs:string` on top of `xs:anySimpleType` content.
- **A `pattern` on a union** is matched against the value as the member type
  that takes it normalizes it: for a restriction of the union of `xs:string`
  and `xs:int` with the pattern `\d+|[a-c]+`, `" abc"` and `"12 "` were valid
  and are not.
- **`block="restriction"`** (also `#all`, and through `blockDefault`) blocks
  an `xsi:type` that names a restriction of a list or union type or a member
  of a union, and a substitution group member of such a type is refused where
  the head's type is final for restriction; `list`, `union` and `extension`
  in a blocking set no longer stop a simple type's derivation.
- **Long derivation chains.** A simple type 100 or more restrictions away
  from its built-in datatype was validated as no datatype at all (every value
  valid), and from about 64 links some facet checks gave up. With the default
  nesting limit chains of about 64 to 127 types were affected. Such types are
  now what their whole chain defines.
- **Restrictions written before their bases.** A restriction of a list or
  union whose base's base is defined later in the document is that list or
  union; with three such restrictions every value was valid, with two a union
  refused every value.
- **In an XSD 1.0 schema** the patterns of a `<simpleContent>` restriction
  are XSD 1.0 patterns (`\d` with the categories of Unicode 3.0, as everywhere
  else in such a schema); they were read as XSD 1.1 patterns.

### Values

- **`xs:base64Binary` newly accepted** with white space between its
  characters, so a value wrapped in lines is valid.
- **Integers newly refused** with `_` between or after the digits (`1_000`,
  `1_`): in `xs:integer` and its one-sided types, in documents, `default`,
  `fixed` and facet values, and in XPath casts to every integer type.
- **Dates and times.** `2147483647-12-31T24:00:00`, the end of the last day
  of the largest year held, is refused (a release build read it as the first
  instant of the year -2147483648); hour 24 with a fraction that is not all
  zeros is refused however long the fraction is.
- **XSD 1.0 years.** `0000-12-31T24:00:00` is refused (the year `0000` as
  written) and `-0001-12-31T24:00:00` accepted, as the first instant of the
  year 1. Identity constraints, `fixed` values and the enumerations of lists
  and unions compare date/time values in the XSD 1.0 year count, where
  `-0001` is the year before 1: `-0001-12-31T23:00:00-01:00` and
  `0001-01-01T00:00:00Z` are one key, and a schema that writes the one where
  it must equal the other (a `fixed` value in a restriction, an enumeration
  that keeps a base's value) is accepted.
- **`fixed` values of types with QName values** (also a union with such a
  member, or a list of one) are compared by value, the literal read with the
  bindings of its declaration: an instance that spells the fixed value but is
  the other kind of value (a string where the fixed value is a QName) is
  refused, and ` q:k ` is accepted where the fixed value is that `xs:token`.
- **XPath (`xsd11`).** Casts and constructors from a string remove XML white
  space only around the value (`xs:integer` of a no-break space and `1` was
  1); `TypeConverter::to_double` reads the `xs:double` lexical space (`inf`
  and `nan` were accepted); `XPathEvaluator::run_number` gives `NaN` for a
  string that is not an `xs:double`, and 1 and 0 for `true()` and `false()`.

### Attributes

- **Schemas newly refused:**
  - a local attribute declaration whose `type` is a complex type
    (`xs:anyType`, or one with simple content);
  - a complex type restriction that declares an attribute of its base again
    without a type (the base's `a` of `xs:int` as `<xs:attribute name="a"/>`:
    `a="x"` was then valid), and an `xs:redefine` that restricts an attribute
    group in that way;
  - a `fixed` on a reference to an attribute declared without a type that
    differs as written from the declaration's (`" x"` for `"x"`);
  - in an attribute group, used or not: a use's `fixed` that differs from its
    declaration's, a `default` on a reference to a fixed declaration, a
    `default` or `fixed` that is not valid for its type, two declarations of
    one name; under XSD 1.0 an `xs:ID` attribute with a `default` or `fixed`
    value, and two `xs:ID` attributes;
  - a `fixed` on an attribute use that repeats a QName-valued declaration's
    value with a prefix bound to another namespace.

### Content models, extension and substitution groups

- **Newly accepted documents:** the children of a local element declared
  without a type inside a named model group (`<xs:group name="g">` …
  `<xs:element name="r1"/>`): the declaration is `xs:anyType`'s, as one
  written in a complex type always was, and `<r1><x/></r1>` was refused.
- **Substitution groups.** A member is refused in its head's place when a
  complex type between its type and the head's blocks the derivation
  (`block="extension"` on an intermediate type); a member of a member is no
  longer kept out by the head's `final`, which limits direct members only.
- **Particles with `minOccurs="0" maxOccurs="0"`** correspond to no
  component: schemas refused for a "UPA violation" or `cos-element-consistent`
  because of such a particle are accepted.
- **Element Declarations Consistent** is checked for every model group
  definition, used or not: a group whose two declarations of one name have
  different types is refused. After `xs:redefine` of a group that references
  its original, the check reaches the original's declarations too.
- **XSD 1.0, extensions and `xs:all`.** A base whose content is an empty
  `<xs:sequence/>`, `<xs:all/>` or `<xs:choice minOccurs="0"/>` has an empty
  content type: white space in such an element is invalid, and an extension's
  own content is its content type. A reference to an all group in such an
  extension made the group's elements optional (`<doc/>` was valid for a
  required `e1`); they are now required as the group says. An extension that
  would put an all group into a sequence is refused where it was accepted (an
  all group extended by a non-empty sequence, among others), and an inline
  `<xs:all>` over an empty `<xs:sequence/>` is accepted where it was refused.
  With `xsd11`, an XSD 1.0 schema with a wildcard inside `xs:all` is refused
  with `cos-all-limited`.
- **XSD 1.1, extensions and `xs:all`.** An all group reached through
  `<xs:group ref>` is placed as one written inline is: an all group extending
  a mixed base without a particle or an empty base with open content, and a
  reference to an all group extending a sequence with an optional element,
  are refused (every instance tried was valid for them); a mixed base
  `<xs:all/>` extended by a choice, and with
  `xsd11` a base that references an all group extended by an inline
  `<xs:all>`, are accepted.
- **Mixed and element-only.** An extension is compared with its base by
  their content types, not by the `mixed` attributes: an element-only
  extension of `<xs:complexType mixed="true"/>` is refused, a mixed extension
  of a type whose mixed content type comes from its own base accepted. A
  `default` or `fixed` value follows the content type: accepted on an element
  whose type extends a mixed type or simple content without content of its
  own, refused on mixed content whose particle is not emptiable, and under
  XSD 1.0 where the simple content is or derives from `xs:ID`.
- **`xs:override` (XSD 1.1).** A child with an explicit empty `block=""` or
  `final=""` keeps it (it took the overridden document's default); an element
  declaration that was replaced no longer stays in its substitution group.
- **Identity constraints.** The names in a `selector` and a `field` are read
  with XML's name characters: a name with U+1680 is accepted, a selector
  naming `&#xAA;` refused.
- **`form`** on a local element declaration is `qualified` or `unqualified`;
  any other value compiled.
- **`vc:minVersion` and `vc:maxVersion`** are compared as `xs:decimal`
  values, and an element whose `vc:maxVersion` equals the processor's version
  is ignored (it was kept: a declaration marked `vc:maxVersion="1.1"` and its
  replacement marked `vc:minVersion="1.1"` were a duplicate under XSD 1.1).
  Under XSD 1.1 a value that is no `xs:decimal` (`inf`, `1e0`) is a schema
  error.

### The build without `xsd11`

- **A pattern matches the whole value**, all its branches together:
  `\d{5}|\d{5}-\d{4}` accepted `12345-67` and `x12345-6789`, and `a|ab`
  accepted `abc`. `^` and `$` outside a character class are ordinary
  characters, as in the build with `xsd11`: `^[A-Z]{2}$` accepted `AB`, and
  now matches `^AB$` only. Documents that were valid in that build can be
  invalid now. Under `RegexCompat::LenientMs` `^` and `$` stay anchors.
- **`\i`, `\c`, `\I` and `\C`** are XML's name characters (they were ASCII
  classes: `\i\c*` refused `été`), **`\s`** the four XML white-space
  characters and **`.`** every character but line feed and carriage return
  (`a.b` accepted `a&#xD;b`). On the W3C XSD 1.0 tests in that build, 8 valid
  documents that were refused are accepted and 4 invalid ones refused.
- **Character classes** mean what XSD says where the `regex` crate's syntax
  reads them otherwise: `[a&&b]` matches `a`, `&` and `b`; a class that starts
  with `:` is a class of characters; `[a--b]`, `[a[b]]` and `[a-z-[b]c]` are
  invalid patterns.
- **Newly refused schemas:** a pattern whose translation exceeds the `regex`
  crate's size limit (a counted repetition of `\i` or `\c` in the thousands,
  `\c{1,5000}`; see
  [Implementation Limits](IMPLEMENTATION_LIMITS.md#without-the-xsd11-feature)).
- **An XSD 1.1 schema set (`SchemaSet::xsd11()`) in that build** refuses
  `notNamespace` and `notQName` on `xs:any` and `xs:anyAttribute` (they were
  read and ignored, so the wildcard took the names they exclude), and every
  extension that merges two all groups, with an error that names the feature
  (the merged group was validated without the groups' constraints).
- **XSD 1.0:** a complex type that extends a type whose content is an empty
  `xs:all` by a reference to a named `xs:all` group requires the group's
  elements as the group declares them; `<doc/>` was valid for required
  elements.

### Changes in 0.4.1

0.4.1 changes the verdicts below against 0.4.0. Three of them refuse schemas
that 0.4.0 compiled in the cases a schema is likely to have (below, with the
smallest schema of each); two narrower ones, listed with the newly accepted
cases, refuse a redefinition and an XSD 1.0 value; one, under XSD 1.1, makes
documents invalid that 0.4.0 accepted (below, with the smallest case). None
of the schemas of the GAEB DA XML 3.3 and WSDL corpora, NF-e 4.00,
FatturaPA 1.2 and the UBL 2.1 document schemas is refused by them, and the
W3C suites give the same results. Each holds under XSD 1.0 and 1.1 and in
both builds unless it says otherwise; the [CHANGELOG](../CHANGELOG.md) has
the clause of each.

- **An enumeration on a boolean type is refused.** Datatypes §4.1.5 gives
  `xs:boolean` the facets `pattern`, `whiteSpace` and (XSD 1.1) `assertions`
  only. The smallest schema now refused:

  ```xml
  <xs:schema xmlns:xs="http://www.w3.org/2001/XMLSchema">
    <xs:simpleType name="t">
      <xs:restriction base="xs:boolean"><xs:enumeration value="true"/></xs:restriction>
    </xs:simpleType>
  </xs:schema>
  ```

  It fails with `cos-applicable-facets`: "Atomic type 't' has inapplicable
  facet(s) for primitive 'boolean': enumeration". The same holds for a type
  derived from `xs:boolean` through other types, an element's anonymous type, and a
  `<simpleContent>` restriction whose content type is boolean ("Complex type
  'T': facet(s) enumeration are not applicable to its simple content type").
  A list of `xs:boolean` and a union with a boolean member keep their
  `enumeration`. What to change: an enumeration compares values, so
  `value="true"` admits the lexical forms `true` and `1`; write them as a
  pattern, `<xs:pattern value="true|1"/>`, which `xs:boolean` takes and which
  accepts the same documents.
- **Two uses of one global attribute declaration are refused.** Two
  `<xs:attribute ref>` to one declaration that end up in one complex type's
  attribute uses, or in one attribute group's, are two attribute uses with one
  name (Structures §3.4.6.1 clause 4, §3.6.6 clause 2); 0.4.0 kept the first
  and dropped the other, with its `use` and `fixed`. The smallest schema now
  refused:

  ```xml
  <xs:schema xmlns:xs="http://www.w3.org/2001/XMLSchema"
             xmlns:t="urn:t" targetNamespace="urn:t">
    <xs:attribute name="g"/>
    <xs:complexType name="T">
      <xs:attribute ref="t:g"/>
      <xs:attribute ref="t:g"/>
    </xs:complexType>
  </xs:schema>
  ```

  It fails with `ct-props-correct`: "Complex type '{urn:t}T': two attribute uses
  with
  the same expanded name 'g' (ct-props-correct clause 4 / ag-props-correct
  clause 2)"; for two uses in an attribute group that no complex type uses,
  `ag-props-correct`. The
  same holds for a reference in a type and in an attribute group the type
  references (`<xs:attribute ref="xml:lang"/>` beside a group that has it
  too), in two such groups, in a base type and its extension, and under XSD
  1.1 in a type and the schema's `defaultAttributes` group, also when the two
  uses are identical. What to change: keep one of the two references, the one
  whose `use`, `fixed` or `default` the schema means; an extension inherits
  its base's uses and does not write them again; a type that must not take
  the `defaultAttributes` group sets `defaultAttributesApply="false"`. One
  attribute group reached along several paths, and a use of the base restated
  in a restriction, are not refused.
- **An extension that declares an attribute its base inherited through a
  restriction is refused.** A restriction that does not state an attribute of
  its base inherits it (Structures §3.4.2.4 clause 3.2), so an extension of
  that restriction that declares the name again has two attribute uses with
  one name (§3.4.6.1 clause 4); 0.4.0 compared an extension's uses only with
  those of the bases reached through extensions, and let the extension's use
  replace the inherited one. The smallest schema now refused:

  ```xml
  <xs:schema xmlns:xs="http://www.w3.org/2001/XMLSchema"
             xmlns:t="urn:t" targetNamespace="urn:t">
    <xs:attribute name="g"/>
    <xs:complexType name="A"><xs:attribute ref="t:g"/></xs:complexType>
    <xs:complexType name="B"><xs:complexContent>
      <xs:restriction base="t:A"/>
    </xs:complexContent></xs:complexType>
    <xs:complexType name="D"><xs:complexContent>
      <xs:extension base="t:B"><xs:attribute ref="t:g" use="required"/></xs:extension>
    </xs:complexContent></xs:complexType>
  </xs:schema>
  ```

  It fails with `ct-props-correct`: "Complex type '{urn:t}D': two attribute
  uses with the same expanded name 'g' (ct-props-correct clause 4 /
  ag-props-correct clause 2)". The same holds with two local declarations of
  one name, through several restrictions, with the use in an attribute group
  of the base's base, and with simple content. Under XSD 1.0, an `xs:ID`
  attribute inherited that way counts toward the one `xs:ID` attribute a type
  may have ("Complex type '{urn:t}D': attributes 'j' and 'i' both have
  xs:ID-derived types"). What to change: state the attribute in the
  restriction, with the `use`, `fixed` or `default` meant (a restriction may
  make an optional attribute required), and let the extension inherit it.
- **XSD 1.1 (`xsd11`): a `##definedSibling` wildcard refuses every name of
  its content model.** Structures 1.1 §3.10.4.1 clause 3 excludes the names
  of the element declarations "·contained· in the content model of T", the
  whole model of the wildcard's type; 0.4.0 excluded those of the wildcard's
  own group and the groups it references. The smallest case now refused:

  ```xml
  <xs:schema xmlns:xs="http://www.w3.org/2001/XMLSchema">
    <xs:element name="a" type="xs:string"/>
    <xs:element name="r"><xs:complexType><xs:sequence>
      <xs:sequence><xs:element ref="a"/></xs:sequence>
      <xs:any notQName="##definedSibling" processContents="lax" minOccurs="0"/>
    </xs:sequence></xs:complexType></xs:element>
  </xs:schema>
  ```

  `<r><a/><a/></r>` is invalid with `cvc-complex-type.2.4`: "Element 'a' is
  not allowed at this position in the content model" (0.4.0 let the wildcard
  take the second `a`). The same holds for a name declared beside the
  wildcard's group, in another branch of a choice, in the group that
  references it, in the original of a redefined group, and between an
  extension and its base type, in both directions. The schema compiles as
  before. What to change: if the wildcard is meant to take such a name, name
  the excluded elements with `notQName="…"` in place of `##definedSibling`.
- **Newly accepted, and two narrower refusals:**
  - an `xsi:` attribute other than the four built-in ones, taken by a
    `lax` or `skip` attribute wildcard, is one node to an identity-constraint field (`@*`,
    `@xsi:bogus`); it was refused as "more than one node";
  - XSD 1.1 (`xsd11`): an abstract member of a substitution group whose head
    the content model declares, taken by the type's open content, is governed
    by its own type (it was refused with `cvc-elt.2`);
  - XSD 1.1 (`xsd11`): `notQName="##definedSibling"` takes the name of a
    substitution group member that a `block` keeps out of the head's group;
  - `xs:redefine` of an attribute group compares `fixed` values as values:
    `fixed="01"` for an `xs:int` `1`, or a QName written with another prefix
    bound to the same namespace, compiles; the same QName text under a prefix
    bound to another namespace is now refused (`src-redefine.7.2.2`);
  - XSD 1.0: a `<simpleContent>` restriction compares dates in the XSD 1.0
    year count, so an enumeration or a restated fixed bound written across 1
    BCE / 1 CE (`-0001-12-31T23:00:00-01:00` for `0001-01-01T00:00:00Z`)
    compiles, and a value equal to an enumeration value or an inclusive bound
    there is valid; a value equal to an exclusive bound is now invalid.

One call of the document push API (`xsd11`) is refused too:

- **`BufferDocumentBuilder::attribute` refuses an attribute after content.**
  An element's attributes come before its content in a buffer document, and
  its navigation relies on it; 0.4.0 accepted an attribute added after a child
  element, text, a comment or a processing instruction, and the document then
  answered wrong or panicked when navigated. The smallest call now refused:

  ```rust
  # #[cfg(feature = "xsd11")] {
  use bumpalo::Bump;
  use xsd_schema::document::{BufferDocumentBuilder, BufferDocumentError, BufferDocumentOptions};
  use xsd_schema::namespace::NameTable;

  let arena = Bump::new();
  let names = NameTable::new();
  let mut builder =
      BufferDocumentBuilder::new(&arena, &names, None, BufferDocumentOptions::default())?;
  builder.start_element("r", "", "", &[])?;
  builder.end_of_attributes();
  builder.text("t");
  // accepted by 0.4.0
  let refused = builder.attribute("k", "", "", "v").unwrap_err();
  assert!(matches!(refused, BufferDocumentError::AttributeAfterContent { .. }));
  assert_eq!(
      refused.to_string(),
      r#"attribute "k" cannot be added after the element already has content"#,
  );
  # }
  # Ok::<(), Box<dyn std::error::Error>>(())
  ```

  It fails with `BufferDocumentError::AttributeAfterContent`: "attribute "k"
  cannot be added after the element already has content". The same holds at
  document level after the root element. The builder is left as it was. A
  document read from text, a typed document and `copy_attribute` (which
  already refused it) are not affected. What to change: add an element's
  attributes before its content.

So is validation with a schema set whose processing failed:

- **A set kept after a processing error validates no document.** When
  `load_and_process_schema` or `process_loaded_schemas` answers `Err` once
  the set's components are being processed, they are left half processed;
  0.4.0 validated over them, and aborted the process with a stack overflow
  when a type was left derived from itself (`ct-props-correct.3`). The
  smallest use now refused:

  ```rust
  use xsd_schema::pipeline::load_and_process_schema;
  use xsd_schema::validation::{
      drive_quick_xml_bytes, CollectingValidationSink, DriveError, SchemaValidator,
      ValidationFlags,
  };
  use xsd_schema::SchemaSet;

  let xsd = r#"<xs:schema xmlns:xs="http://www.w3.org/2001/XMLSchema">
    <xs:element name="b"><xs:complexType>
      <xs:attribute name="a" type="xs:int" default="x"/>
    </xs:complexType></xs:element>
  </xs:schema>"#;
  let mut set = SchemaSet::new();
  assert!(load_and_process_schema(xsd.as_bytes(), "b.xsd", &mut set, None).is_err());
  let validator = SchemaValidator::new(&set, ValidationFlags::default());
  let (mut errors, mut warnings) = (Vec::new(), Vec::new());
  let mut runtime = validator.start_run(CollectingValidationSink {
      errors: &mut errors,
      warnings: &mut warnings,
  });
  // validated by 0.4.0
  let refused = drive_quick_xml_bytes(b"<b/>", &mut runtime, &set).unwrap_err();
  assert!(matches!(
      &refused,
      DriveError::Validation(e) if e.constraint == "validation-preparation-failed"
  ));
  assert_eq!(
      refused.to_string(),
      "end_validation failed: [validation-preparation-failed] The processing of the \
       schema set returned an error: it is not a compiled set; assessment aborted",
  );
  ```

  Every run over such a set stops at its first element with the operational
  failure `validation-preparation-failed`: "The processing of the schema set
  returned an error: it is not a compiled set; assessment aborted", which
  `end_validation` returns and the drivers return as `DriveError::Validation`.
  An error in reading or parsing a schema document, or in resolving its
  directives, comes before processing and does not refuse the set; a set that
  compiled is not affected. `SchemaSet::processing_failed` tells such a set
  without a run: it answers `true` from the error on, whatever is loaded into
  the set later. What to change: correct the schema and compile it into a new
  set.
