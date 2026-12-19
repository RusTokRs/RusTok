//! Sparse, root-local facts and joins. This module does not recognize rules
//! or infer Rust types. A reachable path without evidence is not unreachable,
//! and possible positive evidence is not a universal proof.

pub(super) mod transfer;

#[cfg(test)]
use std::collections::VecDeque;
use std::collections::{BTreeMap, BTreeSet};

use super::{bindings::BindingId, cfg::reaching::DefinitionId};

/// Initial ceilings from the owner plan. The solver must also account for
/// retained entries and transfer/join work across program points (D03.4).
const MAX_ORIGINS: usize = 32;
pub(super) const MAX_FACT_ENTRIES: usize = 131_072;

#[derive(Clone, Debug, PartialEq, Eq)]
enum OriginSet {
    Tracked {
        ids: BTreeSet<DefinitionId>,
        unknown: bool,
    },
    // Absorbing top: once the alternatives overflow, later joins must not
    // accidentally recover a truncated set or depend on predecessor order.
    Widened,
}

/// Candidate definition identities, optionally with unmodeled alternatives.
/// A singleton is known only if no unknown alternative is present.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Origins(OriginSet);

impl Origins {
    pub(super) fn unknown() -> Self {
        Self(OriginSet::Tracked {
            ids: BTreeSet::new(),
            unknown: true,
        })
    }

    pub(super) fn definition(id: DefinitionId) -> Self {
        Self(OriginSet::Tracked {
            ids: BTreeSet::from([id]),
            unknown: false,
        })
    }

    pub(super) fn from_definitions(
        definitions: impl IntoIterator<Item = DefinitionId>,
        unknown: bool,
    ) -> Self {
        let mut ids = BTreeSet::new();
        for definition in definitions {
            if !ids.contains(&definition) && ids.len() == MAX_ORIGINS {
                return Self(OriginSet::Widened);
            }
            ids.insert(definition);
        }
        let unknown = unknown || ids.is_empty();
        Self(OriginSet::Tracked { ids, unknown })
    }

    pub(super) fn known(&self) -> Option<DefinitionId> {
        match &self.0 {
            OriginSet::Tracked {
                ids,
                unknown: false,
            } if ids.len() == 1 => ids.first().copied(),
            _ => None,
        }
    }

    /// None indicates widening, not absence of a reaching definition.
    pub(super) fn candidates(&self) -> Option<&BTreeSet<DefinitionId>> {
        match &self.0 {
            OriginSet::Tracked { ids, .. } => Some(ids),
            OriginSet::Widened => None,
        }
    }

    pub(super) fn has_unknown(&self) -> bool {
        match &self.0 {
            OriginSet::Tracked { unknown, .. } => *unknown,
            OriginSet::Widened => true,
        }
    }

    pub(super) fn join(&self, other: &Self) -> Self {
        match (&self.0, &other.0) {
            (
                OriginSet::Tracked {
                    ids: left,
                    unknown: a,
                },
                OriginSet::Tracked {
                    ids: right,
                    unknown: b,
                },
            ) => Self::from_definitions(left.union(right).copied(), *a || *b),
            _ => Self(OriginSet::Widened),
        }
    }
}

/// Constants are a distinct flat lattice: differing literals do not become
/// a finite set of constants. T is the supported literal representation.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Constant<T> {
    Unknown,
    Known(T),
}

impl<T: Clone + Eq> Constant<T> {
    pub(super) fn join(&self, other: &Self) -> Self {
        if self == other {
            self.clone()
        } else {
            Self::Unknown
        }
    }
}

/// Positive evidence only. None is not proof of a negative property.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Evidence {
    None,
    May,
    Must,
}

