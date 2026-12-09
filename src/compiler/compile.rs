//! NFA compilation functions
//!
//! This module implements the core compilation logic for transforming
//! XSD content model particles into NFAs.

use crate::arenas::{ComplexTypeDefData, ModelGroupData};
use crate::ids::ModelGroupKey;
use crate::ids::{ElementKey, NameId, TypeKey};
use crate::parser::frames::DerivationMethod;
use crate::parser::frames::{
    ComplexContentResult, Compositor, ElementFrameResult, ModelGroupDefResult, NotQNameItem,
    OpenContentResult, ParticleResult, ParticleTerm, ProcessContents, QNameRef, TypeRefResult,
    WildcardNamespace, WildcardResult,
};
use crate::parser::location::SourceRef;
use crate::schema::model::{DefaultOpenContent, DerivationSet, XsdVersion};
use crate::schema::wildcard::{ElementWildcard, NamespaceConstraint as SchemaNamespaceConstraint};
#[cfg(test)]
use crate::schema::FormChoice;
use crate::schema::SchemaSet;
use crate::types::complex::{
    NamespaceConstraint, OpenContent, OpenContentMode as TypesOpenContentMode,
    ProcessContents as TypesProcessContents, WildcardRef,
};

use super::all_group::{
    AllGroupModel, AllParticle, OpenContentMode as AllGroupOpenContentMode, OpenContentWildcard,
};
use super::error::{NfaCompileError, NfaCompileResult};
use super::fragment::{fragment_to_table, FragmentBuilder, NfaFragment};
use super::nfa::{NfaTable, NfaTerm};
use super::particle::{apply_occurs, MaxOccurs};
use super::substitution::{
    derivation_exclusions, effective_element_constraints, head_type_prohibited_substitutions,
    intermediate_prohibited_substitutions, is_substitutable, SubstitutionMembers,
};
use super::ContentModelMatcher;

/// Maximum recursion depth for compiling nested groups
const MAX_RECURSION_DEPTH: usize = 100;

/// Context for NFA compilation
///
/// Provides access to the schema set for resolving references during compilation.
pub struct CompileContext<'a> {
    /// Reference to the schema set for resolving references
    pub schema_set: &'a SchemaSet,
    /// Target namespace for the content model being compiled
    pub target_namespace: Option<NameId>,
    /// Fragment builder for constructing NFA fragments
    builder: FragmentBuilder,
    /// Current recursion depth
    depth: usize,
    /// Resolved types from resolved_particles (set when compiling a model group)
    resolved_particle_types: Vec<Option<TypeKey>>,
    /// Current particle index within the model group being compiled
    current_particle_idx: Option<usize>,
    /// Flat depth-first element counter for content particle compilation.
    /// When Some, overrides per-level `current_particle_idx` for type resolution.
    content_flat_idx: Option<usize>,
    /// Resolved element keys for local elements in content particles (flat depth-first order)
    resolved_particle_elements: Vec<Option<ElementKey>>,
    /// Current sibling element QNames for ##definedSibling expansion in wildcard compilation.
    /// Set before compiling particles in a model group (sequence/choice/all);
    /// read only when no `sibling_scope` is set.
    current_sibling_elements: Vec<(Option<NameId>, NameId)>,
    /// The complex type whose content model a `##definedSibling` wildcard is
    /// compiled for, with the names of that model once collected: set by the
    /// compile of a complex type's content model and shared with the compile
    /// of its base's, so a wildcard anywhere in the model reads the names of
    /// all of it. `None` for a particle or a group compiled on its own, whose
    /// wildcards read the names of their own group.
    sibling_scope: Option<std::sync::Arc<SiblingScope<'a>>>,
    /// The members of every substitution group by head, built the first time
    /// a `##definedSibling` wildcard asks for the siblings.
    substitution_members: std::sync::OnceLock<SubstitutionMembers>,
    /// When compiling a redefining group, stores (group_name, group_ns, original_key)
    /// so self-referencing QName refs are redirected to the original group.
    redefine_redirect: Option<(NameId, Option<NameId>, ModelGroupKey)>,
    /// When true, occurrence bounds are capped for UPA checking.
    /// Produces counter-free NFAs suitable for epsilon-closure-based UPA analysis.
    upa_mode: bool,
}

impl<'a> CompileContext<'a> {
    /// Create a new compilation context
    pub fn new(schema_set: &'a SchemaSet, target_namespace: Option<NameId>) -> Self {
        Self {
            schema_set,
            target_namespace,
            builder: FragmentBuilder::new(),
            depth: 0,
            resolved_particle_types: Vec::new(),
            current_particle_idx: None,
            content_flat_idx: None,
            resolved_particle_elements: Vec::new(),
            current_sibling_elements: Vec::new(),
            sibling_scope: None,
            substitution_members: std::sync::OnceLock::new(),
            redefine_redirect: None,
            upa_mode: false,
        }
    }

    /// Create a compilation context with UPA occurrence-bound capping enabled.
    pub fn new_for_upa(schema_set: &'a SchemaSet, target_namespace: Option<NameId>) -> Self {
        Self {
            upa_mode: true,
            ..Self::new(schema_set, target_namespace)
        }
    }

    /// Compile a particle to an NFA table
    ///
    /// This is the main entry point for compiling a content model particle.
    pub fn compile_particle(&mut self, particle: &ParticleResult) -> NfaCompileResult<NfaTable> {
        self.check_recursion(particle.source.as_ref())?;
        self.depth += 1;

        let fragment = self.compile_particle_to_fragment(particle)?;
        let table = fragment_to_table(fragment);

        self.depth -= 1;
        Ok(table)
    }

    /// Compile a model group to an NFA table
    ///
    /// Used for compiling named groups (xs:group).
    pub fn compile_model_group(
        &mut self,
        group: &ModelGroupDefResult,
    ) -> NfaCompileResult<NfaTable> {
        self.check_recursion(group.source.as_ref())?;
        self.depth += 1;

        let fragment = self.compile_model_group_to_fragment(group)?;
        let table = fragment_to_table(fragment);

        self.depth -= 1;
        Ok(table)
    }

    /// Compile a particle to a fragment (internal use)
    fn compile_particle_to_fragment(
        &mut self,
        particle: &ParticleResult,
    ) -> NfaCompileResult<NfaFragment> {
        // Validate occurrence constraints
        if let Some(max) = particle.max_occurs {
            if particle.min_occurs > max {
                return Err(NfaCompileError::invalid_occurrence(
                    particle.min_occurs,
                    max,
                    particle.source.clone(),
                ));
            }
        }

        // Compile the term
        let term_fragment = self.compile_term(&particle.term, particle.source.as_ref())?;

        // Apply occurrence constraints
        let mut fragment =
            self.apply_occurrences(term_fragment, particle.min_occurs, particle.max_occurs);
        // The occurrence wrapper's entry/exit epsilons belong to this particle.
        if let Some(origin) = particle.source.as_ref() {
            fragment.fill_missing_origin(origin);
        }

        Ok(fragment)
    }

    /// Compile a particle term to a fragment
    fn compile_term(
        &mut self,
        term: &ParticleTerm,
        source: Option<&SourceRef>,
    ) -> NfaCompileResult<NfaFragment> {
        match term {
            ParticleTerm::Element(elem) => self.compile_element(elem, source),
            ParticleTerm::Group(group) => self.compile_model_group_to_fragment(group),
            ParticleTerm::Any(wildcard) => self.compile_wildcard(wildcard, source),
        }
    }

    /// Build an NfaTerm for an element declaration, resolving name, namespace,
    /// element_key, and type information.
    ///
    /// This is the shared logic used by both `compile_element()` (NFA path)
    /// and `compile_all_group_model()` (AllGroup path).
    fn build_element_term(
        &mut self,
        elem: &ElementFrameResult,
        source: Option<&SourceRef>,
    ) -> NfaCompileResult<NfaTerm> {
        // Grab and increment flat element index (if compiling content particles)
        let current_flat_idx = if let Some(flat_idx) = self.content_flat_idx {
            self.content_flat_idx = Some(flat_idx + 1);
            Some(flat_idx)
        } else {
            None
        };

        // Determine element name and namespace
        let (name, namespace, element_key) = if let Some(ref_name) = &elem.ref_name {
            // An unresolved ref with an explicit namespace is an error
            // (§4.2.4: imports are not transitive). No-namespace refs
            // stay lenient — chameleon-adopted target components leave
            // such refs pointing at empty-namespace names that no
            // longer exist, but the owning complex type is replaced by
            // an override before any instance reaches it.
            let key = self
                .schema_set
                .lookup_element(ref_name.namespace, ref_name.local_name);
            if key.is_none() && ref_name.namespace.is_some() {
                let name_str = crate::schema::resolver::format_resolved_qname(
                    &self.schema_set.name_table,
                    ref_name.namespace,
                    ref_name.local_name,
                );
                return Err(NfaCompileError::unresolved_element(
                    name_str,
                    elem.source.clone().or_else(|| source.cloned()),
                ));
            }
            (ref_name.local_name, ref_name.namespace, key)
        } else if let Some(name) = elem.name {
            // Local element declaration
            let source_ref = source.or(elem.source.as_ref());
            let namespace = self.effective_element_namespace(elem, source_ref);
            // Look up local element key from resolved_particle_elements
            let local_key = current_flat_idx
                .and_then(|idx| self.resolved_particle_elements.get(idx).copied().flatten())
                .or_else(|| {
                    self.current_particle_idx
                        .and_then(|idx| self.resolved_particle_elements.get(idx).copied().flatten())
                });
            (name, namespace, local_key)
        } else {
            return Err(NfaCompileError::unresolved_element(
                "anonymous element without name or ref".to_string(),
                source.cloned(),
            ));
        };

        // For local elements (element_key is None), resolve type
        let resolved_type = if element_key.is_none() {
            // First: check context for resolved type
            let type_from_context = if let Some(flat_idx) = current_flat_idx {
                self.resolved_particle_types
                    .get(flat_idx)
                    .copied()
                    .flatten()
            } else {
                self.current_particle_idx
                    .and_then(|idx| self.resolved_particle_types.get(idx).copied().flatten())
            };
            // Then: try QName resolution
            type_from_context.or_else(|| self.resolve_element_type_ref(elem))
        } else {
            None // Elements with key get type from element declaration via arena
        };

        Ok(NfaTerm::element_with_type(
            name,
            namespace,
            element_key,
            resolved_type,
        ))
    }

    /// Compile an element to a fragment
    fn compile_element(
        &mut self,
        elem: &ElementFrameResult,
        source: Option<&SourceRef>,
    ) -> NfaCompileResult<NfaFragment> {
        let nfa_term = self.build_element_term(elem, source)?;
        Ok(self.builder.single_term(nfa_term, source.cloned()))
    }

    /// Resolve a local element's QName type reference to a TypeKey
    fn resolve_element_type_ref(&self, elem: &ElementFrameResult) -> Option<TypeKey> {
        match &elem.type_ref {
            Some(TypeRefResult::QName(qname)) => self
                .schema_set
                .lookup_type(qname.namespace, qname.local_name)
                .or_else(|| {
                    self.schema_set
                        .get_built_in_type_by_qname(qname.namespace, qname.local_name)
                }),
            _ => None, // Inline types not resolved at compile time
        }
    }

    /// Compile a wildcard to a fragment
    fn compile_wildcard(
        &mut self,
        wildcard: &WildcardResult,
        source: Option<&SourceRef>,
    ) -> NfaCompileResult<NfaFragment> {
        let namespace_constraint = self.wildcard_namespace_constraint(wildcard);
        let process_contents = self.convert_process_contents(wildcard.process_contents);

        // Expand notQName items — use current_sibling_elements for ##definedSibling
        let not_qnames = self.expand_not_qnames(&wildcard.not_qname);

        let nfa_term =
            NfaTerm::wildcard_with_not_qnames(namespace_constraint, process_contents, not_qnames);
        Ok(self.builder.single_term(nfa_term, source.cloned()))
    }

    /// Expand NotQNameItems into concrete (namespace, local_name) pairs.
    /// Uses `self.current_sibling_elements` for ##definedSibling expansion.
    fn expand_not_qnames(&self, items: &[NotQNameItem]) -> Vec<(Option<NameId>, NameId)> {
        let mut result = Vec::new();
        for item in items {
            match item {
                NotQNameItem::QName {
                    namespace,
                    local_name,
                } => {
                    result.push((*namespace, *local_name));
                }
                NotQNameItem::Defined => {
                    result.extend(expand_defined_element_qnames(self.schema_set));
                }
                NotQNameItem::DefinedSibling => match &self.sibling_scope {
                    Some(scope) => result.extend_from_slice(
                        scope
                            .names
                            .get_or_init(|| self.content_model_element_qnames(scope.owner)),
                    ),
                    None => result.extend_from_slice(&self.current_sibling_elements),
                },
            }
        }
        result
    }

