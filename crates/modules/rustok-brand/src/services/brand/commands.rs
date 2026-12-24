use std::collections::BTreeSet;

use chrono::Utc;
use rustok_events::BrandLifecycleEvent;
use rustok_outbox_storage::idempotency;
use sea_orm::sea_query::Expr;
use sea_orm::{
    ActiveModelTrait, ColumnTrait, ConnectionTrait, DatabaseBackend, DatabaseTransaction, DbErr,
    EntityTrait, QueryFilter, QuerySelect, Set, TransactionTrait,
};
use uuid::Uuid;

use crate::{
    dto::{BrandDto, BrandTranslationInput, CreateBrandInput, UpdateBrandInput},
    entities::{
        brand::{self, ActiveModel as BrandActiveModel, Column as BrandColumn, Entity as Brand},
        brand_category::{
            ActiveModel as BrandCategoryActiveModel, Column as BrandCategoryColumn,
            Entity as BrandCategory,
        },
        brand_translation::{
            ActiveModel as BrandTranslationActiveModel, Column as BrandTranslationColumn,
            Entity as BrandTranslation,
        },
    },
    error::{BrandError, BrandResult},
};

use super::{
    BrandService,
    repository::{assemble_brand_dto, load_translations},
};

impl BrandService {
    #[tracing::instrument(
        skip(self, input),
        fields(tenant_id = %tenant_id, slug = %input.slug),
        err
    )]
    pub(super) async fn create_brand(
        &self,
        tenant_id: Uuid,
        input: CreateBrandInput,
    ) -> BrandResult<BrandDto> {
        self.create_brand_with_receipt(tenant_id, input, None).await
    }

    pub(super) async fn create_brand_with_receipt(
        &self,
        tenant_id: Uuid,
        input: CreateBrandInput,
        receipt: Option<idempotency::Lease>,
    ) -> BrandResult<BrandDto> {
        if tenant_id.is_nil() {
            return Err(BrandError::InvalidInput(
                "Tenant ID cannot be nil".to_string(),
            ));
        }
        let slug = normalize_slug(&input.slug)?;
        validate_website_url(input.website_url.as_deref())?;
        let translations = normalize_translations(input.translations)?;

        // Verify uniqueness
        let existing = Brand::find()
            .filter(BrandColumn::TenantId.eq(tenant_id))
            .filter(BrandColumn::Slug.eq(&slug))
            .one(&self.db)
            .await?;

        if existing.is_some() {
            return Err(BrandError::SlugAlreadyExists(slug));
        }

        self.validate_logo(tenant_id, input.logo_media_id).await?;

        let brand_id = Uuid::new_v4();
        let now = Utc::now();

        let txn = self.db.begin().await?;
        let result = async {
            let brand_model = BrandActiveModel {
                id: Set(brand_id),
                tenant_id: Set(tenant_id),
                slug: Set(slug),
                logo_media_id: Set(input.logo_media_id),
                banner_media_id: Set(input.banner_media_id),
                website_url: Set(input.website_url),
                is_active: Set(input.is_active.unwrap_or(true)),
                metadata: Set(input.metadata.unwrap_or_else(|| serde_json::json!({}))),
                created_at: Set(now.into()),
                updated_at: Set(now.into()),
            }
            .insert(&txn)
            .await?;

            let mut trans_models = Vec::new();
            for t in translations {
                let trans_model = BrandTranslationActiveModel {
                    id: Set(Uuid::new_v4()),
                    brand_id: Set(brand_id),
                    locale: Set(t.locale),
                    name: Set(t.name),
                    description: Set(t.description),
                    created_at: Set(now.into()),
                    updated_at: Set(now.into()),
                }
                .insert(&txn)
                .await?;
                trans_models.push(trans_model);
            }

            self.publish_lifecycle(
                &txn,
                tenant_id,
                BrandLifecycleEvent::BrandCreated {
                    brand_id,
                    slug: brand_model.slug.clone(),
                },
            )
            .await?;
            Ok(assemble_brand_dto(brand_model, trans_models, None))
        }
        .await;
        finish_brand_transaction(txn, result, receipt).await
    }

    #[tracing::instrument(
        skip(self, input),
        fields(tenant_id = %tenant_id, id = %id),
        err
    )]
    pub(super) async fn update_brand(
        &self,
        tenant_id: Uuid,
        id: Uuid,
        input: UpdateBrandInput,
    ) -> BrandResult<BrandDto> {
        self.update_brand_with_receipt(tenant_id, id, input, None)
            .await
    }

    pub(super) async fn update_brand_with_receipt(
        &self,
        tenant_id: Uuid,
        id: Uuid,
        input: UpdateBrandInput,
        receipt: Option<idempotency::Lease>,
    ) -> BrandResult<BrandDto> {
        if tenant_id.is_nil() {
            return Err(BrandError::InvalidInput(
                "Tenant ID cannot be nil".to_string(),
            ));
        }
        if id.is_nil() {
            return Err(BrandError::InvalidInput(
                "Brand ID cannot be nil".to_string(),
            ));
        }

        let slug = input.slug.as_deref().map(normalize_slug).transpose()?;
        validate_website_url(input.website_url.as_ref().and_then(|url| url.as_deref()))?;
        let translations = input.translations.map(normalize_translations).transpose()?;

        if let Some(media_id) = input.logo_media_id.flatten() {
            // Scope admission before calling Media, but discard the preflight row.
            if scoped_brand(tenant_id, id).one(&self.db).await?.is_none() {
                return Err(BrandError::NotFound(id));
            }
            self.validate_logo(tenant_id, Some(media_id)).await?;
        }

        let txn = self.db.begin().await?;
        let result = async {
            let brand = lock_brand_for_write(&txn, tenant_id, id)
                .await?
                .ok_or(BrandError::NotFound(id))?;

            let mut active: BrandActiveModel = brand.into();
            let now = Utc::now();
            active.updated_at = Set(now.into());

            if let Some(clean_slug) = slug {
                let duplicate = Brand::find()
                    .filter(BrandColumn::TenantId.eq(tenant_id))
                    .filter(BrandColumn::Slug.eq(&clean_slug))
                    .filter(BrandColumn::Id.ne(id))
                    .one(&txn)
                    .await?;
                if duplicate.is_some() {
                    return Err(BrandError::SlugAlreadyExists(clean_slug));
                }
                active.slug = Set(clean_slug);
            }

            if let Some(logo) = input.logo_media_id {
                active.logo_media_id = Set(logo);
            }
            if let Some(banner) = input.banner_media_id {
                active.banner_media_id = Set(banner);
            }
            if let Some(url) = input.website_url {
                active.website_url = Set(url);
            }
            if let Some(is_active) = input.is_active {
                active.is_active = Set(is_active);
            }
            if let Some(metadata) = input.metadata {
                active.metadata = Set(metadata);
            }

            let updated_brand = active.update(&txn).await?;

            if let Some(translations) = translations {
                for t in translations {
                    let existing_trans = BrandTranslation::find()
                        .filter(BrandTranslationColumn::BrandId.eq(id))
                        .filter(BrandTranslationColumn::Locale.eq(&t.locale))
                        .one(&txn)
                        .await?;

                    if let Some(existing) = existing_trans {
                        let mut trans_active: BrandTranslationActiveModel = existing.into();
                        trans_active.name = Set(t.name);
                        trans_active.description = Set(t.description);
                        trans_active.updated_at = Set(now.into());
                        trans_active.update(&txn).await?;
                    } else {
                        BrandTranslationActiveModel {
                            id: Set(Uuid::new_v4()),
                            brand_id: Set(id),
                            locale: Set(t.locale),
                            name: Set(t.name),
                            description: Set(t.description),
                            created_at: Set(now.into()),
                            updated_at: Set(now.into()),
                        }
                        .insert(&txn)
                        .await?;
                    }
                }
            }

            // Read back the result before commit so a snapshot error rolls back
            // the update instead of reporting a failure after the write succeeded.
            let all_translations = load_translations(&txn, id).await?;
            self.publish_lifecycle(
                &txn,
                tenant_id,
                BrandLifecycleEvent::BrandUpdated {
                    brand_id: id,
                    slug: updated_brand.slug.clone(),
                },
            )
            .await?;
            Ok(assemble_brand_dto(updated_brand, all_translations, None))
        }
        .await;
        finish_brand_transaction(txn, result, receipt).await
    }

    #[tracing::instrument(
        skip(self),
        fields(tenant_id = %tenant_id, id = %id),
        err
    )]
    pub(super) async fn delete_brand(&self, tenant_id: Uuid, id: Uuid) -> BrandResult<()> {
        self.delete_brand_with_receipt(tenant_id, id, None).await
    }

    pub(super) async fn delete_brand_with_receipt(
        &self,
        tenant_id: Uuid,
        id: Uuid,
        receipt: Option<idempotency::Lease>,
    ) -> BrandResult<()> {
        if tenant_id.is_nil() {
            return Err(BrandError::InvalidInput(
                "Tenant ID cannot be nil".to_string(),
            ));
        }
        if id.is_nil() {
            return Err(BrandError::InvalidInput(
                "Brand ID cannot be nil".to_string(),
            ));
        }

        let txn = self.db.begin().await?;
        let result = async {
            lock_brand_for_write(&txn, tenant_id, id)
                .await?
                .ok_or(BrandError::NotFound(id))?;

            BrandCategory::delete_many()
                .filter(BrandCategoryColumn::TenantId.eq(tenant_id))
                .filter(BrandCategoryColumn::BrandId.eq(id))
                .exec(&txn)
                .await?;

            BrandTranslation::delete_many()
                .filter(BrandTranslationColumn::BrandId.eq(id))
                .exec(&txn)
                .await?;

            let deleted = Brand::delete_many()
                .filter(BrandColumn::TenantId.eq(tenant_id))
                .filter(BrandColumn::Id.eq(id))
                .exec(&txn)
                .await?;

            if deleted.rows_affected != 1 {
                return Err(BrandError::Database(DbErr::Custom(
                    "Brand deletion did not remove the locked row".into(),
                )));
            }

            self.publish_lifecycle(
                &txn,
                tenant_id,
                BrandLifecycleEvent::BrandDeleted { brand_id: id },
            )
            .await?;
            Ok(())
        }
        .await;
        finish_brand_transaction(txn, result, receipt).await
    }

    pub(super) async fn assign_brand_category(
        &self,
        tenant_id: Uuid,
        brand_id: Uuid,
        category_id: Uuid,
        is_featured: bool,
    ) -> BrandResult<()> {
        if tenant_id.is_nil() {
            return Err(BrandError::InvalidInput(
                "Tenant ID cannot be nil".to_string(),
            ));
        }
        if brand_id.is_nil() {
            return Err(BrandError::InvalidInput(
                "Brand ID cannot be nil".to_string(),
            ));
        }
        if category_id.is_nil() {
            return Err(BrandError::InvalidInput(
                "Category ID cannot be nil".to_string(),
            ));
        }

        let txn = self.db.begin().await?;
        lock_brand_for_write(&txn, tenant_id, brand_id)
            .await?
            .ok_or(BrandError::NotFound(brand_id))?;

        let existing = BrandCategory::find()
            .filter(BrandCategoryColumn::TenantId.eq(tenant_id))
            .filter(BrandCategoryColumn::BrandId.eq(brand_id))
            .filter(BrandCategoryColumn::CategoryId.eq(category_id))
            .one(&txn)
            .await?;

        if let Some(existing) = existing {
            let mut active: BrandCategoryActiveModel = existing.into();
            active.is_featured = Set(is_featured);
            active.update(&txn).await?;
        } else {
            BrandCategoryActiveModel {
                id: Set(Uuid::new_v4()),
                tenant_id: Set(tenant_id),
                brand_id: Set(brand_id),
                category_id: Set(category_id),
                is_featured: Set(is_featured),
                created_at: Set(Utc::now().into()),
            }
            .insert(&txn)
            .await?;
        }

        txn.commit().await?;
        Ok(())
    }

    pub(super) async fn unassign_brand_category(
        &self,
        tenant_id: Uuid,
        brand_id: Uuid,
        category_id: Uuid,
    ) -> BrandResult<()> {
        if tenant_id.is_nil() {
            return Err(BrandError::InvalidInput(
                "Tenant ID cannot be nil".to_string(),
            ));
        }
        if brand_id.is_nil() {
            return Err(BrandError::InvalidInput(
                "Brand ID cannot be nil".to_string(),
            ));
        }
        if category_id.is_nil() {
            return Err(BrandError::InvalidInput(
                "Category ID cannot be nil".to_string(),
            ));
        }

        let txn = self.db.begin().await?;
        if lock_brand_for_write(&txn, tenant_id, brand_id)
            .await?
            .is_some()
        {
            BrandCategory::delete_many()
                .filter(BrandCategoryColumn::TenantId.eq(tenant_id))
                .filter(BrandCategoryColumn::BrandId.eq(brand_id))
                .filter(BrandCategoryColumn::CategoryId.eq(category_id))
                .exec(&txn)
                .await?;
        }
        txn.commit().await?;
        Ok(())
    }
}