impl Evidence {
    pub(super) fn join(self, other: Self) -> Self {
        match (self, other) {
            (Self::Must, Self::Must) => Self::Must,
            (Self::None, Self::None) => Self::None,
            _ => Self::May,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum FactError {
    Entries,
    UnprovenIdentity,
}

/// Possible local places referenced by a value. Unknown may alias any tracked
/// place; an empty known set denotes no tracked local alias.
/// This does not establish a Rust lifetime, pointer identity or borrow proof.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Aliases {
    Unknown,
    Local(BTreeSet<BindingId>),
}

impl Aliases {
    pub(super) fn none() -> Self {
        Self::Local(BTreeSet::new())
    }

    pub(super) fn local(binding: BindingId) -> Self {
        Self::Local(BTreeSet::from([binding]))
    }

    fn entries(&self) -> usize {
        match self {
            Self::Unknown => 0,
            Self::Local(targets) => 1 + targets.len(),
        }
    }

    fn join(&self, other: &Self) -> Self {
        let (Self::Local(left), Self::Local(right)) = (self, other) else {
            return Self::Unknown;
        };
        let mut targets = BTreeSet::new();
        for &target in left.union(right) {
            if targets.len() == MAX_ORIGINS {
                return Self::Unknown;
            }
            targets.insert(target);
        }
        Self::Local(targets)
    }
}

/// A mutation candidate has its own root-local CFG identity. It is not a
/// reaching definition and may never establish a Must property.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum PropertyOrigin {
    Definition(DefinitionId),
    Mutation(usize),
}

/// A property is tied to an exact definition or possible mutation site,
/// not merely a spelling or a binding that may have been overwritten.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct BindingFacts<T, P> {
    origins: Origins,
    constant: Constant<T>,
    aliases: Aliases,
    // Positive syntactic reference candidates survive weakening of precise
    // alias facts. They are never used to justify a strong update.
    possible_aliases: BTreeSet<BindingId>,
    properties: BTreeMap<(PropertyOrigin, P), Evidence>,
}

impl<T: Clone + Eq, P: Clone + Ord> BindingFacts<T, P> {
    pub(super) fn new(origins: Origins, constant: Constant<T>) -> Self {
        Self {
            origins,
            constant,
            aliases: Aliases::Unknown,
            possible_aliases: BTreeSet::new(),
            properties: BTreeMap::new(),
        }
    }

    pub(super) fn unknown() -> Self {
        Self::new(Origins::unknown(), Constant::Unknown)
    }

    #[cfg(test)]
    pub(super) fn origins(&self) -> &Origins {
        &self.origins
    }

    #[cfg(test)]
    pub(super) fn constant(&self) -> &Constant<T> {
        &self.constant
    }

    #[cfg(test)]
    pub(super) fn evidence(&self, definition: DefinitionId, property: P) -> Evidence {
        self.properties
            .get(&(PropertyOrigin::Definition(definition), property))
            .copied()
            .unwrap_or(Evidence::None)
    }

    /// Called only with rule-owned positive evidence. A must property may
    /// not be installed for an ambiguous or different reaching definition.
    pub(super) fn set_evidence(
        &mut self,
        definition: DefinitionId,
        property: P,
        evidence: Evidence,
    ) -> Result<(), FactError> {
        self.set_evidence_bounded(definition, property, evidence, MAX_FACT_ENTRIES)
    }

    fn set_evidence_bounded(
        &mut self,
        definition: DefinitionId,
        property: P,
        evidence: Evidence,
        limit: usize,
    ) -> Result<(), FactError> {
        self.set_property_bounded(
            PropertyOrigin::Definition(definition),
            property,
            evidence,
            limit,
        )
    }

    fn set_property_bounded(
        &mut self,
        origin: PropertyOrigin,
        property: P,
        evidence: Evidence,
        limit: usize,
    ) -> Result<(), FactError> {
        if evidence == Evidence::Must
            && !matches!(origin, PropertyOrigin::Definition(id) if self.origins.known() == Some(id))
        {
            return Err(FactError::UnprovenIdentity);
        }
        let key = (origin, property);
        if evidence == Evidence::None {
            let _removed = self.properties.remove(&key);
        } else {
            if !self.properties.contains_key(&key) && self.entries() >= limit {
                return Err(FactError::Entries);
            }
            let _previous = self.properties.insert(key, evidence);
        }
        Ok(())
    }

    fn entries(&self) -> usize {
        // Count the binding slot, origin candidates, and property entries.
        // All individual collections have bounded sizes before addition.
        1 + self.origins.candidates().map_or(0, BTreeSet::len)
            + self.aliases.entries()
            + self.possible_aliases.len()
            + self.properties.len()
    }

    fn is_default(&self) -> bool {
        self.origins == Origins::unknown()
            && self.constant == Constant::Unknown
            && self.aliases == Aliases::Unknown
            && self.possible_aliases.is_empty()
            && self.properties.is_empty()
    }

