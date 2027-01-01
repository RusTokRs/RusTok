//! Native storage contract for registered donors whose shared and localized values
//! are both Flex-owned. The caller admits and locks the canonical aggregate.
use async_trait::async_trait;
use rustok_api::{PortContext, PortError, Resource};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{collections::BTreeMap, sync::Arc};
use uuid::Uuid;

/// A persisted entity key is opaque to Flex. The selected owner declares it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct FlexDonorId(pub String);
impl FlexDonorId {
    pub fn entity_type(&self) -> &str {
        &self.0
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FlexDonorStorage {
    /// The owner has its own shared field values and historical definitions.
    OwnerValues,
    /// The owner supplies both its definition adapter and all value storage.
    OwnerLocal,
    /// The owner owns the aggregate; Flex owns shared and localized values.
    FlexValues,
    /// Flex provides definitions; the owner stores the annotation values.
    OwnerAnnotations,
}

/// Pure contribution from the selected owner, not a list of platform modules.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FlexVersionedSchemaDeclaration {
    pub definitions_table: &'static str,
    pub revisions_table: &'static str,
}
pub fn valid_schema_table_identifier(value: &str) -> bool {
    value.len() <= 63
        && value.as_bytes().first().is_some_and(u8::is_ascii_lowercase)
        && value
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FlexDonorDescriptor {
    pub owner: &'static str,
    pub entity_type: &'static str,
    /// Some requires the owner's resource in addition to capability RBAC.
    /// None is the explicit capability-only administration policy.
    pub resource: Option<Resource>,
    pub storage: FlexDonorStorage,
    pub versioned: Option<FlexVersionedSchemaDeclaration>,
}

#[derive(Clone, Debug, Default)]
pub struct FlexDonorRegistry(BTreeMap<&'static str, FlexDonorDescriptor>);

pub const MAX_FLEX_ENTITY_TYPE_BYTES: usize = 64;
pub fn valid_registered_donor(entity_type: &str) -> bool {
    let segment = |value: &str| {
        value.as_bytes().first().is_some_and(u8::is_ascii_lowercase)
            && value
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
    };
    !entity_type.is_empty()
        && entity_type.len() <= MAX_FLEX_ENTITY_TYPE_BYTES
        && entity_type.split('.').all(segment)
}

impl FlexDonorRegistry {
    /// New modules register a namespaced Flex-owned entity.
    pub fn register(
        &mut self,
        owner: &'static str,
        entity_type: &'static str,
        resource: Resource,
    ) -> Result<(), PortError> {
        if entity_type.split_once('.').map(|(prefix, _)| prefix) != Some(owner) {
            return Err(PortError::validation(
                "flex.donor_registration_invalid",
                "New donor requires its owner namespace",
            ));
        }
        self.declare(FlexDonorDescriptor {
            owner,
            entity_type,
            resource: Some(resource),
            storage: FlexDonorStorage::FlexValues,
            versioned: None,
        })
    }
    /// Historical unqualified identities retain their persisted spelling.
    /// Only a trusted selected module hook/composition may supply descriptors.
    pub fn declare(&mut self, descriptor: FlexDonorDescriptor) -> Result<(), PortError> {
        if !valid_registered_donor(descriptor.entity_type)
            || !rustok_api::is_valid_module_slug(descriptor.owner)
            || descriptor
                .entity_type
                .split_once('.')
                .is_some_and(|(prefix, _)| prefix != descriptor.owner)
            || descriptor.versioned.is_some_and(|binding| {
                !valid_schema_table_identifier(binding.definitions_table)
                    || !valid_schema_table_identifier(binding.revisions_table)
                    || binding.definitions_table == binding.revisions_table
            })
            || self.0.contains_key(descriptor.entity_type)
        {
            return Err(PortError::validation(
                "flex.donor_registration_invalid",
                "Invalid or duplicate Flex donor registration",
            ));
        }
        self.0.insert(descriptor.entity_type, descriptor);
        Ok(())
    }
    /// Explicit library binding for a caller-owned storage profile (for
    /// detached hosts and isolated contract fixtures).
    pub fn owner_values(
        bindings: impl IntoIterator<Item = (&'static str, &'static str)>,
    ) -> Result<Self, PortError> {
        let mut donors = Self::default();
        for (owner, entity_type) in bindings {
            donors.declare(FlexDonorDescriptor {
                owner,
                entity_type,
                resource: None,
                storage: FlexDonorStorage::OwnerValues,
                versioned: None,
            })?;
        }
        Ok(donors)
    }
    pub fn get(&self, entity_type: &str) -> Option<FlexDonorDescriptor> {
        self.0.get(entity_type).copied()
    }
    pub fn iter(&self) -> impl Iterator<Item = FlexDonorDescriptor> + '_ {
        self.0.values().copied()
    }
    pub fn admits(&self, donor: &FlexDonorId) -> bool {
        self.get(donor.entity_type())
            .is_some_and(|d| d.storage == FlexDonorStorage::FlexValues)
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct FlexGenericScope {
    pub tenant_id: Uuid,
    pub donor: FlexDonorId,
    pub entity_id: Uuid,
}
impl FlexGenericScope {
    pub fn validate(&self) -> Result<(), PortError> {
        if self.tenant_id.is_nil()
            || self.entity_id.is_nil()
            || !valid_registered_donor(self.donor.entity_type())
        {
            return Err(PortError::validation(
                "flex.generic_scope_invalid",
                "Generic attached scope requires exact identities",
            ));
        }
        Ok(())
    }
}

fn invalid_proof() -> PortError {
    PortError::invariant_violation(
        "flex.generic_proof_mismatch",
        "Generic attached evidence does not match the requested operation",
    )
}

/// Native generation evidence is transaction-local, not a resource revision.
/// Acquire it before locking the donor owner row, then keep both locks to commit.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct FlexGenericSchemaFence {
    pub tenant_id: Uuid,
    pub donor: FlexDonorId,
    pub generation: i64,
}
impl FlexGenericSchemaFence {
    pub fn verify(&self, scope: &FlexGenericScope) -> Result<(), PortError> {
        scope.validate()?;
        if self.tenant_id != scope.tenant_id || self.donor != scope.donor || self.generation < 0 {
            return Err(invalid_proof());
        }
        Ok(())
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct FlexGenericReadProof {
    pub scope: FlexGenericScope,
    pub preferred_locale: String,
    pub fallback_locale: String,
    pub values: Option<Value>,
}
impl FlexGenericReadProof {
    pub fn verify(
        self,
        scope: &FlexGenericScope,
        preferred: &str,
        fallback: &str,
    ) -> Result<Option<Value>, PortError> {
        scope.validate()?;
        crate::validate_exact_attached_locale(preferred)?;
        crate::validate_exact_attached_locale(fallback)?;
        if &self.scope != scope
            || self.preferred_locale != preferred
            || self.fallback_locale != fallback
            || self.values.as_ref().is_some_and(|value| !value.is_object())
        {
            return Err(invalid_proof());
        }
        Ok(self.values)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum FlexGenericWriteKind {
    Update,
    Clear,
    DeleteDonor,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct FlexGenericWriteProof {
    pub scope: FlexGenericScope,
    pub kind: FlexGenericWriteKind,
    pub locale: Option<String>,
    /// Whether the owner-visible semantic values changed.
    pub changed: bool,
    /// The exact final tombstone if prior Translation state existed.
    pub tombstone_revision: Option<String>,
}
impl FlexGenericWriteProof {
    pub fn verify(
        self,
        scope: &FlexGenericScope,
        kind: FlexGenericWriteKind,
        locale: Option<&str>,
    ) -> Result<bool, PortError> {
        scope.validate()?;
        if let Some(locale) = locale {
            crate::validate_exact_attached_locale(locale)?;
        }
        if &self.scope != scope
            || self.kind != kind
            || self.locale.as_deref() != locale
            || (kind == FlexGenericWriteKind::Update) != locale.is_some()
            || self.tombstone_revision.as_ref().is_some_and(|revision| {
                kind != FlexGenericWriteKind::DeleteDonor
                    || revision
                        != &format!("deleted:{}:{}", scope.donor.entity_type(), scope.entity_id)
            })
        {
            return Err(invalid_proof());
        }
        Ok(self.changed)
    }
}

/// All methods operate on the caller's existing transaction. For writes the
/// caller must lock the canonical owner; for update acquire schema fence first.
/// Clear/delete deliberately do not acquire a schema lock after the owner lock:
/// they remove all data, not just fields in a current schema.
#[async_trait]
pub trait FlexGenericAttachedValuesTransactionPort<T: Sync>: Send + Sync {
    async fn lock_schema_in_tx(
        &self,
        tx: &T,
        scope: &FlexGenericScope,
    ) -> Result<FlexGenericSchemaFence, PortError>;
    async fn read_on(
        &self,
        tx: &T,
        scope: &FlexGenericScope,
        preferred_locale: &str,
        fallback_locale: &str,
    ) -> Result<FlexGenericReadProof, PortError>;
    async fn update_in_tx(
        &self,
        tx: &T,
        scope: &FlexGenericScope,
        fence: &FlexGenericSchemaFence,
        locale: &str,
        payload: Option<Value>,
    ) -> Result<FlexGenericWriteProof, PortError>;
    async fn clear_in_tx(
        &self,
        tx: &T,
        scope: &FlexGenericScope,
    ) -> Result<FlexGenericWriteProof, PortError>;
    async fn delete_donor_in_tx(
        &self,
        tx: &T,
        scope: &FlexGenericScope,
    ) -> Result<FlexGenericWriteProof, PortError>;
}
pub type SharedFlexGenericAttachedValuesTransactionPort<T> =
    Arc<dyn FlexGenericAttachedValuesTransactionPort<T>>;

/// Host-owned admission for a registered native donor. The host proves the
/// selected storage scope, module admission and canonical locale before yielding
/// the transaction; fallback is presentation only, not publication authority. The
/// caller still authorizes the owner action and locks the aggregate.
pub struct FlexGenericDonorTransaction<T> {
    pub transaction: T,
    pub tenant_id: Uuid,
    pub donor: FlexDonorId,
    pub locale: String,
    pub fallback_locale: String,
}
impl<T> FlexGenericDonorTransaction<T> {
    pub fn verify(&self, scope: &FlexGenericScope, locale: &str) -> Result<(), PortError> {
        scope.validate()?;
        crate::validate_exact_attached_locale(locale)?;
        crate::validate_exact_attached_locale(&self.fallback_locale)?;
        if self.tenant_id != scope.tenant_id || self.donor != scope.donor || self.locale != locale {
            return Err(invalid_proof());
        }
        Ok(())
    }
}
#[async_trait]
pub trait FlexGenericDonorAdmissionPort<T: Send>: Send + Sync {
    async fn begin(
        &self,
        context: PortContext,
        scope: &FlexGenericScope,
    ) -> Result<FlexGenericDonorTransaction<T>, PortError>;
}
pub type SharedFlexGenericDonorAdmissionPort<T> = Arc<dyn FlexGenericDonorAdmissionPort<T>>;

#[cfg(test)]
mod registration_tests {
    use super::*;
    #[test]
    fn registration_is_explicit_namespaced_and_unique() {
        let mut donors = FlexDonorRegistry::default();
        assert!(!donors.admits(&FlexDonorId("case.record".into())));
        assert!(
            donors
                .register("case", "case.record", Resource::Posts)
                .is_ok()
        );
        assert!(donors.admits(&FlexDonorId("case.record".into())));
        assert!(
            donors
                .register("other", "case.record", Resource::Posts)
                .is_err()
        );
        assert!(
            donors
                .register("case", "case.record", Resource::Posts)
                .is_err()
        );
        assert!(
            donors
                .register("case", "case.bad-name", Resource::Posts)
                .is_err()
        );
        assert!(
            donors
                .declare(FlexDonorDescriptor {
                    owner: "legacy",
                    entity_type: "record",
                    resource: None,
                    storage: FlexDonorStorage::OwnerValues,
                    versioned: None,
                })
                .is_ok()
        );
        assert!(!donors.admits(&FlexDonorId("record".into())));
        assert_eq!(donors.iter().count(), 2);
    }
}
