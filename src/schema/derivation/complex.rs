//! Complex-type derivation: `cos-ct-extends` (extension),
//! `derivation-ok-restriction` (restriction), mixed-content parity and
//! simple-content restriction.

use super::attributes::{
    validate_attribute_restriction, validate_xsd10_attribute_wildcard_union_expressible,
};
use super::normalize::normalize_type_particle;
use super::particle::{particle_is_emptiable, validate_content_particle_restriction};
#[cfg(feature = "xsd11")]
use super::wildcard::{
    validate_all_group_restriction_edc, validate_open_content_extension,
    validate_open_content_restriction,
};
use super::{format_type_name, is_type_derived_from, type_error_context, DerivationStats};
use crate::error::{SchemaError, SchemaResult};
use crate::ids::{ComplexTypeKey, TypeKey};
use crate::parser::frames::{
    ComplexContentResult, Compositor, DerivationMethod, ParticleResult, ParticleTerm,
};
use crate::schema::SchemaSet;

/// Validate a complex type definition
pub(super) fn validate_complex_type(
    schema_set: &SchemaSet,
    key: ComplexTypeKey,
    stats: &mut DerivationStats,
) -> SchemaResult<()> {
    let type_def = schema_set
        .arenas
        .complex_types
        .get(key)
        .ok_or_else(|| SchemaError::internal("Complex type not found in arena"))?;

    stats.complex_types_validated += 1;

    // Check derivation method
    match type_def.derivation_method {
        Some(DerivationMethod::Extension) => {
            stats.extensions_validated += 1;
            validate_complex_extension(schema_set, key, type_def)?;
        }
        Some(DerivationMethod::Restriction) => {
            stats.restrictions_validated += 1;
            validate_complex_restriction(schema_set, type_def)?;
        }
        None => {
            // No explicit derivation - this is a new complex type definition
            // Implicitly derived from xs:anyType by restriction
        }
    }

    Ok(())
}

