//! Conservative transfer primitives for D03.3. The CFG adapter selects these
//! operations only for supported syntax; the worklist belongs to D03.4.

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::sync::Arc;

use super::{
    Aliases, BindingFacts, BindingId, Constant, DefinitionId, Evidence, FactError,
    MAX_FACT_ENTRIES, MAX_ORIGINS, Origins, PropertyOrigin, State,
};

const MAX_LITERAL_BYTES: usize = 4_096;

/// Syntactic literals, not resolved Rust types or evaluated expressions.
/// Keep integer suffixes distinct and do not fold arithmetic or coercions.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(in crate::dataflow) enum Literal {
    Bool(bool),
    Char(char),
    Byte(u8),
    String(Arc<str>),
    Integer(Arc<str>, Arc<str>),
}

impl Literal {
    pub(in crate::dataflow) fn from_expr(mut expr: &syn::Expr) -> Option<Self> {
        for _ in 0..128 {
            match expr {
                syn::Expr::Paren(value) if value.attrs.is_empty() => expr = &value.expr,
                syn::Expr::Group(value) if value.attrs.is_empty() => expr = &value.expr,
                syn::Expr::Lit(value) if value.attrs.is_empty() => {
                    return match &value.lit {
                        syn::Lit::Bool(value) => Some(Self::Bool(value.value)),
                        syn::Lit::Char(value) => Some(Self::Char(value.value())),
                        syn::Lit::Byte(value) => Some(Self::Byte(value.value())),
                        syn::Lit::Str(value) => {
                            let text = value.value();
                            (text.len() <= MAX_LITERAL_BYTES).then(|| Self::String(Arc::from(text)))
                        }
                        syn::Lit::Int(value) => {
                            let digits = value.base10_digits();
                            let suffix = value.suffix();
                            (digits.len().saturating_add(suffix.len()) <= MAX_LITERAL_BYTES)
                                .then(|| Self::Integer(Arc::from(digits), Arc::from(suffix)))
                        }
                        _ => None,
                    };
                }
                _ => return None,
            }
        }
        None
    }
}

/// A replacement generates a new definition. Source value copies retain
/// syntactic literal and may evidence, never a must proof for the new ID.
/// A shared or mutable reference describes a place, not its stored value.
#[derive(Clone)]
pub(in crate::dataflow) enum Value {
    Unknown,
    /// Consumer-classified fresh result. No literal, alias or Must proof.
    Independent,
    Literal(Literal),
    Local(BindingId),
    Borrow {
        target: BindingId,
        mutable: bool,
    },
    CloneCandidate(BindingId),
}

pub(in crate::dataflow) enum Effect<'a> {
    /// The caller has bounded all possible directly affected places.
    Places(&'a [BindingId]),
    /// A mutation through a reference, or an escaping/call argument.
    #[cfg(test)]
    Through(BindingId),
    /// Unsupported effects whose affected set cannot be established.
    Unknown,
    /// Remove a lexical local. Any aliases to it become unknown.
    ScopeExit(BindingId),
}

impl<P: Clone + Ord> BindingFacts<Literal, P> {
    #[cfg(test)]
    pub(in crate::dataflow) fn aliases(&self) -> &Aliases {
        &self.aliases
    }

    fn weaken(&mut self) {
        self.origins = self.origins.join(&Origins::unknown());
        self.constant = Constant::Unknown;
        self.aliases = Aliases::Unknown;
        for evidence in self.properties.values_mut() {
            if *evidence == Evidence::Must {
                *evidence = Evidence::May;
            }
        }
    }

    fn transferred(
        &self,
        definition: DefinitionId,
        clone_candidate: bool,
    ) -> Result<Self, FactError> {
        let mut result = Self::new(
            if clone_candidate || self.origins.has_unknown() {
                Origins::definition(definition).join(&Origins::unknown())
            } else {
                Origins::definition(definition)
            },
            if clone_candidate {
                Constant::Unknown
            } else {
                self.constant.clone()
            },
        );
        if !clone_candidate {
            result.aliases = self.aliases.clone();
        }
        result.possible_aliases = self.possible_aliases.clone();
        // Possible positive evidence survives a transfer conservatively. It
        // is still keyed to its original proof; no new proof is synthesized.
        result.retain_possible(self)?;
        Ok(result)
    }

