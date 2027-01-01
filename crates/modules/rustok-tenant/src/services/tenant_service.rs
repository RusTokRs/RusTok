use std::collections::{BTreeMap, BTreeSet};

use sea_orm::sea_query::{Expr, Query};
use sea_orm::{
    AccessMode, ActiveModelTrait, ColumnTrait, ConnectionTrait, DatabaseConnection,
    DatabaseTransaction, DbBackend, DbErr, EntityTrait, FromQueryResult, IsolationLevel, Iterable,
    PaginatorTrait, QueryFilter, QueryOrder, QuerySelect, Select, Set, Statement, TransactionTrait,
    Value,
};
use sha2::{Digest, Sha256};
use tracing::instrument;
use uuid::Uuid;

use rustok_core::{
    events::TransactionalEventBus, generate_id, tenant_validation::TenantIdentifierValidator,
};
use rustok_events::DomainEvent;

use crate::dto::{CreateTenantInput, TenantModuleResponse, TenantResponse, UpdateTenantInput};
use crate::entities::tenant::{self, ActiveModel as TenantActiveModel};
use crate::entities::tenant_locale::{self, ActiveModel as TenantLocaleActiveModel};
use crate::entities::tenant_locale_policy_receipt;
use crate::entities::tenant_module;
use crate::error::TenantError;
use crate::ports::{
    ReplaceTenantLocalePolicyRequest, TenantLocalePolicyEntry, TenantLocalePolicyProjection,
};
use crate::settings_schema::validate_tenant_settings;

// 11 bind parameters per locale: 64 rows remain below even the older
// SQLite limit of 999 parameters per statement.
const LOCALE_POLICY_INSERT_BATCH_ROWS: usize = 64;

pub type TenantResult<T> = Result<T, TenantError>;

/// Minimal identity/state projection for trusted host recovery enumeration.
/// It is a scheduling observation, never authority to serve a tenant request.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct TenantStatusProjection {
    pub id: Uuid,
    pub is_active: bool,
}

pub struct TenantService {
    db: DatabaseConnection,
    events: Option<TransactionalEventBus>,
}

impl TenantService {
    pub(crate) fn read_connection(&self) -> &DatabaseConnection {
        &self.db
    }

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

    /// The installation identity is independent of the runtime routing profile.
    pub async fn root_tenant_id(db: &impl ConnectionTrait) -> TenantResult<Option<Uuid>> {
        let backend = db.get_database_backend();
        let projection = match backend {
            DbBackend::Postgres => "tenant_id::text",
            DbBackend::Sqlite => {
                "CASE typeof(tenant_id) WHEN 'blob' THEN hex(tenant_id) ELSE tenant_id END"
            }
            _ => return Err(DbErr::Custom("unsupported Root Tenant backend".into()).into()),
        };
        let row = db
            .query_one_raw(Statement::from_string(
                backend,
                format!("SELECT {projection} AS tenant_uuid FROM root_tenant WHERE singleton = 1"),
            ))
            .await?;
        row.map(|row| {
            let value: String = row.try_get("", "tenant_uuid")?;
            Uuid::parse_str(&value)
                .ok()
                .filter(|id| !id.is_nil())
                .ok_or_else(|| DbErr::Type("invalid persisted Root Tenant UUID".into()).into())
        })
        .transpose()
    }

    /// Installer calls this on the completion transaction or on reconciliation
    /// of completed installation evidence. The binding can only be repeated.
    pub async fn bind_root_tenant_in_transaction(
        tx: &DatabaseTransaction,
        tenant_id: Uuid,
    ) -> TenantResult<()> {
        if tenant_id.is_nil() {
            return Err(TenantError::Validation(
                "Root Tenant UUID cannot be nil".into(),
            ));
        }
        let locked = lock_tenant_for_owner_write(tx, tenant_id).await?;
        if !locked.model.is_active {
            return Err(TenantError::Validation("Root Tenant must be active".into()));
        }
        match Self::root_tenant_id(tx).await? {
            Some(id) if id == tenant_id => return Ok(()),
            Some(_) => {
                return Err(TenantError::Validation(
                    "Root Tenant is already bound".into(),
                ));
            }
            None => {}
        }
        let backend = tx.get_database_backend();
        tx.execute_raw(Statement::from_sql_and_values(
            backend,
            "INSERT INTO root_tenant (singleton, tenant_id) VALUES (1, $1)",
            [locked.key],
        ))
        .await?;
        Ok(())
    }

    /// Returning to fixed routing must not hide another provisioned identity.
    pub async fn has_other_tenants(&self, tenant_id: Uuid) -> TenantResult<bool> {
        let backend = self.db.get_database_backend();
        let (predicate, values) = match backend {
            DbBackend::Postgres => ("id <> $1", vec![tenant_id.into()]),
            DbBackend::Sqlite => (
                "id COLLATE NOCASE NOT IN (?1, ?2, ?3)",
                sqlite_tenant_uuid_values(tenant_id).to_vec(),
            ),
            _ => return Err(DbErr::Custom("unsupported tenant routing backend".into()).into()),
        };
        let row = self
            .db
            .query_one_raw(Statement::from_sql_and_values(
                backend,
                format!("SELECT id FROM tenants WHERE {predicate} LIMIT 1"),
                values,
            ))
            .await?;
        Ok(row.is_some())
    }

    #[instrument(skip(self, input), fields(slug = %input.slug))]
    pub async fn create_tenant(&self, input: CreateTenantInput) -> TenantResult<TenantResponse> {
        let txn = self.db.begin().await?;
        self.create_tenant_under(txn, &self.db, input).await
    }

    /// Create a fresh tenant, including its initial language policy and outbox
    /// event, in a caller-owned transaction. The caller must roll back on any
    /// error and owns the decision to commit the composed provisioning.
    pub async fn create_tenant_in_transaction(
        &self,
        outer: &DatabaseTransaction,
        input: CreateTenantInput,
    ) -> TenantResult<TenantResponse> {
        let savepoint = outer.begin().await?;
        self.create_tenant_under(savepoint, outer, input).await
    }

