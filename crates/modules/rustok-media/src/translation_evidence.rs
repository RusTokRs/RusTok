use chrono::Utc;
use rustok_core::generate_id;
use sea_orm::{ActiveModelTrait, DatabaseTransaction, NotSet, Set};
use uuid::Uuid;

use crate::{Result, entities::translation_change::ActiveModel as TranslationChangeActiveModel};

pub(crate) const TRANSLATION_OWNER_SLUG: &str = "media";
pub(crate) const TRANSLATION_RESOURCE_KIND: &str = "asset";

pub(crate) struct TranslationChangeEvidence<'a> {
    pub tenant_id: Uuid,
    pub media_id: Uuid,
    pub locale: &'a str,
    pub resource_revision: &'a str,
    pub target_revision: i64,
    pub operation: &'a str,
    pub lifecycle: &'a str,
}

pub(crate) async fn record_translation_change_in_transaction(
    transaction: &DatabaseTransaction,
    evidence: TranslationChangeEvidence<'_>,
) -> Result<()> {
    TranslationChangeActiveModel {
        id: Set(generate_id()),
        tenant_id: Set(evidence.tenant_id),
        asset_id: Set(evidence.media_id),
        locale: Set(evidence.locale.to_string()),
        resource_revision: Set(evidence.resource_revision.to_string()),
        target_revision: Set(evidence.target_revision),
        operation: Set(evidence.operation.to_string()),
        lifecycle: Set(evidence.lifecycle.to_string()),
        created_at: Set(Utc::now().fixed_offset()),
        position: NotSet,
    }
    .insert(transaction)
    .await?;

    Ok(())
}