    /// Compile a model group definition to a fragment
    fn compile_model_group_to_fragment(
        &mut self,
        group: &ModelGroupDefResult,
    ) -> NfaCompileResult<NfaFragment> {
        // If this is a group reference, resolve and compile the referenced group
        if let Some(ref_name) = &group.ref_name {
            return self.compile_group_ref(ref_name, group.source.as_ref());
        }

        // Get the compositor, default to sequence
        let compositor = group.compositor.unwrap_or(Compositor::Sequence);

        // Handle empty particle list. An empty sequence/all matches empty
        // content; an empty choice is unsatisfiable (§3.4.2.3).
        if group.particles.is_empty() {
            return Ok(if compositor == Compositor::Choice {
                self.builder.dead_fragment()
            } else {
                self.builder.epsilon_fragment()
            });
        }

        // Compile based on compositor type
        let mut fragment = match compositor {
            Compositor::Sequence => self.compile_sequence(&group.particles)?,
            Compositor::Choice => self.compile_choice(&group.particles)?,
            Compositor::All => self.compile_all(&group.particles, group.source.as_ref())?,
        };
        // The branch/merge epsilons this composition introduced belong to the
        // model group that caused them.
        if let Some(origin) = group.source.as_ref() {
            fragment.fill_missing_origin(origin);
        }
        Ok(fragment)
    }

    /// Compile a particle with a tracked index for resolved type lookup
    fn compile_particle_with_index(
        &mut self,
        particle: &ParticleResult,
        particle_idx: usize,
    ) -> NfaCompileResult<NfaFragment> {
        if self.content_flat_idx.is_some() {
            // When using flat element counter, skip per-level positional indexing
            return self.compile_particle_to_fragment(particle);
        }
        let saved_idx = self.current_particle_idx;
        self.current_particle_idx = Some(particle_idx);
        let result = self.compile_particle_to_fragment(particle);
        self.current_particle_idx = saved_idx;
        result
    }

    /// Compile a sequence (xs:sequence)
    fn compile_sequence(&mut self, particles: &[ParticleResult]) -> NfaCompileResult<NfaFragment> {
        if particles.is_empty() {
            return Ok(self.builder.epsilon_fragment());
        }

        // Set sibling elements for ##definedSibling expansion in wildcards
        let new_siblings = self.sibling_element_qnames(particles);
        let saved_siblings = std::mem::replace(&mut self.current_sibling_elements, new_siblings);

        let mut result = self.compile_particle_with_index(&particles[0], 0)?;
        for (i, particle) in particles[1..].iter().enumerate() {
            let frag = self.compile_particle_with_index(particle, i + 1)?;
            result = result.concat(frag);
        }

        self.current_sibling_elements = saved_siblings;
        Ok(result)
    }

    /// Compile a choice (xs:choice)
    fn compile_choice(&mut self, particles: &[ParticleResult]) -> NfaCompileResult<NfaFragment> {
        if particles.is_empty() {
            // A choice with no particles is unsatisfiable (§3.4.2.3).
            return Ok(self.builder.dead_fragment());
        }

        // Set sibling elements for ##definedSibling expansion in wildcards
        let new_siblings = self.sibling_element_qnames(particles);
        let saved_siblings = std::mem::replace(&mut self.current_sibling_elements, new_siblings);

        // A particle with minOccurs=maxOccurs=0 "maps to no component at all"
        // (§3.3.2, §3.7.2, §3.8.2, §3.10.2), so it is not a branch of the choice. Its
        // occurrence wrapper is an epsilon fragment, and alternating that in
        // would make the choice accept empty content — `choice(e1{0,0}, e2)`
        // accepted no children although `e2` is required. Such a particle is
        // still compiled, and its fragment discarded, so the flat element
        // index stays aligned with `resolved_particle_elements`. With every
        // branch gone the choice has no particles and is unsatisfiable.
        let mut result: Option<NfaFragment> = None;
        for (i, particle) in particles.iter().enumerate() {
            let frag = self.compile_particle_with_index(particle, i)?;
            if particle.max_occurs == Some(0) {
                continue;
            }
            result = Some(match result {
                Some(acc) => acc.alternate(frag),
                None => frag,
            });
        }

        self.current_sibling_elements = saved_siblings;
        Ok(result.unwrap_or_else(|| self.builder.dead_fragment()))
    }

    /// Compile an all-group (xs:all) as NFA — used as fallback for nested
    /// all-groups that cannot use `AllGroupModel` (e.g. inside a sequence
    /// or choice). Top-level all-groups (both inline and named refs) use
    /// `compile_all_group_model()` instead.
    fn compile_all(
        &mut self,
        particles: &[ParticleResult],
        source: Option<&SourceRef>,
    ) -> NfaCompileResult<NfaFragment> {
        // Validate XSD 1.0 constraints
        for particle in particles {
            if !matches!(particle.term, ParticleTerm::Element(_)) {
                return Err(NfaCompileError::invalid_all_group(source.cloned()));
            }

            if let Some(max) = particle.max_occurs {
                if max > 1 {
                    return Err(NfaCompileError::invalid_all_group(source.cloned()));
                }
            } else {
                return Err(NfaCompileError::invalid_all_group(source.cloned()));
            }
        }

        if particles.is_empty() {
            return Ok(self.builder.epsilon_fragment());
        }

        // Choice-of-all with bounded repeat: allows any order but doesn't
        // enforce "each element at most once". Named-group all-groups land
        // here; inline top-level all-groups use AllGroupModel instead.
        let mut choice = self.compile_particle_with_index(&particles[0], 0)?;
        for (i, particle) in particles[1..].iter().enumerate() {
            let frag = self.compile_particle_with_index(particle, i + 1)?;
            choice = choice.alternate(frag);
        }

        let n = particles.len() as u32;
        Ok(choice.repeat_range(0, Some(n)))
    }

    /// Compile an all-group's particles into an `AllGroupModel`.
    ///
    /// Each particle is resolved to an `AllParticle` with its `NfaTerm`,
    /// min/max occurs, and source location. Element and wildcard particles
    /// are supported directly. In XSD 1.1, group references inside all-groups
    /// are flattened per cos-all-limited constraints (the referenced group must
    /// be an all-group with minOccurs=maxOccurs=1). XSD 1.0 rejects group refs.
    fn compile_all_group_model(
        &mut self,
        particles: &[ParticleResult],
        source: Option<&SourceRef>,
    ) -> NfaCompileResult<AllGroupModel> {
        // Set sibling elements for ##definedSibling expansion in wildcards
        let new_siblings = self.sibling_element_qnames(particles);
        let saved_siblings = std::mem::replace(&mut self.current_sibling_elements, new_siblings);

        let mut all_particles = Vec::with_capacity(particles.len());

        for particle in particles {
            let term = match &particle.term {
                ParticleTerm::Element(elem) => {
                    self.build_element_term(elem, particle.source.as_ref().or(source))?
                }
                ParticleTerm::Any(wildcard) => {
                    let ns = self.wildcard_namespace_constraint(wildcard);
                    let pc = self.convert_process_contents(wildcard.process_contents);
                    let not_qnames = self.expand_not_qnames(&wildcard.not_qname);
                    NfaTerm::wildcard_with_not_qnames(ns, pc, not_qnames)
                }
                #[cfg(feature = "xsd11")]
                ParticleTerm::Group(group) => {
                    // XSD 1.0 forbids group refs inside xs:all even in an xsd11 build
                    if !self.schema_set.is_xsd11() {
                        return Err(NfaCompileError::invalid_all_group(
                            particle.source.clone().or_else(|| source.cloned()),
                        ));
                    }
                    // cos-all-limited 1.3: minOccurs = maxOccurs = 1
                    if particle.min_occurs != 1 || particle.max_occurs != Some(1) {
                        return Err(NfaCompileError::InvalidAllGroupOccurs {
                            reason: "cos-all-limited.1.3: group reference inside xs:all \
                                     must have minOccurs = maxOccurs = 1"
                                .into(),
                            location: particle.source.clone().or_else(|| source.cloned()),
                        });
                    }
                    // Must be a group reference, not an inline group.
                    if group.ref_name.is_none() {
                        return Err(NfaCompileError::invalid_all_group(
                            particle.source.clone().or_else(|| source.cloned()),
                        ));
                    }
                    // Flatten: resolve group ref, verify compositor, inline particles
                    self.flatten_all_group_ref_into(
                        group,
                        particle.source.as_ref().or(source),
                        &mut all_particles,
                    )?;
                    continue; // particles already added, skip the push below
                }
                #[cfg(not(feature = "xsd11"))]
                ParticleTerm::Group(_) => {
                    return Err(NfaCompileError::invalid_all_group(source.cloned()));
                }
            };

            let max_occurs = MaxOccurs::from_option(particle.max_occurs);
            all_particles.push(AllParticle::new(
                term,
                particle.min_occurs,
                max_occurs,
                particle.source.clone().or_else(|| source.cloned()),
            ));
        }

        self.current_sibling_elements = saved_siblings;
        Ok(AllGroupModel::new(all_particles))
    }

    /// Flatten a group reference inside an xs:all group into the parent's
    /// `all_particles` vector.
    ///
    /// **Preconditions** (checked by caller):
    /// - `group.ref_name` is `Some` (this is a group reference, not inline)
    /// - The containing particle has `minOccurs = maxOccurs = 1`
    ///
    /// This method resolves the group ref, verifies the referenced group's
    /// compositor is `All` (cos-all-limited rule 2), then recursively compiles
    /// each inner particle into the parent's `all_particles`.
    #[cfg(feature = "xsd11")]
    fn flatten_all_group_ref_into(
        &mut self,
        group: &ModelGroupDefResult,
        source: Option<&SourceRef>,
        all_particles: &mut Vec<AllParticle>,
    ) -> NfaCompileResult<()> {
        // Recursion guard
        self.check_recursion(source)?;
        self.depth += 1;

        let ref_name = group
            .ref_name
            .as_ref()
            .expect("caller checked ref_name is Some");

        // Resolve the group ref (redefine-aware)
        let group_key = self.resolve_model_group_key(ref_name).ok_or_else(|| {
            let name = crate::schema::resolver::format_resolved_qname(
                &self.schema_set.name_table,
                ref_name.namespace,
                ref_name.local_name,
            );
            NfaCompileError::unresolved_group(name, source.cloned())
        })?;

        let group_data = self
            .schema_set
            .arenas
            .get_model_group(group_key)
            .ok_or_else(|| {
                NfaCompileError::unresolved_group(
                    format!("group key {:?}", group_key),
                    source.cloned(),
                )
            })?;

        // cos-all-limited rule 2: compositor must be All
        let compositor = group_data.compositor.unwrap_or(Compositor::Sequence);
        if compositor != Compositor::All {
            self.depth -= 1;
            return Err(NfaCompileError::InvalidAllGroupContent {
                location: source.cloned(),
            });
        }

        // Save context and set up flat indexing for the referenced group
        let saved_flat_idx = self.content_flat_idx.take();
        let saved_particle_elements = std::mem::take(&mut self.resolved_particle_elements);
        let saved_types = std::mem::take(&mut self.resolved_particle_types);
        let saved_idx = self.current_particle_idx;

        self.resolved_particle_types = group_data.resolved_particle_types.clone();
        self.resolved_particle_elements = group_data.resolved_particle_elements.clone();
        self.content_flat_idx = Some(0);

        // Compile each inner particle
        let result = self.flatten_all_group_particles(&group_data.particles, source, all_particles);

        // Restore context
        self.content_flat_idx = saved_flat_idx;
        self.resolved_particle_elements = saved_particle_elements;
        self.resolved_particle_types = saved_types;
        self.current_particle_idx = saved_idx;
        self.depth -= 1;

        result
    }

    /// Compile inner particles of a referenced all-group into the parent's
    /// `all_particles` vector. Called by `flatten_all_group_ref_into`.
    #[cfg(feature = "xsd11")]
    fn flatten_all_group_particles(
        &mut self,
        particles: &[ParticleResult],
        source: Option<&SourceRef>,
        all_particles: &mut Vec<AllParticle>,
    ) -> NfaCompileResult<()> {
        for particle in particles {
            let term = match &particle.term {
                ParticleTerm::Element(elem) => {
                    self.build_element_term(elem, particle.source.as_ref().or(source))?
                }
                ParticleTerm::Any(wildcard) => {
                    let ns = self.wildcard_namespace_constraint(wildcard);
                    let pc = self.convert_process_contents(wildcard.process_contents);
                    let not_qnames = self.expand_not_qnames(&wildcard.not_qname);
                    NfaTerm::wildcard_with_not_qnames(ns, pc, not_qnames)
                }
                ParticleTerm::Group(inner_group) => {
                    // Nested group ref inside the referenced all-group — recurse
                    // cos-all-limited 1.3: minOccurs = maxOccurs = 1
                    if particle.min_occurs != 1 || particle.max_occurs != Some(1) {
                        return Err(NfaCompileError::InvalidAllGroupOccurs {
                            reason: "cos-all-limited.1.3: group reference inside xs:all \
                                     must have minOccurs = maxOccurs = 1"
                                .into(),
                            location: particle.source.clone().or_else(|| source.cloned()),
                        });
                    }
                    if inner_group.ref_name.is_none() {
                        return Err(NfaCompileError::invalid_all_group(
                            particle.source.clone().or_else(|| source.cloned()),
                        ));
                    }
                    self.flatten_all_group_ref_into(
                        inner_group,
                        particle.source.as_ref().or(source),
                        all_particles,
                    )?;
                    continue;
                }
            };

            let max_occurs = MaxOccurs::from_option(particle.max_occurs);
            all_particles.push(AllParticle::new(
                term,
                particle.min_occurs,
                max_occurs,
                particle.source.clone().or_else(|| source.cloned()),
            ));
        }
        Ok(())
    }