/// Validate complex type extension
///
/// Constraint: cos-ct-extends (Complex Type Derivation OK - Extension)
fn validate_complex_extension(
    schema_set: &SchemaSet,
    #[cfg_attr(not(feature = "xsd11"), allow(unused_variables))] derived_key: ComplexTypeKey,
    type_def: &crate::arenas::ComplexTypeDefData,
) -> SchemaResult<()> {
    // Get base type
    let base_key = match type_def.resolved_base_type {
        Some(key) => key,
        None => return Ok(()), // No base type
    };

    // Check that base type exists and is accessible
    match base_key {
        TypeKey::Simple(base_simple_key) => {
            // Extension from simple type is valid only with simpleContent
            // complexContent extension from simple type is invalid
            if matches!(type_def.content, ComplexContentResult::Complex(_)) {
                let (location, type_name) = type_error_context(schema_set, type_def);
                return Err(SchemaError::structural(
                    "cos-ct-extends",
                    format!(
                        "Complex type '{}' cannot use complexContent extension from a simple type",
                        type_name,
                    ),
                    location,
                ));
            }

            // Check that simple base type is not final for extension
            if let Some(base_type) = schema_set.arenas.simple_types.get(base_simple_key) {
                if base_type.final_derivation.contains_extension() {
                    let (location, type_name) = type_error_context(schema_set, type_def);
                    let base_name =
                        format_type_name(schema_set, base_type.name, base_type.target_namespace);
                    return Err(SchemaError::structural(
                        "cos-ct-extends",
                        format!(
                            "Complex type '{}' cannot extend simple type '{}' because it is final for extension",
                            type_name, base_name,
                        ),
                        location,
                    ));
                }
            }
        }
        TypeKey::Complex(base_complex_key) => {
            if let Some(base_type) = schema_set.arenas.complex_types.get(base_complex_key) {
                // Check that base type is not final for extension
                if base_type.final_derivation.contains_extension() {
                    let (location, type_name) = type_error_context(schema_set, type_def);
                    let base_name =
                        format_type_name(schema_set, base_type.name, base_type.target_namespace);
                    return Err(SchemaError::structural(
                        "cos-ct-extends",
                        format!(
                            "Complex type '{}' cannot extend '{}' because base type is final for extension",
                            type_name, base_name
                        ),
                        location,
                    ));
                }

                // XSD 1.1 clause 1.6 for attributes: a name a restriction
                // further up prohibited keeps its type there.
                super::attributes::validate_attribute_locally_declared_types(
                    schema_set,
                    type_def,
                    base_complex_key,
                    "cos-ct-extends",
                )?;

                // src-ct.2 (§3.4.6.2): when the derived type uses <xs:simpleContent>
                // and the <xs:extension> alternative, the base's {content type}
                // must be either a simple type (clause 2.1.3 requires a simple-type
                // base, handled above via TypeKey::Simple) or a complex type whose
                // {content type} is a simple type definition (clause 2.1.1).
                // A base with element-only or mixed complex content is rejected.
                if matches!(type_def.content, ComplexContentResult::Simple(_))
                    && !matches!(base_type.content, ComplexContentResult::Simple(_))
                {
                    let (location, type_name) = type_error_context(schema_set, type_def);
                    let base_name =
                        format_type_name(schema_set, base_type.name, base_type.target_namespace);
                    return Err(SchemaError::structural(
                        "src-ct",
                        format!(
                            "Complex type '{}' uses xs:simpleContent extension but base '{}' \
                             does not have a simple {{content type}} (src-ct.2.1.1)",
                            type_name, base_name,
                        ),
                        location,
                    ));
                }

                // cos-ct-extends: Cannot use complexContent extension to add particles
                // to a base type with simpleContent.
                // XSD 1.0: only rejected when a particle is actually added.
                // XSD 1.1 cos-ct-extends clause 1.4: content variety must match;
                //   simpleContent base + complexContent derived is always invalid.
                if matches!(base_type.content, ComplexContentResult::Simple(_)) {
                    if let ComplexContentResult::Complex(ref complex) = type_def.content {
                        if complex.particle.is_some() || schema_set.is_xsd11() {
                            let (location, type_name) = type_error_context(schema_set, type_def);
                            let base_name = format_type_name(
                                schema_set,
                                base_type.name,
                                base_type.target_namespace,
                            );
                            return Err(SchemaError::structural(
                                "cos-ct-extends",
                                format!(
                                    "Complex type '{}' cannot use complexContent to extend '{}' which has simpleContent{}",
                                    type_name, base_name,
                                    if complex.particle.is_some() { " with element content" }
                                    else { " (XSD 1.1 cos-ct-extends clause 1.4)" },
                                ),
                                location,
                            ));
                        }
                    }
                }

                validate_extension_mixed_parity(schema_set, type_def, base_type)?;

                validate_xsd10_attribute_wildcard_union_expressible(
                    schema_set,
                    type_def,
                    base_complex_key,
                )?;

                // cos-ct-extends / cos-particle-extend: Cannot extend non-empty
                // non-all content with an all compositor.  The effective content
                // type of an extension is sequence(base, extension) per §3.4.2.3.3.
                // cos-particle-extend §3.9.6.2 only allows: (1) same particle,
                // (2) E is a sequence wrapping B, or (3) both are all groups.
                // An all group nested inside a sequence also violates
                // cos-all-limited.1 (placement constraint).
                //
                // Exception: XSD 1.1 allows all-over-all extensions (clause 3 of
                // cos-particle-extend). If both base and extension are all groups,
                // skip this check.
                // XSD 1.0: the content type of the extension decided by §3.4.2
                // (`schema::content_type`), and All Group Limited applied to it.
                // XSD 1.1: a base whose content type is empty (§3.4.2.3.3
                // clauses 2.1.1–2.1.4, not mixed, no open content) leaves the
                // extension's own particle as the content type's (clause
                // 4.2.1), so no placement question arises.
                if schema_set.is_xsd10() {
                    validate_xsd10_extension_all_placement(schema_set, type_def, base_type)?;
                } else if crate::validation::runtime::determine_content_type(schema_set, base_type)
                    != crate::validation::info::ContentType::Empty
                {
                    // The base's particle: none for a base without content
                    // children (`ComplexContentResult::Empty`, here mixed) or
                    // without a particle; simple content is not this check's.
                    // Simple content is not this check's.
                    if let (false, ComplexContentResult::Complex(ref derived_complex)) = (
                        matches!(base_type.content, ComplexContentResult::Simple(_)),
                        &type_def.content,
                    ) {
                        if let Some(ref ext_particle) = derived_complex.particle {
                            validate_xsd11_extension_all_placement(
                                schema_set,
                                type_def,
                                base_type,
                                ext_particle,
                            )?;
                        }
                    }
                }

                // XSD 1.1: Validate open-content compatibility
                #[cfg(feature = "xsd11")]
                validate_open_content_extension(
                    schema_set,
                    derived_key,
                    type_def,
                    base_complex_key,
                    base_type,
                )?;

                // ct-props-correct.4 is enforced globally by
                // `validate_complex_type_attribute_uniqueness` (run from
                // `pipeline.rs` after reference resolution); no extension-
                // local check needed here.
            }
        }
    }

    Ok(())
}

