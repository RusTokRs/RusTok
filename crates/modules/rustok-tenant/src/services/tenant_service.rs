use std::collections::{BTreeMap, BTreeSet};

use sea_orm::{
    ActiveModelTrait, ColumnTrait, ConnectionTrait, DatabaseConnection, DatabaseTransaction,
    DbBackend, DbErr, EntityTrait, PaginatorTrait, QueryFilter, QueryOrder, QuerySelect, Set,
    Statement, TransactionTrait,
};
use sha2::{Digest, Sha256};
use tracing::instrument;
use uuid::Uuid;

use rustok_core::{events::TransactionalEventBus, generate_id};
use rustok_events::DomainEvent;

use crate::dto::{CreateTenantInput, TenantModuleResponse, TenantResponse, UpdateTenantInput};
use crate::entities::tenant::{self, ActiveModel as TenantActiveModel};
use crate::entities::tenant_locale::{self, ActiveModel as TenantLocaleActiveModel};
use crate::entities::tenant_locale_policy_receipt::{
    self, ActiveModel as TenantLocalePolicyReceiptActiveModel,
};
use crate::entities::tenant_module;
use crate::error::TenantError;
use crate::ports::{
    ReplaceTenantLocalePolicyRequest, TenantLocalePolicyEntry, TenantLocalePolicyProjection,
};
use crate::settings_schema::validate_tenant_settings;

pub type TenantResult<T> = Result<T, TenantError>;

pub struct TenantService {
    db: DatabaseConnection,
    events: Option<TransactionalEventBus>,
}

impl TenantService {
    /// For readers that do not need to publish tenant events.
    pub fn new(db: DatabaseConnection) -> Self {
        Self { db, events: None }
    }

    /// Composes the owner with the deployment's transactional Events publisher.
    pub fn with_event_bus(db: DatabaseConnection, events: TransactionalEventBus) -> Self {
        Self {
            db,
            events: Some(events),
        }
    }

    #[instrument(skip(self, input), fields(slug = %input.slug))]
    pub async fn create_tenant(&self, input: CreateTenantInput) -> TenantResult<TenantResponse> {
        let slug =
            rustok_core::tenant_validation::TenantIdentifierValidator::validate_slug(&input.slug)
                .map_err(|e| TenantError::Validation(e.to_string()))?;
        let name = input.name.trim().to_string();
        if name.is_empty() {
            return Err(TenantError::Validation(
                "tenant name cannot be empty".to_string(),
            ));
        }
        if name.chars().count() > 255 {
            return Err(TenantError::Validation(
                "tenant name cannot exceed 255 characters".to_string(),
            ));
        }
        let domain = match input.domain {
            Some(raw) => {
                let trimmed = raw.trim();
                if trimmed.is_empty() {
                    None
                } else {
                    let valid =
                        rustok_core::tenant_validation::TenantIdentifierValidator::validate_host(
                            trimmed,
                        )
                        .map_err(|e| TenantError::Validation(e.to_string()))?;
                    Some(valid)
                }
            }
            None => None,
        };

        tracing::debug!(slug = %slug, name = %name, ?domain, "creating tenant");

        // Let the unique keys arbitrate creation. Starting with the INSERT
        // avoids upgrading a stale SQLite read snapshot and keeps slug/domain
        // conflict classification on the same committed-state path.
        let txn = self.db.begin().await?;
        let now: sea_orm::prelude::DateTimeWithTimeZone = chrono::Utc::now().into();
        let id = generate_id();
        let active_model = TenantActiveModel {
            id: Set(id),
            name: Set(name),
            slug: Set(slug.clone()),
            domain: Set(domain.clone()),
            settings: Set(serde_json::json!({})),
            default_locale: Set("en".to_string()),
            is_active: Set(true),
            created_at: Set(now),
            updated_at: Set(now),
        };
        let model = match active_model.insert(&txn).await {
            Ok(model) => model,
            Err(error) => {
                // SQLite's natural-key BEFORE INSERT guard uses RAISE(IGNORE)
                // to stop OR REPLACE before its implicit DELETE. SeaORM reports
                // that no row was returned rather than a unique violation.
                if !is_unique_violation(&error) && !matches!(&error, DbErr::RecordNotInserted) {
                    return Err(error.into());
                }
                // Roll back before classifying the conflict against committed
                // state. A matching slug takes precedence over its domain.
                txn.rollback().await?;
                if tenant::Entity::find()
                    .filter(tenant::Column::Slug.eq(&slug))
                    .one(&self.db)
                    .await?
                    .is_some()
                {
                    return Err(TenantError::SlugAlreadyExists(slug));
                }
                if let Some(domain) = domain.as_deref() {
                    ensure_domain_available(&self.db, domain, None).await?;
                }
                return Err(error.into());
            }
        };

        tenant_locale::Entity::insert_many(
            [
                ("en", "English", "English", true),
                ("ru", "Russian", "Русский", false),
            ]
            .into_iter()
            .map(
                |(locale, name, native_name, is_default)| TenantLocaleActiveModel {
                    id: Set(generate_id()),
                    tenant_id: Set(id),
                    locale: Set(locale.to_owned()),
                    name: Set(name.to_owned()),
                    native_name: Set(native_name.to_owned()),
                    is_default: Set(is_default),
                    is_enabled: Set(true),
                    fallback_locale: Set(None),
                    policy_revision: Set(1),
                    created_at: Set(now),
                    updated_at: Set(now),
                },
            ),
        )
        .exec(&txn)
        .await?;

        self.publish_event_in_tx(&txn, id, DomainEvent::TenantCreated { tenant_id: id })
            .await?;

        txn.commit().await?;

        Ok(to_tenant_response(model))
    }