    fn retain_possible(&mut self, source: &Self) -> Result<(), FactError> {
        for ((origin, property), evidence) in &source.properties {
            if *evidence != Evidence::None {
                self.set_property_bounded(
                    *origin,
                    property.clone(),
                    Evidence::May,
                    MAX_FACT_ENTRIES,
                )?;
            }
        }
        Ok(())
    }
}

impl<P: Clone + Ord> State<Literal, P> {
    /// Apply a whole-binding replacement atomically. Snapshot RHS facts
    /// before the destination is changed (including self-assignment).
    #[cfg(test)]
    pub(in crate::dataflow) fn assign(
        &mut self,
        binding: BindingId,
        definition: DefinitionId,
        value: Value,
    ) -> Result<(), FactError> {
        self.assign_with_property(binding, definition, value, None)
    }

    /// Attach a rule-classified RHS candidate to this exact definition.
    /// Classification is syntactic: it never installs Must or bypasses the
    /// existing conservative effects of an unknown replacement.
    pub(in crate::dataflow) fn assign_with_property(
        &mut self,
        binding: BindingId,
        definition: DefinitionId,
        value: Value,
        property: Option<P>,
    ) -> Result<(), FactError> {
        if !self.is_reachable() {
            return Ok(());
        }
        let mut next = self.clone();
        let opaque_replacement = matches!(&value, Value::Unknown | Value::CloneCandidate(_));
        let mut facts = match value {
            Value::Unknown | Value::Independent => BindingFacts::new(
                Origins::definition(definition).join(&Origins::unknown()),
                Constant::Unknown,
            ),
            Value::Literal(literal) => {
                let mut facts =
                    BindingFacts::new(Origins::definition(definition), Constant::Known(literal));
                facts.aliases = Aliases::none();
                facts
            }
            Value::Local(source) => self
                .get(source)
                .unwrap_or_else(BindingFacts::unknown)
                .transferred(definition, false)?,
            Value::CloneCandidate(source) => {
                // Arbitrary clone implementations may mutate/escape their
                // receiver. Do not treat spelling as a pure copy contract.
                let facts = self
                    .get(source)
                    .unwrap_or_else(BindingFacts::unknown)
                    .transferred(definition, true)?;
                next.effect(Effect::Unknown)?;
                facts
            }
            Value::Borrow { target, mutable } => {
                if mutable {
                    next.effect(Effect::Places(&[target]))?;
                }
                let mut facts =
                    BindingFacts::new(Origins::definition(definition), Constant::Unknown);
                facts.aliases = Aliases::local(target);
                facts.possible_aliases.insert(target);
                if let Some(source) = self.facts.as_ref().and_then(|entries| entries.get(&target)) {
                    facts.retain_possible(source)?;
                }
                facts
            }
        };
        // With an opaque RHS there is no supported strong reset of value
        // evidence. Any tracked local may contribute to the result. Retain
        // positive candidates as May (never Must); fail atomically if the
        // union exceeds the bounded property domain.
        if opaque_replacement && let Some(entries) = &self.facts {
            for source in entries.values() {
                facts.retain_possible(source)?;
            }
        }
        // A self-referential alias cannot be established from syntax alone.
        if matches!(&facts.aliases, Aliases::Local(targets) if targets.contains(&binding)) {
            facts.aliases = Aliases::Unknown;
        }
        facts.possible_aliases.remove(&binding);
        // A missing sparse entry is unknown, not proof that the place has
        // no observers. Apply the same kill on both sides of a join.
        next.invalidate(&[binding], false)?;
        if let Some(property) = property {
            facts.set_evidence(definition, property, Evidence::May)?;
        }
        next.replace(binding, facts)?;
        *self = next;
        Ok(())
    }