/// Validate complex type restriction
///
/// Constraint: derivation-ok-restriction (Complex Type Derivation OK - Restriction)
fn validate_complex_restriction(
    schema_set: &SchemaSet,
    type_def: &crate::arenas::ComplexTypeDefData,
) -> SchemaResult<()> {
    // Get base type
    let base_key = match type_def.resolved_base_type {
        Some(key) => key,
        None => return Ok(()), // No base type (derived from anyType)
    };

    match base_key {
        TypeKey::Simple(base_simple_key) => {
            // ct-props-correct.2: If the base type is a simple type definition,
            // the derivation method must be extension (not restriction).
            let (location, type_name) = type_error_context(schema_set, type_def);
            let base_name =
                if let Some(base_type) = schema_set.arenas.simple_types.get(base_simple_key) {
                    format_type_name(schema_set, base_type.name, base_type.target_namespace)
                } else {
                    "(unknown)".to_string()
                };
            return Err(SchemaError::structural(
                "ct-props-correct",
                format!(
                    "Complex type '{}' cannot restrict simple type '{}'; \
                     derivation from a simple type must use extension",
                    type_name, base_name,
                ),
                location,
            ));
        }
        TypeKey::Complex(base_complex_key) => {
            if let Some(base_type) = schema_set.arenas.complex_types.get(base_complex_key) {
                // Check that base type is not final for restriction
                if base_type.final_derivation.contains_restriction() {
                    let (location, type_name) = type_error_context(schema_set, type_def);
                    let base_name =
                        format_type_name(schema_set, base_type.name, base_type.target_namespace);
                    return Err(SchemaError::structural(
                        "derivation-ok-restriction",
                        format!(
                            "Complex type '{}' cannot restrict '{}' because base type is final for restriction",
                            type_name, base_name
                        ),
                        location,
                    ));
                }

                // §3.4.6.4 clause 5.4.1 mixed-parity (one direction only):
                // restricting an element-only base to a `mixed="true"` derived
                // type would add character data, which is incompatible with
                // restriction. The reverse (mixed → element-only) is the
                // "pointless mixed restriction" tolerated by Saxon/Xerces and
                // exercised by valid-schema tests particlesL012 / mgA015 /
                // idK012, so only the asymmetric error is enforced here.
                // ctF006 (element-only choice + mixed restriction). The base
                // is mixed by its content type, which an extension without
                // content of its own takes from its base, not by its own
                // `mixed` flags; the restriction's content type is its own.
                if let (
                    ComplexContentResult::Complex(_),
                    ComplexContentResult::Complex(derived_complex),
                ) = (&base_type.content, &type_def.content)
                {
                    let base_mixed = matches!(
                        crate::validation::runtime::determine_content_type(schema_set, base_type),
                        crate::validation::info::ContentType::Mixed
                    );
                    let derived_mixed = effective_mixed_of(type_def, derived_complex);
                    if derived_mixed && !base_mixed {
                        let (location, type_name) = type_error_context(schema_set, type_def);
                        let base_name = format_type_name(
                            schema_set,
                            base_type.name,
                            base_type.target_namespace,
                        );
                        return Err(SchemaError::structural(
                            "derivation-ok-restriction",
                            format!(
                                "Complex type '{}' cannot restrict element-only base '{}' \
                                 to mixed content (§3.4.6.4 clause 5.4.1)",
                                type_name, base_name,
                            ),
                            location,
                        ));
                    }
                }

                // src-ct.2 (§3.4.6.2): when the derived type uses <xs:simpleContent>
                // and the <xs:restriction> alternative, the base must be either a
                // complex type with a simple {content type} (clause 2.1.1) or a
                // complex type whose {content type} is mixed and whose particle is
                // emptiable (clause 2.1.2). Element-only or mixed-but-not-emptiable
                // bases are rejected.
                if matches!(type_def.content, ComplexContentResult::Simple(_))
                    && !is_valid_simple_content_restriction_base(schema_set, base_type)
                {
                    let (location, type_name) = type_error_context(schema_set, type_def);
                    let base_name =
                        format_type_name(schema_set, base_type.name, base_type.target_namespace);
                    return Err(SchemaError::structural(
                        "src-ct",
                        format!(
                            "Complex type '{}' uses xs:simpleContent restriction but base '{}' \
                             does not have a simple {{content type}} nor mixed+emptiable content \
                             (src-ct.2.1.1 / 2.1.2)",
                            type_name, base_name,
                        ),
                        location,
                    ));
                }

                // cos-applicable-facets: facets in a simpleContent restriction
                // constrain the base's effective simple content type. When that
                // content type is xs:anySimpleType (absent {variety}), no
                // constraining facet is applicable (msData stZ010: minLength
                // over an anySimpleType content type).
                if let ComplexContentResult::Simple(sc) = &type_def.content {
                    if !sc.facets.is_empty() {
                        if let Some(TypeKey::Simple(sk)) =
                            effective_simple_content_type_key(schema_set, base_type)
                        {
                            if sk == schema_set.builtin_types().any_simple_type {
                                let (location, type_name) =
                                    type_error_context(schema_set, type_def);
                                return Err(SchemaError::structural(
                                    "cos-applicable-facets",
                                    format!(
                                        "Complex type '{}': constraining facets are not \
                                         applicable to xs:anySimpleType content \
                                         (absent variety)",
                                        type_name
                                    ),
                                    location,
                                ));
                            }
                        }
                    }
                }

                // src-ct.2.2: when the base qualifies only via clause 2.1.2
                // (mixed content with emptiable particle, e.g. xs:anyType),
                // the <xs:restriction> must supply the simple content type
                // itself via an inline <xs:simpleType> child (msData ctD004).
                if let ComplexContentResult::Simple(sc) = &type_def.content {
                    let base_has_simple_content =
                        matches!(base_type.content, ComplexContentResult::Simple(_));
                    if !base_has_simple_content && sc.content_type.is_none() {
                        let (location, type_name) = type_error_context(schema_set, type_def);
                        let base_name = format_type_name(
                            schema_set,
                            base_type.name,
                            base_type.target_namespace,
                        );
                        return Err(SchemaError::structural(
                            "src-ct",
                            format!(
                                "Complex type '{}': simpleContent restriction of mixed base '{}' \
                                 requires an inline <simpleType> child (src-ct.2.2)",
                                type_name, base_name,
                            ),
                            location,
                        ));
                    }
                }

                validate_content_particle_restriction(schema_set, type_def, base_type)?;

                // XSD 1.1 §3.4.6.4 / cos-element-consistent (extended for
                // all-group restrictions): when a derived all-group restricts
                // a base all-group and removes a base local element, any
                // wildcard in the derived that admits the removed element's
                // QName must resolve to a governing type that's substitutable
                // for the base local's type. This is the schema-time analog of
                // dynamic EDC, applied where the all-group's unordered
                // matching makes the conflict structurally inevitable
                // (wild069 — the corresponding xs:sequence case wild068 is
                // covered by runtime dynamic EDC instead).
                #[cfg(feature = "xsd11")]
                validate_all_group_restriction_edc(schema_set, type_def, base_type)?;

                // XSD 1.1: Validate open-content compatibility
                #[cfg(feature = "xsd11")]
                validate_open_content_restriction(schema_set, type_def, base_type)?;

                // Validate attribute restriction (derivation-ok-restriction clause 3)
                validate_attribute_restriction(schema_set, type_def, base_type)?;

                // Validate simpleContent inline type restriction
                // (derivation-ok-restriction clause 2.2.2.1)
                validate_simple_content_restriction(schema_set, type_def, base_type)?;
                validate_simple_content_base_not_final(schema_set, type_def, base_type)?;

                // The simpleContent restriction's own facets restrict the
                // base content type (Datatypes constraints on facets).
                super::simple::validate_simple_content_restriction_facets(
                    schema_set,
                    type_def,
                    base_complex_key,
                )?;
            }
        }
    }

    Ok(())
}