    fn join_bounded(&self, other: &Self, limit: usize) -> Result<Self, FactError> {
        let mut result = Self::new(
            self.origins.join(&other.origins),
            self.constant.join(&other.constant),
        );
        result.aliases = self.aliases.join(&other.aliases);
        // Do not truncate positive reference alternatives or silently treat
        // overflow as an empty set. A failed root exposes no partial result.
        for &target in self.possible_aliases.union(&other.possible_aliases) {
            if result.possible_aliases.len() >= MAX_ORIGINS || result.entries() >= limit {
                return Err(FactError::Entries);
            }
            result.possible_aliases.insert(target);
        }
        for (key, left) in &self.properties {
            let right = other.properties.get(key).copied().unwrap_or(Evidence::None);
            result.set_property_bounded(key.0, key.1.clone(), left.join(right), limit)?;
        }
        for (key, right) in &other.properties {
            if !self.properties.contains_key(key) {
                result.set_property_bounded(
                    key.0,
                    key.1.clone(),
                    Evidence::None.join(*right),
                    limit,
                )?;
            }
        }
        Ok(result)
    }
}

/// Missing binding entries mean unknown facts on a reachable path. The
/// unreachable state is the join identity, not an empty reachable map.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct State<T, P> {
    facts: Option<BTreeMap<BindingId, BindingFacts<T, P>>>,
    entries: usize,
}

impl<T: Clone + Eq, P: Clone + Ord> State<T, P> {
    pub(super) fn unreachable() -> Self {
        Self {
            facts: None,
            entries: 0,
        }
    }

    pub(super) fn entry() -> Self {
        Self {
            facts: Some(BTreeMap::new()),
            entries: 0,
        }
    }

    pub(super) fn is_reachable(&self) -> bool {
        self.facts.is_some()
    }

    /// None means unreachable; a reachable missing binding is unknown.
    pub(super) fn get(&self, binding: BindingId) -> Option<BindingFacts<T, P>> {
        self.facts.as_ref().map(|facts| {
            facts
                .get(&binding)
                .cloned()
                .unwrap_or_else(BindingFacts::unknown)
        })
    }

    /// Iterate positive rule-owned properties without cloning the state.
    /// Evidence is tied to its original definition, even after a transfer.
    pub(super) fn possible_properties(&self, binding: BindingId) -> impl Iterator<Item = &P> {
        self.facts
            .as_ref()
            .and_then(|facts| facts.get(&binding))
            .into_iter()
            .flat_map(|facts| {
                facts
                    .properties
                    .iter()
                    .filter(|(_, evidence)| **evidence != Evidence::None)
                    .map(|((_, property), _)| property)
            })
    }

    /// Read origin metadata without cloning constants, alias sets or
    /// rule-owned property evidence. Missing reachable facts are unknown.
    pub(super) fn origins_for(&self, binding: BindingId) -> Option<Origins> {
        self.facts.as_ref().map(|facts| {
            facts
                .get(&binding)
                .map_or_else(Origins::unknown, |value| value.origins.clone())
        })
    }

    // Follow nested references and cycles without assuming that an unknown
    // intermediate reference has no targets. Include the argument itself.
    #[cfg(test)]
    fn referenced_places(&self, binding: BindingId) -> Option<Vec<BindingId>> {
        let facts = self.facts.as_ref()?;
        let mut visited = BTreeSet::from([binding]);
        let mut pending = VecDeque::from([binding]);
        while let Some(current) = pending.pop_front() {
            let value = facts.get(&current)?;
            let Aliases::Local(targets) = &value.aliases else {
                return None;
            };
            for &target in targets {
                if visited.insert(target) {
                    pending.push_back(target);
                }
            }
        }
        Some(visited.into_iter().collect())
    }

    /// Positive local reference evidence only. A missing edge is not
    /// proof of disjoint objects. Include a shared directly observed target.
    pub(super) fn observed_reference_overlap(&self, left: BindingId, right: BindingId) -> bool {
        let Some(entries) = &self.facts else {
            return false;
        };
        let a = entries.get(&left).map(|facts| &facts.possible_aliases);
        let b = entries.get(&right).map(|facts| &facts.possible_aliases);
        a.is_some_and(|targets| targets.contains(&right))
            || b.is_some_and(|targets| targets.contains(&left))
            || a.zip(b).is_some_and(|(a, b)| !a.is_disjoint(b))
    }

