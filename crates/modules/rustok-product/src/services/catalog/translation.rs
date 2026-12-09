use super::*;

use super::concurrency::next_revision;
use rustok_api::TenantLocale;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use thiserror::Error;

#[derive(Debug, Error)]
pub enum ProductTranslationExactLocaleError {
    #[error(transparent)]
    Commerce(#[from] CommerceError),

    #[error("Product translation source locale not found: {locale} for product {product_id}")]
    SourceLocaleNotFound { product_id: Uuid, locale: String },

    #[error(
        "Product translation target locale missing after apply: {locale} for product {product_id}"
    )]
    TargetLocaleMissingAfterApply { product_id: Uuid, locale: String },

    #[error("Product translation {revision} revision conflict")]
    RevisionConflict { revision: &'static str },
}

impl From<sea_orm::DbErr> for ProductTranslationExactLocaleError {
    fn from(error: sea_orm::DbErr) -> Self {
        Self::Commerce(CommerceError::Database(error))
    }
}

pub type ProductTranslationExactLocaleResult<T> = Result<T, ProductTranslationExactLocaleError>;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProductTranslationExactLocaleRecord {
    pub locale: String,
    pub title: String,
    pub handle: String,
    pub description: Option<String>,
    pub meta_title: Option<String>,
    pub meta_description: Option<String>,
}