// Only this helper commits Brand mutations. Terminal failure is returned
// after awaited rollback, so the independent receipt writer cannot race it.
async fn finish_brand_transaction<T: serde::Serialize>(
    txn: DatabaseTransaction,
    result: BrandResult<T>,
    receipt: Option<idempotency::Lease>,
) -> BrandResult<T> {
    match result {
        Ok(value) => {
            if let Some(lease) = receipt {
                if let Err(error) = idempotency::complete(&txn, lease, &value).await {
                    txn.rollback().await?;
                    return Err(BrandError::Receipt(error));
                }
            }
            txn.commit().await?;
            Ok(value)
        }
        Err(error) => {
            txn.rollback().await?;
            Err(error)
        }
    }
}

fn scoped_brand(tenant_id: Uuid, id: Uuid) -> sea_orm::Select<Brand> {
    Brand::find_by_id(id).filter(BrandColumn::TenantId.eq(tenant_id))
}

async fn lock_brand_for_write(
    txn: &DatabaseTransaction,
    tenant_id: Uuid,
    id: Uuid,
) -> BrandResult<Option<brand::Model>> {
    let query = scoped_brand(tenant_id, id);
    match txn.get_database_backend() {
        DatabaseBackend::Postgres => Ok(query.lock_exclusive().one(txn).await?),
        DatabaseBackend::Sqlite => {
            // Reserve the SQLite writer before opening a read snapshot. SQLite
            // has no row-level FOR UPDATE; a deferred read-to-write upgrade
            // could otherwise fail when another writer commits.
            Brand::update_many()
                .col_expr(BrandColumn::UpdatedAt, Expr::col(BrandColumn::UpdatedAt))
                .filter(BrandColumn::TenantId.eq(tenant_id))
                .filter(BrandColumn::Id.eq(id))
                .exec(txn)
                .await?;
            Ok(query.one(txn).await?)
        }
        backend => Err(DbErr::Custom(format!(
            "Brand write locking does not support database backend {backend:?}"
        ))
        .into()),
    }
}