    /// Returns the tenant identified by `input.slug`, creating it when absent.
    ///
    /// Bootstrap and installer flows need idempotent tenant provisioning, while
    /// ordinary tenant creation must continue to reject duplicate slugs through
    /// [`Self::create_tenant`]. Keeping both operations in the tenant owner
    /// avoids host-side copies of the tenant persistence policy.
    #[instrument(skip(self, input), fields(slug = %input.slug))]
    pub async fn ensure_tenant(
        &self,
        input: CreateTenantInput,
    ) -> TenantResult<(TenantResponse, bool)> {
        let slug = input.slug.trim().to_string();
        let slug = rustok_core::tenant_validation::TenantIdentifierValidator::validate_slug(&slug)
            .map_err(|e| TenantError::Validation(e.to_string()))?;
        tracing::debug!(slug = %slug, "ensuring tenant");

        if let Some(existing) = tenant::Entity::find()
            .filter(tenant::Column::Slug.eq(&slug))
            .one(&self.db)
            .await?
        {
            return Ok((to_tenant_response(existing), false));
        }

        let name = input.name.trim().to_string();
        let domain = input.domain;

        match self
            .create_tenant(CreateTenantInput {
                name,
                slug: slug.clone(),
                domain,
            })
            .await
        {
            Ok(tenant) => Ok((tenant, true)),
            Err(error @ TenantError::SlugAlreadyExists(_)) => {
                match self.get_tenant_by_slug(&slug).await {
                    Ok(existing) => Ok((existing, false)),
                    Err(TenantError::NotFound) => Err(error),
                    Err(read_error) => Err(read_error),
                }
            }
            Err(error) => Err(error),
        }
    }

    #[instrument(skip(self), fields(tenant_id = %tenant_id))]
    pub async fn get_tenant(&self, tenant_id: Uuid) -> TenantResult<TenantResponse> {
        if tenant_id.is_nil() {
            return Err(TenantError::Validation(
                "tenant id cannot be nil UUID".to_string(),
            ));
        }
        tracing::debug!(tenant_id = %tenant_id, "getting tenant by id");
        let model = tenant::Entity::find_by_id(tenant_id)
            .one(&self.db)
            .await?
            .ok_or(TenantError::NotFound)?;
        Ok(to_tenant_response(model))
    }

    #[instrument(skip(self), fields(slug = %slug))]
    pub async fn get_tenant_by_slug(&self, slug: &str) -> TenantResult<TenantResponse> {
        // Slugs are stored canonicalized (trimmed, lowercased) by the write
        // boundary, so the read boundary canonicalizes identically; otherwise
        // a caller passing raw route input would miss an existing tenant.
        let slug = slug.trim().to_lowercase();
        if slug.is_empty() {
            return Err(TenantError::NotFound);
        }
        tracing::debug!(slug = %slug, "getting tenant by slug");
        let model = tenant::Entity::find()
            .filter(tenant::Column::Slug.eq(slug))
            .one(&self.db)
            .await?
            .ok_or(TenantError::NotFound)?;
        Ok(to_tenant_response(model))
    }

    #[instrument(skip(self), fields(domain = %domain))]
    pub async fn get_tenant_by_domain(&self, domain: &str) -> TenantResult<TenantResponse> {
        // Domains are stored canonicalized (trimmed, lowercased, no trailing
        // dot) by the write boundary and by host resolution, so canonicalize
        // identically here instead of exact-matching raw caller input.
        let domain = domain.trim().strip_suffix('.').unwrap_or(domain.trim());
        let domain = domain.to_lowercase();
        if domain.is_empty() {
            return Err(TenantError::NotFound);
        }
        tracing::debug!(domain = %domain, "getting tenant by domain");
        let model = tenant::Entity::find()
            .filter(tenant::Column::Domain.eq(domain))
            .one(&self.db)
            .await?
            .ok_or(TenantError::NotFound)?;
        Ok(to_tenant_response(model))
    }

    #[instrument(skip(self))]
    pub async fn first_active_tenant(&self) -> TenantResult<TenantResponse> {
        tracing::debug!("fetching first active tenant");
        tenant::Entity::find()
            .filter(tenant::Column::IsActive.eq(true))
            .order_by_asc(tenant::Column::CreatedAt)
            .order_by_asc(tenant::Column::Id)
            .one(&self.db)
            .await?
            .map(to_tenant_response)
            .ok_or(TenantError::NotFound)
    }