/// §3.4.2.3 mapping: the `mixed` flag carried by a `<complexContent>` wrapper
/// overrides the outer `<complexType mixed="…">` attribute.  For complex
/// types authored in the short form (no `<complexContent>` wrapper), the
/// outer attribute applies unchanged.
fn effective_mixed_of(
    type_def: &crate::arenas::ComplexTypeDefData,
    complex: &crate::parser::frames::ComplexContentDefResult,
) -> bool {
    // `complex.mixed` reflects the `<complexContent mixed="…">` attribute.
    // When the complexType was parsed from a short form, the wrapper is
    // synthesized with mixed=false and the outer attribute is preserved on
    // `type_def.mixed` — so we OR the two.  When the wrapper is present,
    // `type_def.mixed` carries the same bit, so the OR is a no-op.
    complex.mixed || type_def.mixed
}

/// The particle of the XSD 1.1 {content type} of `base`, the ·base particle·
/// of an extension of it (§3.4.2.3.3): its explicit content, unless that is
/// empty (clauses 2.1.1–2.1.4). A type whose explicit content is empty and
/// that extends a complex type with content has that type's particle (clause
/// 4.2.2; mixed, clause 4.2.3.1 over an all group, or 4.2.3.3, a sequence
/// that holds no all group of its own); otherwise its particle is the empty
/// sequence of clause 3.1.1 or 6.2, or there is none (`None`).
fn xsd11_base_particle<'a>(
    schema_set: &'a SchemaSet,
    base: &'a crate::arenas::ComplexTypeDefData,
) -> Option<&'a ParticleResult> {
    let mut current = base;
    // A derivation chain holds each complex type once at most.
    for _ in 0..=schema_set.arenas.complex_types.len() {
        if let ComplexContentResult::Complex(def) = &current.content {
            if let Some(particle) = def
                .particle
                .as_ref()
                .filter(|p| !crate::parser::frames::particle_is_explicit_empty(p))
            {
                return Some(particle);
            }
        }
        if current.derivation_method != Some(DerivationMethod::Extension) {
            return None;
        }
        let Some(TypeKey::Complex(key)) = current.resolved_base_type else {
            return None;
        };
        let next = schema_set.arenas.complex_types.get(key)?;
        if crate::validation::runtime::determine_content_type(schema_set, next)
            == crate::validation::info::ContentType::Empty
        {
            return None;
        }
        current = next;
    }
    None
}