    /// Compile a group reference
    fn compile_group_ref(
        &mut self,
        ref_name: &QNameRef,
        source: Option<&SourceRef>,
    ) -> NfaCompileResult<NfaFragment> {
        // Check recursion depth to detect circular group references
        self.check_recursion(source)?;
        self.depth += 1;

        // Look up the referenced group (redefine-aware)
        let group_key = self.resolve_model_group_key(ref_name).ok_or_else(|| {
            let name = crate::schema::resolver::format_resolved_qname(
                &self.schema_set.name_table,
                ref_name.namespace,
                ref_name.local_name,
            );
            NfaCompileError::unresolved_group(name, source.cloned())
        })?;

        // Get the group data from arenas
        let group_data = self
            .schema_set
            .arenas
            .get_model_group(group_key)
            .ok_or_else(|| {
                NfaCompileError::unresolved_group(
                    format!("group key {:?}", group_key),
                    source.cloned(),
                )
            })?;

        // Convert ModelGroupData particles to fragments
        let result = self.compile_model_group_data(group_data, source);
        self.depth -= 1;
        result
    }

    /// Resolve a model group reference QName to a key, redirecting self-references
    /// in redefining groups to the original group to avoid infinite recursion.
    fn resolve_model_group_key(&self, ref_name: &QNameRef) -> Option<ModelGroupKey> {
        if let Some((name, ns, original_key)) = self.redefine_redirect {
            if ref_name.local_name == name && ref_name.namespace == ns {
                return Some(original_key);
            }
        }
        self.schema_set
            .lookup_model_group(ref_name.namespace, ref_name.local_name)
    }

    /// Compile from ModelGroupData (arena storage format)
    fn compile_model_group_data(
        &mut self,
        group: &ModelGroupData,
        source: Option<&SourceRef>,
    ) -> NfaCompileResult<NfaFragment> {
        let compositor = group.compositor.unwrap_or(Compositor::Sequence);

        // Empty sequence/all matches empty content; empty choice is
        // unsatisfiable (§3.4.2.3).
        if group.particles.is_empty() {
            return Ok(if compositor == Compositor::Choice {
                self.builder.dead_fragment()
            } else {
                self.builder.epsilon_fragment()
            });
        }

        // Save context and set up flat indexing for the named group
        let saved_flat_idx = self.content_flat_idx.take();
        let saved_particle_elements = std::mem::take(&mut self.resolved_particle_elements);
        let saved_types = std::mem::take(&mut self.resolved_particle_types);
        let saved_idx = self.current_particle_idx;

        // Set up redefine redirect if this is a redefining group
        let saved_redirect = self.redefine_redirect.take();
        if let (Some(original_key), Some(name)) = (group.redefine_original, group.name) {
            self.redefine_redirect = Some((name, group.target_namespace, original_key));
        }

        // Use flat-indexed fields from ModelGroupData
        self.resolved_particle_types = group.resolved_particle_types.clone();
        self.resolved_particle_elements = group.resolved_particle_elements.clone();
        // Enable flat indexing within the group
        self.content_flat_idx = Some(0);

        let mut result = match compositor {
            Compositor::Sequence => self.compile_sequence(&group.particles),
            Compositor::Choice => self.compile_choice(&group.particles),
            Compositor::All => self.compile_all(&group.particles, source),
        };
        // As above: attribute the composition's epsilons to the named group,
        // falling back to the reference site when the definition has no span.
        if let (Ok(fragment), Some(origin)) = (&mut result, group.source.as_ref().or(source)) {
            fragment.fill_missing_origin(origin);
        }

        // Restore previous context
        self.redefine_redirect = saved_redirect;
        self.content_flat_idx = saved_flat_idx;
        self.resolved_particle_elements = saved_particle_elements;
        self.resolved_particle_types = saved_types;
        self.current_particle_idx = saved_idx;
        result
    }

    /// Apply occurrence constraints to a fragment
    ///
    /// Small maxOccurs are unrolled; every larger finite value uses counted
    /// NFA transitions and is enforced exactly (no finite bound is widened).
    ///
    /// When `upa_mode` is true, bounds are capped to small values first,
    /// producing a counter-free NFA suitable for UPA analysis.
    fn apply_occurrences(
        &mut self,
        fragment: NfaFragment,
        min: u32,
        max: Option<u32>,
    ) -> NfaFragment {
        let (eff_min, eff_max) = if self.upa_mode {
            cap_for_upa(min, max)
        } else {
            (min, max)
        };
        let max_occurs = MaxOccurs::from_option(eff_max);
        apply_occurs(fragment, eff_min, max_occurs)
    }

    /// Check recursion depth
    fn check_recursion(&self, source: Option<&SourceRef>) -> NfaCompileResult<()> {
        if self.depth >= self.schema_set.recursion_bound(MAX_RECURSION_DEPTH) {
            return Err(NfaCompileError::recursion_exceeded(source.cloned()));
        }
        Ok(())
    }

    /// The `{namespace constraint}` of a wildcard particle, as a term of the
    /// content model being compiled.
    ///
    /// `##targetNamespace` and `##other` denote the target namespace of the
    /// schema document that declares the wildcard (Structures §3.10.2.2; see
    /// [`SchemaSet::wildcard_target_namespace`]). The symbolic forms are
    /// evaluated against the target namespace of the type whose content model
    /// they end up in (UPA check, instance validation), so they are kept only
    /// when that is the declaring namespace; a wildcard reached through a
    /// model group of another namespace gets the explicit constraint.
    fn wildcard_namespace_constraint(&self, wildcard: &WildcardResult) -> NamespaceConstraint {
        let declared = self
            .schema_set
            .wildcard_target_namespace(wildcard.source.as_ref(), self.target_namespace);
        if !wildcard.not_namespace.is_empty() {
            return NamespaceConstraint::Not(
                wildcard
                    .not_namespace
                    .iter()
                    .map(|t| t.resolve(declared))
                    .collect(),
            );
        }
        let constraint = match &wildcard.namespace {
            WildcardNamespace::Any => NamespaceConstraint::Any,
            WildcardNamespace::Other => NamespaceConstraint::Other,
            WildcardNamespace::TargetNamespace => NamespaceConstraint::TargetNamespace,
            WildcardNamespace::Local => NamespaceConstraint::Local,
            WildcardNamespace::List(list) => {
                NamespaceConstraint::List(list.iter().map(|t| t.resolve(declared)).collect())
            }
        };
        if declared == self.target_namespace {
            constraint
        } else {
            pin_namespace_constraint(constraint, declared)
        }
    }

    /// Convert parser ProcessContents to types ProcessContents
    fn convert_process_contents(&self, pc: ProcessContents) -> TypesProcessContents {
        match pc {
            ProcessContents::Strict => TypesProcessContents::Strict,
            ProcessContents::Lax => TypesProcessContents::Lax,
            ProcessContents::Skip => TypesProcessContents::Skip,
        }
    }

    fn effective_element_namespace(
        &self,
        elem: &ElementFrameResult,
        source: Option<&SourceRef>,
    ) -> Option<NameId> {
        self.schema_set.effective_local_element_namespace(
            elem.target_namespace,
            elem.form.as_deref(),
            source,
            self.target_namespace,
        )
    }

    /// The sibling element QNames of the group with `particles`, for the
    /// wildcards it compiles: collected only when one of them has
    /// `notQName="##definedSibling"`. Nothing else reads the list, and
    /// collecting it walks the substitution group of every element reference.
    fn sibling_element_qnames(
        &self,
        particles: &[ParticleResult],
    ) -> Vec<(Option<NameId>, NameId)> {
        if self.sibling_scope.is_none() && self.wildcard_reads_siblings(particles, 0) {
            self.collect_sibling_element_qnames(particles)
        } else {
            Vec::new()
        }
    }

    /// Does a wildcard that reads the siblings of the group with `particles`
    /// have `##definedSibling`? Those are the group's own wildcard particles
    /// and, through group references, the wildcards of the referenced groups:
    /// a group referenced from an `xs:all` is flattened into it
    /// (`flatten_all_group_ref_into`), and its wildcards are compiled with
    /// the siblings of that `xs:all`. An inline group, and a group referenced
    /// from a sequence or a choice, sets its own siblings before it compiles
    /// its wildcards; following the references there too only collects a list
    /// that is not read.
    fn wildcard_reads_siblings(&self, particles: &[ParticleResult], depth: usize) -> bool {
        if depth >= self.schema_set.recursion_bound(MAX_RECURSION_DEPTH) {
            return false;
        }
        particles.iter().any(|p| match &p.term {
            ParticleTerm::Any(wildcard) => wildcard
                .not_qname
                .iter()
                .any(|item| matches!(item, NotQNameItem::DefinedSibling)),
            ParticleTerm::Group(group) => group
                .ref_name
                .as_ref()
                .and_then(|ref_name| self.resolve_model_group_key(ref_name))
                .and_then(|key| self.schema_set.arenas.get_model_group(key))
                .is_some_and(|data| self.wildcard_reads_siblings(&data.particles, depth + 1)),
            ParticleTerm::Element(_) => false,
        })
    }

    /// Collect sibling element QNames from a particle list, using proper
    /// namespace resolution (element refs, form attribute, elementFormDefault).
    /// Used for ##definedSibling expansion. Recurses into group refs to
    /// include elements from referenced groups.
    fn collect_sibling_element_qnames(
        &self,
        particles: &[ParticleResult],
    ) -> Vec<(Option<NameId>, NameId)> {
        self.collect_sibling_element_qnames_inner(particles, 0)
    }

    fn collect_sibling_element_qnames_inner(
        &self,
        particles: &[ParticleResult],
        depth: usize,
    ) -> Vec<(Option<NameId>, NameId)> {
        // Defense-in-depth: bail on unreasonably deep nesting
        if depth >= self.schema_set.recursion_bound(MAX_RECURSION_DEPTH) {
            return Vec::new();
        }
        let mut result = SiblingNames::default();
        // A particle with minOccurs=maxOccurs=0 maps to no component, so it
        // declares no sibling element.
        for p in particles.iter().filter(|p| p.max_occurs != Some(0)) {
            match &p.term {
                ParticleTerm::Element(elem) => {
                    if let Some(ref_name) = &elem.ref_name {
                        // Element reference — use the ref's resolved QName
                        result.push((ref_name.namespace, ref_name.local_name));
                        // §3.10.6.1 ##definedSibling also excludes substitution-
                        // group members of any sibling element declaration.
                        // Local elements cannot be substitution heads (members
                        // must be globally declared per §3.3.3), so this only
                        // applies to refs.
                        if let Some(head_key) = self
                            .schema_set
                            .lookup_element(ref_name.namespace, ref_name.local_name)
                        {
                            let members = self
                                .substitution_members
                                .get_or_init(|| SubstitutionMembers::new(self.schema_set));
                            collect_substitution_members(
                                self.schema_set,
                                members,
                                head_key,
                                &mut result,
                            );
                        }
                    } else if let Some(name) = elem.name {
                        // Local element — resolve namespace through form/elementFormDefault
                        let source = p.source.as_ref().or(elem.source.as_ref());
                        let ns = self.effective_element_namespace(elem, source);
                        result.push((ns, name));
                    }
                }
                ParticleTerm::Group(group) => {
                    if let Some(ref_name) = &group.ref_name {
                        if let Some(key) = self.resolve_model_group_key(ref_name) {
                            if let Some(data) = self.schema_set.arenas.get_model_group(key) {
                                for name in self.collect_sibling_element_qnames_inner(
                                    &data.particles,
                                    depth + 1,
                                ) {
                                    result.push(name);
                                }
                            }
                        }
                    }
                }
                ParticleTerm::Any(_) => {}
            }
        }
        result.names
    }