    #[instrument(skip(self, input), fields(tenant_id = %tenant_id))]
    pub async fn update_tenant(
        &self,
        tenant_id: Uuid,
        input: UpdateTenantInput,
    ) -> TenantResult<TenantResponse> {
        if tenant_id.is_nil() {
            return Err(TenantError::Validation(
                "tenant id cannot be nil UUID".to_string(),
            ));
        }
        tracing::debug!(tenant_id = %tenant_id, "updating tenant");
        let txn = self.db.begin().await?;

        let existing = lock_tenant_for_owner_write(&txn, tenant_id).await?;

        let now = chrono::Utc::now().into();
        let mut active: tenant::ActiveModel = existing.into();
        if let Some(name) = input.name {
            let name = name.trim().to_string();
            if name.is_empty() {
                return Err(TenantError::Validation(
                    "tenant name cannot be empty".to_string(),
                ));
            }
            if name.chars().count() > 255 {
                return Err(TenantError::Validation(
                    "tenant name cannot exceed 255 characters".to_string(),
                ));
            }
            active.name = Set(name);
        }
        let mut requested_domain: Option<String> = None;
        if let Some(domain) = input.domain {
            let trimmed = domain.trim();
            if trimmed.is_empty() {
                active.domain = Set(None);
            } else {
                let valid =
                    rustok_core::tenant_validation::TenantIdentifierValidator::validate_host(
                        trimmed,
                    )
                    .map_err(|e| TenantError::Validation(e.to_string()))?;
                // Moving a tenant onto another tenant's domain would make
                // host-based resolution ambiguous, so the same uniqueness rule
                // that guards creation applies here, ignoring this tenant's own
                // current row.
                ensure_domain_available(&txn, &valid, Some(tenant_id)).await?;
                requested_domain = Some(valid.clone());
                active.domain = Set(Some(valid));
            }
        }
        if let Some(is_active) = input.is_active {
            active.is_active = Set(is_active);
        }
        if let Some(settings) = input.settings {
            validate_tenant_settings(&settings)?;
            active.settings = Set(settings);
        }
        active.updated_at = Set(now);

        let model = match active.update(&txn).await {
            Ok(model) => model,
            Err(error) => {
                if !is_unique_violation(&error) {
                    return Err(error.into());
                }
                // Same race as creation: a concurrent writer can claim the
                // domain between the probe above and this update. Name the
                // conflict via a fresh probe instead of leaking the raw
                // constraint violation.
                txn.rollback().await?;
                if let Some(domain) = requested_domain.as_deref() {
                    ensure_domain_available(&self.db, domain, Some(tenant_id)).await?;
                }
                return Err(error.into());
            }
        };

        self.publish_event_in_tx(&txn, tenant_id, DomainEvent::TenantUpdated { tenant_id })
            .await?;

        txn.commit().await?;

        Ok(to_tenant_response(model))
    }

    #[instrument(skip(self))]
    pub async fn list_tenants(
        &self,
        page: u64,
        per_page: u64,
    ) -> TenantResult<(Vec<TenantResponse>, u64)> {
        let per_page = per_page.clamp(1, 100);
        let page = page.max(1);
        tracing::debug!(page, per_page, "listing tenants");
        // Deterministic ordering is required for page walks: without it the
        // backend may return rows in any order, so concurrent inserts (or a
        // different plan) can shift rows across page boundaries and a caller
        // iterating pages can skip a tenant entirely. `id` is the unique
        // tie-breaker for identical timestamps, matching the ordering other
        // paginated list endpoints in this workspace use.
        let paginator = tenant::Entity::find()
            .order_by_asc(tenant::Column::CreatedAt)
            .order_by_asc(tenant::Column::Id)
            .paginate(&self.db, per_page);
        let total = paginator.num_items().await?;
        let page_index = page - 1;
        // SeaORM multiplies the page index by the page size for OFFSET.
        // An out-of-range page needs no query and must not overflow or wrap.
        if page_index >= total.div_ceil(per_page) {
            return Ok((Vec::new(), total));
        }
        let models = paginator.fetch_page(page_index).await?;
        let items = models.into_iter().map(to_tenant_response).collect();
        Ok((items, total))
    }

    /// Bounded keyset projection for host-owned background enumeration.
    /// Only active IDs strictly after the previous UUID are returned in
    /// ascending order. This is not an admission check or a snapshot: callers
    /// must recheck authorization at the effect boundary, and tenants becoming
    /// active behind the cursor are discovered on the next sweep.
    #[instrument(skip(self))]
    pub async fn list_active_tenant_ids_after(
        &self,
        after: Option<Uuid>,
        limit: u64,
    ) -> TenantResult<Vec<Uuid>> {
        let mut query = tenant::Entity::find()
            .filter(tenant::Column::IsActive.eq(true))
            .order_by_asc(tenant::Column::Id);
        if let Some(id) = after {
            query = query.filter(tenant::Column::Id.gt(id));
        }
        Ok(query
            .select_only()
            .column(tenant::Column::Id)
            .limit(limit.clamp(1, 100))
            .into_tuple::<Uuid>()
            .all(&self.db)
            .await?)
    }

    #[instrument(skip(self), fields(tenant_id = %tenant_id))]
    pub async fn list_tenant_modules(
        &self,
        tenant_id: Uuid,
    ) -> TenantResult<Vec<TenantModuleResponse>> {
        if tenant_id.is_nil() {
            return Err(TenantError::Validation(
                "tenant id cannot be nil UUID".to_string(),
            ));
        }
        tracing::debug!(tenant_id = %tenant_id, "listing tenant modules");
        tenant::Entity::find_by_id(tenant_id)
            .one(&self.db)
            .await?
            .ok_or(TenantError::NotFound)?;

        let modules = tenant_module::Entity::find()
            .filter(tenant_module::Column::TenantId.eq(tenant_id))
            .all(&self.db)
            .await?;

        Ok(modules.into_iter().map(to_module_response).collect())
    }

    /// Returns one tenant module configuration for an owner-module read path.
    ///
    /// This read deliberately does not require an existing tenant row because
    /// callers may use the absence of both records as the default feature
    /// configuration during bootstrap and isolated module tests.
    #[instrument(skip(self), fields(tenant_id = %tenant_id, module_slug = %module_slug))]
    pub async fn find_tenant_module(
        &self,
        tenant_id: Uuid,
        module_slug: &str,
    ) -> TenantResult<Option<TenantModuleResponse>> {
        if tenant_id.is_nil() {
            return Ok(None);
        }
        let module_slug = module_slug.trim();
        if module_slug.is_empty() {
            return Ok(None);
        }
        tracing::debug!(tenant_id = %tenant_id, module_slug = %module_slug, "finding tenant module");
        tenant_module::Entity::find()
            .filter(tenant_module::Column::TenantId.eq(tenant_id))
            .filter(tenant_module::Column::ModuleSlug.eq(module_slug))
            .one(&self.db)
            .await
            .map(|module| module.map(to_module_response))
            .map_err(Into::into)
    }