/// XSD 1.1 cos-ct-extends with All Group Limited (§3.8.6.1), for a base whose
/// {content type} is not empty: §3.4.2.3.3 clause 4.2.3 makes the content
/// type's particle "4.2.3.2 … a model group whose {compositor} is all" when
/// the ·base particle· and the ·effective content· are both all groups, and
/// otherwise "4.2.3.3 … a model group whose {compositor} is sequence and whose
/// {particles} are the ·base particle· followed by the ·effective content·",
/// where an all group on either side would be a member of a sequence. The
/// base particle is the particle of the base's {content type}
/// ([`xsd11_base_particle`]).
fn validate_xsd11_extension_all_placement(
    schema_set: &SchemaSet,
    type_def: &crate::arenas::ComplexTypeDefData,
    base_type: &crate::arenas::ComplexTypeDefData,
    ext: &ParticleResult,
) -> SchemaResult<()> {
    let base = xsd11_base_particle(schema_set, base_type);
    // A group reference stands for its model group (an all group reached
    // through `<xs:group ref>` is placed as one written inline); a particle
    // with minOccurs = maxOccurs = 0 is none.
    let Some(ext_compositor) = resolved_compositor(schema_set, ext) else {
        return Ok(());
    };
    let base_all =
        base.is_some_and(|b| resolved_compositor(schema_set, b) == Some(Compositor::All));
    let ext_all = ext_compositor == Compositor::All;
    let nested = match (base_all, ext_all) {
        (false, false) => return Ok(()),
        // 4.2.3.2: the two all groups merge.
        (true, true) if merge_is_compiled() => return Ok(()),
        (true, true) => {
            let type_name = format_type_name(schema_set, type_def.name, type_def.target_namespace);
            let base_name =
                format_type_name(schema_set, base_type.name, base_type.target_namespace);
            return Err(SchemaError::feature(
                format!(
                    "Complex type '{}' extends '{}' by merging two xs:all groups (§3.4.2.3.3 \
                     clause 4.2.3.2); the merge is compiled with the `xsd11` feature of this \
                     crate only",
                    type_name, base_name,
                ),
                type_def
                    .source
                    .as_ref()
                    .and_then(|s| schema_set.source_maps.locate(s)),
            ));
        }
        (true, false) => "the base type's xs:all particle",
        (false, true) => "the extension's xs:all group",
    };
    let location = type_def
        .source
        .as_ref()
        .and_then(|s| schema_set.source_maps.locate(s));
    let type_name = format_type_name(schema_set, type_def.name, type_def.target_namespace);
    let base_name = format_type_name(schema_set, base_type.name, base_type.target_namespace);
    Err(SchemaError::structural(
        "cos-ct-extends",
        format!(
            "Complex type '{}' cannot extend '{}': its content type is a sequence of the base \
             type's particle and its own effective content (§3.4.2.3.3 clause 4.2.3.3), and {} \
             would be nested inside that sequence, violating cos-all-limited.1",
            type_name, base_name, nested,
        ),
        location,
    ))
}

/// Whether the merged all group of §3.4.2.3.3 clause 4.2.3.2 is compiled. The
/// merging matcher belongs to the `xsd11` feature; without it the general
/// matcher would lose the all groups' constraints (`<doc/>` valid for required
/// elements), so the merge is refused there, inline or through a group
/// reference.
fn merge_is_compiled() -> bool {
    cfg!(feature = "xsd11")
}

/// The compositor of `particle`'s model group, a group reference resolved to
/// its model group definition; `None` for an element, a wildcard, or a
/// particle with minOccurs = maxOccurs = 0, which is no component (§3.8.2,
/// §3.4.2.3.3 clause 2.1.4).
fn resolved_compositor(schema_set: &SchemaSet, particle: &ParticleResult) -> Option<Compositor> {
    if crate::parser::frames::particle_is_no_component(particle) {
        return None;
    }
    let ParticleTerm::Group(group) = &particle.term else {
        return None;
    };
    match &group.ref_name {
        Some(name) => schema_set
            .lookup_model_group(name.namespace, name.local_name)
            .and_then(|key| schema_set.arenas.get_model_group(key))
            .and_then(|mg| mg.compositor),
        None => group.compositor,
    }
}

