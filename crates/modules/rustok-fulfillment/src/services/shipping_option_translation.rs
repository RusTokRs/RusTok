use std::{
    collections::{BTreeSet, HashMap},
    fmt::Write as _,
};

use rustok_api::{PortError, TenantLocale, UNKNOWN_PROVENANCE_LOCALE, sha256_digest};
use rustok_core::generate_id;
use rustok_outbox_storage::idempotency;
use sea_orm::{
    ColumnTrait, ConnectionTrait, DatabaseBackend, DatabaseConnection, EntityTrait, QueryFilter,
    QueryOrder, QuerySelect, RelationTrait, Statement, TransactionTrait,
    sea_query::{Expr, ExprTrait, Query},
};
use serde::{Deserialize, Serialize};
use thiserror::Error;
use uuid::Uuid;

use crate::{
    entities::{shipping_option, shipping_option_translation},
    translation_changes::{
        ShippingOptionTranslationChangeLifecycle, record_shipping_option_translation_change_in_tx,
    },
};

pub const MAX_SHIPPING_OPTION_TRANSLATION_RESOURCE_PAGE: u16 = 200;

#[derive(Debug, Error)]
pub enum ShippingOptionTranslationExactLocaleError {
    #[error("Shipping option not found: {0}")]
    ShippingOptionNotFound(Uuid),