    /// Returns one tenant module configuration while holding a shared row lock
    /// for the caller's transaction.
    ///
    /// Owner modules use this boundary when a tenant-module capability must
    /// remain stable for the duration of a cross-module write transaction.
    #[instrument(skip(txn), fields(tenant_id = %tenant_id, module_slug = %module_slug))]
    pub async fn find_tenant_module_locked_in_tx(
        txn: &DatabaseTransaction,
        tenant_id: Uuid,
        module_slug: &str,
    ) -> TenantResult<Option<TenantModuleResponse>> {
        if tenant_id.is_nil() {
            return Ok(None);
        }
        let module_slug = module_slug.trim();
        if module_slug.is_empty() {
            return Ok(None);
        }
        tracing::debug!(
            tenant_id = %tenant_id,
            module_slug = %module_slug,
            "finding tenant module locked in tx"
        );
        let query = || {
            tenant_module::Entity::find()
                .filter(tenant_module::Column::TenantId.eq(tenant_id))
                .filter(tenant_module::Column::ModuleSlug.eq(module_slug))
        };
        let module = match txn.get_database_backend() {
            DbBackend::Sqlite => query().one(txn).await?,
            DbBackend::Postgres | DbBackend::MySql => query().lock_shared().one(txn).await?,
            backend => {
                return Err(DbErr::Custom(format!(
                    "tenant module locking is unsupported for {backend:?}"
                ))
                .into());
            }
        };
        Ok(module.map(to_module_response))
    }

    #[instrument(skip(self, settings), fields(tenant_id = %tenant_id, module_slug = %module_slug))]
    pub async fn update_tenant_module_settings(
        &self,
        tenant_id: Uuid,
        module_slug: &str,
        settings: serde_json::Value,
    ) -> TenantResult<TenantModuleResponse> {
        if tenant_id.is_nil() {
            return Err(TenantError::Validation(
                "tenant id cannot be nil UUID".to_string(),
            ));
        }
        let module_slug = module_slug.trim();
        if module_slug.is_empty() {
            return Err(TenantError::Validation(
                "Module slug cannot be empty".to_string(),
            ));
        }
        validate_tenant_settings(&settings)?;
        let Some(model) = tenant_module::Entity::find()
            .filter(tenant_module::Column::TenantId.eq(tenant_id))
            .filter(tenant_module::Column::ModuleSlug.eq(module_slug))
            .one(&self.db)
            .await?
        else {
            return Err(TenantError::NotFound);
        };

        let now = chrono::Utc::now();
        let mut active: tenant_module::ActiveModel = model.into();
        active.settings = Set(settings);
        active.updated_at = Set(now.into());
        let updated = active.update(&self.db).await?;
        Ok(to_module_response(updated))
    }

    #[instrument(skip(self), fields(tenant_id = %tenant_id))]
    pub(crate) async fn read_locale_policy_owned(
        &self,
        tenant_id: Uuid,
    ) -> TenantResult<TenantLocalePolicyProjection> {
        if tenant_id.is_nil() {
            return Err(TenantError::Validation(
                "tenant id cannot be nil UUID".to_string(),
            ));
        }
        tracing::debug!(tenant_id = %tenant_id, "reading tenant locale policy");
        // One statement: a concurrent replacement must not pair the old
        // tenant default with the new locale rows (or the reverse).
        let (tenant, locales) = tenant::Entity::find_by_id(tenant_id)
            .find_with_related(tenant_locale::Entity)
            .all(&self.db)
            .await?
            .into_iter()
            .next()
            .ok_or(TenantError::NotFound)?;

        locale_policy_projection(&tenant, locales)
    }