fn normalize_slug(slug: &str) -> BrandResult<String> {
    let slug = slug.trim().to_lowercase();
    if slug.is_empty() {
        return Err(BrandError::InvalidInput("Slug cannot be empty".to_string()));
    }
    if slug.len() > 100 {
        return Err(BrandError::InvalidInput(
            "Slug exceeds maximum length of 100 characters".to_string(),
        ));
    }
    Ok(slug)
}

fn validate_website_url(url: Option<&str>) -> BrandResult<()> {
    if url.is_some_and(|url| url.len() > 512) {
        return Err(BrandError::InvalidInput(
            "Website URL exceeds maximum length of 512 characters".to_string(),
        ));
    }
    Ok(())
}

fn normalize_translations(
    mut translations: Vec<BrandTranslationInput>,
) -> BrandResult<Vec<BrandTranslationInput>> {
    let mut locales = BTreeSet::new();
    for translation in &mut translations {
        let locale = translation.locale.trim().to_lowercase();
        let name = translation.name.trim();
        if locale.is_empty() {
            return Err(BrandError::InvalidInput(
                "Translation locale cannot be empty".to_string(),
            ));
        }
        // Check the string actually persisted, including lowercase expansion.
        if locale.chars().count() > 16 {
            return Err(BrandError::InvalidInput(
                "Translation locale exceeds maximum length of 16 characters".to_string(),
            ));
        }
        if name.is_empty() {
            return Err(BrandError::InvalidInput(
                "Translation name cannot be empty".to_string(),
            ));
        }
        if name.chars().count() > 255 {
            return Err(BrandError::InvalidInput(
                "Translation name exceeds maximum length of 255 characters".to_string(),
            ));
        }
        if !locales.insert(locale.clone()) {
            return Err(BrandError::InvalidInput(
                "Translation locales must be unique".to_string(),
            ));
        }
        translation.locale = locale;
        translation.name = name.to_owned();
    }
    Ok(translations)
}
