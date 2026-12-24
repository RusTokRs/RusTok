//! Native owner contract for posted-document annotations, not journal posting.
use async_trait::async_trait;
use rustok_api::{PortError, RuntimeLocale};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::sync::Arc;
use uuid::Uuid;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AccountingAnnotationScope {
    pub tenant_id: Uuid,
    pub journal_id: Uuid,
}
impl AccountingAnnotationScope {
    pub fn validate(self) -> Result<(), PortError> {
        if self.tenant_id.is_nil() || self.journal_id.is_nil() {
            return Err(PortError::validation(
                "accounting.annotation_scope_invalid",
                "Annotation scope requires exact identities",
            ));
        }
        Ok(())
    }
}
/// Stored unknown provenance is never an admissible authoring locale.
pub fn validate_annotation_locale(locale: &str) -> Result<(), PortError> {
    if !RuntimeLocale::new(locale).is_ok_and(|canonical| canonical.as_str() == locale) {
        return Err(PortError::validation(
            "accounting.annotation_locale_invalid",
            "Annotation locale must be canonical and runtime-admissible",
        ));
    }
    Ok(())
}
fn invalid_proof() -> PortError {
    PortError::invariant_violation(
        "accounting.annotation_proof_invalid",
        "Annotation evidence does not match the requested document",
    )
}
fn verify_values(values: &Option<Value>) -> Result<(), PortError> {
    if values.as_ref().is_some_and(|value| !value.is_object()) {
        return Err(invalid_proof());
    }
    Ok(())
}
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct AccountingAnnotationReadProof {
    pub scope: AccountingAnnotationScope,
    pub locale: String,
    pub fallback_locale: String,
    pub values: Option<Value>,
}
impl AccountingAnnotationReadProof {
    pub fn verify(
        self,
        scope: AccountingAnnotationScope,
        locale: &str,
        fallback: &str,
    ) -> Result<Option<Value>, PortError> {
        scope.validate()?;
        validate_annotation_locale(locale)?;
        validate_annotation_locale(fallback)?;
        if self.scope != scope || self.locale != locale || self.fallback_locale != fallback {
            return Err(invalid_proof());
        }
        verify_values(&self.values)?;
        Ok(self.values)
    }
}
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct AccountingAnnotationWriteProof {
    pub scope: AccountingAnnotationScope,
    pub actor: Uuid,
    /// Exact update locale; None identifies a clear of all annotations.
    pub locale: Option<String>,
    pub values: Option<Value>,
}
impl AccountingAnnotationWriteProof {
    pub fn verify(
        self,
        scope: AccountingAnnotationScope,
        actor: Uuid,
        locale: Option<&str>,
    ) -> Result<Option<Value>, PortError> {
        scope.validate()?;
        if let Some(locale) = locale {
            validate_annotation_locale(locale)?;
        }
        if actor.is_nil()
            || self.scope != scope
            || self.actor != actor
            || self.locale.as_deref() != locale
            || (locale.is_none() && self.values.is_some())
        {
            return Err(invalid_proof());
        }
        verify_values(&self.values)?;
        Ok(self.values)
    }
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AccountingAnnotationEditorProof {
    pub scope: AccountingAnnotationScope,
    pub actor: Option<Uuid>,
}
impl AccountingAnnotationEditorProof {
    pub fn verify(self, scope: AccountingAnnotationScope) -> Result<Option<Uuid>, PortError> {
        scope.validate()?;
        if self.scope != scope || self.actor.is_some_and(|id| id.is_nil()) {
            return Err(invalid_proof());
        }
        Ok(self.actor)
    }
}

/// Caller admits Accounting + Flex and a direct authenticated actor. Native
/// provider reads the selected Flex schema in the same snapshot/transaction;
/// lock schema before annotation storage on update. The caller commits.
#[async_trait]
pub trait AccountingDocumentAnnotationsPort<T: Sync>: Send + Sync {
    async fn read_on(
        &self,
        tx: &T,
        scope: AccountingAnnotationScope,
        locale: &str,
        fallback: &str,
    ) -> Result<AccountingAnnotationReadProof, PortError>;
    async fn update_in_tx(
        &self,
        tx: &T,
        scope: AccountingAnnotationScope,
        actor: Uuid,
        locale: &str,
        payload: Option<Value>,
    ) -> Result<AccountingAnnotationWriteProof, PortError>;
    async fn clear_in_tx(
        &self,
        tx: &T,
        scope: AccountingAnnotationScope,
        actor: Uuid,
    ) -> Result<AccountingAnnotationWriteProof, PortError>;
    async fn last_editor_on(
        &self,
        tx: &T,
        scope: AccountingAnnotationScope,
    ) -> Result<AccountingAnnotationEditorProof, PortError>;
}
pub type SharedAccountingDocumentAnnotationsPort<T> = Arc<dyn AccountingDocumentAnnotationsPort<T>>;