    #[instrument(skip(self, request), fields(tenant_id = %tenant_id, idempotency_key = %idempotency_key))]
    pub(crate) async fn replace_locale_policy_owned(
        &self,
        tenant_id: Uuid,
        request: ReplaceTenantLocalePolicyRequest,
        idempotency_key: &str,
    ) -> TenantResult<TenantLocalePolicyProjection> {
        if tenant_id.is_nil() {
            return Err(TenantError::Validation(
                "tenant id cannot be nil UUID".to_string(),
            ));
        }
        let idempotency_key = idempotency_key.trim();
        if idempotency_key.is_empty() || idempotency_key.len() > 191 {
            return Err(TenantError::InvalidLocalePolicy(
                "idempotency key must contain between 1 and 191 bytes".to_string(),
            ));
        }
        tracing::debug!(
            tenant_id = %tenant_id,
            idempotency_key = %idempotency_key,
            expected_revision = request.expected_revision,
            "replacing tenant locale policy"
        );

        let request = canonicalize_locale_policy_request(request)?;
        let request_hash = locale_policy_request_hash(&request)?;
        let txn = self.db.begin().await?;
        // Serialize before checking the receipt or revision. Identical
        // concurrent calls see the winner's receipt in this transaction.
        let tenant = lock_tenant_for_owner_write(&txn, tenant_id).await?;

        if let Some(receipt) = tenant_locale_policy_receipt::Entity::find_by_id((
            tenant_id,
            idempotency_key.to_string(),
        ))
        .one(&txn)
        .await?
        {
            if receipt.request_hash != request_hash {
                return Err(TenantError::LocalePolicyIdempotencyConflict);
            }
            return serde_json::from_value(receipt.response).map_err(|error| {
                TenantError::LocalePolicyInvariant(format!(
                    "stored idempotency receipt is invalid: {error}"
                ))
            });
        }

        let existing = tenant_locale::Entity::find()
            .filter(tenant_locale::Column::TenantId.eq(tenant_id))
            .order_by_asc(tenant_locale::Column::Locale)
            .all(&txn)
            .await?;
        let actual_revision = locale_policy_revision(&existing)?;
        if actual_revision != request.expected_revision {
            return Err(TenantError::LocalePolicyConflict {
                expected: request.expected_revision,
                actual: actual_revision,
            });
        }

        let next_revision = actual_revision.checked_add(1).ok_or_else(|| {
            TenantError::LocalePolicyInvariant(
                "tenant locale policy revision overflowed".to_string(),
            )
        })?;
        let default_locale = request
            .locales
            .iter()
            .find(|locale| locale.is_default)
            .ok_or_else(|| {
                TenantError::LocalePolicyInvariant(
                    "validated locale policy has exactly one default".to_string(),
                )
            })?
            .locale
            .clone();
        let previous_enabled = existing
            .iter()
            .filter(|locale| locale.is_enabled)
            .map(|locale| locale.locale.clone())
            .collect::<BTreeSet<_>>();
        let next_enabled = request
            .locales
            .iter()
            .filter(|locale| locale.is_enabled)
            .map(|locale| locale.locale.as_str().to_string())
            .collect::<BTreeSet<_>>();

        tenant_locale::Entity::delete_many()
            .filter(tenant_locale::Column::TenantId.eq(tenant_id))
            .exec(&txn)
            .await?;

        let now: sea_orm::prelude::DateTimeWithTimeZone = chrono::Utc::now().into();
        let locale_models = request
            .locales
            .iter()
            .map(|locale| TenantLocaleActiveModel {
                id: Set(generate_id()),
                tenant_id: Set(tenant_id),
                locale: Set(locale.locale.as_str().to_string()),
                name: Set(locale.name.clone()),
                native_name: Set(locale.native_name.clone()),
                is_default: Set(locale.is_default),
                is_enabled: Set(locale.is_enabled),
                fallback_locale: Set(locale
                    .fallback_locale
                    .as_ref()
                    .map(|fallback| fallback.as_str().to_string())),
                policy_revision: Set(next_revision),
                created_at: Set(now),
                updated_at: Set(now),
            })
            .collect::<Vec<_>>();
        tenant_locale::Entity::insert_many(locale_models)
            .exec(&txn)
            .await?;

        let mut active_tenant: tenant::ActiveModel = tenant.into();
        active_tenant.default_locale = Set(default_locale.as_str().to_string());
        active_tenant.updated_at = Set(now);
        active_tenant.update(&txn).await?;

        let mut locales = request.locales;
        order_locale_policy_entries(&mut locales);
        let projection = TenantLocalePolicyProjection {
            tenant_id,
            revision: next_revision,
            default_locale,
            locales,
        };
        TenantLocalePolicyReceiptActiveModel {
            tenant_id: Set(tenant_id),
            idempotency_key: Set(idempotency_key.to_string()),
            request_hash: Set(request_hash),
            response: Set(serde_json::to_value(&projection).map_err(|error| {
                TenantError::LocalePolicyInvariant(format!(
                    "failed to serialize locale policy receipt: {error}"
                ))
            })?),
            created_at: Set(now),
        }
        .insert(&txn)
        .await?;

        self.publish_event_in_tx(&txn, tenant_id, DomainEvent::TenantUpdated { tenant_id })
            .await?;
        for locale in next_enabled.difference(&previous_enabled) {
            self.publish_event_in_tx(
                &txn,
                tenant_id,
                DomainEvent::LocaleEnabled {
                    tenant_id,
                    locale: locale.clone(),
                },
            )
            .await?;
        }
        for locale in previous_enabled.difference(&next_enabled) {
            self.publish_event_in_tx(
                &txn,
                tenant_id,
                DomainEvent::LocaleDisabled {
                    tenant_id,
                    locale: locale.clone(),
                },
            )
            .await?;
        }

        txn.commit().await?;
        Ok(projection)
    }

    async fn publish_event_in_tx(
        &self,
        txn: &DatabaseTransaction,
        tenant_id: Uuid,
        event: DomainEvent,
    ) -> TenantResult<()> {
        let events = self.events.as_ref().ok_or_else(|| {
            TenantError::EventPublish("transactional Events publisher is unavailable".into())
        })?;
        events
            .publish_in_tx(txn, tenant_id, None, event)
            .await
            .map_err(|error| TenantError::EventPublish(error.to_string()))
    }
}

/// Serialize Tenant owner writes on the canonical parent before reading state.
async fn lock_tenant_for_owner_write(
    txn: &DatabaseTransaction,
    tenant_id: Uuid,
) -> TenantResult<tenant::Model> {
    let query = tenant::Entity::find_by_id(tenant_id);
    let tenant = match txn.get_database_backend() {
        DbBackend::Sqlite => {
            // SQLite ignores SELECT FOR UPDATE. Acquire its writer slot before
            // any read so this cannot upgrade a stale snapshot later.
            txn.execute_raw(Statement::from_sql_and_values(
                DbBackend::Sqlite,
                "UPDATE tenants SET updated_at = updated_at WHERE id = ?",
                [tenant_id.into()],
            ))
            .await?;
            query.one(txn).await?
        }
        DbBackend::Postgres | DbBackend::MySql => query.lock_exclusive().one(txn).await?,
        backend => {
            return Err(
                DbErr::Custom(format!("unsupported tenant write fence: {backend:?}")).into(),
            );
        }
    };
    tenant.ok_or(TenantError::NotFound)
}