    #[error(
        "Shipping option translation source locale not found: {locale} for shipping option {shipping_option_id}"
    )]
    SourceLocaleNotFound {
        shipping_option_id: Uuid,
        locale: String,
    },

    #[error(
        "Shipping option translation target locale missing after apply: {locale} for shipping option {shipping_option_id}"
    )]
    TargetLocaleMissingAfterApply {
        shipping_option_id: Uuid,
        locale: String,
    },

    #[error("Shipping option translation {revision} revision conflict")]
    RevisionConflict { revision: &'static str },

    #[error("Shipping option translation validation failed: {0}")]
    Validation(String),

    #[error("Shipping option translation owner receipt failed: {0}")]
    OperationReceipt(PortError),

    #[error(transparent)]
    Database(#[from] sea_orm::DbErr),
}

pub type ShippingOptionTranslationExactLocaleResult<T> =
    Result<T, ShippingOptionTranslationExactLocaleError>;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ShippingOptionTranslationExactLocaleRecord {
    pub locale: String,
    pub name: String,
}

impl From<shipping_option_translation::Model> for ShippingOptionTranslationExactLocaleRecord {
    fn from(value: shipping_option_translation::Model) -> Self {
        Self {
            locale: value.locale,
            name: value.name,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ShippingOptionTranslationExactLocaleSnapshot {
    pub shipping_option_id: Uuid,
    pub active: bool,
    pub source_locale: String,
    pub target_locale: String,
    pub resource_revision: String,
    pub source_revision: String,
    pub target_revision: Option<String>,
    pub exact_locales: Vec<String>,
    pub source: ShippingOptionTranslationExactLocaleRecord,
    pub target: Option<ShippingOptionTranslationExactLocaleRecord>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ShippingOptionTranslationExactLocaleApply {
    pub source_locale: String,
    pub target_locale: String,
    pub name: String,
    pub expected_resource_revision: String,
    pub expected_source_revision: String,
    pub expected_target_revision: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ShippingOptionTranslationExactLocaleApplyReceipt {
    pub operation_id: Option<Uuid>,
    pub shipping_option_id: Uuid,
    pub resource_revision: String,
    pub target_revision: String,
    pub target: ShippingOptionTranslationExactLocaleRecord,
}

/// Fulfillment-owned exact-locale mutation boundary for Shipping Option presentation copy.
///
/// The parent Shipping Option row is locked for the complete compare-and-swap mutation so all
/// Translation callers serialize on owner state. Revisions intentionally cover only owner identity
/// plus localized `name`; amount, currency, provider, shipping-profile rules, metadata and active
/// state are operational Fulfillment data and are excluded from Translation revisions.
pub struct ShippingOptionTranslationService {
    db: DatabaseConnection,
}

impl ShippingOptionTranslationService {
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
    ) -> ShippingOptionTranslationExactLocaleResult<(
        Vec<ShippingOptionTranslationExactLocaleSnapshot>,
        Option<Uuid>,
    )> {
        validate_tenant(tenant_id)?;
        let source_locale = canonical_locale(source_locale)?;
        let target_locale = canonical_locale(target_locale)?;
        validate_locale_pair(&source_locale, &target_locale)?;
        if limit == 0 || limit > MAX_SHIPPING_OPTION_TRANSLATION_RESOURCE_PAGE {
            return Err(ShippingOptionTranslationExactLocaleError::Validation(
                format!(
                    "Fulfillment translation resource page size must be between 1 and {MAX_SHIPPING_OPTION_TRANSLATION_RESOURCE_PAGE}"
                ),
            ));
        }

        let source_shipping_option_ids = sea_orm::sea_query::Query::select()
            .column(shipping_option_translation::Column::ShippingOptionId)
            .from(shipping_option_translation::Entity)
            .and_where(
                sea_orm::sea_query::Expr::col(shipping_option_translation::Column::Locale)
                    .eq(source_locale.clone()),
            )
            .to_owned();
        let mut query = shipping_option::Entity::find()
            .filter(shipping_option::Column::TenantId.eq(tenant_id))
            .filter(shipping_option::Column::Id.in_subquery(source_shipping_option_ids))
            .order_by_asc(shipping_option::Column::Id);
        if let Some(after) = after {
            query = query.filter(shipping_option::Column::Id.gt(after));
        }

        let mut options = query.limit(u64::from(limit) + 1).all(&self.db).await?;
        let has_more = options.len() > usize::from(limit);
        if has_more {
            options.truncate(usize::from(limit));
        }
        let next_after = has_more
            .then(|| options.last().map(|option| option.id))
            .flatten();
        if options.is_empty() {
            return Ok((Vec::new(), None));
        }

        let option_ids = options.iter().map(|option| option.id).collect::<Vec<_>>();
        let mut translations =
            load_translations_for_shipping_options(&self.db, tenant_id, &option_ids)
                .await?
                .into_iter()
                .fold(
                    HashMap::<Uuid, Vec<shipping_option_translation::Model>>::new(),
                    |mut grouped, translation| {
                        grouped
                            .entry(translation.shipping_option_id)
                            .or_default()
                            .push(translation);
                        grouped
                    },
                );

        let mut snapshots = Vec::with_capacity(options.len());
        for option in options {
            let exact = translations.remove(&option.id).ok_or_else(|| {
                ShippingOptionTranslationExactLocaleError::SourceLocaleNotFound {
                    shipping_option_id: option.id,
                    locale: source_locale.clone(),
                }
            })?;
            snapshots.push(build_snapshot(
                option,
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
        shipping_option_id: Uuid,
        source_locale: &str,
        target_locale: &str,
    ) -> ShippingOptionTranslationExactLocaleResult<ShippingOptionTranslationExactLocaleSnapshot>
    {
        validate_tenant(tenant_id)?;
        let source_locale = canonical_locale(source_locale)?;
        let target_locale = canonical_locale(target_locale)?;
        validate_locale_pair(&source_locale, &target_locale)?;

        let option = load_shipping_option(&self.db, tenant_id, shipping_option_id).await?;
        let translations = load_translations(&self.db, tenant_id, shipping_option_id).await?;
        build_snapshot(option, translations, source_locale, target_locale)
    }

    pub async fn apply_exact_locale(
        &self,
        tenant_id: Uuid,
        shipping_option_id: Uuid,
        request: ShippingOptionTranslationExactLocaleApply,
    ) -> ShippingOptionTranslationExactLocaleResult<ShippingOptionTranslationExactLocaleApplyReceipt>
    {
        self.apply_exact_locale_inner(tenant_id, shipping_option_id, request, None)
            .await
    }

    pub(crate) async fn apply_exact_locale_with_operation(
        &self,
        tenant_id: Uuid,
        shipping_option_id: Uuid,
        request: ShippingOptionTranslationExactLocaleApply,
        operation_lease: idempotency::Lease,
    ) -> ShippingOptionTranslationExactLocaleResult<ShippingOptionTranslationExactLocaleApplyReceipt>
    {
        self.apply_exact_locale_inner(
            tenant_id,
            shipping_option_id,
            request,
            Some(operation_lease),
        )
        .await
    }

    async fn apply_exact_locale_inner(
        &self,
        tenant_id: Uuid,
        shipping_option_id: Uuid,
        request: ShippingOptionTranslationExactLocaleApply,
        operation_lease: Option<idempotency::Lease>,
    ) -> ShippingOptionTranslationExactLocaleResult<ShippingOptionTranslationExactLocaleApplyReceipt>
    {
        validate_tenant(tenant_id)?;
        let source_locale = canonical_locale(&request.source_locale)?;
        let target_locale = canonical_locale(&request.target_locale)?;
        validate_locale_pair(&source_locale, &target_locale)?;
        let target_name = normalize_name(&request.name)?;

        let txn = self.db.begin().await?;
        let option = shipping_option::Entity::find_by_id(shipping_option_id)
            .filter(shipping_option::Column::TenantId.eq(tenant_id))
            .lock_exclusive()
            .one(&txn)
            .await?
            .ok_or(
                ShippingOptionTranslationExactLocaleError::ShippingOptionNotFound(
                    shipping_option_id,
                ),
            )?;
        let translations = load_translations(&txn, tenant_id, shipping_option_id).await?;
        let source = exact_locale_row(&translations, &source_locale).ok_or_else(|| {
            ShippingOptionTranslationExactLocaleError::SourceLocaleNotFound {
                shipping_option_id,
                locale: source_locale.clone(),
            }
        })?;
        let target = exact_locale_row(&translations, &target_locale);

        ensure_revision(
            "resource",
            &request.expected_resource_revision,
            &resource_revision(&option, &translations),
        )?;
        ensure_revision(
            "source",
            &request.expected_source_revision,
            &locale_revision(source),
        )?;
        let current_target_revision = target.map(locale_revision);
        if request.expected_target_revision != current_target_revision {
            txn.rollback().await?;
            return Err(
                ShippingOptionTranslationExactLocaleError::RevisionConflict { revision: "target" },
            );
        }

        let unchanged = target.is_some_and(|existing| existing.name == target_name);
        if !unchanged {
            if let Some(existing) = target.cloned() {
                let update_result = shipping_option_translation::Entity::update_many()
                    .col_expr(
                        shipping_option_translation::Column::Name,
                        Expr::value(target_name.clone()),
                    )
                    .filter(shipping_option_translation::Column::Id.eq(existing.id))
                    .filter(
                        shipping_option_translation::Column::ShippingOptionId
                            .eq(shipping_option_id),
                    )
                    .filter(shipping_option_tenant_exists(tenant_id, shipping_option_id))
                    .exec(&txn)
                    .await?;
                if update_result.rows_affected != 1 {
                    txn.rollback().await?;
                    return Err(ShippingOptionTranslationExactLocaleError::Database(
                        sea_orm::DbErr::RecordNotUpdated,
                    ));
                }
            } else {
                insert_translation_for_tenant(
                    &txn,
                    tenant_id,
                    shipping_option_id,
                    &target_locale,
                    &target_name,
                )
                .await?;
            }
        }

        let translations_after = load_translations(&txn, tenant_id, shipping_option_id).await?;
        let target_after = exact_locale_row(&translations_after, &target_locale)
            .cloned()
            .ok_or_else(|| {
                ShippingOptionTranslationExactLocaleError::TargetLocaleMissingAfterApply {
                    shipping_option_id,
                    locale: target_locale.clone(),
                }
            })?;
        let resource_revision = resource_revision(&option, &translations_after);
        let operation_id = operation_lease.map(|lease| lease.operation_id);
        if !unchanged {
            record_shipping_option_translation_change_in_tx(
                &txn,
                tenant_id,
                shipping_option_id,
                operation_id.unwrap_or_else(generate_id),
                &resource_revision,
                ShippingOptionTranslationChangeLifecycle::from(option.active),
            )
            .await?;
        }
        let receipt = ShippingOptionTranslationExactLocaleApplyReceipt {
            operation_id,
            shipping_option_id,
            resource_revision,
            target_revision: locale_revision(&target_after),
            target: ShippingOptionTranslationExactLocaleRecord::from(target_after),
        };
        if let Some(lease) = operation_lease {
            idempotency::complete(&txn, lease, &receipt)
                .await
                .map_err(ShippingOptionTranslationExactLocaleError::OperationReceipt)?;
        }

        txn.commit().await?;
        Ok(receipt)
    }
}

async fn load_shipping_option<C>(
    db: &C,
    tenant_id: Uuid,
    shipping_option_id: Uuid,
) -> ShippingOptionTranslationExactLocaleResult<shipping_option::Model>
where
    C: ConnectionTrait,
{
    shipping_option::Entity::find_by_id(shipping_option_id)
        .filter(shipping_option::Column::TenantId.eq(tenant_id))
        .one(db)
        .await?
        .ok_or(
            ShippingOptionTranslationExactLocaleError::ShippingOptionNotFound(shipping_option_id),
        )
}

async fn load_translations<C>(
    db: &C,
    tenant_id: Uuid,
    shipping_option_id: Uuid,
) -> ShippingOptionTranslationExactLocaleResult<Vec<shipping_option_translation::Model>>
where
    C: ConnectionTrait,
{
    Ok(shipping_option_translation::Entity::find()
        .join(
            sea_orm::JoinType::InnerJoin,
            shipping_option_translation::Relation::ShippingOption.def(),
        )
        .filter(shipping_option::Column::TenantId.eq(tenant_id))
        .filter(shipping_option_translation::Column::ShippingOptionId.eq(shipping_option_id))
        .order_by_asc(shipping_option_translation::Column::Locale)
        .all(db)
        .await?)
}

async fn load_translations_for_shipping_options<C>(
    db: &C,
    tenant_id: Uuid,
    shipping_option_ids: &[Uuid],
) -> ShippingOptionTranslationExactLocaleResult<Vec<shipping_option_translation::Model>>
where
    C: ConnectionTrait,
{
    if shipping_option_ids.is_empty() {
        return Ok(Vec::new());
    }
    Ok(shipping_option_translation::Entity::find()
        .join(
            sea_orm::JoinType::InnerJoin,
            shipping_option_translation::Relation::ShippingOption.def(),
        )
        .filter(shipping_option::Column::TenantId.eq(tenant_id))
        .filter(
            shipping_option_translation::Column::ShippingOptionId
                .is_in(shipping_option_ids.to_vec()),
        )
        .order_by_asc(shipping_option_translation::Column::ShippingOptionId)
        .order_by_asc(shipping_option_translation::Column::Locale)
        .all(db)
        .await?)
}

fn shipping_option_tenant_exists(
    tenant_id: Uuid,
    shipping_option_id: Uuid,
) -> sea_orm::sea_query::SimpleExpr {
    Expr::exists(
        Query::select()
            .column(shipping_option::Column::Id)
            .from(shipping_option::Entity)
            .and_where(shipping_option::Column::Id.eq(shipping_option_id))
            .and_where(shipping_option::Column::TenantId.eq(tenant_id))
            .to_owned(),
    )
}

async fn insert_translation_for_tenant(
    txn: &sea_orm::DatabaseTransaction,
    tenant_id: Uuid,
    shipping_option_id: Uuid,
    locale: &str,
    name: &str,
) -> ShippingOptionTranslationExactLocaleResult<()> {
    let backend = txn.get_database_backend();
    let sql = match backend {
        DatabaseBackend::Postgres => {
            r#"
INSERT INTO shipping_option_translations (id, shipping_option_id, locale, name)
SELECT $1, id, $2, $3
FROM shipping_options
WHERE id = $4 AND tenant_id = $5
"#
        }
        _ => {
            r#"
INSERT INTO shipping_option_translations (id, shipping_option_id, locale, name)
SELECT ?, id, ?, ?
FROM shipping_options
WHERE id = ? AND tenant_id = ?
"#
        }
    };
    let result = txn
        .execute_raw(Statement::from_sql_and_values(
            backend,
            sql.to_string(),
            vec![
                generate_id().into(),
                locale.to_string().into(),
                name.to_string().into(),
                shipping_option_id.into(),
                tenant_id.into(),
            ],
        ))
        .await?;
    if result.rows_affected() != 1 {
        return Err(
            ShippingOptionTranslationExactLocaleError::ShippingOptionNotFound(shipping_option_id),
        );
    }
    Ok(())
}

fn build_snapshot(
    option: shipping_option::Model,
    translations: Vec<shipping_option_translation::Model>,
    source_locale: String,
    target_locale: String,
) -> ShippingOptionTranslationExactLocaleResult<ShippingOptionTranslationExactLocaleSnapshot> {
    let source = exact_locale_row(&translations, &source_locale)
        .cloned()
        .ok_or_else(
            || ShippingOptionTranslationExactLocaleError::SourceLocaleNotFound {
                shipping_option_id: option.id,
                locale: source_locale.clone(),
            },
        )?;
    let target = exact_locale_row(&translations, &target_locale).cloned();
    let resource_revision = resource_revision(&option, &translations);
    let source_revision = locale_revision(&source);
    let target_revision = target.as_ref().map(locale_revision);
    let exact_locales = exact_locales(&translations)?;

    Ok(ShippingOptionTranslationExactLocaleSnapshot {
        shipping_option_id: option.id,
        active: option.active,
        source_locale,
        target_locale,
        resource_revision,
        source_revision,
        target_revision,
        exact_locales,
        source: ShippingOptionTranslationExactLocaleRecord::from(source),
        target: target.map(ShippingOptionTranslationExactLocaleRecord::from),
    })
}

fn exact_locale_row<'a>(
    translations: &'a [shipping_option_translation::Model],
    locale: &str,
) -> Option<&'a shipping_option_translation::Model> {
    translations
        .iter()
        .find(|translation| translation.locale == locale)
}

fn exact_locales(
    translations: &[shipping_option_translation::Model],
) -> ShippingOptionTranslationExactLocaleResult<Vec<String>> {
    let mut seen = BTreeSet::new();
    let mut locales = Vec::with_capacity(translations.len());

    for translation in translations {
        if translation.locale == UNKNOWN_PROVENANCE_LOCALE {
            continue;
        }
        let locale = TenantLocale::new(&translation.locale).map_err(|error| {
            ShippingOptionTranslationExactLocaleError::Validation(format!(
                "Shipping option translation contains an invalid persisted locale: {error}"
            ))
        })?;
        if locale.as_str() != translation.locale {
            return Err(ShippingOptionTranslationExactLocaleError::Validation(
                "Shipping option translation contains a non-canonical persisted locale".to_string(),
            ));
        }
        if !seen.insert(locale.as_str().to_string()) {
            return Err(ShippingOptionTranslationExactLocaleError::Validation(
                "Shipping option translations contain duplicate canonical locales".to_string(),
            ));
        }
        locales.push(locale.into_inner());
    }

    Ok(locales)
}

fn validate_tenant(tenant_id: Uuid) -> ShippingOptionTranslationExactLocaleResult<()> {
    if tenant_id.is_nil() {
        return Err(ShippingOptionTranslationExactLocaleError::Validation(
            "Fulfillment translation tenant_id must not be nil".to_string(),
        ));
    }
    Ok(())
}

fn canonical_locale(locale: &str) -> ShippingOptionTranslationExactLocaleResult<String> {
    TenantLocale::new(locale)
        .map(TenantLocale::into_inner)
        .map_err(|error| ShippingOptionTranslationExactLocaleError::Validation(error.to_string()))
}

fn validate_locale_pair(
    source_locale: &str,
    target_locale: &str,
) -> ShippingOptionTranslationExactLocaleResult<()> {
    if source_locale == target_locale {
        return Err(ShippingOptionTranslationExactLocaleError::Validation(
            "Shipping option translation source and target locale must differ".to_string(),
        ));
    }
    Ok(())
}

pub(crate) const SHIPPING_OPTION_TRANSLATION_NAME_MAX: u32 = 120;

fn normalize_name(name: &str) -> ShippingOptionTranslationExactLocaleResult<String> {
    let name = name.trim();
    if name.is_empty() {
        return Err(ShippingOptionTranslationExactLocaleError::Validation(
            "Shipping option name cannot be empty".to_string(),
        ));
    }
    if name.chars().count() > SHIPPING_OPTION_TRANSLATION_NAME_MAX as usize {
        return Err(ShippingOptionTranslationExactLocaleError::Validation(
            "Shipping option name must be at most 120 characters".to_string(),
        ));
    }
    Ok(name.to_string())
}

fn ensure_revision(
    revision: &'static str,
    expected: &str,
    current: &str,
) -> ShippingOptionTranslationExactLocaleResult<()> {
    if expected != current {
        return Err(ShippingOptionTranslationExactLocaleError::RevisionConflict { revision });
    }
    Ok(())
}

pub(crate) fn resource_revision(
    option: &shipping_option::Model,
    translations: &[shipping_option_translation::Model],
) -> String {
    let mut payload = Vec::new();
    append_text(
        &mut payload,
        "rustok-fulfillment/shipping-option-translation-resource/v1",
    );
    append_text(&mut payload, &option.id.to_string());
    append_text(&mut payload, &option.tenant_id.to_string());
    for translation in translations {
        append_translation(&mut payload, translation);
    }
    digest_revision(&payload)
}

fn locale_revision(translation: &shipping_option_translation::Model) -> String {
    let mut payload = Vec::new();
    append_text(
        &mut payload,
        "rustok-fulfillment/shipping-option-translation-locale/v1",
    );
    append_translation(&mut payload, translation);
    digest_revision(&payload)
}

fn append_translation(payload: &mut Vec<u8>, translation: &shipping_option_translation::Model) {
    append_text(payload, &translation.shipping_option_id.to_string());
    append_text(payload, &translation.locale);
    append_text(payload, &translation.name);
}

fn append_text(payload: &mut Vec<u8>, value: &str) {
    payload.extend_from_slice(&(value.len() as u64).to_be_bytes());
    payload.extend_from_slice(value.as_bytes());
}

fn digest_revision(payload: &[u8]) -> String {
    let digest = sha256_digest(&[payload]);
    let mut revision = String::with_capacity(71);
    revision.push_str("sha256:");
    for byte in digest {
        // INVARIANT: writing to in-memory String cannot fail.
        write!(&mut revision, "{byte:02x}").expect("writing to String cannot fail");
    }
    revision
}

#[cfg(test)]
mod tests {
    use super::*;

    fn translation(locale: &str, name: &str) -> shipping_option_translation::Model {
        shipping_option_translation::Model {
            id: Uuid::new_v4(),
            shipping_option_id: Uuid::new_v4(),
            locale: locale.to_string(),
            name: name.to_string(),
        }
    }

    #[test]
    fn exact_locales_rejects_invalid_persisted_locale_instead_of_dropping_it() {
        let result = exact_locales(&[
            translation("en", "Express"),
            translation("not@a-locale", "Broken"),
        ]);

        assert!(matches!(
            result,
            Err(ShippingOptionTranslationExactLocaleError::Validation(message))
                if message.contains("invalid persisted locale")
        ));
    }

    #[test]
    fn exact_locales_rejects_noncanonical_and_duplicate_locales() {
        let noncanonical = exact_locales(&[
            translation("en", "Express"),
            translation("EN", "Express uppercase"),
        ]);
        assert!(matches!(
            noncanonical,
            Err(ShippingOptionTranslationExactLocaleError::Validation(message))
                if message.contains("non-canonical persisted locale")
        ));

        let duplicate = exact_locales(&[
            translation("en", "Express"),
            translation("en-US", "Express US"),
            translation("en-US", "Express US duplicate"),
        ]);
        assert!(matches!(
            duplicate,
            Err(ShippingOptionTranslationExactLocaleError::Validation(message))
                if message.contains("duplicate canonical locales")
        ));
    }

    #[test]
    fn exact_locales_excludes_storage_only_unknown_provenance() {
        let result = exact_locales(&[
            translation("und", "Legacy name"),
            translation("en", "Express"),
        ])
        .expect("storage-only provenance must not be an exact runtime locale");

        assert_eq!(result, vec!["en".to_string()]);
    }
}