    /// The names of the element declarations contained in the content model
    /// of `owner`, for its `##definedSibling` wildcards: those of its own
    /// particle, of every group in it, inline or referenced, and for an
    /// extension those of its base type's content model, with the members of
    /// the substitution group of each element reference.
    ///
    /// Structures §3.10.4.1, Item Valid (Wildcard), clause 3: "the expanded
    /// name of I does not ·match· any element declaration ·contained· in the
    /// content model of T, whether ·directly·, ·indirectly·, or ·implicitly·",
    /// T being the type that "contains W in its ·content model·" (clause 3.6);
    /// §3.8.1: "A model group indirectly contains the particles, groups,
    /// wildcards, and element declarations which are ·contained· by the
    /// particles it ·directly contains·." An extension's content model is a
    /// sequence of its base's and its own (§3.4.2.3.3), a restriction's is its
    /// own particle. Each group and each head is walked once.
    fn content_model_element_qnames(
        &self,
        owner: &ComplexTypeDefData,
    ) -> Vec<(Option<NameId>, NameId)> {
        let any_type = self.schema_set.any_type_key();
        let mut walk = ModelNames::default();
        let mut level = Some(owner);
        let mut depth = 0;
        while let Some(def) = level {
            if depth >= self.schema_set.recursion_bound(MAX_RECURSION_DEPTH) {
                break;
            }
            if let ComplexContentResult::Complex(content) = &def.content {
                if let Some(particle) = &content.particle {
                    self.collect_model_names(
                        std::slice::from_ref(particle),
                        def.target_namespace,
                        None,
                        &mut walk,
                        0,
                    );
                }
            }
            level = match (def.derivation_method, def.resolved_base_type) {
                (Some(DerivationMethod::Extension), Some(TypeKey::Complex(base_key)))
                    if base_key != any_type =>
                {
                    self.schema_set.arenas.complex_types.get(base_key)
                }
                _ => None,
            };
            depth += 1;
        }
        walk.names.names
    }

    /// [`content_model_element_qnames`](Self::content_model_element_qnames)
    /// for `particles`, written in a document with `target_namespace`;
    /// `redirect` is the redefinition a self-reference inside a redefining
    /// group resolves to, as [`resolve_model_group_key`](Self::resolve_model_group_key)
    /// resolves it when that group compiles.
    fn collect_model_names(
        &self,
        particles: &[ParticleResult],
        target_namespace: Option<NameId>,
        redirect: Option<(NameId, Option<NameId>, ModelGroupKey)>,
        walk: &mut ModelNames,
        depth: usize,
    ) {
        if depth >= self.schema_set.recursion_bound(MAX_RECURSION_DEPTH) {
            return;
        }
        // A particle with minOccurs=maxOccurs=0 maps to no component.
        for p in particles.iter().filter(|p| p.max_occurs != Some(0)) {
            match &p.term {
                ParticleTerm::Element(elem) => {
                    if let Some(ref_name) = &elem.ref_name {
                        walk.names
                            .push_new((ref_name.namespace, ref_name.local_name));
                        if let Some(head_key) = self
                            .schema_set
                            .lookup_element(ref_name.namespace, ref_name.local_name)
                        {
                            if walk.heads.insert(head_key) {
                                let members = self
                                    .substitution_members
                                    .get_or_init(|| SubstitutionMembers::new(self.schema_set));
                                collect_substitution_members(
                                    self.schema_set,
                                    members,
                                    head_key,
                                    &mut walk.names,
                                );
                            }
                        }
                    } else if let Some(name) = elem.name {
                        let source = p.source.as_ref().or(elem.source.as_ref());
                        let ns = self.schema_set.effective_local_element_namespace(
                            elem.target_namespace,
                            elem.form.as_deref(),
                            source,
                            target_namespace,
                        );
                        walk.names.push_new((ns, name));
                    }
                }
                ParticleTerm::Group(group) => match &group.ref_name {
                    Some(ref_name) => {
                        let key = match redirect {
                            Some((name, ns, original))
                                if ref_name.local_name == name && ref_name.namespace == ns =>
                            {
                                Some(original)
                            }
                            _ => self
                                .schema_set
                                .lookup_model_group(ref_name.namespace, ref_name.local_name),
                        };
                        let Some(key) = key else { continue };
                        if !walk.groups.insert(key) {
                            continue;
                        }
                        if let Some(data) = self.schema_set.arenas.get_model_group(key) {
                            let inner = match (data.redefine_original, data.name) {
                                (Some(original), Some(name)) => {
                                    Some((name, data.target_namespace, original))
                                }
                                _ => None,
                            };
                            self.collect_model_names(
                                &data.particles,
                                data.target_namespace,
                                inner,
                                walk,
                                depth + 1,
                            );
                        }
                    }
                    None => self.collect_model_names(
                        &group.particles,
                        target_namespace,
                        redirect,
                        walk,
                        depth + 1,
                    ),
                },
                ParticleTerm::Any(_) => {}
            }
        }
    }
}

/// The complex type a content model is compiled for, and the names of the
/// element declarations its model contains, collected the first time a
/// `##definedSibling` wildcard of the model asks for them.
struct SiblingScope<'a> {
    owner: &'a ComplexTypeDefData,
    names: std::sync::OnceLock<Vec<(Option<NameId>, NameId)>>,
}

impl<'a> SiblingScope<'a> {
    fn new(owner: &'a ComplexTypeDefData) -> std::sync::Arc<Self> {
        std::sync::Arc::new(SiblingScope {
            owner,
            names: std::sync::OnceLock::new(),
        })
    }
}

/// The state of one walk of a content model for its element names: the
/// names, and the groups and substitution group heads already walked.
#[derive(Default)]
struct ModelNames {
    names: SiblingNames,
    groups: std::collections::HashSet<ModelGroupKey, ahash::RandomState>,
    heads: std::collections::HashSet<ElementKey, ahash::RandomState>,
}

/// Element QNames gathered for `##definedSibling`, in the order found, with
/// the set of them: asking whether a name is there does not scan the list.
#[derive(Default)]
struct SiblingNames {
    names: Vec<(Option<NameId>, NameId)>,
    seen: std::collections::HashSet<(Option<NameId>, NameId), ahash::RandomState>,
}

impl SiblingNames {
    /// Appends `name`, also when it is already there.
    fn push(&mut self, name: (Option<NameId>, NameId)) {
        self.seen.insert(name);
        self.names.push(name);
    }

    /// Appends `name` unless it is already there.
    fn push_new(&mut self, name: (Option<NameId>, NameId)) {
        if self.seen.insert(name) {
            self.names.push(name);
        }
    }
}

/// Push the QNames of the members of the substitution group of `head_key`
/// that `out` does not have yet: the declarations ·substitutable· for the
/// head, abstract ones too, found along the chains of declared affiliations.
/// Used for `##definedSibling` expansion.
///
/// Structures §3.10.4.1, Item Valid (Wildcard) clause 3: "the expanded name
/// of I does not ·match· any element declaration ·contained· in the content
/// model of T, whether ·directly·, ·indirectly·, or ·implicitly·". §3.8.6.3:
/// "A list of particles implicitly contains an element declaration if and
/// only if a member of the list contains that element declaration in its
/// ·substitution group·", and §3.3.6.4: "An element declaration is in the
/// substitution group of HEAD if and only if it is ·substitutable· for HEAD"
/// — Substitution Group OK (Transitive), §3.3.6.3: "2.1 H.{disallowed
/// substitutions} does not contain substitution", and by 2.3 no
/// {derivation method} from H's type to M's is in H.{disallowed
/// substitutions}, H's type's {prohibited substitutions}, or those of "any
/// intermediate declared {type definition}s". That is the test the
/// substitution group map with abstract members makes
/// (`build_substitution_group_map_with_abstract`, the schema-time notion that
/// Unique Particle Attribution and EDC use), made here for the heads a
/// wildcard reads only. Each member is judged against the head, so the walk
/// goes on below a member that is not substitutable, as the map's does.
///
/// `members` gives the direct members of each head, so the walk costs the
/// members it visits. Scanning every element declaration for each of them,
/// and the output list for each name, took time quadratic in the size of the
/// group — with a group of thousands of members, most of a schema's
/// compilation.
fn collect_substitution_members(
    schema_set: &SchemaSet,
    members: &SubstitutionMembers,
    head_key: ElementKey,
    out: &mut SiblingNames,
) {
    // Resolve through ref to get the canonical head decl.
    let head_key = schema_set
        .arenas
        .elements
        .get(head_key)
        .and_then(|e| e.resolved_ref)
        .unwrap_or(head_key);
    let Some(head) = schema_set.arenas.elements.get(head_key) else {
        return;
    };
    // Clause 2.1: a head that blocks substitution has no other member.
    let (head_block, _) = effective_element_constraints(schema_set, head);
    if head_block.contains_substitution() {
        return;
    }
    let head_type = head.resolved_type;
    // Clause 2.3, (1) and (2); (3) depends on the member's type.
    let head_exclude = derivation_exclusions(
        head_block | head_type_prohibited_substitutions(schema_set, head_type),
        DerivationSet::empty(),
    );
    let mut visited = std::collections::HashSet::new();
    let mut stack = vec![head_key];
    while let Some(current) = stack.pop() {
        if !visited.insert(current) {
            continue;
        }
        for &member_key in members.direct(current) {
            let Some(member) = schema_set.arenas.elements.get(member_key) else {
                continue;
            };
            if let Some(name) = member.name {
                let exclude = head_exclude
                    | intermediate_prohibited_substitutions(
                        schema_set,
                        head_type,
                        member.resolved_type,
                    );
                if is_substitutable(schema_set, head_type, exclude, member.resolved_type) {
                    out.push_new((member.target_namespace, name));
                }
            }
            stack.push(member_key);
        }
    }
}

/// Cap occurrence bounds for UPA checking.
///
/// UPA ambiguity is structural: it arises at iteration boundaries.
/// `maxOccurs=2` is sufficient to expose any boundary ambiguity.
/// This follows the approach used by Xerces-J, Saxon, and .NET.
///
/// See Sperberg-McQueen (2005): for determinism testing, `F{n,m}` can be
/// replaced with `F{min(n,1), min(m,2)}` without affecting the result.
#[cfg_attr(test, allow(dead_code))]
pub(super) fn cap_for_upa(min: u32, max: Option<u32>) -> (u32, Option<u32>) {
    match (min, max) {
        // Dead particle: maxOccurs=0 means the particle is absent
        (0, Some(0)) => (0, Some(0)),
        // Already simple: no capping needed
        (m, Some(1)) if m <= 1 => (m, Some(1)),
        // Exact repeat (min == max > 1): cap to {2, 2}
        (m, Some(mx)) if m == mx && m > 1 => (2, Some(2)),
        // Optional with repetition: preserve optionality + iteration boundary
        (0, _) => (0, Some(2)),
        // Required with repetition: cap to {1, 2}
        (_, _) => (min.min(1), Some(2)),
    }
}

/// Compile a particle to an NFA table (convenience function)
pub fn compile_particle(
    schema_set: &SchemaSet,
    particle: &ParticleResult,
    target_namespace: Option<NameId>,
) -> NfaCompileResult<NfaTable> {
    let mut ctx = CompileContext::new(schema_set, target_namespace);
    ctx.compile_particle(particle)
}

/// Compile a model group to an NFA table (convenience function)
pub fn compile_model_group(
    schema_set: &SchemaSet,
    group: &ModelGroupDefResult,
    target_namespace: Option<NameId>,
) -> NfaCompileResult<NfaTable> {
    let mut ctx = CompileContext::new(schema_set, target_namespace);
    ctx.compile_model_group(group)
}

/// Detect an inline `xs:all` at the top level of a particle.
///
/// Returns the all-group's particles and source if the particle's term is a
/// group with `compositor == All` and no `ref_name` (i.e., an inline definition,
/// not a named model group reference).
pub(crate) fn is_top_level_all_group(
    particle: &ParticleResult,
) -> Option<(&[ParticleResult], Option<&SourceRef>)> {
    if let ParticleTerm::Group(group) = &particle.term {
        if group.compositor == Some(Compositor::All) && group.ref_name.is_none() {
            return Some((&group.particles, group.source.as_ref()));
        }
    }
    None
}

/// Whether `particle` has minOccurs = maxOccurs = 0 — an `<element>`, `<group
/// ref>`, `<all>`, `<choice>`, `<sequence>` or `<any>` that "corresponds to no
/// component at all" (Structures §3.3.2, §3.7.2, §3.8.2, §3.10.2; XSD 1.0
/// alike).
pub(crate) fn is_zero_occurrence(particle: &ParticleResult) -> bool {
    particle.min_occurs == 0 && particle.max_occurs == Some(0)
}

/// Detect a named model group reference at the top level that resolves to
/// an `xs:all` group.
///
/// Returns the resolved [`ModelGroupData`] when the particle's term is a
/// group with a `ref_name` and the referenced definition has
/// `compositor == All`.
pub(crate) fn resolve_top_level_all_group_ref<'a>(
    particle: &ParticleResult,
    schema_set: &'a SchemaSet,
) -> Option<&'a ModelGroupData> {
    if let ParticleTerm::Group(group) = &particle.term {
        let ref_name = group.ref_name.as_ref()?;
        let group_key = schema_set.lookup_model_group(ref_name.namespace, ref_name.local_name)?;
        let group_data = schema_set.arenas.get_model_group(group_key)?;
        if group_data.compositor == Some(Compositor::All) {
            return Some(group_data);
        }
    }
    None
}