/// XSD 1.0 cos-ct-extends with All Group Limited (§3.8.6: an all group
/// "appears only as … the {term} property of a particle with {max occurs}=1
/// which is part of a pair which constitutes the {content type} of a complex
/// type definition"): when §3.4.2 clause 3.2.3 makes the extension's content
/// type a sequence of the base's particle and its own effective content, an
/// all group on either side would be a member of that sequence.
fn validate_xsd10_extension_all_placement(
    schema_set: &SchemaSet,
    type_def: &crate::arenas::ComplexTypeDefData,
    base_type: &crate::arenas::ComplexTypeDefData,
) -> SchemaResult<()> {
    use crate::schema::content_type::{
        particle_term_is_all, xsd10_content_particle_is_all, xsd10_extension, Xsd10Extension,
    };
    if xsd10_extension(schema_set, type_def) != Xsd10Extension::Sequence {
        return Ok(());
    }
    let ComplexContentResult::Complex(ref derived) = type_def.content else {
        return Ok(());
    };
    let own = derived.particle.as_ref();
    let own_all = own.is_some_and(|p| particle_term_is_all(schema_set, p));
    let base_all = xsd10_content_particle_is_all(schema_set, base_type);
    if !own_all && !base_all {
        return Ok(());
    }
    let location = type_def
        .source
        .as_ref()
        .and_then(|s| schema_set.source_maps.locate(s));
    let type_name = format_type_name(schema_set, type_def.name, type_def.target_namespace);
    let base_name = format_type_name(schema_set, base_type.name, base_type.target_namespace);
    // What the extension itself contributes to the sequence of clause 3.2.3.
    let own_desc = match own {
        _ if own_all => "an xs:all group",
        Some(p) if !crate::parser::frames::particle_is_explicit_empty(p) => match &p.term {
            ParticleTerm::Group(mg) if mg.ref_name.is_some() => "a group reference",
            ParticleTerm::Group(mg) => match mg.compositor {
                Some(Compositor::Choice) => "an xs:choice",
                Some(Compositor::Sequence) => "an xs:sequence",
                _ => "a model group",
            },
            ParticleTerm::Element(_) => "an element",
            ParticleTerm::Any(_) => "a wildcard",
        },
        // A mixed extension without a particle of its own: its effective
        // content is an empty sequence (clause 2.1.4), not empty.
        _ => {
            "no particle, but it is mixed, so its effective content is an empty sequence \
              (§3.4.2 clause 2.1.4)"
        }
    };
    let nested = match (base_all, own_all) {
        (true, true) => "both xs:all groups",
        (true, false) => "the base type's xs:all particle",
        (false, _) => "the extension's xs:all group",
    };
    Err(SchemaError::structural(
        "cos-ct-extends",
        format!(
            "Complex type '{}' cannot extend '{}': the extension has {}, so its content type is \
             a sequence of the base type's particle and its own effective content (§3.4.2 clause \
             3.2.3), and {} would be nested inside that sequence, violating cos-all-limited.1",
            type_name, base_name, own_desc, nested,
        ),
        location,
    ))
}

/// Derivation Valid (Extension) clause 1.4 (XSD 1.0 cos-ct-extends: "1.4.2
/// The {content type} of both the {base type definition} and the complex type
/// definition itself must be empty. 1.4.3 … 1.4.3.2.1 The {content type} of
/// the {base type definition} must be empty. 1.4.3.2.2 … 1.4.3.2.2.1 Both
/// {content type}s must be mixed or both must be element-only"; Structures
/// 1.1 §3.4.6.2 alike): a base whose content type is empty takes any
/// extension, otherwise both content types are mixed or both are
/// element-only. The varieties are the content types', read by
/// `determine_content_type` (the XSD 1.0 reading of `schema::content_type`;
/// for XSD 1.1 with open content), not the types' own `mixed` flags: an
/// extension without content of its own has its base's content type, and a
/// mixed type without a particle is mixed, not empty. Simple content reached
/// through such an extension (XSD 1.0) takes only the same simple content
/// (clause 1.4.1); a `<simpleContent>` type on either side is not checked
/// here.
fn validate_extension_mixed_parity(
    schema_set: &SchemaSet,
    type_def: &crate::arenas::ComplexTypeDefData,
    base_type: &crate::arenas::ComplexTypeDefData,
) -> SchemaResult<()> {
    use crate::validation::info::ContentType;
    use crate::validation::runtime::determine_content_type;
    if matches!(base_type.content, ComplexContentResult::Simple(_))
        || matches!(type_def.content, ComplexContentResult::Simple(_))
    {
        return Ok(());
    }
    let base = determine_content_type(schema_set, base_type);
    let derived = determine_content_type(schema_set, type_def);
    let clause = match (base, derived) {
        (ContentType::Empty, _) | (_, ContentType::Empty) => return Ok(()),
        (b, d) if b == d => return Ok(()),
        // Simple content reached through an extension without content of its
        // own (XSD 1.0 §3.4.2 clause 3.2.1): clause 1.4.1 takes the same simple
        // type only, and clause 1.4.3.2 neither mixed nor element-only content.
        (ContentType::TextOnly, _) | (_, ContentType::TextOnly) => "1.4",
        _ => "1.4.3.2.2.1",
    };
    let describe = |content| match content {
        ContentType::Mixed => "mixed",
        ContentType::ElementOnly => "element-only",
        ContentType::TextOnly => "simple",
        ContentType::Empty => "empty",
    };
    let (location, type_name) = type_error_context(schema_set, type_def);
    let base_name = format_type_name(schema_set, base_type.name, base_type.target_namespace);
    Err(SchemaError::structural(
        "cos-ct-extends",
        format!(
            "Complex type '{}' cannot extend '{}' — derived is {} but base is {} \
             (cos-ct-extends clause {})",
            type_name,
            base_name,
            describe(derived),
            describe(base),
            clause,
        ),
        location,
    ))
}

