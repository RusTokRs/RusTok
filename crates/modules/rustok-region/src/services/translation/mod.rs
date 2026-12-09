pub mod changes;
mod progress;

use std::collections::HashMap;

use crate::entities;
use rustok_api::{PortError, TenantLocale, sha256_digest};
use rustok_core::generate_id;
use rustok_outbox_storage::idempotency;
use sea_orm::{
    ActiveModelTrait, ColumnTrait, ConnectionTrait, DatabaseConnection, EntityTrait, QueryFilter,
    QueryOrder, QuerySelect, Set, TransactionTrait, sea_query::ExprTrait,
};
use serde::{Deserialize, Serialize};
use thiserror::Error;
use uuid::Uuid;

use self::changes::{RegionTranslationChangeLifecycle, record_region_translation_change_in_tx};
use crate::error::RegionError;

pub const MAX_REGION_TRANSLATION_RESOURCE_PAGE: u16 = 200;

#[derive(Debug, Error)]
pub enum RegionTranslationExactLocaleError {
    #[error(transparent)]
    Region(#[from] RegionError),

    #[error("Region translation source locale not found: {locale} for region {region_id}")]
    SourceLocaleNotFound { region_id: Uuid, locale: String },

    #[error(
        "Region translation target locale missing after apply: {locale} for region {region_id}"
    )]
    TargetLocaleMissingAfterApply { region_id: Uuid, locale: String },

    #[error("Region translation {revision} revision conflict")]
    RevisionConflict { revision: &'static str },

    #[error("Region translation owner receipt failed: {0}")]
    OperationReceipt(PortError),
}

impl From<sea_orm::DbErr> for RegionTranslationExactLocaleError {
    fn from(error: sea_orm::DbErr) -> Self {
        Self::Region(RegionError::Database(error))
    }
}

pub type RegionTranslationExactLocaleResult<T> = Result<T, RegionTranslationExactLocaleError>;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RegionTranslationExactLocaleRecord {
    pub locale: String,
    pub name: String,
}