/// Backend-portable unique-constraint detection using SeaORM's SQLSTATE discriminator.
fn is_unique_violation(error: &sea_orm::DbErr) -> bool {
    matches!(
        error.sql_err(),
        Some(sea_orm::SqlErr::UniqueConstraintViolation(_))
    )
}

/// Reject a host name that another tenant already claims.
///
/// `tenants.domain` is declared `unique_key()` and host-based tenant resolution
/// (`TenantReadSelector::Domain`) calls `.one()`, so two tenants sharing a host
/// would make resolution pick an arbitrary row. The unique index remains the
/// authority; this check turns the common case into a named conflict and
/// excludes the tenant being updated from its own comparison.
async fn ensure_domain_available<C>(
    db: &C,
    domain: &str,
    ignore_tenant_id: Option<Uuid>,
) -> TenantResult<()>
where
    C: sea_orm::ConnectionTrait,
{
    let mut query = tenant::Entity::find().filter(tenant::Column::Domain.eq(domain));
    if let Some(tenant_id) = ignore_tenant_id {
        query = query.filter(tenant::Column::Id.ne(tenant_id));
    }
    if query.one(db).await?.is_some() {
        return Err(TenantError::DomainAlreadyExists(domain.to_string()));
    }
    Ok(())
}

fn canonicalize_locale_policy_request(
    mut request: ReplaceTenantLocalePolicyRequest,
) -> TenantResult<ReplaceTenantLocalePolicyRequest> {
    if request.expected_revision < 0 {
        return Err(TenantError::InvalidLocalePolicy(
            "expected_revision cannot be negative".to_string(),
        ));
    }
    if request.locales.is_empty() {
        return Err(TenantError::InvalidLocalePolicy(
            "at least one tenant locale is required".to_string(),
        ));
    }

    for entry in &mut request.locales {
        entry.name = entry.name.trim().to_string();
        entry.native_name = entry.native_name.trim().to_string();
        if entry.name.is_empty()
            || entry.native_name.is_empty()
            || entry.name.chars().count() > 50
            || entry.native_name.chars().count() > 50
        {
            return Err(TenantError::InvalidLocalePolicy(format!(
                "locale {} requires non-empty name/native_name values of at most 50 characters",
                entry.locale
            )));
        }
    }
    request
        .locales
        .sort_by(|left, right| left.locale.cmp(&right.locale));
    validate_locale_policy_entries(&request.locales)?;
    Ok(request)
}

fn validate_locale_policy_entries(entries: &[TenantLocalePolicyEntry]) -> TenantResult<()> {
    let by_locale = entries
        .iter()
        .map(|entry| (entry.locale.as_str(), entry))
        .collect::<BTreeMap<_, _>>();
    if by_locale.len() != entries.len() {
        return Err(TenantError::InvalidLocalePolicy(
            "tenant locale policy contains duplicate canonical locale tags".to_string(),
        ));
    }

    let defaults = entries
        .iter()
        .filter(|entry| entry.is_default)
        .collect::<Vec<_>>();
    if defaults.len() != 1 {
        return Err(TenantError::InvalidLocalePolicy(
            "tenant locale policy requires exactly one default locale".to_string(),
        ));
    }
    if !defaults[0].is_enabled {
        return Err(TenantError::InvalidLocalePolicy(
            "tenant default locale must be enabled".to_string(),
        ));
    }

    for entry in entries {
        let Some(fallback) = entry.fallback_locale.as_ref() else {
            continue;
        };
        if fallback == &entry.locale {
            return Err(TenantError::InvalidLocalePolicy(format!(
                "locale {} cannot fall back to itself",
                entry.locale
            )));
        }
        let target = by_locale.get(fallback.as_str()).ok_or_else(|| {
            TenantError::InvalidLocalePolicy(format!(
                "fallback locale {} is not part of the tenant policy",
                fallback
            ))
        })?;
        if !target.is_enabled {
            return Err(TenantError::InvalidLocalePolicy(format!(
                "fallback locale {} must be enabled",
                fallback
            )));
        }
    }

    let mut verified = BTreeSet::new();
    for entry in entries {
        let mut visited = BTreeSet::new();
        let mut cursor = Some(entry.locale.as_str());
        while let Some(locale) = cursor {
            if verified.contains(locale) {
                break;
            }
            if !visited.insert(locale) {
                return Err(TenantError::InvalidLocalePolicy(format!(
                    "fallback cycle detected at locale {locale}"
                )));
            }
            cursor = by_locale
                .get(locale)
                .and_then(|candidate| candidate.fallback_locale.as_ref())
                .map(|fallback| fallback.as_str());
        }
        verified.extend(visited);
    }

    Ok(())
}

fn locale_policy_request_hash(request: &ReplaceTenantLocalePolicyRequest) -> TenantResult<String> {
    let encoded = serde_json::to_vec(request).map_err(|error| {
        TenantError::InvalidLocalePolicy(format!("failed to encode locale policy request: {error}"))
    })?;
    Ok(hex::encode(Sha256::digest(encoded)))
}

