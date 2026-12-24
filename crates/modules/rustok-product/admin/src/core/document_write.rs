/*
 * Copyright (c) 2026 RusTokRs.
 * Licensed under the Business Source License 1.1 with RusTok Additional Use Grant.
 * See the LICENSE file in the project root for full license terms.
 */

//! The editor document's immutable create/update caller request, independent of Product GET.
use super::write_journal::{
    JournalScope, JournalState, RecoveryQueryKey, WriteJournal, WriteJournalError, valid_uuid,
};
use crate::model::ProductDraft;
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct DocumentWriteScope {
    pub tenant_id: String,
    pub actor_id: String,
    // None identifies the new-product route, never a fabricated Product UUID.
    pub product_id: Option<String>,
    pub locale: String,
}

impl JournalScope for DocumentWriteScope {
    fn valid(&self) -> bool {
        valid_uuid(&self.tenant_id)
            && valid_uuid(&self.actor_id)
            && self.product_id.as_deref().is_none_or(valid_uuid)
            && rustok_api::TenantLocale::new(self.locale.as_str()).is_ok()
    }

    fn same_identity(&self, other: &Self) -> bool {
        self.tenant_id == other.tenant_id
            && self.actor_id == other.actor_id
            && self.product_id == other.product_id
    }

    fn storage_key<S: JournalState>(&self) -> String {
        format!(
            "{}:{}:{}:{}",
            S::STORAGE_PREFIX,
            self.tenant_id,
            self.actor_id,
            self.product_id.as_deref().unwrap_or("new")
        )
    }

    fn for_locale(&self, locale: String) -> Self {
        Self {
            locale,
            ..self.clone()
        }
    }
    #[cfg(any(target_arch = "wasm32", test))]
    fn product_id(&self) -> Option<&str> {
        self.product_id.as_deref()
    }
    #[cfg(any(target_arch = "wasm32", test))]
    fn peer_identity(&self, product_id: &str) -> Option<(String, String)> {
        (self
            .product_id
            .as_deref()
            .is_none_or(|expected| expected == product_id)
            && valid_uuid(product_id))
        .then(|| (self.tenant_id.clone(), self.actor_id.clone()))
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(tag = "phase", rename_all = "snake_case", deny_unknown_fields)]
pub(crate) enum DocumentWritePhase {
    Ready,
    Pending {
        draft: Box<ProductDraft>,
    },
    Confirmed {
        draft: Box<ProductDraft>,
        product_id: String,
    },
    Rejected {
        draft: Box<ProductDraft>,
    },
}

impl DocumentWritePhase {
    pub fn is_pending(&self) -> bool {
        matches!(self, Self::Pending { .. })
    }

    pub fn confirmed_id(&self) -> Option<&str> {
        match self {
            Self::Confirmed { product_id, .. } => Some(product_id),
            _ => None,
        }
    }

    pub fn pending(&self) -> Option<&ProductDraft> {
        match self {
            Self::Pending { draft } => Some(draft.as_ref()),
            _ => None,
        }
    }

    pub fn blocks_new_write(&self, creating: bool) -> bool {
        self.is_pending() || (creating && self.confirmed_id().is_some())
    }

    fn draft(&self) -> Option<&ProductDraft> {
        match self {
            Self::Ready => None,
            Self::Pending { draft } | Self::Confirmed { draft, .. } | Self::Rejected { draft } => {
                Some(draft.as_ref())
            }
        }
    }
}

impl JournalState for DocumentWritePhase {
    type Scope = DocumentWriteScope;
    const STORAGE_PREFIX: &'static str = "rustok.product.document_attempt";
    const DOCUMENT_QUERY: RecoveryQueryKey = RecoveryQueryKey::Document;