    async fn create_tenant_under<C: ConnectionTrait>(
        &self,
        txn: DatabaseTransaction,
        conflict_read: &C,
        input: CreateTenantInput,
    ) -> TenantResult<TenantResponse> {
        let slug = TenantIdentifierValidator::validate_slug(&input.slug)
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
        let domain = input
            .domain
            .as_deref()
            .map(optional_domain)
            .transpose()?
            .flatten();

        tracing::debug!(slug = %slug, name = %name, ?domain, "creating tenant");

        // Let the unique keys arbitrate creation. Starting with the INSERT
        // avoids upgrading a stale SQLite read snapshot and keeps slug/domain
        // conflict classification on the same committed-state path.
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
                let insert_skipped = matches!(&error, DbErr::RecordNotInserted)
                    || (txn.get_database_backend() == DbBackend::Sqlite
                        && matches!(&error, DbErr::RecordNotFound(_)));
                if !is_unique_violation(&error) && !insert_skipped {
                    return Err(error.into());
                }
                // Roll back the failed transaction or savepoint before
                // inspecting the winner. Slug takes precedence over domain.
                txn.rollback().await?;
                if tenant::Entity::find()
                    .filter(tenant::Column::Slug.eq(&slug))
                    .count(conflict_read)
                    .await?
                    > 0
                {
                    return Err(TenantError::SlugAlreadyExists(slug));
                }
                if let Some(domain) = domain.as_deref() {
                    ensure_domain_available(conflict_read, domain, None).await?;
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
    /// avoids host-side copies of the tenant persistence policy. A supplied
    /// nonblank domain asserts identity on reuse; the display name is not an
    /// identity claim and neither field is changed on reuse.
    #[instrument(skip(self, input), fields(slug = %input.slug))]
    pub async fn ensure_tenant(
        &self,
        input: CreateTenantInput,
    ) -> TenantResult<(TenantResponse, bool)> {
        let slug = input.slug.trim().to_string();
        let slug = TenantIdentifierValidator::validate_slug(&slug)
            .map_err(|e| TenantError::Validation(e.to_string()))?;
        let domain = input
            .domain
            .as_deref()
            .map(optional_domain)
            .transpose()?
            .flatten();
        tracing::debug!(slug = %slug, "ensuring tenant");

        match self.get_tenant_by_slug(&slug).await {
            Ok(existing) => return reuse_provisioned_tenant(existing, domain.as_deref()),
            Err(TenantError::NotFound) => {}
            Err(error) => return Err(error),
        }

        let name = input.name.trim().to_string();

        match self
            .create_tenant(CreateTenantInput {
                name,
                slug: slug.clone(),
                domain: domain.clone(),
            })
            .await
        {
            Ok(tenant) => Ok((tenant, true)),
            Err(error @ TenantError::SlugAlreadyExists(_)) => {
                match self.get_tenant_by_slug(&slug).await {
                    Ok(existing) => reuse_provisioned_tenant(existing, domain.as_deref()),
                    Err(TenantError::NotFound) => Err(error),
                    Err(read_error) => Err(read_error),
                }
            }
            Err(error) => Err(error),
        }
    }

    #[instrument(skip(self), fields(tenant_id = %tenant_id))]
    pub async fn get_tenant(&self, tenant_id: Uuid) -> TenantResult<TenantResponse> {
        Self::get_tenant_on(&self.db, tenant_id).await
    }

    pub(crate) async fn get_tenant_on(
        db: &impl ConnectionTrait,
        tenant_id: Uuid,
    ) -> TenantResult<TenantResponse> {
        if tenant_id.is_nil() {
            return Err(TenantError::Validation(
                "tenant id cannot be nil UUID".to_string(),
            ));
        }
        tracing::debug!(tenant_id = %tenant_id, "getting tenant by id");
        let backend = db.get_database_backend();
        let query = tenant_metadata_query(backend);
        let model = if backend == DbBackend::Sqlite {
            // Use the existing case-insensitive identity index without
            // normalizing the persisted key or changing any FK comparison.
            let mut models = query
                .filter(Expr::cust_with_values(
                    "id COLLATE NOCASE IN (?, ?, ?)",
                    sqlite_tenant_uuid_values(tenant_id),
                ))
                .limit(2)
                .all(db)
                .await?;
            if models.len() > 1 {
                return Err(DbErr::Type("ambiguous persisted tenant UUID".into()).into());
            }
            models.pop()
        } else {
            query
                .filter(tenant::Column::Id.eq(tenant_id))
                .one(db)
                .await?
        };
        model.map(to_tenant_response).ok_or(TenantError::NotFound)
    }

    #[instrument(skip(self), fields(slug = %slug))]
    pub async fn get_tenant_by_slug(&self, slug: &str) -> TenantResult<TenantResponse> {
        Self::get_tenant_by_slug_on(&self.db, slug).await
    }

    pub(crate) async fn get_tenant_by_slug_on(
        db: &impl ConnectionTrait,
        slug: &str,
    ) -> TenantResult<TenantResponse> {
        // Slugs are stored canonicalized (trimmed, lowercased) by the write
        // boundary, so the read boundary canonicalizes identically; otherwise
        // a caller passing raw route input would miss an existing tenant.
        let slug = slug.trim().to_lowercase();
        if slug.is_empty() {
            return Err(TenantError::NotFound);
        }
        tracing::debug!(slug = %slug, "getting tenant by slug");
        let model = tenant_metadata_query(db.get_database_backend())
            .filter(tenant::Column::Slug.eq(slug))
            .one(db)
            .await?
            .ok_or(TenantError::NotFound)?;
        Ok(to_tenant_response(model))
    }

    #[instrument(skip(self), fields(domain = %domain))]
    pub async fn get_tenant_by_domain(&self, domain: &str) -> TenantResult<TenantResponse> {
        Self::get_tenant_by_domain_on(&self.db, domain).await
    }

    pub(crate) async fn get_tenant_by_domain_on(
        db: &impl ConnectionTrait,
        domain: &str,
    ) -> TenantResult<TenantResponse> {
        let domain = optional_domain(domain)?.ok_or(TenantError::NotFound)?;
        tracing::debug!(domain = %domain, "getting tenant by domain");
        let model = tenant_metadata_query(db.get_database_backend())
            .filter(tenant::Column::Domain.eq(domain))
            .one(db)
            .await?
            .ok_or(TenantError::NotFound)?;
        Ok(to_tenant_response(model))
    }

    #[instrument(skip(self))]
    pub async fn first_active_tenant(&self) -> TenantResult<TenantResponse> {
        tracing::debug!("fetching first active tenant");
        tenant_metadata_query(self.db.get_database_backend())
            .filter(tenant::Column::IsActive.eq(true))
            .order_by_asc(tenant::Column::CreatedAt)
            .order_by_asc(tenant::Column::Id)
            .one(&self.db)
            .await?
            .map(to_tenant_response)
            .ok_or(TenantError::NotFound)
    }

    /// Applies a validated patch against the locked tenant snapshot.
    ///
    /// If the requested fields already have their canonical values, return
    /// that snapshot without changing its timestamp or publishing an event.
    #[instrument(skip(self, input), fields(tenant_id = %tenant_id))]
    pub async fn update_tenant(
        &self,
        tenant_id: Uuid,
        input: UpdateTenantInput,
    ) -> TenantResult<TenantResponse> {
        let tx = self.db.begin().await?;
        match self
            .update_tenant_in_transaction(&tx, tenant_id, input)
            .await
        {
            Ok(tenant) => {
                tx.commit().await?;
                Ok(tenant)
            }
            Err(error) => {
                tx.rollback().await?;
                Err(error)
            }
        }
    }

    /// Apply the tenant-owned patch inside a composed authority transaction.
    pub async fn update_tenant_in_transaction(
        &self,
        txn: &DatabaseTransaction,
        tenant_id: Uuid,
        input: UpdateTenantInput,
    ) -> TenantResult<TenantResponse> {
        if tenant_id.is_nil() {
            return Err(TenantError::Validation(
                "tenant id cannot be nil UUID".to_string(),
            ));
        }
        tracing::debug!(tenant_id = %tenant_id, "updating tenant");

        let LockedTenant {
            model: existing,
            key,
        } = lock_tenant_for_owner_write(txn, tenant_id).await?;

        let name = if let Some(name) = input.name {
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
            (name != existing.name).then_some(name)
        } else {
            None
        };
        // Outer None means keep the field; Some(None) releases the domain.
        let domain = input
            .domain
            .as_deref()
            .map(optional_domain)
            .transpose()?
            .filter(|domain| domain != &existing.domain);
        let requested_domain = domain.as_ref().and_then(|value| value.as_deref());
        if let Some(domain) = requested_domain {
            // Keep an existing claim on this row, but reject a claim owned by another tenant.
            ensure_domain_available(txn, domain, Some(&key)).await?;
        }
        let is_active = input.is_active.filter(|value| *value != existing.is_active);
        if is_active == Some(false) && Self::root_tenant_id(txn).await? == Some(tenant_id) {
            return Err(TenantError::Validation(
                "Root Tenant must remain active".into(),
            ));
        }
        let settings = if let Some(settings) = input.settings {
            validate_tenant_settings(&settings)?;
            (settings != existing.settings).then_some(settings)
        } else {
            None
        };

        if name.is_none() && domain.is_none() && is_active.is_none() && settings.is_none() {
            // Release the fence without writing a timestamp or event.
            return Ok(to_tenant_response(existing));
        }

        let mut active: tenant::ActiveModel = existing.into();
        if let Some(name) = name {
            active.name = Set(name);
        }
        if let Some(domain) = &domain {
            active.domain = Set(domain.clone());
        }
        if let Some(is_active) = is_active {
            active.is_active = Set(is_active);
        }
        if let Some(settings) = settings {
            active.settings = Set(settings);
        }
        active.updated_at = Set(chrono::Utc::now().into());

        if let Some(domain) = requested_domain {
            // Recover from a PostgreSQL unique violation without aborting the
            // enclosing authorization transaction. A fresh owner read can
            // identify the concurrent claimant after restoring the savepoint.
            let savepoint = txn.begin().await?;
            match update_locked_tenant(&savepoint, &key, active).await {
                Ok(()) => savepoint.commit().await?,
                Err(error) => {
                    savepoint.rollback().await?;
                    if is_unique_violation(&error) {
                        ensure_domain_available(txn, domain, Some(&key)).await?;
                    }
                    return Err(error.into());
                }
            }
        } else {
            update_locked_tenant(txn, &key, active).await?;
        }

        let model = tenant_metadata_query(txn.get_database_backend())
            .filter(tenant::Column::Id.eq(key))
            .one(txn)
            .await?
            .ok_or(DbErr::RecordNotUpdated)?;

        self.publish_event_in_tx(txn, tenant_id, DomainEvent::TenantUpdated { tenant_id })
            .await?;

        Ok(to_tenant_response(model))
    }

    /// The total and rows refer to the same database snapshot for each call.
    /// Separate offset pages are still separate observations.
    #[instrument(skip(self))]
    pub async fn list_tenants(
        &self,
        page: u64,
        per_page: u64,
    ) -> TenantResult<(Vec<TenantResponse>, u64)> {
        let snapshot = begin_tenant_list_snapshot(&self.db).await?;
        let result = tenant_list_page_on(&snapshot, page, per_page).await?;
        snapshot.commit().await?;
        Ok(result)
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
        let limit = limit.clamp(1, 100);
        if self.db.get_database_backend() == DbBackend::Sqlite {
            // SQLite orders TEXT before BLOB. A UUID bound by SeaORM is a
            // BLOB, so comparing raw IDs would skip text IDs on later pages.
            let rows = self
                .db
                .query_all_raw(crate::sqlite_active_tenant_cursor::page_statement(
                    after, limit,
                ))
                .await?;
            return rows
                .into_iter()
                .map(|row| {
                    let key: String = row.try_get("", "cursor_key")?;
                    Uuid::try_parse(&key).map_err(|_| {
                        DbErr::Type("invalid persisted tenant UUID cursor key".into()).into()
                    })
                })
                .collect();
        }

        let mut query = tenant::Entity::find()
            .filter(tenant::Column::IsActive.eq(true))
            .order_by_asc(tenant::Column::Id);
        if let Some(id) = after {
            query = query.filter(tenant::Column::Id.gt(id));
        }
        Ok(query
            .select_only()
            .column(tenant::Column::Id)
            .limit(limit)
            .into_tuple::<Uuid>()
            .all(&self.db)
            .await?)
    }

    /// Enumerate one bounded page of tenant identities, including inactive
    /// tenants whose already-admitted durable effects still need reconciliation.
    /// Like the active-only projection this is a live exclusive UUID keyset,
    /// not a snapshot or an authorization decision for new tenant work.
    #[instrument(skip(self))]
    pub async fn list_tenant_statuses_after(
        &self,
        after: Option<Uuid>,
        limit: u64,
    ) -> TenantResult<Vec<TenantStatusProjection>> {
        let limit = limit.clamp(1, 100);
        if self.db.get_database_backend() == DbBackend::Sqlite {
            let rows = self
                .db
                .query_all_raw(crate::sqlite_active_tenant_cursor::status_page_statement(
                    after, limit,
                ))
                .await?;
            return rows
                .into_iter()
                .map(|row| {
                    let key: String = row.try_get("", "cursor_key")?;
                    let id = Uuid::try_parse(&key).map_err(|_| {
                        DbErr::Type("invalid persisted tenant UUID cursor key".into())
                    })?;
                    Ok(TenantStatusProjection {
                        id,
                        is_active: row.try_get("", "is_active")?,
                    })
                })
                .collect();
        }
        let mut query = tenant::Entity::find()
            .select_only()
            .columns([tenant::Column::Id, tenant::Column::IsActive])
            .order_by_asc(tenant::Column::Id);
        if let Some(id) = after {
            query = query.filter(tenant::Column::Id.gt(id));
        }
        Ok(query
            .limit(limit)
            .into_tuple::<(Uuid, bool)>()
            .all(&self.db)
            .await?
            .into_iter()
            .map(|(id, is_active)| TenantStatusProjection { id, is_active })
            .collect())
    }

    /// Filter a bounded PostgreSQL deployment allowlist before queue selection.
    /// This is a fresh scheduling hint, not authority to execute a job.
    #[instrument(skip(self, ids), fields(candidate_count = ids.len()))]
    pub async fn filter_active_tenant_ids_postgres(&self, ids: &[Uuid]) -> TenantResult<Vec<Uuid>> {
        if ids.len() > 256 || ids.iter().any(Uuid::is_nil) {
            return Err(TenantError::Validation(
                "background tenant allowlist must contain at most 256 non-nil UUIDs".into(),
            ));
        }
        if self.db.get_database_backend() != DbBackend::Postgres {
            return Err(TenantError::Validation(
                "this background tenant projection requires PostgreSQL".into(),
            ));
        }
        if ids.is_empty() {
            return Ok(Vec::new());
        }
        Ok(tenant::Entity::find()
            .filter(tenant::Column::Id.is_in(ids.iter().copied()))
            .filter(tenant::Column::IsActive.eq(true))
            .select_only()
            .column(tenant::Column::Id)
            .order_by_asc(tenant::Column::Id)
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
        self.get_tenant(tenant_id).await?;
        let modules = tenant_module_projection_query(self.db.get_database_backend(), tenant_id)
            .order_by_asc(tenant_module::Column::ModuleSlug)
            .all(&self.db)
            .await?;
        if modules
            .windows(2)
            .any(|pair| pair[0].module_slug == pair[1].module_slug)
        {
            return Err(DbErr::Type("ambiguous persisted tenant module settings".into()).into());
        }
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
        read_tenant_module_projection(&self.db, tenant_id, module_slug).await
    }

    /// Returns one tenant module configuration for a consumer write transaction.
    ///
    /// PostgreSQL shares the Modules slug gate, including when no override
    /// exists. The caller must use READ COMMITTED and retry the whole write on
    /// contention; acquiring the gate cannot wait behind an owner writer.
    /// SQLite callers must already hold a writer reservation.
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
            DbBackend::Sqlite => {
                return read_tenant_module_projection(txn, tenant_id, module_slug).await;
            }
            DbBackend::Postgres => {
                if !rustok_core::module::try_lock_postgres_module_slug_for_read(txn, module_slug)
                    .await?
                {
                    return Err(TenantError::ModuleSettingsBusy);
                }
                query().lock_shared().one(txn).await?
            }
            DbBackend::MySql => query().lock_shared().one(txn).await?,
            backend => {
                return Err(DbErr::Custom(format!(
                    "tenant module locking is unsupported for {backend:?}"
                ))
                .into());
            }
        };
        Ok(module.map(to_module_response))
    }

    #[instrument(skip(self), fields(tenant_id = %tenant_id))]
    pub(crate) async fn read_locale_policy_owned(
        &self,
        tenant_id: Uuid,
    ) -> TenantResult<TenantLocalePolicyProjection> {
        Self::read_locale_policy_on(&self.db, tenant_id).await
    }

    pub(crate) async fn read_locale_policy_on(
        db: &impl ConnectionTrait,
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
        if db.get_database_backend() == DbBackend::Sqlite {
            return read_sqlite_locale_policy(db, tenant_id).await;
        }
        let (tenant, locales) = tenant::Entity::find_by_id(tenant_id)
            .find_with_related(tenant_locale::Entity)
            .all(db)
            .await?
            .into_iter()
            .next()
            .ok_or(TenantError::NotFound)?;

        locale_policy_projection(
            tenant.id,
            &tenant.default_locale,
            locales
                .into_iter()
                .map(StoredLocalePolicyRow::from)
                .collect(),
        )
    }

    /// Admit a caller-owned localized write before any lower-ranked owner
    /// row locks. Concurrent authors share the parent fence on PostgreSQL;
    /// locale replacement and tenant deactivation require its exclusive lock.
    pub(crate) async fn read_locale_policy_for_authoring_on(
        txn: &DatabaseTransaction,
        tenant_id: Uuid,
    ) -> TenantResult<TenantLocalePolicyProjection> {
        if tenant_id.is_nil() {
            return Err(TenantError::Validation(
                "tenant id cannot be nil UUID".into(),
            ));
        }
        let tenant = match txn.get_database_backend() {
            DbBackend::Sqlite => lock_tenant_for_owner_write(txn, tenant_id).await?.model,
            DbBackend::Postgres | DbBackend::MySql => tenant::Entity::find_by_id(tenant_id)
                .lock_shared()
                .one(txn)
                .await?
                .ok_or(TenantError::NotFound)?,
            backend => {
                return Err(DbErr::Custom(format!(
                    "unsupported Tenant authoring fence: {backend:?}"
                ))
                .into());
            }
        };
        if !tenant.is_active {
            return Err(TenantError::Validation("tenant is inactive".into()));
        }
        Self::read_locale_policy_on(txn, tenant_id).await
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
        let LockedTenant { model: tenant, key } =
            lock_tenant_for_owner_write(&txn, tenant_id).await?;

        if let Some((stored_hash, response)) = tenant_locale_policy_receipt::Entity::find()
            .select_only()
            .columns([
                tenant_locale_policy_receipt::Column::RequestHash,
                tenant_locale_policy_receipt::Column::Response,
            ])
            .filter(tenant_locale_policy_receipt::Column::TenantId.eq(key.clone()))
            .filter(tenant_locale_policy_receipt::Column::IdempotencyKey.eq(idempotency_key))
            .into_tuple::<(String, serde_json::Value)>()
            .one(&txn)
            .await?
        {
            if stored_hash != request_hash {
                return Err(TenantError::LocalePolicyIdempotencyConflict);
            }
            let projection = serde_json::from_value(response).map_err(|error| {
                TenantError::LocalePolicyInvariant(format!(
                    "stored idempotency receipt is invalid: {error}"
                ))
            })?;
            validate_locale_policy_receipt(tenant_id, &request, &projection)?;
            txn.commit().await?;
            return Ok(projection);
        }

        let existing = tenant_locale::Entity::find()
            .select_only()
            .columns([
                tenant_locale::Column::Locale,
                tenant_locale::Column::Name,
                tenant_locale::Column::NativeName,
                tenant_locale::Column::IsDefault,
                tenant_locale::Column::IsEnabled,
                tenant_locale::Column::FallbackLocale,
                tenant_locale::Column::PolicyRevision,
            ])
            .filter(tenant_locale::Column::TenantId.eq(key.clone()))
            .order_by_asc(tenant_locale::Column::Locale)
            .into_model::<StoredLocalePolicyRow>()
            .all(&txn)
            .await?;
        let actual_revision =
            locale_policy_revision(existing.iter().map(|row| row.policy_revision))?;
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
            .filter(tenant_locale::Column::TenantId.eq(key.clone()))
            .exec(&txn)
            .await?;

        let now: sea_orm::prelude::DateTimeWithTimeZone = chrono::Utc::now().into();
        let backend = txn.get_database_backend();
        // Bound each statement without splitting the transaction, revision,
        // receipt or events across batches.
        for batch in request.locales.chunks(LOCALE_POLICY_INSERT_BATCH_ROWS) {
            let mut insert_locales = Query::insert();
            insert_locales.into_table(tenant_locale::Entity).columns([
                tenant_locale::Column::Id,
                tenant_locale::Column::TenantId,
                tenant_locale::Column::Locale,
                tenant_locale::Column::Name,
                tenant_locale::Column::NativeName,
                tenant_locale::Column::IsDefault,
                tenant_locale::Column::IsEnabled,
                tenant_locale::Column::FallbackLocale,
                tenant_locale::Column::PolicyRevision,
                tenant_locale::Column::CreatedAt,
                tenant_locale::Column::UpdatedAt,
            ]);
            for locale in batch {
                insert_locales
                    .values(
                        [
                            generate_id().into(),
                            key.clone(),
                            locale.locale.as_str().into(),
                            locale.name.as_str().into(),
                            locale.native_name.as_str().into(),
                            locale.is_default.into(),
                            locale.is_enabled.into(),
                            locale
                                .fallback_locale
                                .as_ref()
                                .map(|fallback| fallback.as_str())
                                .into(),
                            next_revision.into(),
                            now.into(),
                            now.into(),
                        ]
                        .map(Expr::val),
                    )
                    .map_err(|error| DbErr::Custom(error.to_string()))?;
            }
            txn.execute_raw(backend.build(&insert_locales)).await?;
        }

        let mut active_tenant: tenant::ActiveModel = tenant.into();
        active_tenant.default_locale = Set(default_locale.as_str().to_string());
        active_tenant.updated_at = Set(now);
        update_locked_tenant(&txn, &key, active_tenant).await?;

        let mut locales = request.locales;
        order_locale_policy_entries(&mut locales);
        let projection = TenantLocalePolicyProjection {
            tenant_id,
            revision: next_revision,
            default_locale,
            locales,
        };
        let response = serde_json::to_value(&projection).map_err(|error| {
            TenantError::LocalePolicyInvariant(format!(
                "failed to serialize locale policy receipt: {error}"
            ))
        })?;
        let mut insert_receipt = Query::insert();
        insert_receipt
            .into_table(tenant_locale_policy_receipt::Entity)
            .columns([
                tenant_locale_policy_receipt::Column::TenantId,
                tenant_locale_policy_receipt::Column::IdempotencyKey,
                tenant_locale_policy_receipt::Column::RequestHash,
                tenant_locale_policy_receipt::Column::Response,
                tenant_locale_policy_receipt::Column::CreatedAt,
            ])
            .values(
                [
                    key,
                    idempotency_key.into(),
                    request_hash.into(),
                    response.into(),
                    now.into(),
                ]
                .map(Expr::val),
            )
            .map_err(|error| DbErr::Custom(error.to_string()))?;
        txn.execute_raw(backend.build(&insert_receipt)).await?;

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

async fn begin_tenant_list_snapshot(db: &DatabaseConnection) -> TenantResult<DatabaseTransaction> {
    let snapshot = match db.get_database_backend() {
        DbBackend::Postgres | DbBackend::MySql => {
            db.begin_with_config(
                Some(IsolationLevel::RepeatableRead),
                Some(AccessMode::ReadOnly),
            )
            .await?
        }
        DbBackend::Sqlite => db.begin().await?,
        backend => {
            return Err(DbErr::Custom(format!(
                "tenant list snapshots are unsupported for {backend:?}"
            ))
            .into());
        }
    };
    Ok(snapshot)
}

fn ordered_tenant_list(backend: DbBackend) -> Select<tenant::Entity> {
    // The UUID tie-breaker is unique even when timestamps are identical.
    tenant_metadata_query(backend)
        .order_by_asc(tenant::Column::CreatedAt)
        .order_by_asc(tenant::Column::Id)
}

async fn tenant_list_page_on(
    snapshot: &DatabaseTransaction,
    page: u64,
    per_page: u64,
) -> TenantResult<(Vec<TenantResponse>, u64)> {
    let per_page = per_page.clamp(1, 100);
    let page_index = page.max(1) - 1;
    let paginator =
        ordered_tenant_list(snapshot.get_database_backend()).paginate(snapshot, per_page);
    let total = paginator.num_items().await?;
    // SeaORM multiplies the page index by the page size for OFFSET.
    // An out-of-range page needs no query and must not overflow or wrap.
    if page_index >= total.div_ceil(per_page) {
        return Ok((Vec::new(), total));
    }
    let models = paginator.fetch_page(page_index).await?;
    Ok((models.into_iter().map(to_tenant_response).collect(), total))
}

/// Read-only persisted override projection, not an admission or effective
/// policy decision. Match all supported encodings of the caller's typed
/// tenant ID, but never pick an arbitrary row if both encodings are present.
fn tenant_module_projection_query(
    backend: DbBackend,
    tenant_id: Uuid,
) -> Select<tenant_module::Entity> {
    let query = tenant_module::Entity::find();
    if backend != DbBackend::Sqlite {
        return query.filter(tenant_module::Column::TenantId.eq(tenant_id));
    }
    use tenant_module::Column;
    // Decode identifier columns to the shape expected by SQLx without
    // rewriting either stored UUID. The index applies to the raw tenant key.
    let normalized_id = crate::sqlite_active_tenant_cursor::UUID_KEY;
    query
        .filter(Expr::cust_with_values(
            "tenant_id COLLATE NOCASE IN (?, ?, ?)",
            sqlite_tenant_uuid_values(tenant_id),
        ))
        .select_only()
        .columns(Column::iter().filter(|column| !matches!(column, Column::Id | Column::TenantId)))
        .column_as(
            Expr::cust(format!(
                "CASE WHEN typeof(id) = 'blob' THEN id ELSE unhex({normalized_id}) END"
            )),
            "id",
        )
        .column_as(Expr::val(tenant_id), "tenant_id")
}

async fn read_tenant_module_projection(
    db: &impl ConnectionTrait,
    tenant_id: Uuid,
    module_slug: &str,
) -> TenantResult<Option<TenantModuleResponse>> {
    let mut rows = tenant_module_projection_query(db.get_database_backend(), tenant_id)
        .filter(tenant_module::Column::ModuleSlug.eq(module_slug))
        .limit(2)
        .all(db)
        .await?;
    if rows.len() > 1 {
        return Err(DbErr::Type("ambiguous persisted tenant module settings".into()).into());
    }
    Ok(rows.pop().map(to_module_response))
}

/// Tenant metadata reads expose a typed UUID independently of how SQLite
/// stores it. Do not use this query to construct an ActiveModel for writes:
/// the original storage class is part of the database foreign key.
fn tenant_metadata_query(backend: DbBackend) -> Select<tenant::Entity> {
    let query = tenant::Entity::find();
    if backend != DbBackend::Sqlite {
        return query;
    }
    let normalized_uuid = crate::sqlite_active_tenant_cursor::UUID_KEY;
    query
        .select_only()
        .columns(tenant::Column::iter().filter(|column| !matches!(column, tenant::Column::Id)))
        .column_as(
            Expr::cust(format!(
                "CASE WHEN typeof(id) = 'blob' THEN id ELSE unhex({normalized_uuid}) END"
            )),
            "id",
        )
}

struct LockedTenant {
    model: tenant::Model,
    /// Exact database key: a SQLite text-backed tenant and its children must
    /// keep using the original spelling and storage class.
    key: Value,
}

async fn update_locked_tenant(
    txn: &DatabaseTransaction,
    key: &Value,
    active: tenant::ActiveModel,
) -> Result<(), DbErr> {
    let result = tenant::Entity::update_many()
        .set(active)
        .filter(tenant::Column::Id.eq(key.clone()))
        .exec(txn)
        .await?;
    if result.rows_affected != 1 {
        return Err(DbErr::RecordNotUpdated);
    }
    Ok(())
}

/// Serialize Tenant owner writes on the canonical parent before reading state.
async fn lock_tenant_for_owner_write(
    txn: &DatabaseTransaction,
    tenant_id: Uuid,
) -> TenantResult<LockedTenant> {
    let backend = txn.get_database_backend();
    let (key, model) = match backend {
        DbBackend::Sqlite => {
            // Enter a write transaction before selecting identity. No row is
            // updated, so this fence fires no triggers and writes no timestamp.
            txn.execute_unprepared("UPDATE tenants SET updated_at = updated_at WHERE 0")
                .await?;
            let mut matches = txn
                .query_all_raw(Statement::from_sql_and_values(
                    DbBackend::Sqlite,
                    "SELECT CASE WHEN typeof(id) = 'text' THEN id END AS text_key
                 FROM tenants WHERE id COLLATE NOCASE IN (?1, ?2, ?3) LIMIT 2",
                    sqlite_tenant_uuid_values(tenant_id),
                ))
                .await?;
            if matches.len() > 1 {
                return Err(DbErr::Type("ambiguous persisted tenant UUID".into()).into());
            }
            let row = matches.pop().ok_or(TenantError::NotFound)?;
            let text_key: Option<String> = row.try_get("", "text_key")?;
            let key = text_key.map_or_else(|| tenant_id.into(), Value::from);
            let model = tenant_metadata_query(backend)
                .filter(tenant::Column::Id.eq(key.clone()))
                .one(txn)
                .await?;
            (key, model)
        }
        DbBackend::Postgres | DbBackend::MySql => (
            tenant_id.into(),
            tenant::Entity::find_by_id(tenant_id)
                .lock_exclusive()
                .one(txn)
                .await?,
        ),
        _ => {
            return Err(
                DbErr::Custom(format!("unsupported tenant write fence: {backend:?}")).into(),
            );
        }
    };
    Ok(LockedTenant {
        model: model.ok_or(TenantError::NotFound)?,
        key,
    })
}

/// Apply the same identity check to an existing row and a concurrent winner.
fn reuse_provisioned_tenant(
    existing: TenantResponse,
    expected_domain: Option<&str>,
) -> TenantResult<(TenantResponse, bool)> {
    if let Some(domain) = expected_domain
        && existing.domain.as_deref() != Some(domain)
    {
        return Err(TenantError::ProvisioningDomainMismatch(existing.slug));
    }
    Ok((existing, false))
}

/// Blank input means no domain; all nonblank identifiers share the routing grammar.
fn optional_domain(raw: &str) -> TenantResult<Option<String>> {
    if raw.trim().is_empty() {
        return Ok(None);
    }
    TenantIdentifierValidator::validate_host(raw)
        .map(Some)
        .map_err(|error| TenantError::Validation(error.to_string()))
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
    ignore_tenant_id: Option<&Value>,
) -> TenantResult<()>
where
    C: sea_orm::ConnectionTrait,
{
    let mut query = tenant::Entity::find().filter(tenant::Column::Domain.eq(domain));
    if let Some(tenant_id) = ignore_tenant_id {
        query = query.filter(tenant::Column::Id.ne(tenant_id.clone()));
    }
    if query.count(db).await? > 0 {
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

/// Verify durable replay evidence against the command it claims to answer,
/// not against today's policy: a later revision must not invalidate a retry.
fn validate_locale_policy_receipt(
    tenant_id: Uuid,
    request: &ReplaceTenantLocalePolicyRequest,
    projection: &TenantLocalePolicyProjection,
) -> TenantResult<()> {
    let mut stored_entries = projection.locales.iter().collect::<Vec<_>>();
    // Earlier receipts did not necessarily order the default locale first.
    // Compare canonical entries without changing the recorded response.
    stored_entries.sort_unstable_by(|left, right| left.locale.cmp(&right.locale));

    if projection.tenant_id != tenant_id
        || request.expected_revision.checked_add(1) != Some(projection.revision)
        || !request
            .locales
            .iter()
            .any(|entry| entry.is_default && entry.locale == projection.default_locale)
        || !stored_entries.into_iter().eq(request.locales.iter())
    {
        return Err(TenantError::LocalePolicyInvariant(
            "stored idempotency receipt does not match the tenant locale command".to_string(),
        ));
    }

    Ok(())
}

fn locale_policy_revision(mut revisions: impl Iterator<Item = i64>) -> TenantResult<i64> {
    let revision = revisions.next().unwrap_or(0);
    if revision < 0 || revisions.any(|value| value != revision) {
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

#[derive(FromQueryResult)]
struct StoredLocalePolicyRow {
    locale: String,
    name: String,
    native_name: String,
    is_default: bool,
    is_enabled: bool,
    fallback_locale: Option<String>,
    policy_revision: i64,
}

impl From<tenant_locale::Model> for StoredLocalePolicyRow {
    fn from(row: tenant_locale::Model) -> Self {
        Self {
            locale: row.locale,
            name: row.name,
            native_name: row.native_name,
            is_default: row.is_default,
            is_enabled: row.is_enabled,
            fallback_locale: row.fallback_locale,
            policy_revision: row.policy_revision,
        }
    }
}

fn sqlite_tenant_uuid_values(tenant_id: Uuid) -> [sea_orm::Value; 3] {
    [
        tenant_id.into(),
        tenant_id.hyphenated().to_string().into(),
        tenant_id.simple().to_string().into(),
    ]
}

async fn read_sqlite_locale_policy(
    db: &impl ConnectionTrait,
    tenant_id: Uuid,
) -> TenantResult<TenantLocalePolicyProjection> {
    // Resolve supported UUID encodings only at the parent boundary. Match
    // children by the parent's exact stored foreign key, not its logical UUID.
    // The singleton facts row distinguishes absent/ambiguous parents from a
    // valid tenant whose locale rows have not been seeded.
    let rows = db
        .query_all_raw(Statement::from_sql_and_values(
            DbBackend::Sqlite,
            "WITH matched AS (
                SELECT id, default_locale FROM tenants
                WHERE id COLLATE NOCASE IN (?1, ?2, ?3) LIMIT 2
             ), facts AS (SELECT COUNT(*) AS parent_count FROM matched)
             SELECT facts.parent_count, parent.default_locale, child.locale, child.name,
                    child.native_name, child.is_default, child.is_enabled,
                    child.fallback_locale, child.policy_revision
             FROM facts
             LEFT JOIN matched AS parent ON facts.parent_count = 1
             LEFT JOIN tenant_locales AS child ON child.tenant_id = parent.id",
            sqlite_tenant_uuid_values(tenant_id),
        ))
        .await?;
    let first = rows
        .first()
        .ok_or_else(|| DbErr::Type("tenant locale query did not return parent facts".into()))?;
    match first.try_get::<i64>("", "parent_count")? {
        0 => return Err(TenantError::NotFound),
        1 => {}
        _ => return Err(DbErr::Type("ambiguous persisted tenant UUID".into()).into()),
    }
    let default_locale: String = first.try_get("", "default_locale")?;
    let mut locales = Vec::new();
    for row in rows {
        // A NULL revision is the empty side of the LEFT JOIN; the schema
        // requires a non-NULL revision for every persisted locale.
        if let Some(policy_revision) = row.try_get::<Option<i64>>("", "policy_revision")? {
            locales.push(StoredLocalePolicyRow {
                locale: row.try_get("", "locale")?,
                name: row.try_get("", "name")?,
                native_name: row.try_get("", "native_name")?,
                is_default: row.try_get("", "is_default")?,
                is_enabled: row.try_get("", "is_enabled")?,
                fallback_locale: row.try_get("", "fallback_locale")?,
                policy_revision,
            });
        }
    }
    locale_policy_projection(tenant_id, &default_locale, locales)
}

fn locale_policy_projection(
    tenant_id: Uuid,
    default_locale: &str,
    locales: Vec<StoredLocalePolicyRow>,
) -> TenantResult<TenantLocalePolicyProjection> {
    let default_locale = rustok_api::TenantLocale::new(default_locale).map_err(|error| {
        TenantError::LocalePolicyInvariant(format!("tenant default locale is invalid: {error}"))
    })?;
    let revision = locale_policy_revision(locales.iter().map(|row| row.policy_revision))?;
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
        tenant_id,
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
        allowed: m.allowed,
        enabled: m.enabled,
        settings: m.settings,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use sea_orm::{ActiveModelTrait, ConnectionTrait, Database};

    #[test]
    fn tenant_list_query_orders_by_timestamp_then_unique_id() {
        use sea_orm::{DbBackend, QueryTrait};

        // A page walk is only stable when the ordering is total. Without the
        // unique tie-breaker two tenants created in the same instant could swap
        // positions between page requests.
        let statement = ordered_tenant_list(DbBackend::Sqlite).build(DbBackend::Sqlite);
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
    async fn tenant_status_cursor_includes_inactive_and_survives_deleted_cursor() {
        let db = Database::connect("sqlite::memory:").await.unwrap();
        db.execute_unprepared(
            "CREATE TABLE tenants (id BLOB PRIMARY KEY NOT NULL, is_active BOOLEAN NOT NULL);
             INSERT INTO tenants VALUES
               ('00000000-0000-0000-0000-000000000001', 0),
               (x'00000000000000000000000000000002', 1),
               ('0000000000000000000000000000000A', 0),
               (x'0000000000000000000000000000000B', 1)",
        )
        .await
        .unwrap();
        let owner = TenantService::new(db.clone());
        let first = owner.list_tenant_statuses_after(None, 2).await.unwrap();
        assert_eq!(
            first,
            vec![
                TenantStatusProjection {
                    id: Uuid::from_u128(1),
                    is_active: false
                },
                TenantStatusProjection {
                    id: Uuid::from_u128(2),
                    is_active: true
                },
            ]
        );
        db.execute_unprepared("DELETE FROM tenants WHERE id = x'00000000000000000000000000000002'")
            .await
            .unwrap();
        let second = owner
            .list_tenant_statuses_after(Some(first[1].id), 2)
            .await
            .unwrap();
        assert_eq!(
            second,
            vec![
                TenantStatusProjection {
                    id: Uuid::from_u128(10),
                    is_active: false
                },
                TenantStatusProjection {
                    id: Uuid::from_u128(11),
                    is_active: true
                },
            ]
        );
        assert!(
            owner
                .list_tenant_statuses_after(Some(second[1].id), 2)
                .await
                .unwrap()
                .is_empty()
        );
        assert_eq!(
            owner.list_active_tenant_ids_after(None, 100).await.unwrap(),
            vec![Uuid::from_u128(11)]
        );
        assert_eq!(
            owner
                .list_tenant_statuses_after(None, 0)
                .await
                .unwrap()
                .len(),
            1
        );
        // Even an oversized request stays bounded, and the next cursor
        // yields every remaining active/inactive identity exactly once.
        db.execute_unprepared(
            "WITH RECURSIVE seq(n) AS (
                 SELECT 1000 UNION ALL SELECT n + 1 FROM seq WHERE n < 1102
             ) INSERT INTO tenants SELECT printf('%032x', n), n % 2 FROM seq",
        )
        .await
        .unwrap();
        let bounded = owner
            .list_tenant_statuses_after(None, u64::MAX)
            .await
            .unwrap();
        assert_eq!(bounded.len(), 100);
        let tail = owner
            .list_tenant_statuses_after(Some(bounded.last().unwrap().id), 100)
            .await
            .unwrap();
        assert_eq!(tail.len(), 6);
        assert!(bounded.last().unwrap().id < tail.first().unwrap().id);
        assert!(
            owner
                .list_tenant_statuses_after(Some(tail.last().unwrap().id), 100)
                .await
                .unwrap()
                .is_empty()
        );
    }

    #[tokio::test]
    async fn tenant_list_page_and_total_stay_on_one_snapshot_after_a_concurrent_commit() {
        let path = std::env::temp_dir().join(format!("tenant-list-{}.sqlite", Uuid::new_v4()));
        let url = format!("sqlite://{}?mode=rwc", path.display());
        let reader = Database::connect(&url).await.unwrap();
        reader
            .execute_unprepared("PRAGMA journal_mode = WAL")
            .await
            .unwrap();
        reader.execute_unprepared(
            "CREATE TABLE tenants (
                id BLOB PRIMARY KEY NOT NULL, name TEXT NOT NULL, slug TEXT NOT NULL UNIQUE,
                domain TEXT, settings TEXT NOT NULL DEFAULT '{}', default_locale TEXT NOT NULL DEFAULT 'en',
                is_active INTEGER NOT NULL DEFAULT 1, created_at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP,
                updated_at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP
             );
             INSERT INTO tenants (id, name, slug) VALUES
             (x'00000000000000000000000000000001', 'Original', 'original')",
        ).await.unwrap();

        let snapshot = begin_tenant_list_snapshot(&reader).await.unwrap();
        // Establish the reader's snapshot before committing the other
        // connection's mutation. WAL allows that commit without a sleep or
        // a race against scheduling.
        assert_eq!(tenant::Entity::find().count(&snapshot).await.unwrap(), 1);
        let writer = Database::connect(&url).await.unwrap();
        writer
            .execute_unprepared(
                "INSERT INTO tenants (id, name, slug) VALUES
             (x'00000000000000000000000000000002', 'Added', 'added')",
            )
            .await
            .unwrap();

        let (original, total) = tenant_list_page_on(&snapshot, 1, 1).await.unwrap();
        assert_eq!(total, 1);
        assert_eq!(original.len(), 1);
        assert_eq!(original[0].slug, "original");
        let (absent, total) = tenant_list_page_on(&snapshot, 2, 1).await.unwrap();
        assert!(absent.is_empty());
        assert_eq!(total, 1);
        snapshot.commit().await.unwrap();

        let service = TenantService::new(reader.clone());
        let (added, total) = service.list_tenants(2, 1).await.unwrap();
        assert_eq!(total, 2);
        assert_eq!(added.len(), 1);
        assert_eq!(added[0].slug, "added");
        drop(service);
        reader.close().await.unwrap();
        writer.close().await.unwrap();
        std::fs::remove_file(path).unwrap();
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