fn locale_policy_revision(locales: &[tenant_locale::Model]) -> TenantResult<i64> {
    let revision = locales.first().map_or(0, |locale| locale.policy_revision);
    if revision < 0
        || locales
            .iter()
            .any(|locale| locale.policy_revision != revision)
    {
        return Err(TenantError::LocalePolicyInvariant(
            "stored tenant locales must share a single nonnegative revision".to_string(),
        ));
    }
    Ok(revision)
}

fn order_locale_policy_entries(entries: &mut [TenantLocalePolicyEntry]) {
    entries.sort_by(|left, right| {
        right
            .is_default
            .cmp(&left.is_default)
            .then_with(|| left.locale.cmp(&right.locale))
    });
}

fn locale_policy_projection(
    tenant: &tenant::Model,
    locales: Vec<tenant_locale::Model>,
) -> TenantResult<TenantLocalePolicyProjection> {
    let default_locale =
        rustok_api::TenantLocale::new(&tenant.default_locale).map_err(|error| {
            TenantError::LocalePolicyInvariant(format!("tenant default locale is invalid: {error}"))
        })?;
    let revision = locale_policy_revision(&locales)?;
    let mut entries = locales
        .into_iter()
        .map(|locale| {
            Ok(TenantLocalePolicyEntry {
                locale: rustok_api::TenantLocale::new(locale.locale).map_err(|error| {
                    TenantError::LocalePolicyInvariant(format!(
                        "stored tenant locale is invalid: {error}"
                    ))
                })?,
                name: locale.name,
                native_name: locale.native_name,
                is_default: locale.is_default,
                is_enabled: locale.is_enabled,
                fallback_locale: locale
                    .fallback_locale
                    .map(rustok_api::TenantLocale::new)
                    .transpose()
                    .map_err(|error| {
                        TenantError::LocalePolicyInvariant(format!(
                            "stored tenant fallback locale is invalid: {error}"
                        ))
                    })?,
            })
        })
        .collect::<TenantResult<Vec<_>>>()?;

    if !entries.is_empty() {
        validate_locale_policy_entries(&entries)
            .map_err(|error| TenantError::LocalePolicyInvariant(error.to_string()))?;
        let stored_default = entries
            .iter()
            .find(|entry| entry.is_default)
            .ok_or_else(|| {
                TenantError::LocalePolicyInvariant(
                    "validated locale policy has a default".to_string(),
                )
            })?;
        if stored_default.locale != default_locale {
            return Err(TenantError::LocalePolicyInvariant(format!(
                "tenant default locale {} does not match policy default {}",
                default_locale, stored_default.locale
            )));
        }
    }

    order_locale_policy_entries(&mut entries);
    Ok(TenantLocalePolicyProjection {
        tenant_id: tenant.id,
        revision,
        default_locale,
        locales: entries,
    })
}

fn to_tenant_response(m: tenant::Model) -> TenantResponse {
    TenantResponse {
        id: m.id,
        name: m.name,
        slug: m.slug,
        domain: m.domain,
        is_active: m.is_active,
        default_locale: m.default_locale,
        settings: m.settings,
        created_at: m.created_at.to_rfc3339(),
        updated_at: m.updated_at.to_rfc3339(),
    }
}