/// Validate the outer occurrence constraints on a particle whose term is an all-group.
///
/// XSD 1.0 (cos-all-limited.2): minOccurs must be 0 or 1, maxOccurs must be 1.
/// XSD 1.1 (All Group Limited, §3.8.6.2 clause 1.2: "the {term} property of a
/// Particle with {max occurs} = 1 which is the {particle} of the {content
/// type} of a complex type definition"; §3.8.2 `<all maxOccurs = (0 | 1)>`):
/// maxOccurs must not exceed 1. minOccurs > maxOccurs is always invalid.
pub(crate) fn validate_outer_all_group_occurs(
    particle: &ParticleResult,
    xsd_version: XsdVersion,
) -> NfaCompileResult<()> {
    let min = particle.min_occurs;
    let max = particle.max_occurs; // Option<u32>, None means unbounded

    // A reference with minOccurs = maxOccurs = 0 "maps to no component at
    // all" (§3.7.2, both versions): it is no all-group particle. (An inline
    // <xs:all> is bound by §3.8.2's own minOccurs / maxOccurs: XSD 1.0 allows
    // only maxOccurs="1".)
    if is_zero_occurrence(particle)
        && matches!(&particle.term, ParticleTerm::Group(group) if group.ref_name.is_some())
    {
        return Ok(());
    }

    // XSD 1.0 specific constraints (check first for more specific error messages)
    if xsd_version == XsdVersion::V1_0 {
        if min > 1 {
            return Err(NfaCompileError::InvalidAllGroupOccurs {
                reason: format!(
                    "cos-all-limited.2: minOccurs must be 0 or 1 for xs:all group, found {}",
                    min
                ),
                location: particle.source.clone(),
            });
        }
        match max {
            Some(1) => {} // OK
            Some(n) => {
                return Err(NfaCompileError::InvalidAllGroupOccurs {
                    reason: format!(
                        "cos-all-limited.2: maxOccurs must be 1 for xs:all group, found {}",
                        n
                    ),
                    location: particle.source.clone(),
                });
            }
            None => {
                return Err(NfaCompileError::InvalidAllGroupOccurs {
                    reason: "cos-all-limited.2: maxOccurs='unbounded' not allowed for xs:all group"
                        .to_string(),
                    location: particle.source.clone(),
                });
            }
        }
    } else if max.is_none_or(|n| n > 1) {
        return Err(NfaCompileError::InvalidAllGroupOccurs {
            reason: format!(
                "cos-all-limited.1.2: an xs:all group that is the particle of a content type \
                 must have maxOccurs 0 or 1, found {}",
                max.map_or_else(|| "unbounded".to_string(), |n| n.to_string())
            ),
            location: particle.source.clone(),
        });
    }

    // Universal: minOccurs > maxOccurs is always invalid
    if let Some(max_val) = max {
        if min > max_val {
            return Err(NfaCompileError::InvalidOccurrence {
                min,
                max: max_val,
                location: particle.source.clone(),
            });
        }
    }

    Ok(())
}

/// Compile the base type's all-group model for an extension type.
///
/// If the extension's resolved base type is a complex type whose content model
/// compiles to an `AllGroup`, returns the `AllGroupModel`. Otherwise returns `None`.
///
/// `upa_mode` is the mode of the compilation that asked for the base, and must
/// be passed through rather than defaulted: UPA analysis compiles the whole
/// content model with bounds capped by [`cap_for_upa`] (Sperberg-McQueen 2005
/// — for determinism testing `F{n,m}` can be replaced by `F{min(n,1),
/// min(m,2)}`), which keeps the automaton counter-free so the closure-based
/// analysis can run on it. Compiling one half of the same model uncapped
/// breaks that uniformity, and does the expensive counted construction for a
/// result the UPA check then discards.
#[cfg(feature = "xsd11")]
fn compile_base_all_group(
    base: &mut LazyBase<'_>,
    type_def: &ComplexTypeDefData,
) -> NfaCompileResult<Option<AllGroupModel>> {
    let Some(base_type_def) = base.def() else {
        return Ok(None);
    };
    if !matches!(base.get()?, ContentModelMatcher::AllGroup(_)) {
        return Ok(None);
    }
    let ContentModelMatcher::AllGroup(mut model) = base.take()? else {
        unreachable!("checked above");
    };
    if base_type_def.target_namespace != type_def.target_namespace {
        pin_all_group_namespaces(&mut model, base_type_def.target_namespace);
    }
    Ok(Some(model))
}

/// The content model of an extension's base type, compiled once, when it
/// is first needed: each of the matchers below may look at it, and an
/// extension chain compiled once per look would cost time exponential in
/// its length.
struct LazyBase<'a> {
    schema_set: &'a SchemaSet,
    base: Option<&'a ComplexTypeDefData>,
    upa_mode: bool,
    /// The extension's sibling scope: the base's wildcards are compiled for
    /// the extension's content model, which contains them.
    scope: std::sync::Arc<SiblingScope<'a>>,
    compiled: Option<NfaCompileResult<ContentModelMatcher>>,
}

impl<'a> LazyBase<'a> {
    fn new(
        schema_set: &'a SchemaSet,
        type_def: &ComplexTypeDefData,
        upa_mode: bool,
        scope: std::sync::Arc<SiblingScope<'a>>,
    ) -> Self {
        let base = match type_def.resolved_base_type {
            Some(TypeKey::Complex(key)) => schema_set.arenas.complex_types.get(key),
            _ => None,
        };
        LazyBase {
            schema_set,
            base,
            upa_mode,
            scope,
            compiled: None,
        }
    }

    /// The base type, when it is a complex type.
    fn def(&self) -> Option<&'a ComplexTypeDefData> {
        self.base
    }

    fn compile(&mut self) {
        if self.compiled.is_none() {
            let base = self.base.expect("a complex base type");
            self.compiled = Some(compile_content_model_matcher_impl(
                self.schema_set,
                base,
                self.upa_mode,
                Some(self.scope.clone()),
            ));
        }
    }

    /// The base type's content model (compiled on first use).
    #[cfg_attr(not(feature = "xsd11"), allow(dead_code))]
    fn get(&mut self) -> NfaCompileResult<&ContentModelMatcher> {
        self.compile();
        match self.compiled.as_ref().expect("compiled") {
            Ok(matcher) => Ok(matcher),
            Err(e) => Err(e.clone()),
        }
    }

    /// The base type's content model, moved out (compiled again if asked
    /// for after that).
    fn take(&mut self) -> NfaCompileResult<ContentModelMatcher> {
        self.compile();
        self.compiled.take().expect("compiled")
    }
}

/// The explicit form of a symbolic `##other` / `##targetNamespace`
/// constraint whose wildcard is declared in a schema document with target
/// namespace `declared` (Structures §3.10.2.2: `##other` is "not" with the
/// namespaces ·absent· and the target namespace, if present). Other
/// constraints are returned unchanged.
fn pin_namespace_constraint(
    constraint: NamespaceConstraint,
    declared: Option<NameId>,
) -> NamespaceConstraint {
    match constraint {
        NamespaceConstraint::Other => match declared {
            Some(ns) => NamespaceConstraint::Not(vec![Some(ns), None]),
            None => NamespaceConstraint::Not(vec![None]),
        },
        NamespaceConstraint::TargetNamespace => NamespaceConstraint::List(vec![declared]),
        other => other,
    }
}

/// Make every symbolic `##other` / `##targetNamespace` wildcard constraint of
/// a matcher compiled for a type of target namespace `declared` explicit.
///
/// The symbolic forms are evaluated against the namespace of the type that
/// owns the content model; a base type's matcher embedded in the content
/// model of an extension in another namespace must keep the base's meaning
/// (a wildcard's namespaces are fixed by its own schema document,
/// Structures §3.10.2.2).
fn pin_wildcard_namespaces(matcher: &mut ContentModelMatcher, declared: Option<NameId>) {
    match matcher {
        ContentModelMatcher::Nfa(table) => pin_table_namespaces(table, declared),
        ContentModelMatcher::AllGroup(model) => pin_all_group_namespaces(model, declared),
        ContentModelMatcher::WithOpenContent { nfa, wildcard, .. } => {
            pin_table_namespaces(nfa, declared);
            if let Some(wildcard) = wildcard {
                pin_constraint(&mut wildcard.namespace_constraint, declared);
            }
        }
    }
}

/// [`pin_wildcard_namespaces`] for an all-group model.
fn pin_all_group_namespaces(model: &mut AllGroupModel, declared: Option<NameId>) {
    for particle in &mut model.particles {
        pin_term(&mut particle.term, declared);
    }
    if let Some(open_content) = model.open_content.as_mut() {
        pin_constraint(&mut open_content.namespace_constraint, declared);
    }
}

fn pin_table_namespaces(table: &mut NfaTable, declared: Option<NameId>) {
    for state in &mut table.states {
        if let Some(term) = state.term.as_mut() {
            pin_term(term, declared);
        }
    }
}

fn pin_term(term: &mut NfaTerm, declared: Option<NameId>) {
    if let NfaTerm::Wildcard {
        namespace_constraint,
        ..
    } = term
    {
        pin_constraint(namespace_constraint, declared);
    }
}

fn pin_constraint(constraint: &mut NamespaceConstraint, declared: Option<NameId>) {
    if matches!(
        constraint,
        NamespaceConstraint::Other | NamespaceConstraint::TargetNamespace
    ) {
        *constraint = pin_namespace_constraint(std::mem::take(constraint), declared);
    }
}

/// Convert an `AllGroupModel` into an NFA table for concatenation with
/// extension content. Each particle becomes a choice alternative wrapped
/// in repeat(0, max_occurs).
fn all_group_to_nfa(model: &AllGroupModel) -> NfaTable {
    let builder = FragmentBuilder::new();
    if model.particles.is_empty() {
        return fragment_to_table(builder.epsilon_fragment());
    }

    let fragments: Vec<NfaFragment> = model
        .particles
        .iter()
        .map(|p| {
            let frag = builder.single_term(p.term.clone(), p.source.clone());
            let max = match p.max_occurs {
                MaxOccurs::Bounded(n) => Some(n),
                MaxOccurs::Unbounded => None,
            };
            apply_occurs(frag, p.min_occurs, MaxOccurs::from_option(max))
        })
        .collect();

    let mut choice = fragments.into_iter().reduce(|a, b| a.alternate(b)).unwrap();
    let n = model.particles.len() as u32;
    choice = choice.repeat_range(0, Some(n));

    fragment_to_table(choice)
}

/// Build the content-model matcher for a complex type whose top-level
/// particle resolves (via `resolve_top_level_all_group_ref`) to a named
/// `xs:all` group. Validates outer occurrence constraints, sets up the
/// redefine redirect when applicable, compiles the all-group's particles,
/// and attaches open content.
fn compile_top_level_all_group_ref_matcher(
    ctx: &mut CompileContext<'_>,
    schema_set: &SchemaSet,
    type_def: &ComplexTypeDefData,
    particle: &ParticleResult,
    group_data: &ModelGroupData,
) -> NfaCompileResult<ContentModelMatcher> {
    // No component (§3.7.2): the content is empty.
    if is_zero_occurrence(particle) {
        return Ok(attach_own_open_content(
            schema_set,
            type_def,
            ContentModelMatcher::Nfa(empty_nfa()),
        ));
    }
    validate_outer_all_group_occurs(particle, schema_set.xsd_version)?;
    ctx.resolved_particle_types = group_data.resolved_particle_types.clone();
    ctx.resolved_particle_elements = group_data.resolved_particle_elements.clone();
    ctx.content_flat_idx = Some(0);
    // Self-references inside the all-group resolve to the original group,
    // not back to the redefining group.
    if let (Some(original_key), Some(name)) = (group_data.redefine_original, group_data.name) {
        ctx.redefine_redirect = Some((name, group_data.target_namespace, original_key));
    }
    let mut model =
        ctx.compile_all_group_model(&group_data.particles, group_data.source.as_ref())?;
    if particle.min_occurs == 0 {
        model.outer_optional = true;
    }
    let base_matcher = ContentModelMatcher::AllGroup(model);
    let open_content = resolve_open_content(schema_set, type_def);
    Ok(attach_open_content(schema_set, base_matcher, open_content))
}

/// Compile a complex type's content model into a matcher, applying open content defaults.
pub fn compile_content_model_matcher(
    schema_set: &SchemaSet,
    type_def: &ComplexTypeDefData,
) -> NfaCompileResult<ContentModelMatcher> {
    compile_content_model_matcher_impl(schema_set, type_def, false, None)
}

