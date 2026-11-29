//! The XSD 1.0 {content type} of a complex type, as far as two questions
//! go: is it empty, and which clause gives an extension its content type.
//!
//! XSD 1.0 §3.4.2 (2004 Recommendation), the effective content: "2.1 If one
//! of the following is true 2.1.1 There is no `<group>`, `<all>`, `<choice>` or
//! `<sequence>` among the [children]; 2.1.2 There is an `<all>` or `<sequence>`
//! among the [children] with no [children] of its own excluding
//! `<annotation>`; 2.1.3 There is a `<choice>` among the [children] with no
//! [children] of its own excluding `<annotation>` whose minOccurs [attribute]
//! has the ·actual value· 0; , then the appropriate case among the following:
//! 2.1.4 If the ·effective mixed· is true, then A particle whose properties
//! are as follows: {min occurs} 1 {max occurs} 1 {term} A model group whose
//! {compositor} is sequence and whose {particles} is empty. 2.1.5 otherwise
//! empty 2.2 otherwise the particle corresponding to the `<all>`, `<choice>`,
//! `<group>` or `<sequence>` among the [children]." A child with minOccurs =
//! maxOccurs = 0 "corresponds to no component at all" (§3.3.2, §3.7.2,
//! §3.8.2), so it is no particle either (`particle_is_explicit_empty`).
//!
//! The extension: "3.2.1 If the ·effective content· is empty, then the
//! {content type} of the type definition ·resolved· to by the ·actual value·
//! of the base [attribute] 3.2.2 If the type definition ·resolved· to by the
//! ·actual value· of the base [attribute] has a {content type} of empty, then
//! a pair as per clause 3.1.2 above; 3.2.3 otherwise a pair of mixed or
//! elementOnly … and a particle whose … {term} A model group whose
//! {compositor} is sequence and whose {particles} are the particle of the
//! {content type} of the type definition ·resolved· to by the ·actual value·
//! of the base [attribute] followed by the ·effective content·."
//!
//! One determination, used by the derivation checks and by the choice of the
//! content-model matcher for XSD 1.0 schema sets.

use crate::arenas::ComplexTypeDefData;
use crate::ids::TypeKey;
use crate::parser::frames::{
    particle_is_explicit_empty, ComplexContentResult, Compositor, DerivationMethod, ParticleResult,
    ParticleTerm,
};
use crate::schema::model::SchemaSet;

/// Which clause of XSD 1.0 §3.4.2 gives an extension its {content type}.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Xsd10Extension {
    /// 3.2.1: the extension's effective content is empty; its content type is
    /// the base's.
    BaseContent,
    /// 3.2.2: the base's content type is empty; the extension's content type
    /// holds its own effective content.
    OwnContent,
    /// 3.2.3: a sequence of the base's particle and the extension's effective
    /// content.
    Sequence,
}

/// The ·effective mixed· of a complex type (clause 1).
fn effective_mixed(ct: &ComplexTypeDefData) -> bool {
    ct.mixed || matches!(&ct.content, ComplexContentResult::Complex(def) if def.mixed)
}

/// Clause 2.1.5: the ·effective content· is empty (clauses 2.1.1–2.1.3 and not
/// mixed).
fn effective_content_is_empty(ct: &ComplexTypeDefData) -> bool {
    let explicit_empty = match &ct.content {
        ComplexContentResult::Empty => true,
        ComplexContentResult::Simple(_) => return false,
        ComplexContentResult::Complex(def) => {
            def.particle.as_ref().is_none_or(particle_is_explicit_empty)
        }
    };
    explicit_empty && !effective_mixed(ct)
}

/// The complex base type of an extension.
fn complex_base<'a>(
    schema_set: &'a SchemaSet,
    ct: &ComplexTypeDefData,
) -> Option<&'a ComplexTypeDefData> {
    match ct.resolved_base_type {
        Some(TypeKey::Complex(key)) => schema_set.arenas.complex_types.get(key),
        _ => None,
    }
}

/// The longest derivation chain the arena can hold: one link per complex
/// type, and one more for the last step.
fn chain_bound(schema_set: &SchemaSet) -> usize {
    schema_set.arenas.complex_types.len() + 1
}

/// Whether `ct`'s {content type} is empty under XSD 1.0 §3.4.2.
pub(crate) fn xsd10_content_type_is_empty(schema_set: &SchemaSet, ct: &ComplexTypeDefData) -> bool {
    let mut current = ct;
    // A derivation chain is finite (circular ones are refused) and holds each
    // complex type once at most, so it ends within that many steps; the bound
    // only keeps a broken arena from looping.
    for _ in 0..chain_bound(schema_set) {
        if !effective_content_is_empty(current) {
            return false;
        }
        if current.derivation_method != Some(DerivationMethod::Extension) {
            return true;
        }
        // 3.2.1: the base's content type.
        match complex_base(schema_set, current) {
            Some(base) => current = base,
            None => return !matches!(current.resolved_base_type, Some(TypeKey::Simple(_))),
        }
    }
    false
}

/// The clause of XSD 1.0 §3.4.2 that gives the extension `ct` its {content
/// type}.
pub(crate) fn xsd10_extension(schema_set: &SchemaSet, ct: &ComplexTypeDefData) -> Xsd10Extension {
    if effective_content_is_empty(ct) {
        Xsd10Extension::BaseContent
    } else if complex_base(schema_set, ct)
        .is_some_and(|b| xsd10_content_type_is_empty(schema_set, b))
    {
        Xsd10Extension::OwnContent
    } else {
        Xsd10Extension::Sequence
    }
}

/// Whether the {term} of `particle` is an all group, a group reference
/// resolved to its model group.
pub(crate) fn particle_term_is_all(schema_set: &SchemaSet, particle: &ParticleResult) -> bool {
    let ParticleTerm::Group(group) = &particle.term else {
        return false;
    };
    match &group.ref_name {
        Some(name) => schema_set
            .lookup_model_group(name.namespace, name.local_name)
            .and_then(|key| schema_set.arenas.get_model_group(key))
            .is_some_and(|mg| mg.compositor == Some(Compositor::All)),
        None => group.compositor == Some(Compositor::All),
    }
}

/// Whether the particle of `ct`'s XSD 1.0 {content type} has an all group as
/// its {term} (group references resolved, inherited base content followed).
pub(crate) fn xsd10_content_particle_is_all(
    schema_set: &SchemaSet,
    ct: &ComplexTypeDefData,
) -> bool {
    let mut current = ct;
    for _ in 0..chain_bound(schema_set) {
        if effective_content_is_empty(current) {
            // No particle of its own: empty content, or (3.2.1) the base's.
            if current.derivation_method != Some(DerivationMethod::Extension) {
                return false;
            }
            match complex_base(schema_set, current) {
                Some(base) => {
                    current = base;
                    continue;
                }
                None => return false,
            }
        }
        if current.derivation_method == Some(DerivationMethod::Extension)
            && xsd10_extension(schema_set, current) == Xsd10Extension::Sequence
        {
            // 3.2.3: a sequence.
            return false;
        }
        // 3.1.2 / 3.2.2: the effective content itself; a mixed type's empty
        // sequence (2.1.4) is no all group.
        return match &current.content {
            ComplexContentResult::Complex(def) => def.particle.as_ref().is_some_and(|p| {
                !particle_is_explicit_empty(p) && particle_term_is_all(schema_set, p)
            }),
            _ => false,
        };
    }
    false
}