    /// Add positive evidence to a receiver and its possible local reference
    /// component. The source is snapshotted before any destination changes.
    /// Unknown references are not evidence for arbitrary additional targets;
    /// ordinary opaque invalidation still follows this candidate operation.
    pub(in crate::dataflow) fn append_candidate<E: From<FactError>>(
        &mut self,
        binding: BindingId,
        source: Option<BindingId>,
        site: usize,
        property: Option<P>,
        charge: &mut impl FnMut(usize) -> Result<(), E>,
    ) -> Result<(), E> {
        let Some(entries) = &self.facts else {
            return Ok(());
        };
        charge(8 * (self.entries() + 4))?;
        let source = source.and_then(|id| entries.get(&id)).cloned();
        if property.is_none()
            && source
                .as_ref()
                .is_none_or(|facts| facts.properties.is_empty())
        {
            return Ok(());
        }
        let mut links: BTreeMap<BindingId, Vec<BindingId>> = BTreeMap::new();
        for (&from, facts) in entries {
            for &to in &facts.possible_aliases {
                if entries.contains_key(&to) {
                    links.entry(from).or_default().push(to);
                    links.entry(to).or_default().push(from);
                }
            }
        }
        let mut affected = BTreeSet::from([binding]);
        let mut pending = VecDeque::from([binding]);
        while let Some(current) = pending.pop_front() {
            if let Some(neighbors) = links.get(&current) {
                for &target in neighbors {
                    charge(1)?;
                    if !affected.contains(&target) {
                        if affected.len() >= MAX_ORIGINS {
                            return Err(FactError::Entries.into());
                        }
                        affected.insert(target);
                        pending.push_back(target);
                    }
                }
            }
        }
        let mut next = self.clone();
        for target in affected {
            charge(8 * (next.entries() + 4))?;
            let Some(mut facts) = next.get(target) else {
                continue;
            };
            if let Some(source) = &source {
                facts.retain_possible(source)?;
            }
            if let Some(property) = &property {
                facts.set_property_bounded(
                    PropertyOrigin::Mutation(site),
                    property.clone(),
                    Evidence::May,
                    MAX_FACT_ENTRIES,
                )?;
            }
            facts.weaken();
            next.replace(target, facts)?;
        }
        *self = next;
        Ok(())
    }

    /// Clear only this consumer's positive value properties on a directly
    /// selected local. The caller must establish the reset contract; neither
    /// possible aliases nor a method name alone authorize this operation.
    /// Keep uncertain origins and reference facts, and do not reset observers.
    pub(in crate::dataflow) fn reset_properties(
        &mut self,
        binding: BindingId,
    ) -> Result<(), FactError> {
        let Some(mut facts) = self.get(binding) else {
            return Ok(());
        };
        facts.weaken();
        facts.properties.clear();
        self.replace(binding, facts)
    }

    /// Apply a mutation/escape without claiming absence of a hazard.
    /// Unknown targets widen all tracked facts; known places only affect
    /// their connected local aliases plus unknown potential observers.
    pub(in crate::dataflow) fn effect(&mut self, effect: Effect<'_>) -> Result<(), FactError> {
        if !self.is_reachable() {
            return Ok(());
        }
        let mut next = self.clone();
        match effect {
            Effect::Places(places) => next.invalidate(places, false)?,
            #[cfg(test)]
            Effect::Through(binding) => match self.referenced_places(binding) {
                Some(targets) => next.invalidate(&targets, false)?,
                None => next.invalidate(&[], true)?,
            },
            Effect::Unknown => next.invalidate(&[], true)?,
            Effect::ScopeExit(binding) => {
                // A sparse missing entry does not exclude an alias to that
                // place, so invalidate possible observers even in that case.
                next.invalidate(&[binding], false)?;
                next.replace(binding, BindingFacts::unknown())?;
                // Binding IDs are lexical. Do not carry a reference edge to
                // a departed place into a later iteration of the same scope.
                let observers: Vec<_> = next
                    .facts
                    .as_ref()
                    .into_iter()
                    .flat_map(|facts| {
                        facts.iter().filter_map(|(&id, value)| {
                            value.possible_aliases.contains(&binding).then_some(id)
                        })
                    })
                    .collect();
                for observer in observers {
                    if let Some(mut value) = next.get(observer) {
                        value.possible_aliases.remove(&binding);
                        next.replace(observer, value)?;
                    }
                }
            }
        }
        *self = next;
        Ok(())
    }