/// §3.4.6.2 src-ct.2: a complex type derived via `<xs:simpleContent>` from
/// another complex base is legal only when the base's `{content type}` is
/// a simple type (clause 2.1.1) or when — for the restriction branch — the
/// base is mixed with an emptiable particle (clause 2.1.2).
/// Returns `true` if the base is acceptable for a simpleContent restriction.
fn is_valid_simple_content_restriction_base(
    schema_set: &SchemaSet,
    base: &crate::arenas::ComplexTypeDefData,
) -> bool {
    match &base.content {
        ComplexContentResult::Simple(_) => true,
        ComplexContentResult::Complex(complex) => {
            // Clause 2.1.2: mixed content with an emptiable particle.  The
            // `mixed` flag on a <complexContent> wrapper overrides the outer
            // <complexType mixed="…"> attribute per §3.4.2.2, so consult it
            // here; the outer flag applies only to the short-form path.
            if !complex.mixed {
                return false;
            }
            match &complex.particle {
                // Absent particle ≡ empty sequence ≡ emptiable.
                None => true,
                Some(particle) => match normalize_type_particle(schema_set, base, particle) {
                    Ok(normalized) => particle_is_emptiable(&normalized),
                    Err(_) => false,
                },
            }
        }
        // Short-form complex type without <simpleContent>/<complexContent>:
        // the {content type} is determined by §3.4.2.2 from the outer
        // `mixed` attribute and any top-level particle.  When `mixed` is
        // true and no particle is present, the type has mixed emptiable
        // content and is a valid base for simpleContent restriction
        // (clause 2.1.2).  When `mixed` is false, the content type is
        // element-only-empty, which is not a valid base.
        ComplexContentResult::Empty => base.mixed,
    }
}

/// The simple type definition that the {content type} of `type_def` is, or
/// restricts with the facets of its `<simpleContent>` restrictions: the
/// nearest simple type along the chain of its content. A `<simpleContent>`
/// restriction with a `<simpleType>` child starts from that type, every other
/// step from its base (Structures 1.1 §3.4.2.2, the {simple type definition}
/// of the content type: "let B be 1.1 the simple type definition
/// corresponding to the <simpleType> among the [children] of <restriction>
/// if there is one; 1.2 otherwise (<restriction> has no <simpleType> among
/// its [children]), the simple type definition which is the {simple type
/// definition} of the {content type} of the {base type definition}"; XSD 1.0
/// §3.4.2 alike). `None` when the chain reaches no simple type (complex
/// content all the way, a mixed base restricted without a `<simpleType>`).
pub(super) fn effective_simple_content_type_key(
    schema_set: &SchemaSet,
    type_def: &crate::arenas::ComplexTypeDefData,
) -> Option<TypeKey> {
    let mut current = type_def;
    // A derivation chain is finite (circular ones are refused) and holds each
    // complex type once at most, so it ends within that many steps; the bound
    // only keeps a broken arena from looping.
    for _ in 0..=schema_set.arenas.complex_types.len() {
        match current
            .resolved_simple_content_type
            .or(current.resolved_base_type)?
        {
            TypeKey::Simple(sk) => return Some(TypeKey::Simple(sk)),
            TypeKey::Complex(ck) => current = schema_set.arenas.complex_types.get(ck)?,
        }
    }
    None
}