/// Compile a content model with capped occurrence bounds for UPA checking.
///
/// All `maxOccurs` values are reduced to at most 2 before NFA construction,
/// producing a counter-free NFA suitable for epsilon-closure-based UPA analysis.
/// This is the standard approach used by Xerces-J, Saxon, and .NET.
pub fn compile_content_model_for_upa(
    schema_set: &SchemaSet,
    type_def: &ComplexTypeDefData,
) -> NfaCompileResult<ContentModelMatcher> {
    compile_content_model_matcher_impl(schema_set, type_def, true, None)
}

/// Resolve a complex type's own open content (declared or default) and attach
/// it to an already-built matcher.
fn attach_own_open_content(
    schema_set: &SchemaSet,
    type_def: &ComplexTypeDefData,
    matcher: ContentModelMatcher,
) -> ContentModelMatcher {
    let open_content = resolve_open_content(schema_set, type_def);
    attach_open_content(schema_set, matcher, open_content)
}

/// Try the all-group path for a non-extension type whose top-level particle is
/// an inline `xs:all`, or a named group reference resolving to one. Returns
/// `None` when the shape doesn't apply, leaving the caller to fall through.
fn compile_all_group_matcher(
    ctx: &mut CompileContext<'_>,
    schema_set: &SchemaSet,
    type_def: &ComplexTypeDefData,
    is_extension: bool,
) -> NfaCompileResult<Option<ContentModelMatcher>> {
    if is_extension {
        return Ok(None);
    }
    let ComplexContentResult::Complex(def) = &type_def.content else {
        return Ok(None);
    };
    let Some(particle) = def.particle.as_ref() else {
        return Ok(None);
    };

    if let Some((all_particles, all_source)) = is_top_level_all_group(particle) {
        validate_outer_all_group_occurs(particle, schema_set.xsd_version)?;
        // `<xs:all minOccurs="0" maxOccurs="0">` (XSD 1.1, §3.8.2: "unless
        // minOccurs=maxOccurs=0, in which case the item corresponds to no
        // component at all"): the content is empty.
        if is_zero_occurrence(particle) {
            return Ok(Some(attach_own_open_content(
                schema_set,
                type_def,
                ContentModelMatcher::Nfa(empty_nfa()),
            )));
        }
        ctx.resolved_particle_types = type_def.resolved_content_particle_types.to_vec();
        ctx.resolved_particle_elements = type_def.resolved_content_particle_elements.to_vec();
        ctx.content_flat_idx = Some(0);
        let mut model = ctx.compile_all_group_model(all_particles, all_source)?;
        if particle.min_occurs == 0 {
            model.outer_optional = true;
        }
        let base_matcher = ContentModelMatcher::AllGroup(model);

        return Ok(Some(attach_own_open_content(
            schema_set,
            type_def,
            base_matcher,
        )));
    }

    // Named group ref resolving to all-group
    if let Some(group_data) = resolve_top_level_all_group_ref(particle, schema_set) {
        return Ok(Some(compile_top_level_all_group_ref_matcher(
            ctx, schema_set, type_def, particle, group_data,
        )?));
    }

    Ok(None)
}

/// XSD 1.1: extension from an all-group base type — produce the all-group
/// `{content type}` the specification prescribes instead of the lossy NFA
/// conversion. Returns `None` when the base type does not compile to an
/// all-group, leaving the caller to fall through to the standard NFA path.
///
/// Structures §3.4.2.3.3 clause 4.2.3 enumerates every `{particle}` an
/// extension of an all-group base can have, and each case is either a single
/// all group or a schema error — never an "all group plus something else"
/// composite, which is why there is no composite matcher:
///
/// * 4.2.3.1 "If the {term} of the ·base particle· has {compositor} all and
///   the ·explicit content· is empty, then the ·base particle·." — the base
///   all-group, unchanged.
/// * 4.2.3.2 "If the {term} of the ·base particle· has {compositor} all and
///   the {term} of the ·effective content· also has {compositor} all, then a
///   Particle whose properties are as follows: {min occurs} the {min occurs}
///   of the ·effective content·. {max occurs} 1 {term} a model group whose
///   {compositor} is all and whose {particles} are the {particles} of the
///   {term} of the ·base particle· followed by the {particles} of the {term}
///   of the ·effective content·." — one merged all group.
/// * 4.2.3.3 "otherwise … {term} a model group whose {compositor} is sequence
///   and whose {particles} are the ·base particle· followed by the ·effective
///   content·." — this nests the base's all group inside a sequence, which
///   All Group Limited (§3.8.6.2) clause 1 forbids: an all group "appears
///   only as" 1.1 "the {model group} property of a model group definition",
///   1.2 "the {term} property of a Particle with {max occurs} = 1 which is
///   the {particle} of the {content type} of a complex type definition", or
///   1.3 "the {term} property of a Particle P with {min occurs} = {max
///   occurs} = 1, where P is among the {particles} of a Model Group whose
///   {compositor} is all". A sequence member is none of the three, so the
///   schema is in error and the case below rejects it.
#[cfg(feature = "xsd11")]
fn compile_all_group_extension_matcher(
    schema_set: &SchemaSet,
    type_def: &ComplexTypeDefData,
    is_extension: bool,
    upa_mode: bool,
    base: &mut LazyBase<'_>,
) -> NfaCompileResult<Option<ContentModelMatcher>> {
    if !is_extension || !schema_set.is_xsd11() {
        return Ok(None);
    }
    let Some(base_all_model) = compile_base_all_group(base, type_def)? else {
        return Ok(None);
    };

    let open_content = resolve_open_content(schema_set, type_def);

    // Determine what the extension adds — nothing for a particle with
    // minOccurs = maxOccurs = 0 (no component, §3.7.2 / §3.8.2; its explicit
    // content is empty, §3.4.2.3.3 clause 2.1.4).
    let own_particle = match &type_def.content {
        ComplexContentResult::Complex(def) => def.particle.as_ref(),
        _ => None,
    }
    .filter(|particle| !is_zero_occurrence(particle));

    match own_particle {
        None => {
            // Extension adds only attributes — return base AllGroup directly.
            // (The caller takes an extension whose explicit content is empty
            // before it asks here; this arm keeps the function whole.)
            let matcher = ContentModelMatcher::AllGroup(base_all_model);
            Ok(Some(attach_open_content(schema_set, matcher, open_content)))
        }
        Some(particle) => {
            // The extension's own particle is an all group: inline, or a
            // reference to a named one (§3.4.2.3.3 clause 2.2: "the particle
            // corresponding to the <all>, <choice>, <group> or <sequence>
            // among the [children]" — a <group> particle's {term} is the
            // referenced group's model group).
            let ext_all = match is_top_level_all_group(particle) {
                Some((ext_particles, ext_source)) => Some((ext_particles, ext_source, None)),
                None => resolve_top_level_all_group_ref(particle, schema_set).map(|group| {
                    (
                        group.particles.as_slice(),
                        group.source.as_ref(),
                        Some(group),
                    )
                }),
            };

            // An empty all group in the base is no all-group particle: the
            // base's explicit content is empty (clause 2.1.2), so its
            // particle is the empty sequence of a mixed type (clause 3.1.1)
            // or of open content (clause 6.2) — an extension that is not
            // an all group follows it in a sequence (clause 4.2.3.3), and
            // one that is would be an all group inside a sequence. (A base
            // with {variety} empty never gets here: clause 4.2.1.)
            if base_all_model.particles.is_empty() {
                if ext_all.is_none() {
                    return Ok(None);
                }
                return Err(NfaCompileError::InvalidAllGroupOccurs {
                    reason: "cos-all-limited.1: the base type's content is an empty \
                             sequence (mixed or open content), so an extension by an xs:all \
                             group would place it inside a sequence (Structures \
                             §3.4.2.3.3 clause 4.2.3.3)"
                        .to_string(),
                    location: particle.source.clone(),
                });
            }

            if let Some((ext_particles, ext_source, group)) = ext_all {
                // §3.4.2.3 / cos-ct-extends: when both base and extension
                // are all-groups, their outer {min occurs} must match.
                let base_outer_optional = base_all_model.outer_optional;
                let ext_outer_optional = particle.min_occurs == 0;
                if base_outer_optional != ext_outer_optional {
                    return Err(NfaCompileError::InvalidAllGroupOccurs {
                        reason: format!(
                            "cos-ct-extends: when extending an xs:all base with an xs:all, \
                             the outer minOccurs must match (base minOccurs={}, \
                             extension minOccurs={})",
                            if base_outer_optional { 0 } else { 1 },
                            particle.min_occurs,
                        ),
                        location: particle.source.clone().or_else(|| ext_source.cloned()),
                    });
                }
                validate_outer_all_group_occurs(particle, schema_set.xsd_version)?;

                let mut ctx = if upa_mode {
                    CompileContext::new_for_upa(schema_set, type_def.target_namespace)
                } else {
                    CompileContext::new(schema_set, type_def.target_namespace)
                };
                ctx.sibling_scope = Some(base.scope.clone());
                match group {
                    // Clause 4.2.3.2 with a referenced group: its particles
                    // are resolved on the group definition.
                    Some(group_data) => {
                        ctx.resolved_particle_types = group_data.resolved_particle_types.clone();
                        ctx.resolved_particle_elements =
                            group_data.resolved_particle_elements.clone();
                        if let (Some(original_key), Some(name)) =
                            (group_data.redefine_original, group_data.name)
                        {
                            ctx.redefine_redirect =
                                Some((name, group_data.target_namespace, original_key));
                        }
                    }
                    None => {
                        ctx.resolved_particle_types =
                            type_def.resolved_content_particle_types.to_vec();
                        ctx.resolved_particle_elements =
                            type_def.resolved_content_particle_elements.to_vec();
                    }
                }
                ctx.content_flat_idx = Some(0);
                let ext_model = ctx.compile_all_group_model(ext_particles, ext_source)?;

                let merged_outer_optional = base_outer_optional && ext_outer_optional;
                let mut merged_particles = base_all_model.particles;
                merged_particles.extend(ext_model.particles);
                let mut merged = AllGroupModel::new(merged_particles);
                merged.outer_optional = merged_outer_optional;
                let matcher = ContentModelMatcher::AllGroup(merged);
                return Ok(Some(attach_open_content(schema_set, matcher, open_content)));
            }

            // Extension is a sequence, a choice or a reference to one —
            // clause 4.2.3.3 puts the base's all group in a sequence, which
            // All Group Limited (§3.8.6.2) clause 1 forbids.
            Err(NfaCompileError::InvalidAllGroupOccurs {
                reason: "cos-all-limited.1: an extension of a type whose content is an \
                         xs:all group must add an xs:all group or nothing (Structures \
                         §3.4.2.3.3 clause 4.2.3)"
                    .to_string(),
                location: particle.source.clone(),
            })
        }
    }
}

/// Standard NFA path (sequences, choices, named group refs, extensions):
/// compile the type's own particle, prepend the base type's content model for
/// extensions, and attach the effective open content.
fn compile_nfa_matcher(
    ctx: &mut CompileContext<'_>,
    schema_set: &SchemaSet,
    type_def: &ComplexTypeDefData,
    is_extension: bool,
    own: bool,
    base: &mut LazyBase<'_>,
) -> NfaCompileResult<ContentModelMatcher> {
    let own_nfa = match &type_def.content {
        ComplexContentResult::Complex(def) if own => match &def.particle {
            Some(particle) => {
                ctx.resolved_particle_types = type_def.resolved_content_particle_types.to_vec();
                ctx.resolved_particle_elements =
                    type_def.resolved_content_particle_elements.to_vec();
                ctx.content_flat_idx = Some(0);
                Some(ctx.compile_particle(particle)?)
            }
            None => None,
        },
        ComplexContentResult::Complex(_)
        | ComplexContentResult::Empty
        | ComplexContentResult::Simple(_) => None,
    };

    // For extensions, prepend the base type's content model. Capture base's effective
    // OC for §3.4.2.3 clause 6 inheritance/union on XSD 1.1.
    #[cfg(feature = "xsd11")]
    let mut inherited_oc: Option<OpenContent> = None;
    #[cfg(feature = "xsd11")]
    let mut base_target_ns: Option<NameId> = None;

    let base_nfa = if is_extension {
        if let Some(base_type_def) = base.def() {
            #[cfg(feature = "xsd11")]
            {
                base_target_ns = base_type_def.target_namespace;
            }
            let mut base_matcher = base.take()?;
            if base_type_def.target_namespace != type_def.target_namespace {
                pin_wildcard_namespaces(&mut base_matcher, base_type_def.target_namespace);
            }
            match base_matcher {
                ContentModelMatcher::Nfa(nfa) => Some(nfa),
                ContentModelMatcher::WithOpenContent {
                    nfa,
                    mode,
                    wildcard,
                } => {
                    #[cfg(feature = "xsd11")]
                    {
                        inherited_oc = Some(OpenContent {
                            mode,
                            wildcard,
                            source: None,
                        });
                    }
                    #[cfg(not(feature = "xsd11"))]
                    let _ = (mode, wildcard);
                    Some(nfa)
                }
                ContentModelMatcher::AllGroup(ref model) => {
                    if own_nfa.is_none() {
                        // Extension adds only attributes — base AllGroup already carries its OC;
                        // attach_open_content(AllGroup, None) preserves it.
                        return Ok(attach_own_open_content(schema_set, type_def, base_matcher));
                    }
                    // The extension has content of its own after an all-group
                    // base: a sequence of the two. The derivation checks
                    // refuse that for a base all group with particles (All
                    // Group Limited, both versions) and the XSD 1.1 merge is
                    // compiled above, so the group converted here is an
                    // empty one (a mixed or open `<xs:all/>` base), which the
                    // conversion keeps exactly.
                    Some(all_group_to_nfa(model))
                }
            }
        } else {
            None
        }
    } else {
        None
    };

    let effective_nfa = match (base_nfa, own_nfa) {
        (Some(base), Some(own)) => base.concat(own),
        (Some(base), None) => base,
        (None, Some(own)) => own,
        (None, None) => empty_nfa(),
    };

    let base_matcher = ContentModelMatcher::Nfa(effective_nfa);

    // §3.4.2.3 clause 6 (inherit + union) for XSD 1.1 extensions; simple resolve otherwise.
    #[cfg(feature = "xsd11")]
    let open_content = if schema_set.is_xsd11() && is_extension {
        effective_open_content_for_extension(
            schema_set,
            type_def,
            base_target_ns,
            inherited_oc.as_ref(),
        )
    } else {
        resolve_open_content(schema_set, type_def)
    };
    #[cfg(not(feature = "xsd11"))]
    let open_content = resolve_open_content(schema_set, type_def);

    Ok(attach_open_content(schema_set, base_matcher, open_content))
}

