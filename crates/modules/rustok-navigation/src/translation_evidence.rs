use chrono::Utc;
use rustok_api::StorageScope;
use rustok_core::generate_id;
use sea_orm::DatabaseTransaction;
use uuid::Uuid;

use crate::{NavigationResult, entities::translation_change};

pub(crate) const TRANSLATION_OWNER_SLUG: &str = "navigation";
pub(crate) const TRANSLATION_RESOURCE_KIND: &str = "menu";

pub(crate) struct TranslationChangeEvidence<'a> {
    pub storage: StorageScope,
    pub menu_id: Uuid,
    pub locale: &'a str,
    pub resource_revision: i64,
    pub target_revision: i64,
    pub operation: &'a str,
    pub lifecycle: &'a str,
}

pub(crate) async fn record_translation_change_in_tx(
    transaction: &DatabaseTransaction,
    evidence: TranslationChangeEvidence<'_>,
) -> NavigationResult<()> {
    evidence
        .storage
        .insert_on::<translation_change::Entity>(
            transaction,
            [translation_change::Model {
                id: generate_id(),
                resource_kind: TRANSLATION_RESOURCE_KIND.to_string(),
                resource_id: evidence.menu_id,
                locale: evidence.locale.to_string(),
                resource_revision: evidence.resource_revision,
                target_revision: evidence.target_revision,
                operation: evidence.operation.to_string(),
                lifecycle: evidence.lifecycle.to_string(),
                created_at: Utc::now().fixed_offset(),
                position: None,
            }],
        )
        .await?;

    Ok(())
}