/// Validate simpleContent restriction inline simpleType.
///
/// Derivation Valid (Restriction, Complex), Structures 1.1 §3.4.6.3 clause
/// 2.2.2.1: "Let SB be B.{content type}.{simple type definition}, and ST be
/// T.{content type}.{simple type definition}. Then ST is validly derived from
/// SB as defined in Type Derivation OK (Simple) (§3.16.6.3)." XSD 1.0 clause
/// 5.2.2.1: "The {content type} of the {base type definition} must be a simple
/// type definition from which the {content type} is validly derived given the
/// empty set as defined in Type Derivation OK (Simple) (§3.14.6)."
///
/// ST restricts the inline `<simpleType>`, and SB is, or restricts, the
/// simple type [`effective_simple_content_type_key`] gives for the base — the
/// base's own inline `<simpleType>` when it has one. So the inline type must
/// be derived from that type: a necessary condition of the clause, and the
/// whole of it where the base's content type is that type itself (the base
/// reaches it by extensions only).
fn validate_simple_content_restriction(
    schema_set: &SchemaSet,
    derived: &crate::arenas::ComplexTypeDefData,
    base: &crate::arenas::ComplexTypeDefData,
) -> SchemaResult<()> {
    // Only applies when derived has simpleContent with an inline simpleType
    let ComplexContentResult::Simple(ref sc) = derived.content else {
        return Ok(());
    };

    let Some(ref inline_st) = sc.content_type else {
        return Ok(());
    };

    // The simple type the base's content type is or restricts
    let Some(base_simple_key) = effective_simple_content_type_key(schema_set, base) else {
        return Ok(());
    };

    // anySimpleType is the ur-type of all simple types: every simple type,
    // of any variety, is validly derived from it (Type Derivation OK
    // (Simple) clause 2.2.3 for a list or a union).
    if let TypeKey::Simple(sk) = base_simple_key {
        if sk == schema_set.builtin_types().any_simple_type {
            return Ok(());
        }
    }

    // Get the base simple type's variety
    let base_variety = match base_simple_key {
        TypeKey::Simple(sk) => schema_set.arenas.simple_types.get(sk).map(|st| st.variety),
        TypeKey::Complex(_) => None,
    };

    let Some(base_variety) = base_variety else {
        return Ok(());
    };

    // The inline type is derived from the base's simple type: by a chain of
    // restrictions that leads to it, or from a member of it when it is a
    // union (Type Derivation OK (Simple) clause 2.2.4, "B.{variety} = union …
    // D is validly ·derived· from a type definition M in B's transitive
    // membership", which `is_type_derived_from` applies).
    let derived_from_base = match derived.resolved_simple_content_type {
        Some(inline_key) => is_type_derived_from(schema_set, inline_key, base_simple_key),
        // Not resolved to a type of its own: the base it names.
        None => {
            inline_st.variety == base_variety
                || resolve_inline_simple_type_base(schema_set, inline_st).is_some_and(
                    |inline_base| is_type_derived_from(schema_set, inline_base, base_simple_key),
                )
        }
    };
    if derived_from_base {
        return Ok(());
    }

    let location = derived
        .source
        .as_ref()
        .and_then(|s| schema_set.source_maps.locate(s));
    let type_name = format_type_name(schema_set, derived.name, derived.target_namespace);
    let base_name = format_type_name(schema_set, base.name, base.target_namespace);
    let derived_variety = inline_st.variety;
    let reason = if derived_variety != base_variety {
        format!(
            "has variety {:?} which is not a valid restriction of the base type's simple \
             content (variety {:?})",
            derived_variety, base_variety,
        )
    } else {
        "is not derived from the simple type of the base type's content (Type Derivation OK \
         (Simple))"
            .to_string()
    };
    Err(SchemaError::structural(
        "derivation-ok-restriction",
        format!(
            "Complex type '{}' restricting '{}': simpleContent inline type {}",
            type_name, base_name, reason,
        ),
        location,
    ))
}

/// A `<simpleContent>` restriction without a `<simpleType>` of its own makes
/// a new simple type whose {base type definition} B is "the {simple type
/// definition} of the {content type} of the {base type definition}"
/// (Structures 1.1 §3.4.2.2, {content type} clause 1.2; XSD 1.0 §3.4.2
/// alike), so B must allow restriction: Derivation Valid (Restriction,
/// Simple) §3.16.6.2 clauses 1.2, 2.2.2.2 and 3.2.2.2, "B.{final} does not
/// contain restriction" (and Type Derivation OK (Simple) §3.16.6.3 clause
/// 2.1, which derivation-ok-restriction clause 2.2.2.1 applies). The base's
/// content type is that type when the base reaches it by extensions; a
/// restriction between them would itself be refused here.
fn validate_simple_content_base_not_final(
    schema_set: &SchemaSet,
    derived: &crate::arenas::ComplexTypeDefData,
    base: &crate::arenas::ComplexTypeDefData,
) -> SchemaResult<()> {
    let ComplexContentResult::Simple(ref sc) = derived.content else {
        return Ok(());
    };
    if sc.content_type.is_some() || !matches!(base.content, ComplexContentResult::Simple(_)) {
        return Ok(());
    }
    let Some(TypeKey::Simple(sk)) = effective_simple_content_type_key(schema_set, base) else {
        return Ok(());
    };
    let Some(content_type) = schema_set.arenas.simple_types.get(sk) else {
        return Ok(());
    };
    if !content_type.final_derivation.contains_restriction() {
        return Ok(());
    }
    let (location, type_name) = type_error_context(schema_set, derived);
    let content_name =
        format_type_name(schema_set, content_type.name, content_type.target_namespace);
    Err(SchemaError::structural(
        "cos-st-restricts",
        format!(
            "Complex type '{type_name}': its simpleContent restriction restricts '{content_name}', \
             the simple type of the base type's content, which is final for restriction"
        ),
        location,
    ))
}

/// Try to resolve the base type key of an inline SimpleTypeResult.
/// The inline type may have a base_type as a QName that has been resolved,
/// or it may reference a known type directly.
fn resolve_inline_simple_type_base(
    schema_set: &SchemaSet,
    inline_st: &crate::parser::frames::SimpleTypeResult,
) -> Option<TypeKey> {
    // For inline types used in simpleContent/restriction, the base_type
    // is the type the restriction derives from. If it was resolved during
    // assembly, it would be in the arena. We can try to find it by matching
    // the QName if present.
    match &inline_st.base_type {
        // A built-in base (`xs:string`, a member of a union of built-ins) is
        // not among the schema's own types.
        Some(crate::parser::frames::TypeRefResult::QName(qname)) => schema_set
            .lookup_type(qname.namespace, qname.local_name)
            .or_else(|| schema_set.get_built_in_type_by_qname(qname.namespace, qname.local_name)),
        _ => None,
    }
}