/// `scope` is the sibling scope of the extension whose base `type_def` is;
/// `None` compiles `type_def`'s content model for itself.
fn compile_content_model_matcher_impl<'a>(
    schema_set: &'a SchemaSet,
    type_def: &'a ComplexTypeDefData,
    upa_mode: bool,
    scope: Option<std::sync::Arc<SiblingScope<'a>>>,
) -> NfaCompileResult<ContentModelMatcher> {
    let target_namespace = type_def.target_namespace;
    let mut ctx = if upa_mode {
        CompileContext::new_for_upa(schema_set, target_namespace)
    } else {
        CompileContext::new(schema_set, target_namespace)
    };
    let scope = scope.unwrap_or_else(|| SiblingScope::new(type_def));
    ctx.sibling_scope = Some(scope.clone());
    let is_extension = matches!(
        type_def.derivation_method,
        Some(DerivationMethod::Extension)
    );

    let mut base = LazyBase::new(schema_set, type_def, upa_mode, scope);

    // Try the all-group path for non-extension types with an inline xs:all
    if let Some(matcher) = compile_all_group_matcher(&mut ctx, schema_set, type_def, is_extension)?
    {
        return Ok(matcher);
    }

    // XSD 1.0: the extension's content type as §3.4.2 decides it
    // (`schema::content_type`, the determination the derivation checks use):
    // clause 3.2.2, a base whose content type is empty (`<xs:all/>`,
    // `<xs:sequence/>`, `<xs:choice minOccurs="0"/>`, no content, W3C mgZ003,
    // mgO007), leaves the extension's own effective content, compiled as a
    // restriction's would be, so an all group there (inline or referenced) is
    // the content type's {particle} (All Group Limited clause 1.2) and gets the
    // strict all-group matcher; clause 3.2.1, an empty effective content
    // (also a particle with minOccurs = maxOccurs = 0), keeps the base's
    // content type; clause 3.2.3 is the sequence of the two, where the
    // derivation check has refused an all group on either side.
    if is_extension && schema_set.is_xsd10() {
        use crate::schema::content_type::{xsd10_extension, Xsd10Extension};
        return match xsd10_extension(schema_set, type_def) {
            Xsd10Extension::OwnContent => {
                match compile_all_group_matcher(&mut ctx, schema_set, type_def, false)? {
                    Some(matcher) => Ok(matcher),
                    None => {
                        compile_nfa_matcher(&mut ctx, schema_set, type_def, false, true, &mut base)
                    }
                }
            }
            Xsd10Extension::BaseContent => {
                // The extension's own particle is no particle of its content
                // type, but it is compiled all the same, so that errors in it
                // (an unresolved group reference) are reported as before.
                check_unused_own_particle(&mut ctx, type_def)?;
                compile_nfa_matcher(&mut ctx, schema_set, type_def, true, false, &mut base)
            }
            Xsd10Extension::Sequence => {
                compile_nfa_matcher(&mut ctx, schema_set, type_def, true, true, &mut base)
            }
        };
    }

    // XSD 1.1: an extension of a base whose {content type} has {variety}
    // empty takes its own content as a restriction would: Structures 1.1
    // §3.4.2.3.3 clause "4.2.1 If the {base type definition} is a simple type
    // definition or is a complex type definition whose {content
    // type}.{variety} = empty or simple, then a Content Type as per clause
    // 4.1.1 and clause 4.1.2 above". An all group there — inline or
    // referenced — is the {particle} of the content type (All Group Limited
    // clause 1.2), not a member of a sequence after the base's (empty)
    // particle.
    if is_extension && extends_empty_content(schema_set, type_def) {
        if let Some(matcher) = compile_all_group_matcher(&mut ctx, schema_set, type_def, false)? {
            return Ok(matcher);
        }
        return compile_nfa_matcher(&mut ctx, schema_set, type_def, false, true, &mut base);
    }

    // XSD 1.1: an extension whose ·explicit content· is empty has its base's
    // content model. Structures 1.1 §3.4.2.3.3: the explicit content is empty
    // when "2.1.1 There is no <group>, <all>, <choice> or <sequence> among the
    // [children]; 2.1.2 There is an <all> or <sequence> among the [children]
    // with no [children] of its own excluding <annotation>; 2.1.3 There is
    // among the [children] a <choice> element whose minOccurs [attribute] has
    // the ·actual value· 0 and which has no [children] of its own except for
    // <annotation>; 2.1.4 The <group>, <all>, <choice> or <sequence> element
    // among the [children] has a maxOccurs [attribute] with an ·actual value·
    // of 0". Then "4.2.2 If the {base type definition} is a complex type
    // definition whose {content type}.{variety} = element-only or mixed and
    // the ·effective content· is empty, then {base type definition}.{content
    // type}"; for a mixed extension the effective content is an empty
    // sequence (clause 3.1.1), and the particle is the ·base particle· itself
    // over an all group (clause 4.2.3.1) or a sequence of it and that empty
    // sequence (clause 4.2.3.3): the base's content model in every case.
    //
    // The decision reads the extension's content, not whether a particle
    // was kept: one with maxOccurs="0" stays in the type when a declaration
    // in it has yet to be checked (a `default`, a `fixed`, a group
    // reference). Taking it for content of the extension would send an
    // all-group base through the general matcher, which keeps none of an all
    // group's constraints. The kept particle is still compiled, for its
    // errors only and as a type's own content is: an all group (inline or
    // referenced) by the all-group path, which checks its occurrence range
    // and leaves one that occurs zero times alone, anything else as a
    // particle.
    if is_extension && type_def.content.is_empty() {
        if compile_all_group_matcher(&mut ctx, schema_set, type_def, false)?.is_none() {
            check_unused_own_particle(&mut ctx, type_def)?;
        }
        return compile_nfa_matcher(&mut ctx, schema_set, type_def, true, false, &mut base);
    }

    // XSD 1.1: extension from an all-group base type — produce the all-group
    // §3.4.2.3.3 clause 4.2.3 prescribes instead of the lossy NFA conversion.
    #[cfg(feature = "xsd11")]
    if let Some(matcher) = compile_all_group_extension_matcher(
        schema_set,
        type_def,
        is_extension,
        upa_mode,
        &mut base,
    )? {
        return Ok(matcher);
    }

    // Standard NFA path (sequences, choices, named group refs, extensions)
    compile_nfa_matcher(
        &mut ctx,
        schema_set,
        type_def,
        is_extension,
        true,
        &mut base,
    )
}

/// Compile the own particle of an extension whose content type holds none of
/// it (its explicit content is empty: `maxOccurs="0"`, a compositor without
/// children), for the errors the compilation reports: an unresolved group
/// reference, an occurrence range with minOccurs above maxOccurs. The
/// result is not part of the content model.
fn check_unused_own_particle(
    ctx: &mut CompileContext<'_>,
    type_def: &ComplexTypeDefData,
) -> NfaCompileResult<()> {
    if let ComplexContentResult::Complex(def) = &type_def.content {
        if let Some(particle) = &def.particle {
            ctx.resolved_particle_types = type_def.resolved_content_particle_types.to_vec();
            ctx.resolved_particle_elements = type_def.resolved_content_particle_elements.to_vec();
            ctx.content_flat_idx = Some(0);
            ctx.compile_particle(particle)?;
        }
    }
    Ok(())
}

/// Whether `type_def`'s {base type definition} is a complex type whose
/// {content type} has {variety} empty — no particle, and neither mixed nor
/// widened by open content (`determine_content_type`; in XSD 1.1 an `<all>`
/// or `<sequence>` without children, Structures 1.1 §3.4.2.3.3 clause 2.1.2,
/// is no particle either).
fn extends_empty_content(schema_set: &SchemaSet, type_def: &ComplexTypeDefData) -> bool {
    let Some(TypeKey::Complex(base_key)) = type_def.resolved_base_type else {
        return false;
    };
    schema_set
        .arenas
        .complex_types
        .get(base_key)
        .is_some_and(|base| {
            crate::validation::runtime::determine_content_type(schema_set, base)
                == crate::validation::info::ContentType::Empty
        })
}

/// §3.4.2.3 clauses 5–6: effective open content for an XSD 1.1 extension type.
#[cfg(feature = "xsd11")]
fn effective_open_content_for_extension(
    schema_set: &SchemaSet,
    type_def: &ComplexTypeDefData,
    base_target_ns: Option<NameId>,
    inherited: Option<&OpenContent>,
) -> Option<OpenContent> {
    let own_oc = resolve_open_content(schema_set, type_def);
    match own_oc {
        // Clause 6.1: own OC absent or mode="none" → inherit base OC.
        None => inherited.cloned(),
        // Clause 6.2: union wildcards with base OC.
        Some(own) => {
            let Some(base_oc) = inherited else {
                return Some(own);
            };
            let derived_target_ns = type_def.target_namespace;
            let unioned_wildcard = match (own.wildcard.as_ref(), base_oc.wildcard.as_ref()) {
                (Some(own_wc), Some(base_wc)) => Some(wildcard_ref_union(
                    base_wc,
                    base_target_ns,
                    own_wc,
                    derived_target_ns,
                )),
                (Some(own_wc), None) => Some(own_wc.clone()),
                (None, Some(base_wc)) => Some(base_wc.clone()),
                (None, None) => None,
            };
            Some(OpenContent {
                mode: own.mode,
                wildcard: unioned_wildcard,
                source: own.source,
            })
        }
    }
}

/// §3.10.6.3 cos-aw-union on `WildcardRef`.
#[cfg(feature = "xsd11")]
fn wildcard_ref_union(
    base: &WildcardRef,
    base_target_ns: Option<NameId>,
    derived: &WildcardRef,
    derived_target_ns: Option<NameId>,
) -> WildcardRef {
    let c1 = expand_ns_constraint(&base.namespace_constraint, base_target_ns);
    let c2 = expand_ns_constraint(&derived.namespace_constraint, derived_target_ns);
    let union_ns = namespace_constraint_union(c1, c2);

    let process_contents =
        less_restrictive_process_contents(base.process_contents, derived.process_contents);

    // notQName union: exclusion requires both sides to exclude.
    let not_qnames: Vec<_> = base
        .not_qnames
        .iter()
        .filter(|q| derived.not_qnames.contains(q))
        .cloned()
        .collect();

    WildcardRef {
        namespace_constraint: union_ns,
        process_contents,
        not_qnames,
        has_defined_sibling: false,
        source: derived.source.clone(),
    }
}

/// Expand token-form namespace constraints (Other/TargetNamespace/Local) to explicit sets.
#[cfg(feature = "xsd11")]
fn expand_ns_constraint(
    nc: &NamespaceConstraint,
    target_ns: Option<NameId>,
) -> NamespaceConstraint {
    match nc {
        NamespaceConstraint::Other => NamespaceConstraint::Not(vec![target_ns, None]),
        NamespaceConstraint::TargetNamespace => NamespaceConstraint::List(vec![target_ns]),
        NamespaceConstraint::Local => NamespaceConstraint::List(vec![None]),
        other => other.clone(),
    }
}