impl From<entities::product_translation::Model> for ProductTranslationExactLocaleRecord {
    fn from(value: entities::product_translation::Model) -> Self {
        Self {
            locale: value.locale,
            title: value.title,
            handle: value.handle,
            description: value.description,
            meta_title: value.meta_title,
            meta_description: value.meta_description,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProductTranslationExactLocaleSnapshot {
    pub product_id: Uuid,
    pub product_status: entities::product::ProductStatus,
    pub source_locale: String,
    pub target_locale: String,
    pub resource_revision: String,
    pub source_revision: String,
    pub target_revision: Option<String>,
    pub exact_locales: Vec<String>,
    pub source: ProductTranslationExactLocaleRecord,
    pub target: Option<ProductTranslationExactLocaleRecord>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProductTranslationExactResourceSummary {
    pub product_id: Uuid,
    pub product_status: entities::product::ProductStatus,
    pub resource_revision: String,
    pub exact_locales: Vec<String>,
    pub source: ProductTranslationExactLocaleRecord,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProductTranslationExactResourcePage {
    pub resources: Vec<ProductTranslationExactResourceSummary>,
    pub next_after: Option<Uuid>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProductTranslationExactLocaleApply {
    pub source_locale: String,
    pub target: ProductTranslationInput,
    pub expected_resource_revision: String,
    pub expected_source_revision: String,
    pub expected_target_revision: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProductTranslationExactLocaleApplyReceipt {
    pub operation_id: Option<Uuid>,
    pub product_id: Uuid,
    pub resource_revision: String,
    pub target_revision: String,
    pub target: ProductTranslationExactLocaleRecord,
}

impl CatalogService {
    /// Lists Product resources that own the requested exact source locale.
    ///
    /// Archived Products are excluded from translation inventory. Ordering and
    /// pagination use Product UUIDs, while every summary revision is derived
    /// from the complete exact-locale Product state owned by this service.
    pub async fn list_product_translation_exact_resources(
        &self,
        tenant_id: Uuid,
        source_locale: &str,
        after: Option<Uuid>,
        limit: u16,
    ) -> ProductTranslationExactLocaleResult<ProductTranslationExactResourcePage> {
        let source_locale = canonical_translation_locale(source_locale)?;
        if limit == 0 {
            return Err(CommerceError::Validation(
                "Product translation resource page limit must be positive".to_string(),
            )
            .into());
        }

        let mut query = entities::product_translation::Entity::find()
            .inner_join(entities::product::Entity)
            .filter(entities::product_translation::Column::TenantId.eq(tenant_id))
            .filter(entities::product_translation::Column::Locale.eq(source_locale.clone()))
            .filter(entities::product::Column::TenantId.eq(tenant_id))
            .filter(
                entities::product::Column::Status.ne(entities::product::ProductStatus::Archived),
            )
            .order_by_asc(entities::product_translation::Column::ProductId);
        if let Some(after) = after {
            query = query.filter(entities::product_translation::Column::ProductId.gt(after));
        }

        let mut source_rows = query.limit(u64::from(limit) + 1).all(&self.db).await?;
        let has_more = source_rows.len() > usize::from(limit);
        if has_more {
            source_rows.truncate(usize::from(limit));
        }
        let next_after = has_more
            .then(|| source_rows.last().map(|row| row.product_id))
            .flatten();
        if source_rows.is_empty() {
            return Ok(ProductTranslationExactResourcePage {
                resources: Vec::new(),
                next_after: None,
            });
        }

        let product_ids = source_rows
            .iter()
            .map(|row| row.product_id)
            .collect::<Vec<_>>();
        let products = entities::product::Entity::find()
            .filter(entities::product::Column::TenantId.eq(tenant_id))
            .filter(entities::product::Column::Id.is_in(product_ids.clone()))
            .all(&self.db)
            .await?
            .into_iter()
            .map(|product| (product.id, product))
            .collect::<HashMap<_, _>>();
        let translations =
            load_product_translations_for_products(&self.db, tenant_id, &product_ids)
                .await?
                .into_iter()
                .fold(
                    HashMap::<Uuid, Vec<entities::product_translation::Model>>::new(),
                    |mut grouped, translation| {
                        grouped
                            .entry(translation.product_id)
                            .or_default()
                            .push(translation);
                        grouped
                    },
                );

        let resources = source_rows
            .into_iter()
            .map(|source| {
                let product = products
                    .get(&source.product_id)
                    .ok_or_else(|| CommerceError::ProductNotFound(source.product_id))?;
                let exact = translations.get(&source.product_id).ok_or_else(|| {
                    ProductTranslationExactLocaleError::SourceLocaleNotFound {
                        product_id: source.product_id,
                        locale: source_locale.clone(),
                    }
                })?;
                Ok(ProductTranslationExactResourceSummary {
                    product_id: source.product_id,
                    product_status: product.status.clone(),
                    resource_revision: product_translation_resource_revision(product, exact),
                    exact_locales: exact
                        .iter()
                        .map(|translation| translation.locale.clone())
                        .collect(),
                    source: ProductTranslationExactLocaleRecord::from(source),
                })
            })
            .collect::<ProductTranslationExactLocaleResult<Vec<_>>>()?;

        Ok(ProductTranslationExactResourcePage {
            resources,
            next_after,
        })
    }

    /// Reads one exact Product source locale and one exact target locale without
    /// consulting runtime fallback. Revisions are stable SHA-256 owner digests
    /// suitable for the neutral Translation target CAS contract.
    pub async fn read_product_translation_exact_locale(
        &self,
        tenant_id: Uuid,
        product_id: Uuid,
        source_locale: &str,
        target_locale: &str,
    ) -> ProductTranslationExactLocaleResult<ProductTranslationExactLocaleSnapshot> {
        let source_locale = canonical_translation_locale(source_locale)?;
        let target_locale = canonical_translation_locale(target_locale)?;
        validate_locale_pair(&source_locale, &target_locale)?;

        let product = load_product(&self.db, tenant_id, product_id).await?;
        let translations = load_product_translations(&self.db, tenant_id, product_id).await?;
        build_exact_locale_snapshot(product, translations, source_locale, target_locale)
    }

    /// Applies one exact Product locale under resource/source/target CAS.
    ///
    /// The Product row is locked first so concurrent calls through this owner
    /// primitive serialize on one resource. Only the requested
    /// `product_translations` row is inserted or updated; sibling locale rows
    /// are never deleted or rewritten. The ProductUpdated outbox event and any
    /// active Product owner-operation receipt are completed in the same write
    /// transaction before commit.
    /// A read-only check for the same key as the tenant/locale/handle unique index.
    /// The writer still relies on the index because another Product can change after this read.
    pub(crate) async fn product_translation_handle_is_taken(
        &self,
        tenant_id: Uuid,
        product_id: Uuid,
        target: &ProductTranslationInput,
    ) -> ProductTranslationExactLocaleResult<bool> {
        use crate::entities::product_translation::{Column, Entity};

        let handle = product_translation_handle(target.handle.as_deref(), &target.title);
        let matches = Entity::find()
            .filter(Column::TenantId.eq(tenant_id))
            .filter(Column::Locale.eq(target.locale.as_str()))
            .filter(Column::Handle.eq(handle))
            .filter(Column::ProductId.ne(product_id))
            .count(&self.db)
            .await?;
        Ok(matches != 0)
    }

    pub async fn apply_product_translation_exact_locale(
        &self,
        tenant_id: Uuid,
        actor_user_id: Option<Uuid>,
        product_id: Uuid,
        request: ProductTranslationExactLocaleApply,
    ) -> ProductTranslationExactLocaleResult<ProductTranslationExactLocaleApplyReceipt> {
        request
            .target
            .validate()
            .map_err(|error| CommerceError::Validation(error.to_string()))?;

        let source_locale = canonical_translation_locale(&request.source_locale)?;
        let target_locale = canonical_translation_locale(&request.target.locale)?;
        validate_locale_pair(&source_locale, &target_locale)?;

        let txn = ProductWriteTransaction::begin(&self.db, self.event_bus.clone()).await?;
        let product = entities::product::Entity::find_by_id(product_id)
            .filter(entities::product::Column::TenantId.eq(tenant_id))
            .lock_exclusive()
            .one(&txn)
            .await?
            .ok_or(CommerceError::ProductNotFound(product_id))?;

        let translations = load_product_translations(&txn, tenant_id, product_id).await?;
        let source = exact_locale_row(&translations, &source_locale).ok_or_else(|| {
            ProductTranslationExactLocaleError::SourceLocaleNotFound {
                product_id,
                locale: source_locale.clone(),
            }
        })?;
        let target = exact_locale_row(&translations, &target_locale);

        let current_resource_revision =
            product_translation_resource_revision(&product, &translations);
        let current_source_revision = product_translation_locale_revision(source);
        let current_target_revision = target.map(product_translation_locale_revision);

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
            return Err(ProductTranslationExactLocaleError::RevisionConflict {
                revision: "target",
            });
        }

        let handle =
            product_translation_handle(request.target.handle.as_deref(), &request.target.title);

        if let Some(existing) = target.cloned() {
            let mut active: entities::product_translation::ActiveModel = existing.into();
            active.title = Set(request.target.title.clone());
            active.handle = Set(handle.clone());
            active.description = Set(request.target.description.clone());
            active.meta_title = Set(request.target.meta_title.clone());
            active.meta_description = Set(request.target.meta_description.clone());
            active.update(&txn).await.map_err(|error| {
                map_product_unique_violation(error, &handle, &target_locale, None)
            })?;
        } else {
            entities::product_translation::ActiveModel {
                id: Set(generate_id()),
                product_id: Set(product_id),
                tenant_id: Set(tenant_id),
                locale: Set(target_locale.clone()),
                title: Set(request.target.title.clone()),
                handle: Set(handle.clone()),
                description: Set(request.target.description.clone()),
                meta_title: Set(request.target.meta_title.clone()),
                meta_description: Set(request.target.meta_description.clone()),
            }
            .insert(&txn)
            .await
            .map_err(|error| map_product_unique_violation(error, &handle, &target_locale, None))?;
        }

        // Translation writes are Product aggregate writes too. Advancing the same
        // predecessor revision prevents an already-open Product editor from saving
        // an older translation snapshot over this exact-locale update.
        let mut product_active: entities::product::ActiveModel = product.clone().into();
        product_active.revision = Set(next_revision(product.revision)?);
        product_active.updated_at = Set(Utc::now().into());
        product_active.update(&txn).await?;

        let translations_after = load_product_translations(&txn, tenant_id, product_id).await?;
        let target_after =
            exact_locale_row(&translations_after, &target_locale).ok_or_else(|| {
                ProductTranslationExactLocaleError::TargetLocaleMissingAfterApply {
                    product_id,
                    locale: target_locale.clone(),
                }
            })?;
        let resource_revision =
            product_translation_resource_revision(&product, &translations_after);
        let target_revision = product_translation_locale_revision(target_after);
        let target = ProductTranslationExactLocaleRecord::from(target_after.clone());

        txn.publish_in_tx(
            tenant_id,
            actor_user_id,
            DomainEvent::ProductUpdated { product_id },
        )
        .await?;
        let receipt = ProductTranslationExactLocaleApplyReceipt {
            operation_id: current_product_operation_id(),
            product_id,
            resource_revision,
            target_revision,
            target,
        };
        record_product_operation_result(&receipt);
        txn.commit().await?;

        Ok(receipt)
    }
}

async fn load_product<C>(
    db: &C,
    tenant_id: Uuid,
    product_id: Uuid,
) -> ProductTranslationExactLocaleResult<entities::product::Model>
where
    C: ConnectionTrait,
{
    entities::product::Entity::find_by_id(product_id)
        .filter(entities::product::Column::TenantId.eq(tenant_id))
        .one(db)
        .await?
        .ok_or_else(|| CommerceError::ProductNotFound(product_id).into())
}

async fn load_product_translations<C>(
    db: &C,
    tenant_id: Uuid,
    product_id: Uuid,
) -> ProductTranslationExactLocaleResult<Vec<entities::product_translation::Model>>
where
    C: ConnectionTrait,
{
    Ok(entities::product_translation::Entity::find()
        .filter(entities::product_translation::Column::TenantId.eq(tenant_id))
        .filter(entities::product_translation::Column::ProductId.eq(product_id))
        .order_by_asc(entities::product_translation::Column::Locale)
        .all(db)
        .await?)
}

async fn load_product_translations_for_products<C>(
    db: &C,
    tenant_id: Uuid,
    product_ids: &[Uuid],
) -> ProductTranslationExactLocaleResult<Vec<entities::product_translation::Model>>
where
    C: ConnectionTrait,
{
    if product_ids.is_empty() {
        return Ok(Vec::new());
    }
    Ok(entities::product_translation::Entity::find()
        .filter(entities::product_translation::Column::TenantId.eq(tenant_id))
        .filter(entities::product_translation::Column::ProductId.is_in(product_ids.to_vec()))
        .order_by_asc(entities::product_translation::Column::ProductId)
        .order_by_asc(entities::product_translation::Column::Locale)
        .all(db)
        .await?)
}

fn build_exact_locale_snapshot(
    product: entities::product::Model,
    translations: Vec<entities::product_translation::Model>,
    source_locale: String,
    target_locale: String,
) -> ProductTranslationExactLocaleResult<ProductTranslationExactLocaleSnapshot> {
    let source = exact_locale_row(&translations, &source_locale)
        .cloned()
        .ok_or_else(
            || ProductTranslationExactLocaleError::SourceLocaleNotFound {
                product_id: product.id,
                locale: source_locale.clone(),
            },
        )?;
    let target = exact_locale_row(&translations, &target_locale).cloned();

    let resource_revision = product_translation_resource_revision(&product, &translations);
    let source_revision = product_translation_locale_revision(&source);
    let target_revision = target.as_ref().map(product_translation_locale_revision);
    let exact_locales = translations
        .iter()
        .map(|translation| translation.locale.clone())
        .collect();

    Ok(ProductTranslationExactLocaleSnapshot {
        product_id: product.id,
        product_status: product.status,
        source_locale,
        target_locale,
        resource_revision,
        source_revision,
        target_revision,
        exact_locales,
        source: ProductTranslationExactLocaleRecord::from(source),
        target: target.map(ProductTranslationExactLocaleRecord::from),
    })
}

fn exact_locale_row<'a>(
    translations: &'a [entities::product_translation::Model],
    locale: &str,
) -> Option<&'a entities::product_translation::Model> {
    translations
        .iter()
        .find(|translation| translation.locale == locale)
}

pub(super) fn canonical_translation_locale(
    locale: &str,
) -> ProductTranslationExactLocaleResult<String> {
    TenantLocale::new(locale)
        .map(TenantLocale::into_inner)
        .map_err(|error| CommerceError::Validation(error.to_string()).into())
}

pub(super) fn validate_locale_pair(
    source_locale: &str,
    target_locale: &str,
) -> ProductTranslationExactLocaleResult<()> {
    if source_locale == target_locale {
        return Err(CommerceError::Validation(
            "Product translation source and target locale must differ".to_string(),
        )
        .into());
    }
    Ok(())
}

fn ensure_revision(
    revision: &'static str,
    expected: &str,
    current: &str,
) -> ProductTranslationExactLocaleResult<()> {
    if expected != current {
        return Err(ProductTranslationExactLocaleError::RevisionConflict { revision });
    }
    Ok(())
}

pub(super) fn product_translation_resource_revision(
    product: &entities::product::Model,
    translations: &[entities::product_translation::Model],
) -> String {
    let mut hasher = Sha256::new();
    digest_text(&mut hasher, "rustok-product/translation-resource/v1");
    digest_text(&mut hasher, &product.id.to_string());
    digest_text(&mut hasher, &product.tenant_id.to_string());
    digest_text(&mut hasher, &product.status.to_string());

    let mut exact = translations.iter().collect::<Vec<_>>();
    exact.sort_by(|left, right| left.locale.cmp(&right.locale));
    for translation in exact {
        digest_translation(&mut hasher, translation);
    }
    finish_revision(hasher)
}

fn product_translation_locale_revision(
    translation: &entities::product_translation::Model,
) -> String {
    let mut hasher = Sha256::new();
    digest_text(&mut hasher, "rustok-product/translation-locale/v1");
    digest_translation(&mut hasher, translation);
    finish_revision(hasher)
}

fn digest_translation(hasher: &mut Sha256, translation: &entities::product_translation::Model) {
    digest_text(hasher, &translation.product_id.to_string());
    digest_text(hasher, &translation.tenant_id.to_string());
    digest_text(hasher, &translation.locale);
    digest_text(hasher, &translation.title);
    digest_text(hasher, &translation.handle);
    digest_optional_text(hasher, translation.description.as_deref());
    digest_optional_text(hasher, translation.meta_title.as_deref());
    digest_optional_text(hasher, translation.meta_description.as_deref());
}

fn digest_text(hasher: &mut Sha256, value: &str) {
    hasher.update((value.len() as u64).to_be_bytes());
    hasher.update(value.as_bytes());
}

fn digest_optional_text(hasher: &mut Sha256, value: Option<&str>) {
    match value {
        Some(value) => {
            hasher.update([1]);
            digest_text(hasher, value);
        }
        None => hasher.update([0]),
    }
}

fn finish_revision(hasher: Sha256) -> String {
    format!("sha256:{}", hex::encode(hasher.finalize()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn translation(locale: &str, title: &str) -> entities::product_translation::Model {
        entities::product_translation::Model {
            id: Uuid::new_v4(),
            product_id: Uuid::from_u128(1),
            tenant_id: Uuid::from_u128(2),
            locale: locale.to_string(),
            title: title.to_string(),
            handle: format!("{}-handle", locale.to_ascii_lowercase()),
            description: Some(format!("{title} description")),
            meta_title: Some(format!("{title} meta")),
            meta_description: None,
        }
    }

    #[test]
    fn locale_revision_is_semantic_and_ignores_storage_identity() {
        let first = translation("en", "Title");
        let mut rewritten = first.clone();
        rewritten.id = Uuid::new_v4();

        assert_eq!(
            product_translation_locale_revision(&first),
            product_translation_locale_revision(&rewritten)
        );
    }

    #[test]
    fn resource_revision_is_order_independent_and_tracks_every_exact_locale() {
        let product = entities::product::Model {
            id: Uuid::from_u128(1),
            tenant_id: Uuid::from_u128(2),
            status: entities::product::ProductStatus::Draft,
            seller_id: None,
            vendor: None,
            product_type: None,
            shipping_profile_slug: None,
            primary_category_id: None,
            metadata: serde_json::json!({}),
            created_at: chrono::Utc::now().into(),
            updated_at: chrono::Utc::now().into(),
            published_at: None,
            revision: 1,
        };
        let en = translation("en", "Title");
        let fr = translation("fr", "Titre");

        let ordered = product_translation_resource_revision(&product, &[en.clone(), fr.clone()]);
        let reversed = product_translation_resource_revision(&product, &[fr.clone(), en.clone()]);
        assert_eq!(ordered, reversed);

        let mut changed = fr;
        changed.title = "Nouveau titre".to_string();
        let changed_revision = product_translation_resource_revision(&product, &[en, changed]);
        assert_ne!(ordered, changed_revision);
    }
}