    /// Require both bindings to have known, disjoint local reference sets.
    /// Unknown aliases are not interpreted as proof that two receivers differ.
    /// This is syntactic local-place evidence, not runtime object identity.
    #[cfg(test)]
    pub(super) fn observed_reference_disjoint(&self, left: BindingId, right: BindingId) -> bool {
        if left == right {
            return false;
        }
        let Some(entries) = &self.facts else {
            return false;
        };
        let (Some(a), Some(b)) = (entries.get(&left), entries.get(&right)) else {
            return false;
        };
        if a.possible_aliases.contains(&right)
            || b.possible_aliases.contains(&left)
            || !a.possible_aliases.is_disjoint(&b.possible_aliases)
        {
            return false;
        }
        let (Some(a), Some(b)) = (self.referenced_places(left), self.referenced_places(right))
        else {
            return false;
        };
        a.iter().all(|binding| !b.contains(binding))
    }

    pub(super) fn entries(&self) -> usize {
        self.entries
    }

    /// Replace the full binding fact. A transfer to an unreachable state
    /// cannot make it reachable. A failed budget check leaves it untouched.
    pub(super) fn replace(
        &mut self,
        binding: BindingId,
        value: BindingFacts<T, P>,
    ) -> Result<(), FactError> {
        self.replace_bounded(binding, value, MAX_FACT_ENTRIES)
    }

    fn replace_bounded(
        &mut self,
        binding: BindingId,
        value: BindingFacts<T, P>,
        limit: usize,
    ) -> Result<(), FactError> {
        let Some(facts) = &mut self.facts else {
            return Ok(());
        };
        let old = facts.get(&binding).map_or(0, BindingFacts::entries);
        let new = if value.is_default() {
            0
        } else {
            value.entries()
        };
        let entries = self
            .entries
            .checked_sub(old)
            .and_then(|count| count.checked_add(new))
            .filter(|&count| count <= limit)
            .ok_or(FactError::Entries)?;
        if new == 0 {
            let _removed = facts.remove(&binding);
        } else {
            let _previous = facts.insert(binding, value);
        }
        self.entries = entries;
        Ok(())
    }

    /// Join only modeled reachable predecessors. Return a complete new
    /// state or a typed error; no partial must facts escape an exhausted join.
    #[cfg(test)]
    pub(super) fn join(&self, other: &Self) -> Result<Self, FactError> {
        self.join_bounded(other, MAX_FACT_ENTRIES)
    }