/// §3.10.6.3 set union. Callers must pre-expand token forms via `expand_ns_constraint`.
#[cfg(feature = "xsd11")]
fn namespace_constraint_union(
    c1: NamespaceConstraint,
    c2: NamespaceConstraint,
) -> NamespaceConstraint {
    match (c1, c2) {
        // Any ∪ X = Any
        (NamespaceConstraint::Any, _) | (_, NamespaceConstraint::Any) => NamespaceConstraint::Any,
        // Not(E1) ∪ Not(E2) = Not(E1 ∩ E2)
        (NamespaceConstraint::Not(e1), NamespaceConstraint::Not(e2)) => {
            let intersection: Vec<_> = e1.iter().filter(|x| e2.contains(x)).cloned().collect();
            if intersection.is_empty() {
                NamespaceConstraint::Any
            } else {
                NamespaceConstraint::Not(intersection)
            }
        }
        // Not(E) ∪ Pos(S) = Not(E \ S)  [and symmetric]
        (NamespaceConstraint::Not(e), NamespaceConstraint::List(s))
        | (NamespaceConstraint::List(s), NamespaceConstraint::Not(e)) => {
            let diff: Vec<_> = e.into_iter().filter(|x| !s.contains(x)).collect();
            if diff.is_empty() {
                NamespaceConstraint::Any
            } else {
                NamespaceConstraint::Not(diff)
            }
        }
        // Pos(S1) ∪ Pos(S2) = Pos(S1 ∪ S2)
        (NamespaceConstraint::List(mut a), NamespaceConstraint::List(b)) => {
            for x in b {
                if !a.contains(&x) {
                    a.push(x);
                }
            }
            NamespaceConstraint::List(a)
        }
        // Token forms should be pre-expanded; widen to Any defensively.
        (
            NamespaceConstraint::Other
            | NamespaceConstraint::TargetNamespace
            | NamespaceConstraint::Local,
            _,
        )
        | (
            _,
            NamespaceConstraint::Other
            | NamespaceConstraint::TargetNamespace
            | NamespaceConstraint::Local,
        ) => NamespaceConstraint::Any,
    }
}

/// Return the less-restrictive of two processContents values (skip > lax > strict).
#[cfg(feature = "xsd11")]
fn less_restrictive_process_contents(
    a: TypesProcessContents,
    b: TypesProcessContents,
) -> TypesProcessContents {
    match (a, b) {
        (TypesProcessContents::Skip, _) | (_, TypesProcessContents::Skip) => {
            TypesProcessContents::Skip
        }
        (TypesProcessContents::Lax, _) | (_, TypesProcessContents::Lax) => {
            TypesProcessContents::Lax
        }
        _ => TypesProcessContents::Strict,
    }
}

fn empty_nfa() -> NfaTable {
    let builder = FragmentBuilder::new();
    fragment_to_table(builder.epsilon_fragment())
}

fn attach_open_content(
    schema_set: &SchemaSet,
    matcher: ContentModelMatcher,
    open_content: Option<OpenContent>,
) -> ContentModelMatcher {
    let open_content = match open_content {
        Some(open_content) => open_content,
        None => return matcher,
    };

    match matcher {
        ContentModelMatcher::Nfa(nfa) => {
            let wildcard = open_content.wildcard.map(|mut w| {
                if w.has_defined_sibling {
                    w.not_qnames
                        .extend(collect_nfa_element_qnames(schema_set, &nfa));
                    w.has_defined_sibling = false;
                }
                w
            });
            ContentModelMatcher::WithOpenContent {
                nfa,
                mode: open_content.mode,
                wildcard,
            }
        }
        ContentModelMatcher::AllGroup(mut model) => {
            if let Some(mut wildcard_ref) = open_content.wildcard {
                if wildcard_ref.has_defined_sibling {
                    wildcard_ref
                        .not_qnames
                        .extend(collect_all_group_element_qnames(schema_set, &model));
                    wildcard_ref.has_defined_sibling = false;
                }
                let mode = match open_content.mode {
                    TypesOpenContentMode::Interleave => AllGroupOpenContentMode::Interleave,
                    TypesOpenContentMode::Suffix => AllGroupOpenContentMode::Suffix,
                    TypesOpenContentMode::None => AllGroupOpenContentMode::None,
                };
                model.open_content = Some(OpenContentWildcard {
                    namespace_constraint: wildcard_ref.namespace_constraint,
                    process_contents: wildcard_ref.process_contents,
                    mode,
                    not_qnames: wildcard_ref.not_qnames,
                });
            }
            ContentModelMatcher::AllGroup(model)
        }
        other => other,
    }
}

fn resolve_open_content(
    schema_set: &SchemaSet,
    type_def: &ComplexTypeDefData,
) -> Option<OpenContent> {
    let content = &type_def.content;
    let explicit = type_def.open_content.as_ref();
    let source = type_def.source.as_ref();
    if !schema_set.is_xsd11() {
        return None;
    }

    if let Some(explicit) = explicit {
        let target_namespace = source
            .and_then(|s| schema_set.documents.get(s.doc_id as usize))
            .and_then(|d| d.target_namespace);
        return open_content_from_result(explicit, schema_set, target_namespace);
    }

    if !matches!(
        content,
        ComplexContentResult::Complex(_) | ComplexContentResult::Empty
    ) {
        return None;
    }

    // Use defaults_doc() so components that were moved into an xs:override
    // read the overridden schema document's <xs:defaultOpenContent> — per
    // §4.2.5 and the saxon open043 test ("For types defined within xs:override,
    // the relevant defaultOpenContent is the one in the overridden schema
    // document").  For non-override components defaults_doc() == doc_id so
    // normal parsing is unchanged.
    let doc = source.and_then(|s| schema_set.documents.get(s.defaults_doc() as usize));
    let default = doc.and_then(|d| d.default_open_content.as_ref())?;

    // §3.4.2.3 step 5.2.2: defaultOpenContent only applies to a type whose
    // explicit content type variety = empty when appliesToEmpty=true.
    // "Variety = empty" requires *both* an empty explicit content (step 2)
    // AND effective mixed = false (step 3.1.2). When mixed=true, an empty
    // explicit content promotes to a non-empty mixed content type, so
    // appliesToEmpty=false should still attach the OC.
    if !default.applies_to_empty && type_def.explicit_content_type_is_empty(schema_set) {
        return None;
    }

    open_content_from_default(default, schema_set)
}

fn open_content_from_result(
    result: &OpenContentResult,
    schema_set: &SchemaSet,
    target_namespace: Option<NameId>,
) -> Option<OpenContent> {
    let mode: TypesOpenContentMode = result.mode.into();
    if matches!(mode, TypesOpenContentMode::None) {
        return None;
    }

    Some(OpenContent {
        mode,
        wildcard: result
            .wildcard
            .as_ref()
            .map(|w| wildcard_ref_from_result(w, schema_set, target_namespace)),
        source: result.source.clone(),
    })
}

fn open_content_from_default(
    default: &DefaultOpenContent,
    schema_set: &SchemaSet,
) -> Option<OpenContent> {
    let mode: TypesOpenContentMode = default.mode.into();
    if matches!(mode, TypesOpenContentMode::None) {
        return None;
    }

    Some(OpenContent {
        mode,
        wildcard: default
            .wildcard
            .as_ref()
            .map(|w| wildcard_ref_from_default(w, schema_set)),
        source: default.source.clone(),
    })
}

/// Expand all globally declared element QNames from the schema set.
fn expand_defined_element_qnames(schema_set: &SchemaSet) -> Vec<(Option<NameId>, NameId)> {
    schema_set
        .namespaces
        .iter()
        .flat_map(|(ns, table)| table.elements.keys().map(move |name| (*ns, *name)))
        .collect()
}

/// Collect all element QNames from an NFA content model (for ##definedSibling
/// expansion). Includes substitution-group members of each declared element.
fn collect_nfa_element_qnames(
    schema_set: &SchemaSet,
    nfa: &NfaTable,
) -> Vec<(Option<NameId>, NameId)> {
    let terms = nfa.states.iter().filter_map(|state| state.term.as_ref());
    collect_term_element_qnames(schema_set, terms)
}

/// Collect all element QNames from an all-group model (for ##definedSibling
/// expansion). Includes substitution-group members of each declared element.
fn collect_all_group_element_qnames(
    schema_set: &SchemaSet,
    model: &AllGroupModel,
) -> Vec<(Option<NameId>, NameId)> {
    collect_term_element_qnames(schema_set, model.particles.iter().map(|p| &p.term))
}

/// The QNames of the element terms among `terms` and of the members of
/// their substitution groups, each once.
fn collect_term_element_qnames<'t>(
    schema_set: &SchemaSet,
    terms: impl Iterator<Item = &'t NfaTerm>,
) -> Vec<(Option<NameId>, NameId)> {
    let mut result = SiblingNames::default();
    let mut members: Option<SubstitutionMembers> = None;
    for term in terms {
        if let NfaTerm::Element {
            namespace,
            name,
            element_key,
            ..
        } = term
        {
            result.push_new((*namespace, *name));
            if let Some(head_key) = element_key {
                let members = members.get_or_insert_with(|| SubstitutionMembers::new(schema_set));
                collect_substitution_members(schema_set, members, *head_key, &mut result);
            }
        }
    }
    result.names
}

fn wildcard_ref_from_result(
    wildcard: &WildcardResult,
    schema_set: &SchemaSet,
    target_namespace: Option<NameId>,
) -> WildcardRef {
    let mut namespace_constraint = match &wildcard.namespace {
        WildcardNamespace::Any => NamespaceConstraint::Any,
        WildcardNamespace::Other => NamespaceConstraint::Other,
        WildcardNamespace::TargetNamespace => NamespaceConstraint::TargetNamespace,
        WildcardNamespace::Local => NamespaceConstraint::Local,
        WildcardNamespace::List(list) => {
            NamespaceConstraint::List(list.iter().map(|t| t.resolve(target_namespace)).collect())
        }
    };

    // Override with notNamespace if present
    if !wildcard.not_namespace.is_empty() {
        let excluded: Vec<Option<NameId>> = wildcard
            .not_namespace
            .iter()
            .map(|t| t.resolve(target_namespace))
            .collect();
        namespace_constraint = NamespaceConstraint::Not(excluded);
    }

    // Expand notQName — resolve ##defined to concrete QNames using schema_set
    let mut not_qnames: Vec<(Option<NameId>, NameId)> = Vec::new();
    let mut has_defined_sibling = false;
    for item in &wildcard.not_qname {
        match item {
            NotQNameItem::QName {
                namespace,
                local_name,
            } => {
                not_qnames.push((*namespace, *local_name));
            }
            NotQNameItem::Defined => {
                not_qnames.extend(expand_defined_element_qnames(schema_set));
            }
            NotQNameItem::DefinedSibling => {
                // Defer: sibling context not yet available for open content wildcards.
                // Resolved in attach_open_content when siblings are known.
                has_defined_sibling = true;
            }
        }
    }

    let process_contents = match wildcard.process_contents {
        ProcessContents::Strict => TypesProcessContents::Strict,
        ProcessContents::Lax => TypesProcessContents::Lax,
        ProcessContents::Skip => TypesProcessContents::Skip,
    };

    WildcardRef {
        namespace_constraint,
        process_contents,
        not_qnames,
        has_defined_sibling,
        source: wildcard.source.clone(),
    }
}

fn wildcard_ref_from_default(wildcard: &ElementWildcard, schema_set: &SchemaSet) -> WildcardRef {
    let namespace_constraint = match &wildcard.namespace_constraint {
        SchemaNamespaceConstraint::Any => NamespaceConstraint::Any,
        SchemaNamespaceConstraint::Other => NamespaceConstraint::Other,
        SchemaNamespaceConstraint::Enumeration(list) => NamespaceConstraint::List(list.clone()),
        SchemaNamespaceConstraint::Not(excluded) => NamespaceConstraint::Not(excluded.clone()),
    };

    // Expand not_qnames from ElementWildcard — resolve ##defined using schema_set
    let mut not_qnames: Vec<(Option<NameId>, NameId)> = Vec::new();
    let mut has_defined_sibling = false;
    for item in &wildcard.not_qnames {
        match item {
            crate::schema::wildcard::QNameDisallowed::QName {
                namespace,
                local_name,
            } => {
                not_qnames.push((*namespace, *local_name));
            }
            crate::schema::wildcard::QNameDisallowed::Defined => {
                not_qnames.extend(expand_defined_element_qnames(schema_set));
            }
            crate::schema::wildcard::QNameDisallowed::DefinedSibling => {
                // Defer: sibling context not yet available for open content wildcards.
                // Resolved in attach_open_content when siblings are known.
                has_defined_sibling = true;
            }
        }
    }

    WildcardRef {
        namespace_constraint,
        process_contents: wildcard.process_contents,
        not_qnames,
        has_defined_sibling,
        source: wildcard.source.clone(),
    }
}

#[cfg(test)]
#[path = "compile_tests.rs"]
mod tests;