    // Build a bounded reverse alias index from existing sparse entries.
    // Visit each connected local once. Unknown observers may be affected
    // by any seed, and their dependents must also be weakened. Otherwise
    // widening an alias at a join could restore a stale dependent proof.
    // The solver meters these bounded scans and snapshots.
    fn invalidate(&mut self, seeds: &[BindingId], all: bool) -> Result<(), FactError> {
        let Some(facts) = &self.facts else {
            return Ok(());
        };
        if !all && seeds.is_empty() {
            return Ok(());
        }
        let mut reverse: BTreeMap<BindingId, Vec<BindingId>> = BTreeMap::new();
        let mut affected = BTreeSet::new();
        for (&binding, value) in facts {
            match &value.aliases {
                Aliases::Unknown => {
                    affected.insert(binding);
                }
                Aliases::Local(targets) => {
                    for &target in targets {
                        reverse.entry(target).or_default().push(binding);
                    }
                }
            }
        }
        if all {
            affected.extend(facts.keys().copied());
        } else {
            // A referenced place missing from the sparse map is also
            // unknown. Seed it so aliases through it cannot retain proof
            // just because its own non-default facts disappeared.
            affected.extend(
                reverse
                    .keys()
                    .filter(|key| !facts.contains_key(*key))
                    .copied(),
            );
            let mut visited = BTreeSet::new();
            let mut pending = VecDeque::new();
            for &seed in seeds.iter().chain(affected.iter()) {
                if visited.insert(seed) {
                    pending.push_back(seed);
                }
            }
            while let Some(binding) = pending.pop_front() {
                affected.insert(binding);
                if let Some(aliases) = reverse.get(&binding) {
                    for &alias in aliases {
                        if visited.insert(alias) {
                            pending.push_back(alias);
                        }
                    }
                }
            }
        }
        for binding in affected {
            if let Some(mut value) = self.get(binding) {
                value.weaken();
                self.replace(binding, value)?;
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dataflow::bindings::{Bindings, Limits, Resolution};

    type Flow = State<Literal, &'static str>;

    fn locals() -> [BindingId; 3] {
        let mut table = Bindings::new(Limits::default());
        ["x", "y", "z"].map(|name| {
            let ident = syn::parse_str(name).unwrap();
            table.declare_ident(&ident, false).unwrap();
            let Resolution::Local(binding) = table.resolve(&ident) else {
                panic!("binding");
            };
            binding
        })
    }

    fn text(value: &str) -> Literal {
        Literal::String(Arc::from(value))
    }

    fn put(flow: &mut Flow, binding: BindingId, id: usize, value: &str) {
        flow.assign(binding, DefinitionId(id), Value::Literal(text(value)))
            .unwrap();
    }

    #[test]
    fn append_through_weakened_reference_chain_keeps_may_evidence() {
        let [x, y, z] = locals();
        let mut flow = Flow::entry();
        put(&mut flow, x, 0, "sql");
        flow.assign(
            y,
            DefinitionId(1),
            Value::Borrow {
                target: x,
                mutable: true,
            },
        )
        .unwrap();
        flow.assign(
            z,
            DefinitionId(2),
            Value::Borrow {
                target: y,
                mutable: true,
            },
        )
        .unwrap();
        flow.effect(Effect::Unknown).unwrap();
        assert_eq!(flow.get(z).unwrap().aliases(), &Aliases::Unknown);
        flow.append_candidate(z, None, 4, Some("hazard"), &mut |_| Ok::<(), FactError>(()))
            .unwrap();
        for binding in [x, y, z] {
            assert_eq!(
                flow.possible_properties(binding)
                    .copied()
                    .collect::<Vec<_>>(),
                ["hazard"]
            );
            assert_eq!(flow.get(binding).unwrap().origins().known(), None);
        }
    }

    #[test]
    fn scope_exit_and_replacement_remove_old_reference_edges() {
        let [x, y, z] = locals();
        let mut flow = Flow::entry();
        put(&mut flow, x, 0, "x");
        put(&mut flow, z, 1, "z");
        flow.assign(
            y,
            DefinitionId(2),
            Value::Borrow {
                target: x,
                mutable: true,
            },
        )
        .unwrap();
        flow.effect(Effect::ScopeExit(x)).unwrap();
        assert!(flow.get(y).unwrap().possible_aliases.is_empty());
        put(&mut flow, x, 3, "new x");
        flow.assign(
            y,
            DefinitionId(4),
            Value::Borrow {
                target: z,
                mutable: true,
            },
        )
        .unwrap();
        flow.append_candidate(y, None, 5, Some("hazard"), &mut |_| Ok::<(), FactError>(()))
            .unwrap();
        assert_eq!(flow.possible_properties(x).count(), 0);
        assert_eq!(flow.possible_properties(z).count(), 1);
        put(&mut flow, y, 6, "owned");
        assert!(flow.get(y).unwrap().possible_aliases.is_empty());
    }

    #[test]
    fn joining_reference_alternatives_keeps_both_candidates_without_must() {
        let [x, y, z] = locals();
        let mut left = Flow::entry();
        put(&mut left, x, 0, "x");
        put(&mut left, z, 1, "z");
        let mut right = left.clone();
        left.assign(
            y,
            DefinitionId(2),
            Value::Borrow {
                target: x,
                mutable: true,
            },
        )
        .unwrap();
        right
            .assign(
                y,
                DefinitionId(3),
                Value::Borrow {
                    target: z,
                    mutable: true,
                },
            )
            .unwrap();
        right.effect(Effect::Unknown).unwrap();
        let mut joined = left.join(&right).unwrap();
        assert_eq!(joined.get(y).unwrap().aliases(), &Aliases::Unknown);
        joined
            .append_candidate(y, None, 4, Some("hazard"), &mut |_| Ok::<(), FactError>(()))
            .unwrap();
        assert_eq!(joined.possible_properties(x).count(), 1);
        assert_eq!(joined.possible_properties(z).count(), 1);
    }

    #[test]
    fn literals_are_bounded_and_do_not_evaluate_arithmetic_or_methods() {
        let expr = |source| syn::parse_str::<syn::Expr>(source).unwrap();
        assert_eq!(Literal::from_expr(&expr("true")), Some(Literal::Bool(true)));
        assert_eq!(Literal::from_expr(&expr("r#\"sql\"#")), Some(text("sql")));
        assert_ne!(
            Literal::from_expr(&expr("1u8")),
            Literal::from_expr(&expr("1u64"))
        );
        assert_eq!(Literal::from_expr(&expr("1 + 2")), None);
        assert_eq!(Literal::from_expr(&expr("value.clone()")), None);
        let long = format!("\"{}\"", "x".repeat(MAX_LITERAL_BYTES + 1));
        assert_eq!(Literal::from_expr(&expr(&long)), None);
    }

    #[test]
    fn local_copy_uses_rhs_before_replacement_and_does_not_copy_must() {
        let [x, y, _] = locals();
        let mut flow = Flow::entry();
        put(&mut flow, x, 0, "sql");
        let mut old = flow.get(x).unwrap();
        old.set_evidence(DefinitionId(0), "validated", Evidence::Must)
            .unwrap();
        flow.replace(x, old).unwrap();
        flow.assign(y, DefinitionId(1), Value::Local(x)).unwrap();
        let copied = flow.get(y).unwrap();
        assert_eq!(copied.constant(), &Constant::Known(text("sql")));
        assert_eq!(copied.origins().known(), Some(DefinitionId(1)));
        assert_eq!(copied.evidence(DefinitionId(0), "validated"), Evidence::May);
        flow.assign(y, DefinitionId(2), Value::Local(y)).unwrap();
        assert_eq!(
            flow.get(y).unwrap().constant(),
            &Constant::Known(text("sql"))
        );
    }

    #[test]
    fn borrow_and_mutation_invalidate_observers_not_unrelated_literals() {
        let [x, y, z] = locals();
        let mut flow = Flow::entry();
        put(&mut flow, x, 0, "old");
        put(&mut flow, z, 1, "unrelated");
        flow.assign(
            y,
            DefinitionId(2),
            Value::Borrow {
                target: x,
                mutable: true,
            },
        )
        .unwrap();
        assert_eq!(flow.get(x).unwrap().constant(), &Constant::Unknown);
        assert_eq!(flow.get(y).unwrap().aliases(), &Aliases::local(x));
        assert_eq!(
            flow.get(z).unwrap().constant(),
            &Constant::Known(text("unrelated"))
        );
        // A mutated target has unknown reference provenance. A later escape
        // through it cannot safely bound the affected places.
        flow.effect(Effect::Through(y)).unwrap();
        assert!(flow.get(y).unwrap().origins().has_unknown());
        assert_eq!(flow.get(z).unwrap().constant(), &Constant::Unknown);
    }

    #[test]
    fn known_reference_chain_invalidates_all_nested_places() {
        let [x, y, z] = locals();
        let mut flow = Flow::entry();
        put(&mut flow, x, 0, "x");
        flow.assign(
            y,
            DefinitionId(1),
            Value::Borrow {
                target: x,
                mutable: false,
            },
        )
        .unwrap();
        flow.assign(
            z,
            DefinitionId(2),
            Value::Borrow {
                target: y,
                mutable: false,
            },
        )
        .unwrap();
        flow.effect(Effect::Through(z)).unwrap();
        assert_eq!(flow.get(x).unwrap().constant(), &Constant::Unknown);
        assert!(flow.get(y).unwrap().origins().has_unknown());
        assert!(flow.get(z).unwrap().origins().has_unknown());
    }

    #[test]
    fn unknown_effects_downgrade_proofs_but_preserve_possible_hazards() {
        let [x, y, _] = locals();
        let mut flow = Flow::entry();
        put(&mut flow, x, 0, "sql");
        let mut facts = flow.get(x).unwrap();
        facts
            .set_evidence(DefinitionId(0), "validated", Evidence::Must)
            .unwrap();
        facts
            .set_evidence(DefinitionId(0), "hazard", Evidence::May)
            .unwrap();
        flow.replace(x, facts).unwrap();
        flow.assign(y, DefinitionId(1), Value::CloneCandidate(x))
            .unwrap();
        assert_eq!(flow.get(y).unwrap().constant(), &Constant::Unknown);
        assert_eq!(
            flow.get(x).unwrap().evidence(DefinitionId(0), "validated"),
            Evidence::May
        );
        assert_eq!(
            flow.get(y).unwrap().evidence(DefinitionId(0), "hazard"),
            Evidence::May
        );
    }

    #[test]
    fn join_alias_alternatives_and_scope_exit_are_conservative() {
        let [x, y, z] = locals();
        let mut left = Flow::entry();
        put(&mut left, x, 0, "x");
        put(&mut left, z, 1, "z");
        let mut right = left.clone();
        left.assign(
            y,
            DefinitionId(2),
            Value::Borrow {
                target: x,
                mutable: false,
            },
        )
        .unwrap();
        right
            .assign(
                y,
                DefinitionId(3),
                Value::Borrow {
                    target: z,
                    mutable: false,
                },
            )
            .unwrap();
        let mut joined = left.join(&right).unwrap();
        assert_eq!(
            joined.get(y).unwrap().aliases(),
            &Aliases::Local(BTreeSet::from([x, z]))
        );
        joined.effect(Effect::ScopeExit(x)).unwrap();
        assert_eq!(joined.get(x).unwrap(), BindingFacts::unknown());
        assert_eq!(joined.get(y).unwrap().aliases(), &Aliases::Unknown);
        assert_eq!(
            joined.get(z).unwrap().constant(),
            &Constant::Known(text("z"))
        );
    }

    #[test]
    fn widened_alias_still_invalidates_transitive_observers() {
        let [x, y, z] = locals();
        let mut precise = Flow::entry();
        put(&mut precise, x, 0, "x");
        precise
            .assign(
                y,
                DefinitionId(1),
                Value::Borrow {
                    target: x,
                    mutable: false,
                },
            )
            .unwrap();
        precise
            .assign(
                z,
                DefinitionId(2),
                Value::Borrow {
                    target: y,
                    mutable: false,
                },
            )
            .unwrap();
        let mut alternative = precise.clone();
        alternative.replace(y, BindingFacts::unknown()).unwrap();
        let mut joined = precise.join(&alternative).unwrap();
        assert_eq!(joined.get(y).unwrap().aliases(), &Aliases::Unknown);
        precise.effect(Effect::Places(&[x])).unwrap();
        joined.effect(Effect::Places(&[x])).unwrap();
        assert!(joined.get(z).unwrap().origins().has_unknown());
        assert_eq!(precise.join(&joined).unwrap(), joined);
    }

    #[test]
    fn replacement_invalidates_observers_even_if_destination_is_missing() {
        let [x, y, z] = locals();
        let mut flow = Flow::entry();
        flow.assign(
            y,
            DefinitionId(0),
            Value::Borrow {
                target: x,
                mutable: false,
            },
        )
        .unwrap();
        // Install a dependent reference independently of the transfer under test.
        let mut dependent =
            BindingFacts::new(Origins::definition(DefinitionId(1)), Constant::Unknown);
        dependent.aliases = Aliases::local(y);
        flow.replace(z, dependent).unwrap();
        assert_eq!(flow.get(x).unwrap(), BindingFacts::unknown());
        put(&mut flow, x, 2, "new");
        assert!(flow.get(y).unwrap().origins().has_unknown());
        assert!(flow.get(z).unwrap().origins().has_unknown());
    }

    #[test]
    fn opaque_assignment_retains_possible_evidence_but_literal_resets_it() {
        let [x, y, _] = locals();
        let mut flow = Flow::entry();
        put(&mut flow, x, 0, "input");
        let mut facts = flow.get(x).unwrap();
        facts
            .set_evidence(DefinitionId(0), "hazard", Evidence::May)
            .unwrap();
        facts
            .set_evidence(DefinitionId(0), "validated", Evidence::Must)
            .unwrap();
        flow.replace(x, facts).unwrap();
        flow.assign(y, DefinitionId(1), Value::Unknown).unwrap();
        let candidate = flow.get(y).unwrap();
        assert_eq!(candidate.evidence(DefinitionId(0), "hazard"), Evidence::May);
        assert_eq!(
            candidate.evidence(DefinitionId(0), "validated"),
            Evidence::May
        );
        assert!(candidate.origins().has_unknown());
        assert_eq!(candidate.constant(), &Constant::Unknown);
        flow.assign(x, DefinitionId(2), Value::Unknown).unwrap();
        assert_eq!(
            flow.get(x).unwrap().evidence(DefinitionId(0), "hazard"),
            Evidence::May
        );
        put(&mut flow, x, 3, "literal");
        assert_eq!(
            flow.get(x).unwrap().evidence(DefinitionId(0), "hazard"),
            Evidence::None
        );
        assert_eq!(
            flow.get(y).unwrap().evidence(DefinitionId(0), "hazard"),
            Evidence::May
        );
    }

    #[test]
    fn copy_and_borrow_preserve_uncertainty_and_positive_candidates() {
        let [x, y, z] = locals();
        let mut flow = Flow::entry();
        flow.assign(x, DefinitionId(0), Value::Unknown).unwrap();
        let mut facts = flow.get(x).unwrap();
        facts
            .set_evidence(DefinitionId(0), "hazard", Evidence::May)
            .unwrap();
        flow.replace(x, facts).unwrap();
        flow.assign(y, DefinitionId(1), Value::Local(x)).unwrap();
        let copied = flow.get(y).unwrap();
        assert!(copied.origins().has_unknown());
        assert_eq!(
            copied.origins().candidates().unwrap(),
            &BTreeSet::from([DefinitionId(1)])
        );
        assert_eq!(copied.evidence(DefinitionId(0), "hazard"), Evidence::May);
        flow.assign(
            z,
            DefinitionId(2),
            Value::Borrow {
                target: x,
                mutable: false,
            },
        )
        .unwrap();
        assert_eq!(
            flow.get(z).unwrap().evidence(DefinitionId(0), "hazard"),
            Evidence::May
        );
    }

    #[test]
    fn unreachable_transfer_does_not_create_facts() {
        let [x, _, _] = locals();
        let mut flow = Flow::unreachable();
        flow.assign(x, DefinitionId(0), Value::Unknown).unwrap();
        flow.effect(Effect::Unknown).unwrap();
        assert!(!flow.is_reachable());
        assert_eq!(flow.entries(), 0);
    }
}