    pub(super) fn join_bounded(&self, other: &Self, limit: usize) -> Result<Self, FactError> {
        let limit = limit.min(MAX_FACT_ENTRIES);
        let (left, right) = match (&self.facts, &other.facts) {
            (None, _) if other.entries() <= limit => return Ok(other.clone()),
            (_, None) if self.entries() <= limit => return Ok(self.clone()),
            (None, _) | (_, None) => return Err(FactError::Entries),
            (Some(left), Some(right)) => (left, right),
        };
        let mut result = Self::entry();
        let unknown = BindingFacts::unknown();
        for (&binding, value) in left {
            let remaining = limit
                .checked_sub(result.entries())
                .ok_or(FactError::Entries)?;
            let joined = value.join_bounded(right.get(&binding).unwrap_or(&unknown), remaining)?;
            result.replace_bounded(binding, joined, limit)?;
        }
        for (&binding, value) in right {
            if !left.contains_key(&binding) {
                let remaining = limit
                    .checked_sub(result.entries())
                    .ok_or(FactError::Entries)?;
                result.replace_bounded(binding, unknown.join_bounded(value, remaining)?, limit)?;
            }
        }
        Ok(result)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dataflow::bindings::{Bindings, Limits, Resolution};

    type TestState = State<u8, &'static str>;

    fn bindings() -> (BindingId, BindingId) {
        let mut table = Bindings::new(Limits::default());
        let name = syn::parse_str("x").unwrap();
        table.declare_ident(&name, false).unwrap();
        let Resolution::Local(first) = table.resolve(&name) else {
            panic!("binding");
        };
        table.enter().unwrap();
        table.declare_ident(&name, false).unwrap();
        let Resolution::Local(second) = table.resolve(&name) else {
            panic!("binding");
        };
        (first, second)
    }

    fn state(binding: BindingId, id: DefinitionId, literal: u8, evidence: Evidence) -> TestState {
        let mut facts = BindingFacts::new(Origins::definition(id), Constant::Known(literal));
        facts.set_evidence(id, "validated", evidence).unwrap();
        let mut result = TestState::entry();
        result.replace(binding, facts).unwrap();
        result
    }

    #[test]
    fn reference_disjointness_requires_known_local_nonoverlapping_alias_sets() {
        let (first, second) = bindings();
        let third = BindingId(2);
        let fourth = BindingId(3);
        let unknown = BindingId(4);
        let other_target = BindingId(5);
        let mut flow = TestState::entry();
        let mut first_target =
            BindingFacts::new(Origins::definition(DefinitionId(6)), Constant::Unknown);
        first_target.aliases = Aliases::none();
        flow.replace(first, first_target).unwrap();
        let mut other_target_facts =
            BindingFacts::new(Origins::definition(DefinitionId(7)), Constant::Unknown);
        other_target_facts.aliases = Aliases::none();
        flow.replace(other_target, other_target_facts).unwrap();

        let mut first_ref =
            BindingFacts::new(Origins::definition(DefinitionId(0)), Constant::Unknown);
        first_ref.aliases = Aliases::local(first);
        first_ref.possible_aliases.insert(first);
        flow.replace(second, first_ref).unwrap();

        let mut same_ref =
            BindingFacts::new(Origins::definition(DefinitionId(1)), Constant::Unknown);
        same_ref.aliases = Aliases::local(first);
        same_ref.possible_aliases.insert(first);
        flow.replace(third, same_ref).unwrap();

        let mut other_ref =
            BindingFacts::new(Origins::definition(DefinitionId(2)), Constant::Unknown);
        other_ref.aliases = Aliases::local(other_target);
        other_ref.possible_aliases.insert(other_target);
        flow.replace(fourth, other_ref).unwrap();

        assert!(!flow.observed_reference_disjoint(second, second));
        assert!(!flow.observed_reference_disjoint(second, third));
        assert!(flow.observed_reference_disjoint(second, fourth));
        flow.replace(unknown, BindingFacts::unknown()).unwrap();
        assert!(!flow.observed_reference_disjoint(second, unknown));
    }

    #[test]
    fn unreachable_is_identity_but_reachable_unknown_weakens_proofs() {
        let (x, _) = bindings();
        let id = DefinitionId(0);
        let known = state(x, id, 3, Evidence::Must);
        let dead = TestState::unreachable();
        assert_eq!(dead.join(&known).unwrap(), known);
        assert_eq!(known.join(&dead).unwrap(), known);
        assert!(!dead.is_reachable());
        assert!(dead.get(x).is_none());
        let joined = known.join(&TestState::entry()).unwrap();
        let value = joined.get(x).unwrap();
        assert_eq!(value.constant(), &Constant::Unknown);
        assert_eq!(value.origins().known(), None);
        assert!(value.origins().has_unknown());
        assert_eq!(value.origins().candidates().unwrap(), &BTreeSet::from([id]));
        assert_eq!(value.evidence(id, "validated"), Evidence::May);
    }

    #[test]
    fn agreement_preserves_must_and_conflicting_values_do_not() {
        let (x, _) = bindings();
        let a = DefinitionId(0);
        let b = DefinitionId(1);
        let left = state(x, a, 3, Evidence::Must);
        assert_eq!(left.join(&left).unwrap(), left);
        let right = state(x, b, 4, Evidence::Must);
        let joined = left.join(&right).unwrap();
        let value = joined.get(x).unwrap();
        assert_eq!(value.constant(), &Constant::Unknown);
        assert_eq!(
            value.origins().candidates().unwrap(),
            &BTreeSet::from([a, b])
        );
        assert!(!value.origins().has_unknown());
        assert_eq!(value.evidence(a, "validated"), Evidence::May);
        assert_eq!(value.evidence(b, "validated"), Evidence::May);
        // Equal literal values do not by themselves establish equivalent proof.
        let same_literal = left
            .join(&state(x, b, 3, Evidence::Must))
            .unwrap()
            .get(x)
            .unwrap();
        assert_eq!(same_literal.constant(), &Constant::Known(3));
        assert_eq!(same_literal.evidence(a, "validated"), Evidence::May);
    }

    #[test]
    fn joins_are_commutative_associative_and_idempotent() {
        let (x, y) = bindings();
        let states = [
            TestState::unreachable(),
            TestState::entry(),
            state(x, DefinitionId(0), 3, Evidence::Must),
            state(x, DefinitionId(1), 4, Evidence::May),
            state(y, DefinitionId(2), 3, Evidence::Must),
        ];
        for a in &states {
            assert_eq!(a.join(a).unwrap(), *a);
            for b in &states {
                assert_eq!(a.join(b).unwrap(), b.join(a).unwrap());
                for c in &states {
                    assert_eq!(
                        a.join(b).unwrap().join(c).unwrap(),
                        a.join(&b.join(c).unwrap()).unwrap()
                    );
                }
            }
        }
    }

    #[test]
    fn alias_joins_are_commutative_associative_and_idempotent() {
        let (x, y) = bindings();
        let values = [
            Aliases::Unknown,
            Aliases::none(),
            Aliases::local(x),
            Aliases::local(y),
            Aliases::Local(BTreeSet::from([x, y])),
        ];
        for a in &values {
            assert_eq!(a.join(a), *a);
            for b in &values {
                assert_eq!(a.join(b), b.join(a));
                for c in &values {
                    assert_eq!(a.join(b).join(c), a.join(&b.join(c)));
                }
            }
        }
    }

    #[test]
    fn aggregate_join_limit_applies_before_property_union_growth() {
        let (x, y) = bindings();
        let mut left = state(x, DefinitionId(0), 1, Evidence::May);
        let right = state(y, DefinitionId(1), 2, Evidence::May);
        let before = left.clone();
        let limit = left.entries() + right.entries() - 1;
        assert_eq!(left.join_bounded(&right, limit), Err(FactError::Entries));
        assert_eq!(left, before);
        // A reachable default result requires no retained entry.
        left.replace(x, BindingFacts::unknown()).unwrap();
        assert_eq!(
            left.join_bounded(&TestState::entry(), 0).unwrap(),
            TestState::entry()
        );
    }

    #[test]
    fn origin_widening_is_bounded_and_absorbing() {
        let full = Origins::from_definitions((0..MAX_ORIGINS).map(DefinitionId), false);
        assert_eq!(full.candidates().unwrap().len(), MAX_ORIGINS);
        let next = Origins::definition(DefinitionId(MAX_ORIGINS));
        let widened = full.join(&next);
        assert!(widened.has_unknown());
        assert!(widened.candidates().is_none());
        assert_eq!(widened.join(&next), widened);
        assert_eq!(
            full.join(&next.join(&Origins::unknown())),
            widened.join(&Origins::unknown())
        );
        assert_eq!(Origins::from_definitions([], false), Origins::unknown());
    }

    #[test]
    fn proof_requires_exact_identity_and_replacement_clears_old_evidence() {
        let (x, y) = bindings();
        let a = DefinitionId(0);
        let b = DefinitionId(1);
        let mut facts = BindingFacts::<u8, &str>::unknown();
        assert_eq!(
            facts.set_evidence(a, "validated", Evidence::Must),
            Err(FactError::UnprovenIdentity)
        );
        facts.set_evidence(a, "hazard", Evidence::May).unwrap();
        let mut result = state(x, a, 3, Evidence::Must);
        assert_eq!(result.get(y).unwrap(), BindingFacts::unknown());
        result
            .replace(
                x,
                BindingFacts::new(Origins::definition(b), Constant::Known(3)),
            )
            .unwrap();
        assert_eq!(
            result.get(x).unwrap().evidence(a, "validated"),
            Evidence::None
        );
        result.replace(x, BindingFacts::unknown()).unwrap();
        assert_eq!(result.entries(), 0);
        let mut dead = TestState::unreachable();
        dead.replace(x, facts).unwrap();
        assert!(!dead.is_reachable());
    }

    #[test]
    fn fact_entry_limit_rejects_growth_without_partial_state() {
        let (x, y) = bindings();
        let id = DefinitionId(0);
        let mut facts = BindingFacts::<u8, usize>::new(Origins::definition(id), Constant::Unknown);
        let limit = 5;
        for property in 0..limit - 2 {
            facts
                .set_evidence_bounded(id, property, Evidence::May, limit)
                .unwrap();
        }
        assert_eq!(
            facts.set_evidence_bounded(id, limit, Evidence::May, limit),
            Err(FactError::Entries)
        );
        let mut result = State::entry();
        result.replace_bounded(x, facts, limit).unwrap();
        assert_eq!(result.entries(), limit);
        assert_eq!(
            result.replace_bounded(
                y,
                BindingFacts::new(Origins::definition(id), Constant::Known(1)),
                limit
            ),
            Err(FactError::Entries)
        );
        assert_eq!(result.entries(), limit);
        assert_eq!(result.get(y).unwrap(), BindingFacts::unknown());
    }
}
