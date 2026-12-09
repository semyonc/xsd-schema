//! `TypeValidator::facet_applicable` answers from the one facet table,
//! `facet_applicable_for_type`, and both answer Datatypes §4.1.5, Applicable
//! Facets, for every built-in type the registry validates.
//!
//! §4.1.5: "If {variety} is list, then the applicable facets are assertions,
//! length, minLength, maxLength, pattern, enumeration, and whiteSpace. … In
//! all other cases ({variety} is atomic and {primitive type definition} is not
//! absent), then the applicable facets are shown in the table below."

use xsd_schema::types::{
    facet_applicable_for_type, FacetApplicability, FacetKind, PrimitiveTypeCode, XmlTypeCode,
    VALIDATOR_REGISTRY,
};

/// Every facet, by the name `FacetKind::from_name` reads.
const FACETS: [&str; 14] = [
    "length",
    "minLength",
    "maxLength",
    "pattern",
    "enumeration",
    "whiteSpace",
    "maxInclusive",
    "maxExclusive",
    "minInclusive",
    "minExclusive",
    "totalDigits",
    "fractionDigits",
    "assertion",
    "explicitTimezone",
];

/// The built-in types of the registry.
const CODES: [XmlTypeCode; 48] = {
    use XmlTypeCode::*;
    [
        String,
        Boolean,
        Decimal,
        Float,
        Double,
        Integer,
        Duration,
        DateTime,
        Date,
        Time,
        GYearMonth,
        GYear,
        GMonthDay,
        GDay,
        GMonth,
        HexBinary,
        Base64Binary,
        AnyUri,
        NormalizedString,
        Token,
        Language,
        NmToken,
        Name,
        NCName,
        Id,
        IdRef,
        Entity,
        Long,
        Int,
        Short,
        Byte,
        NonNegativeInteger,
        PositiveInteger,
        NonPositiveInteger,
        NegativeInteger,
        UnsignedLong,
        UnsignedInt,
        UnsignedShort,
        UnsignedByte,
        QName,
        Notation,
        NmTokens,
        IdRefs,
        Entities,
        YearMonthDuration,
        DayTimeDuration,
        DateTimeStamp,
        UntypedAtomic,
    ]
};

/// §4.1.5, transcribed: the facets of a list, and the table's row of each
/// primitive ("assertions" is the facet `xs:assertion` writes).
fn applicable(code: XmlTypeCode, primitive: PrimitiveTypeCode) -> Option<&'static [&'static str]> {
    const LIST: &[&str] = &[
        "assertion",
        "length",
        "minLength",
        "maxLength",
        "pattern",
        "enumeration",
        "whiteSpace",
    ];
    const STRINGY: &[&str] = &[
        "length",
        "minLength",
        "maxLength",
        "pattern",
        "enumeration",
        "whiteSpace",
        "assertion",
    ];
    const ORDERED: &[&str] = &[
        "pattern",
        "enumeration",
        "whiteSpace",
        "maxInclusive",
        "maxExclusive",
        "minInclusive",
        "minExclusive",
        "assertion",
    ];
    const DATED: &[&str] = &[
        "pattern",
        "enumeration",
        "whiteSpace",
        "maxInclusive",
        "maxExclusive",
        "minInclusive",
        "minExclusive",
        "assertion",
        "explicitTimezone",
    ];
    if matches!(
        code,
        XmlTypeCode::NmTokens | XmlTypeCode::IdRefs | XmlTypeCode::Entities
    ) {
        return Some(LIST);
    }
    use PrimitiveTypeCode as P;
    Some(match primitive {
        P::String | P::HexBinary | P::Base64Binary | P::AnyUri | P::QName | P::Notation => STRINGY,
        P::Boolean => &["pattern", "whiteSpace", "assertion"],
        P::Float | P::Double | P::Duration => ORDERED,
        P::Decimal => &[
            "totalDigits",
            "fractionDigits",
            "pattern",
            "whiteSpace",
            "enumeration",
            "maxInclusive",
            "maxExclusive",
            "minInclusive",
            "minExclusive",
            "assertion",
        ],
        P::DateTime
        | P::Time
        | P::Date
        | P::GYearMonth
        | P::GYear
        | P::GMonthDay
        | P::GDay
        | P::GMonth => DATED,
        #[allow(unreachable_patterns)]
        _ => return None,
    })
}

#[test]
fn the_trait_and_the_table_answer_the_applicable_facets() {
    let mut wrong = Vec::new();
    for code in CODES {
        let validator = VALIDATOR_REGISTRY
            .get_by_code(code)
            .unwrap_or_else(|| panic!("{code:?} has a validator"));
        // xs:untypedAtomic is not a schema type: §4.1.5 has no row for it.
        let expected = if code == XmlTypeCode::UntypedAtomic {
            None
        } else {
            applicable(code, validator.primitive_type())
        };
        for facet in FACETS {
            let table = facet_applicable_for_type(FacetKind::from_name(facet).unwrap(), code)
                != FacetApplicability::NotApplicable;
            let method = validator.facet_applicable(facet);
            if method != table {
                wrong.push(format!("{code:?} {facet}: method {method}, table {table}"));
            }
            if let Some(expected) = expected {
                if table != expected.contains(&facet) {
                    wrong.push(format!(
                        "{code:?} {facet}: table {table}, §4.1.5 {}",
                        !table
                    ));
                }
            }
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// A name that is not a facet's is not applicable.
#[test]
fn a_name_that_is_not_a_facet_is_not_applicable() {
    for code in CODES {
        let validator = VALIDATOR_REGISTRY.get_by_code(code).unwrap();
        for name in ["whitespace", "assertions", "", "Pattern", "maxLength "] {
            assert!(!validator.facet_applicable(name), "{code:?} {name:?}");
        }
    }
}

/// The case the method and the table disagreed on first.
#[test]
fn boolean_takes_no_enumeration() {
    let boolean = VALIDATOR_REGISTRY
        .get_by_code(XmlTypeCode::Boolean)
        .unwrap();
    assert!(!boolean.facet_applicable("enumeration"));
    assert!(boolean.facet_applicable("whiteSpace"));
    assert!(boolean.facet_applicable("pattern"));
}