    fn ready() -> Self {
        Self::Ready
    }
    fn is_ready(&self) -> bool {
        matches!(self, Self::Ready)
    }
    fn is_terminal(&self) -> bool {
        matches!(self, Self::Confirmed { .. } | Self::Rejected { .. })
    }
    #[cfg(any(target_arch = "wasm32", test))]
    fn is_confirmed(&self) -> bool {
        matches!(self, Self::Confirmed { .. })
    }
    #[cfg(any(target_arch = "wasm32", test))]
    fn confirmed_product_ids(&self, _scope: &Self::Scope) -> Vec<String> {
        self.confirmed_id().map(str::to_owned).into_iter().collect()
    }
    fn valid(&self) -> bool {
        self.draft().is_none_or(|draft| {
            !draft.title.trim().is_empty()
                && rustok_api::TenantLocale::new(draft.locale.as_str()).is_ok()
                && draft
                    .status
                    .as_deref()
                    .is_some_and(|status| matches!(status, "DRAFT" | "ACTIVE" | "ARCHIVED"))
                && draft.revision.is_none_or(|revision| revision >= 0)
        }) && self.confirmed_id().is_none_or(valid_uuid)
    }
    fn matches_scope(&self, scope: &Self::Scope) -> bool {
        self.draft().is_none_or(|draft| {
            draft.locale == scope.locale
                && if scope.product_id.is_some() {
                    draft.revision.is_some()
                        && draft.variant_axes.is_empty()
                        && draft.initial_variants.is_none()
                } else {
                    draft.revision.is_none()
                }
        }) && self.confirmed_id().is_none_or(|id| {
            scope
                .product_id
                .as_deref()
                .is_none_or(|expected| expected == id)
        })
    }
    fn can_follow(&self, next: &Self) -> bool {
        match (self, next) {
            (Self::Ready, Self::Pending { .. }) => true,
            (
                Self::Pending { draft: previous },
                Self::Confirmed { draft, .. } | Self::Rejected { draft },
            ) => previous == draft,
            _ => false,
        }
    }
}

pub(crate) type DocumentWriteRecord = WriteJournal<DocumentWritePhase>;

impl WriteJournal<DocumentWritePhase> {
    pub fn begin_document(&self, draft: ProductDraft) -> Result<Self, WriteJournalError> {
        let mut next = self.clone();
        next.scope.locale = draft.locale.clone();
        next.state = DocumentWritePhase::Pending {
            draft: Box::new(draft),
        };
        if self.can_transition_to(&next) {
            Ok(next)
        } else {
            Err(WriteJournalError::Invalid)
        }
    }

    pub fn settle_document(&self, product_id: Option<String>) -> Result<Self, WriteJournalError> {
        let draft = self
            .state
            .pending()
            .ok_or(WriteJournalError::Changed)?
            .clone();
        let mut next = self.clone();
        next.state = match product_id {
            Some(product_id) => DocumentWritePhase::Confirmed {
                draft: Box::new(draft),
                product_id,
            },
            None => DocumentWritePhase::Rejected {
                draft: Box::new(draft),
            },
        };
        if self.can_transition_to(&next) {
            Ok(next)
        } else {
            Err(WriteJournalError::Invalid)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn id() -> String {
        "33333333-3333-3333-3333-333333333333".into()
    }

    fn scope(product_id: Option<String>) -> DocumentWriteScope {
        DocumentWriteScope {
            tenant_id: "11111111-1111-1111-1111-111111111111".into(),
            actor_id: "22222222-2222-2222-2222-222222222222".into(),
            product_id,
            locale: "en".into(),
        }
    }

    fn draft(revision: Option<i32>) -> ProductDraft {
        ProductDraft {
            title: "Original".into(),
            locale: "ru".into(),
            status: Some("ACTIVE".into()),
            revision,
            publish_now: true,
            ..Default::default()
        }
    }

    #[test]
    fn create_recovery_preserves_body_locale_key_and_confirmed_target() {
        let ready = DocumentWriteRecord::new(scope(None)).unwrap();
        let pending = ready.begin_document(draft(None)).unwrap();
        let restored =
            DocumentWriteRecord::decode(&pending.encode().unwrap(), &scope(None)).unwrap();
        assert_eq!(restored, pending);
        assert!(restored.state.blocks_new_write(true));
        assert!(restored.fresh("en".into()).is_err());
        let terminal = restored.settle_document(Some(id())).unwrap();
        assert_eq!(
            terminal.state.confirmed_product_ids(&terminal.scope),
            vec![id()]
        );
        assert!(terminal.state.blocks_new_write(true));
        assert_eq!(terminal.state.confirmed_id(), Some(id().as_str()));
        let fresh = terminal.fresh("en".into()).unwrap();
        assert_ne!(fresh.intent, pending.intent);
        assert_eq!(fresh.document_intent, pending.document_intent);
    }

    #[test]
    fn update_requires_revision_and_cannot_retarget_or_change_pending_body() {
        let ready = DocumentWriteRecord::new(scope(Some(id()))).unwrap();
        assert!(ready.begin_document(draft(None)).is_err());
        let pending = ready.begin_document(draft(Some(4))).unwrap();
        assert!(
            pending
                .settle_document(Some("44444444-4444-4444-4444-444444444444".into()))
                .is_err()
        );
        let terminal = pending.settle_document(Some(id())).unwrap();
        assert!(!terminal.state.blocks_new_write(false));
        let mut changed = terminal.clone();
        if let DocumentWritePhase::Confirmed { draft, .. } = &mut changed.state {
            draft.title = "Other".into();
        }
        assert!(!pending.can_transition_to(&changed));
        assert!(DocumentWriteRecord::decode(&pending.encode().unwrap(), &scope(None)).is_err());
        assert!(
            pending
                .settle_document(None)
                .unwrap()
                .fresh("en".into())
                .is_ok()
        );
    }
}