impl From<entities::region_translation::Model> for RegionTranslationExactLocaleRecord {
    fn from(value: entities::region_translation::Model) -> Self {
        Self {
            locale: value.locale,
            name: value.name,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RegionTranslationExactLocaleSnapshot {
    pub region_id: Uuid,
    pub source_locale: String,
    pub target_locale: String,
    pub resource_revision: String,
    pub source_revision: String,
    pub target_revision: Option<String>,
    pub exact_locales: Vec<String>,
    pub source: RegionTranslationExactLocaleRecord,
    pub target: Option<RegionTranslationExactLocaleRecord>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RegionTranslationExactLocaleApply {
    pub source_locale: String,
    pub target_locale: String,
    pub name: String,
    pub expected_resource_revision: String,
    pub expected_source_revision: String,
    pub expected_target_revision: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RegionTranslationExactLocaleApplyReceipt {
    pub operation_id: Option<Uuid>,
    pub region_id: Uuid,
    pub resource_revision: String,
    pub target_revision: String,
    pub target: RegionTranslationExactLocaleRecord,
}

/// Region-owned exact-locale mutation boundary for Translation callers.
///
/// Resource/source/target revisions are semantic SHA-256 digests. The parent
/// Region row is the serialization lock shared with the canonical Region write
/// path, so one-locale CAS applies cannot race a sibling-locale replacement.
pub struct RegionTranslationService {
    db: DatabaseConnection,
}

impl RegionTranslationService {
    pub fn new(db: DatabaseConnection) -> Self {
        Self { db }
    }

    pub(crate) fn database(&self) -> &DatabaseConnection {
        &self.db
    }

    pub async fn list_exact_resources(
        &self,
        tenant_id: Uuid,
        source_locale: &str,
        target_locale: &str,
        after: Option<Uuid>,
        limit: u16,
    ) -> RegionTranslationExactLocaleResult<(Vec<RegionTranslationExactLocaleSnapshot>, Option<Uuid>)>
    {
        if tenant_id.is_nil() {
            return Err(RegionError::Validation(
                "Region translation tenant_id must not be nil".to_string(),
            )
            .into());
        }
        let source_locale = canonical_locale(source_locale)?;
        let target_locale = canonical_locale(target_locale)?;
        validate_locale_pair(&source_locale, &target_locale)?;
        if limit == 0 || limit > MAX_REGION_TRANSLATION_RESOURCE_PAGE {
            return Err(RegionError::Validation(format!(
                "Region translation resource page size must be between 1 and {MAX_REGION_TRANSLATION_RESOURCE_PAGE}"
            ))
            .into());
        }

        let source_region_ids = sea_orm::sea_query::Query::select()
            .column(entities::region_translation::Column::RegionId)
            .from(entities::region_translation::Entity)
            .and_where(
                sea_orm::sea_query::Expr::col(entities::region_translation::Column::Locale)
                    .eq(source_locale.clone()),
            )
            .to_owned();
        let mut query = entities::region::Entity::find()
            .filter(entities::region::Column::TenantId.eq(tenant_id))
            .filter(entities::region::Column::Id.in_subquery(source_region_ids))
            .order_by_asc(entities::region::Column::Id);
        if let Some(after) = after {
            if after.is_nil() {
                return Err(RegionError::Validation(
                    "Region translation cursor after must not be nil UUID".to_string(),
                )
                .into());
            }
            query = query.filter(entities::region::Column::Id.gt(after));
        }

        let mut regions = query.limit(u64::from(limit) + 1).all(&self.db).await?;
        let has_more = regions.len() > usize::from(limit);
        if has_more {
            regions.truncate(usize::from(limit));
        }
        let next_after = has_more
            .then(|| regions.last().map(|region| region.id))
            .flatten();
        if regions.is_empty() {
            return Ok((Vec::new(), None));
        }

        let region_ids = regions.iter().map(|region| region.id).collect::<Vec<_>>();
        let mut translations = load_translations_for_regions(&self.db, &region_ids)
            .await?
            .into_iter()
            .fold(
                HashMap::<Uuid, Vec<entities::region_translation::Model>>::new(),
                |mut grouped, translation| {
                    grouped
                        .entry(translation.region_id)
                        .or_default()
                        .push(translation);
                    grouped
                },
            );

        let mut snapshots = Vec::with_capacity(regions.len());
        for region in regions {
            let exact = translations.remove(&region.id).ok_or_else(|| {
                RegionTranslationExactLocaleError::SourceLocaleNotFound {
                    region_id: region.id,
                    locale: source_locale.clone(),
                }
            })?;
            snapshots.push(build_snapshot(
                region,
                exact,
                source_locale.clone(),
                target_locale.clone(),
            )?);
        }
        Ok((snapshots, next_after))
    }

    pub async fn read_exact_locale(
        &self,
        tenant_id: Uuid,
        region_id: Uuid,
        source_locale: &str,
        target_locale: &str,
    ) -> RegionTranslationExactLocaleResult<RegionTranslationExactLocaleSnapshot> {
        if tenant_id.is_nil() {
            return Err(RegionError::Validation(
                "Region translation tenant_id must not be nil".to_string(),
            )
            .into());
        }
        if region_id.is_nil() {
            return Err(RegionError::Validation(
                "Region translation region_id must not be nil".to_string(),
            )
            .into());
        }
        let source_locale = canonical_locale(source_locale)?;
        let target_locale = canonical_locale(target_locale)?;
        validate_locale_pair(&source_locale, &target_locale)?;

        let region = load_region(&self.db, tenant_id, region_id).await?;
        let translations = load_translations(&self.db, region_id).await?;
        build_snapshot(region, translations, source_locale, target_locale)
    }

    pub async fn apply_exact_locale(
        &self,
        tenant_id: Uuid,
        region_id: Uuid,
        request: RegionTranslationExactLocaleApply,
    ) -> RegionTranslationExactLocaleResult<RegionTranslationExactLocaleApplyReceipt> {
        self.apply_exact_locale_inner(tenant_id, region_id, request, None)
            .await
    }

    pub(crate) async fn apply_exact_locale_with_operation(
        &self,
        tenant_id: Uuid,
        region_id: Uuid,
        request: RegionTranslationExactLocaleApply,
        operation_lease: idempotency::Lease,
    ) -> RegionTranslationExactLocaleResult<RegionTranslationExactLocaleApplyReceipt> {
        self.apply_exact_locale_inner(tenant_id, region_id, request, Some(operation_lease))
            .await
    }

    async fn apply_exact_locale_inner(
        &self,
        tenant_id: Uuid,
        region_id: Uuid,
        request: RegionTranslationExactLocaleApply,
        operation_lease: Option<idempotency::Lease>,
    ) -> RegionTranslationExactLocaleResult<RegionTranslationExactLocaleApplyReceipt> {
        if tenant_id.is_nil() {
            return Err(RegionError::Validation(
                "Region translation tenant_id must not be nil".to_string(),
            )
            .into());
        }
        if region_id.is_nil() {
            return Err(RegionError::Validation(
                "Region translation region_id must not be nil".to_string(),
            )
            .into());
        }
        let source_locale = canonical_locale(&request.source_locale)?;
        let target_locale = canonical_locale(&request.target_locale)?;
        validate_locale_pair(&source_locale, &target_locale)?;
        let target_name = normalize_name(&request.name)?;

        let txn = self.db.begin().await?;
        let region = entities::region::Entity::find_by_id(region_id)
            .filter(entities::region::Column::TenantId.eq(tenant_id))
            .lock_exclusive()
            .one(&txn)
            .await?
            .ok_or(RegionError::RegionNotFound(region_id))?;
        let translations = load_translations(&txn, region_id).await?;
        let source = exact_locale_row(&translations, &source_locale).ok_or_else(|| {
            RegionTranslationExactLocaleError::SourceLocaleNotFound {
                region_id,
                locale: source_locale.clone(),
            }
        })?;
        let target = exact_locale_row(&translations, &target_locale);

        let current_resource_revision = resource_revision(&region, &translations);
        let current_source_revision = locale_revision(source);
        let current_target_revision = target.map(locale_revision);
        ensure_revision(
            "resource",
            &request.expected_resource_revision,
            &current_resource_revision,
        )?;
        ensure_revision(
            "source",
            &request.expected_source_revision,
            &current_source_revision,
        )?;
        if request.expected_target_revision != current_target_revision {
            txn.rollback().await?;
            return Err(RegionTranslationExactLocaleError::RevisionConflict { revision: "target" });
        }

        let unchanged = target.is_some_and(|existing| existing.name == target_name);
        if !unchanged {
            if let Some(existing) = target.cloned() {
                let mut active: entities::region_translation::ActiveModel = existing.into();
                active.name = Set(target_name);
                active.update(&txn).await?;
            } else {
                entities::region_translation::ActiveModel {
                    id: Set(generate_id()),
                    region_id: Set(region_id),
                    locale: Set(target_locale.clone()),
                    name: Set(target_name),
                }
                .insert(&txn)
                .await?;
            }
        }

        let translations_after = load_translations(&txn, region_id).await?;
        let target_after = exact_locale_row(&translations_after, &target_locale)
            .cloned()
            .ok_or_else(
                || RegionTranslationExactLocaleError::TargetLocaleMissingAfterApply {
                    region_id,
                    locale: target_locale.clone(),
                },
            )?;
        let resource_revision = resource_revision(&region, &translations_after);
        let operation_id = operation_lease
            .map(|lease| lease.operation_id)
            .or_else(|| (!unchanged).then(generate_id));

        if !unchanged {
            let op_id = operation_id.ok_or_else(|| {
                RegionTranslationExactLocaleError::Region(RegionError::Validation(
                    "changed Region translation apply requires operation id".to_string(),
                ))
            })?;
            record_region_translation_change_in_tx(
                &txn,
                tenant_id,
                region_id,
                op_id,
                &resource_revision,
                RegionTranslationChangeLifecycle::Active,
            )
            .await?;
        }

        let receipt = RegionTranslationExactLocaleApplyReceipt {
            operation_id,
            region_id,
            resource_revision,
            target_revision: locale_revision(&target_after),
            target: RegionTranslationExactLocaleRecord::from(target_after),
        };
        if let Some(lease) = operation_lease {
            idempotency::complete(&txn, lease, &receipt)
                .await
                .map_err(RegionTranslationExactLocaleError::OperationReceipt)?;
        }
        txn.commit().await?;
        Ok(receipt)
    }
}

async fn load_region<C>(
    db: &C,
    tenant_id: Uuid,
    region_id: Uuid,
) -> RegionTranslationExactLocaleResult<entities::region::Model>
where
    C: ConnectionTrait,
{
    entities::region::Entity::find_by_id(region_id)
        .filter(entities::region::Column::TenantId.eq(tenant_id))
        .one(db)
        .await?
        .ok_or_else(|| RegionError::RegionNotFound(region_id).into())
}

async fn load_translations<C>(
    db: &C,
    region_id: Uuid,
) -> RegionTranslationExactLocaleResult<Vec<entities::region_translation::Model>>
where
    C: ConnectionTrait,
{
    Ok(entities::region_translation::Entity::find()
        .filter(entities::region_translation::Column::RegionId.eq(region_id))
        .order_by_asc(entities::region_translation::Column::Locale)
        .all(db)
        .await?)
}

async fn load_translations_for_regions<C>(
    db: &C,
    region_ids: &[Uuid],
) -> RegionTranslationExactLocaleResult<Vec<entities::region_translation::Model>>
where
    C: ConnectionTrait,
{
    if region_ids.is_empty() {
        return Ok(Vec::new());
    }
    Ok(entities::region_translation::Entity::find()
        .filter(entities::region_translation::Column::RegionId.is_in(region_ids.to_vec()))
        .order_by_asc(entities::region_translation::Column::RegionId)
        .order_by_asc(entities::region_translation::Column::Locale)
        .all(db)
        .await?)
}

fn build_snapshot(
    region: entities::region::Model,
    translations: Vec<entities::region_translation::Model>,
    source_locale: String,
    target_locale: String,
) -> RegionTranslationExactLocaleResult<RegionTranslationExactLocaleSnapshot> {
    let source = exact_locale_row(&translations, &source_locale)
        .cloned()
        .ok_or_else(|| RegionTranslationExactLocaleError::SourceLocaleNotFound {
            region_id: region.id,
            locale: source_locale.clone(),
        })?;
    let target = exact_locale_row(&translations, &target_locale).cloned();
    let resource_revision = resource_revision(&region, &translations);
    let source_revision = locale_revision(&source);
    let target_revision = target.as_ref().map(locale_revision);
    let exact_locales = translations
        .iter()
        .map(|translation| {
            TenantLocale::new(&translation.locale)
                .map(TenantLocale::into_inner)
                .map_err(|error| {
                    RegionTranslationExactLocaleError::Region(RegionError::Validation(format!(
                        "invalid region translation locale `{}`: {error}",
                        translation.locale
                    )))
                })
        })
        .collect::<Result<Vec<_>, _>>()?;

    Ok(RegionTranslationExactLocaleSnapshot {
        region_id: region.id,
        source_locale,
        target_locale,
        resource_revision,
        source_revision,
        target_revision,
        exact_locales,
        source: RegionTranslationExactLocaleRecord::from(source),
        target: target.map(RegionTranslationExactLocaleRecord::from),
    })
}

fn exact_locale_row<'a>(
    translations: &'a [entities::region_translation::Model],
    locale: &str,
) -> Option<&'a entities::region_translation::Model> {
    translations
        .iter()
        .find(|translation| translation.locale == locale)
}

fn canonical_locale(locale: &str) -> RegionTranslationExactLocaleResult<String> {
    TenantLocale::new(locale)
        .map(TenantLocale::into_inner)
        .map_err(|error| RegionError::Validation(error.to_string()).into())
}

fn validate_locale_pair(
    source_locale: &str,
    target_locale: &str,
) -> RegionTranslationExactLocaleResult<()> {
    if source_locale == target_locale {
        return Err(RegionError::Validation(
            "Region translation source and target locale must differ".to_string(),
        )
        .into());
    }
    Ok(())
}

pub(crate) const REGION_TRANSLATION_NAME_MAX: u32 = 100;

fn normalize_name(name: &str) -> RegionTranslationExactLocaleResult<String> {
    let name = name.trim();
    if name.is_empty() {
        return Err(RegionError::Validation("Region name cannot be empty".to_string()).into());
    }
    if name.chars().count() > REGION_TRANSLATION_NAME_MAX as usize {
        return Err(RegionError::Validation(
            "Region name must be at most 100 characters".to_string(),
        )
        .into());
    }
    Ok(name.to_string())
}

fn ensure_revision(
    revision: &'static str,
    expected: &str,
    current: &str,
) -> RegionTranslationExactLocaleResult<()> {
    if expected != current {
        return Err(RegionTranslationExactLocaleError::RevisionConflict { revision });
    }
    Ok(())
}

pub(crate) fn resource_revision(
    region: &entities::region::Model,
    translations: &[entities::region_translation::Model],
) -> String {
    let mut payload = Vec::new();
    append_text(&mut payload, "rustok-region/translation-resource/v1");
    append_text(&mut payload, &region.id.to_string());
    append_text(&mut payload, &region.tenant_id.to_string());
    for translation in translations {
        append_translation(&mut payload, translation);
    }
    digest_revision(&payload)
}

fn locale_revision(translation: &entities::region_translation::Model) -> String {
    let mut payload = Vec::new();
    append_text(&mut payload, "rustok-region/translation-locale/v1");
    append_translation(&mut payload, translation);
    digest_revision(&payload)
}

fn append_translation(payload: &mut Vec<u8>, translation: &entities::region_translation::Model) {
    append_text(payload, &translation.region_id.to_string());
    append_text(payload, &translation.locale);
    append_text(payload, &translation.name);
}

fn append_text(payload: &mut Vec<u8>, value: &str) {
    payload.extend_from_slice(&(value.len() as u64).to_be_bytes());
    payload.extend_from_slice(value.as_bytes());
}

fn digest_revision(payload: &[u8]) -> String {
    const HEX_DIGITS: &[u8; 16] = b"0123456789abcdef";
    let digest = sha256_digest(&[payload]);
    let mut revision = String::with_capacity(71);
    revision.push_str("sha256:");
    for byte in digest {
        revision.push(HEX_DIGITS[(byte >> 4) as usize] as char);
        revision.push(HEX_DIGITS[(byte & 0x0f) as usize] as char);
    }
    revision
}