fn to_module_response(m: tenant_module::Model) -> TenantModuleResponse {
    TenantModuleResponse {
        id: m.id,
        tenant_id: m.tenant_id,
        module_slug: m.module_slug,
        enabled: m.enabled,
        settings: m.settings,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use sea_orm::{ActiveModelTrait, ConnectionTrait, Database};
    use serde_json::json;

    #[test]
    fn tenant_list_query_orders_by_timestamp_then_unique_id() {
        use sea_orm::{DbBackend, QueryTrait};

        // A page walk is only stable when the ordering is total. Without the
        // unique tie-breaker two tenants created in the same instant could swap
        // positions between page requests.
        let statement = tenant::Entity::find()
            .order_by_asc(tenant::Column::CreatedAt)
            .order_by_asc(tenant::Column::Id)
            .build(DbBackend::Sqlite);
        let sql = statement.to_string();
        let order_by = sql.split("ORDER BY").nth(1).expect("query has ordering");
        let timestamp_position = order_by.find("created_at").expect("timestamp order");
        // Quote the identifier so a substring of another column name (or of
        // `created_at` itself) cannot satisfy the tie-breaker assertion.
        let id_position = order_by
            .find(r#""id""#)
            .expect("unique tie-breaker on the quoted id column");
        assert!(timestamp_position < id_position);
        assert_eq!(order_by.matches("ASC").count(), 2);
    }

    #[tokio::test]
    async fn update_tenant_module_settings_validation_and_lifecycle() {
        let db = Database::connect("sqlite::memory:")
            .await
            .expect("sqlite in-memory db");

        db.execute_unprepared(
            r#"
            CREATE TABLE tenants (
                id TEXT PRIMARY KEY NOT NULL,
                name TEXT NOT NULL,
                slug TEXT UNIQUE NOT NULL,
                domain TEXT,
                default_locale TEXT NOT NULL DEFAULT 'en',
                settings JSON NOT NULL DEFAULT '{}',
                is_active BOOLEAN NOT NULL DEFAULT 1,
                created_at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP,
                updated_at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP
            );
            CREATE TABLE tenant_modules (
                id TEXT PRIMARY KEY NOT NULL,
                tenant_id TEXT NOT NULL,
                module_slug TEXT NOT NULL,
                enabled BOOLEAN,
                settings JSON NOT NULL DEFAULT '{}',
                created_at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP,
                updated_at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP,
                UNIQUE (tenant_id, module_slug)
            );
            "#,
        )
        .await
        .expect("create test tables");

        let service = TenantService::new(db.clone());
        let tenant_id = Uuid::new_v4();

        // 1. Validation error on empty slug
        let res = service
            .update_tenant_module_settings(tenant_id, "  ", json!({"key": "value"}))
            .await;
        assert!(matches!(res, Err(TenantError::Validation(_))));

        // 2. NotFound error when module does not exist
        let res = service
            .update_tenant_module_settings(tenant_id, "seo", json!({"key": "value"}))
            .await;
        assert!(matches!(res, Err(TenantError::NotFound)));

        // 3. Seed module and update settings
        let now = chrono::Utc::now();
        tenant_module::ActiveModel {
            id: Set(Uuid::new_v4()),
            tenant_id: Set(tenant_id),
            module_slug: Set("seo".to_string()),
            enabled: Set(Some(true)),
            settings: Set(json!({"initial": true})),
            created_at: Set(now.into()),
            updated_at: Set(now.into()),
        }
        .insert(&db)
        .await
        .expect("seed module");

        let updated = service
            .update_tenant_module_settings(tenant_id, "seo", json!({"updated": true}))
            .await
            .expect("update module settings");

        assert_eq!(updated.module_slug, "seo");
        assert_eq!(updated.settings, json!({"updated": true}));

        let found = service
            .find_tenant_module(tenant_id, "seo")
            .await
            .expect("find module")
            .expect("module exists");
        assert_eq!(found.settings, json!({"updated": true}));

        // 4. Nil UUID rejected
        let nil_err = service
            .update_tenant_module_settings(Uuid::nil(), "seo", json!({"updated": true}))
            .await
            .expect_err("nil UUID must be rejected");
        assert!(matches!(nil_err, TenantError::Validation(_)));

        // 5. Invalid settings schema rejected (non-object)
        let invalid_schema_err = service
            .update_tenant_module_settings(tenant_id, "seo", json!(["invalid_array"]))
            .await
            .expect_err("non-object settings must be rejected");
        assert!(matches!(
            invalid_schema_err,
            TenantError::InvalidSettingsSchema(_)
        ));
    }

    #[tokio::test]
    async fn tenant_service_rejects_nil_uuid_and_reserved_slugs() {
        let db = Database::connect("sqlite::memory:")
            .await
            .expect("sqlite in-memory db");
        let service = TenantService::new(db);

        // Nil UUID checks
        assert!(matches!(
            service.get_tenant(Uuid::nil()).await,
            Err(TenantError::Validation(_))
        ));
        assert!(matches!(
            service.list_tenant_modules(Uuid::nil()).await,
            Err(TenantError::Validation(_))
        ));
        assert!(matches!(
            service.read_locale_policy_owned(Uuid::nil()).await,
            Err(TenantError::Validation(_))
        ));

        // Reserved slug check
        let reserved_err = service
            .create_tenant(CreateTenantInput {
                name: "Admin Tenant".to_string(),
                slug: "admin".to_string(),
                domain: None,
            })
            .await
            .expect_err("reserved slug 'admin' must be rejected");
        assert!(matches!(reserved_err, TenantError::Validation(_)));

        // Invalid characters in slug
        let invalid_chars_err = service
            .create_tenant(CreateTenantInput {
                name: "Invalid Tenant".to_string(),
                slug: "bad/slug@".to_string(),
                domain: None,
            })
            .await
            .expect_err("invalid characters in slug must be rejected");
        assert!(matches!(invalid_chars_err, TenantError::Validation(_)));
    }

    #[tokio::test]
    async fn identifier_reads_canonicalize_like_the_write_boundary() {
        let db = Database::connect("sqlite::memory:")
            .await
            .expect("sqlite in-memory db");
        db.execute_unprepared(
            r#"
            CREATE TABLE tenants (
                id TEXT PRIMARY KEY NOT NULL,
                name TEXT NOT NULL,
                slug TEXT UNIQUE NOT NULL,
                domain TEXT,
                default_locale TEXT NOT NULL DEFAULT 'en',
                settings JSON NOT NULL DEFAULT '{}',
                is_active BOOLEAN NOT NULL DEFAULT 1,
                created_at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP,
                updated_at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP
            );
            "#,
        )
        .await
        .expect("create tenants table");

        let now: sea_orm::prelude::DateTimeWithTimeZone = chrono::Utc::now().into();
        tenant::ActiveModel {
            id: Set(Uuid::new_v4()),
            name: Set("Acme".to_string()),
            slug: Set("acme".to_string()),
            domain: Set(Some("shop.example.com".to_string())),
            settings: Set(serde_json::json!({})),
            default_locale: Set("en".to_string()),
            is_active: Set(true),
            created_at: Set(now),
            updated_at: Set(now),
        }
        .insert(&db)
        .await
        .expect("seed tenant");

        let service = TenantService::new(db);
        // Write/resolution boundaries store and resolve canonical (trimmed,
        // lowercased, dot-stripped) identifiers, so reads must accept the
        // raw forms callers actually supply.
        assert_eq!(
            service
                .get_tenant_by_slug("  ACME ")
                .await
                .expect("mixed-case slug resolves")
                .slug,
            "acme"
        );
        assert_eq!(
            service
                .get_tenant_by_domain("Shop.Example.COM.")
                .await
                .expect("mixed-case dotted domain resolves")
                .slug,
            "acme"
        );
        assert!(matches!(
            service.get_tenant_by_slug("missing").await,
            Err(TenantError::NotFound)
        ));
    }
}
