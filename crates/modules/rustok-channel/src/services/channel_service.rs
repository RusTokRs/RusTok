use std::collections::{HashMap, HashSet};

use sea_orm::{
    AccessMode, ActiveModelTrait, ColumnTrait, ConnectionTrait, DatabaseConnection,
    DatabaseTransaction, DbBackend, DbErr, EntityTrait, IsolationLevel, PaginatorTrait,
    QueryFilter, QueryOrder, QuerySelect, Set, SqliteTransactionMode, Statement,
    TransactionOptions, TransactionTrait,
    sea_query::{Expr, OnConflict},
};
use tracing::instrument;
use uuid::Uuid;

use rustok_api::{RuntimeLocale, TenantLocale, locale::resolve_by_locale_with_fallback};
use rustok_channel_ports::ChannelIdentity;
use rustok_core::{
    events::TransactionalEventBus, generate_id, resilience::retry::PostgresTransactionConflict,
};
use rustok_events::SalesChannelIndexRefreshEvent;

use crate::dto::{
    BindChannelModuleInput, BindChannelOauthAppInput, BindingExpectation, ChannelAdminCatalog,
    ChannelAdminExactNames, ChannelAdminLegacyNames, ChannelAdminOption, ChannelAdminPage,
    ChannelBootstrapRequest, ChannelDetailResponse, ChannelModuleBindingResponse,
    ChannelNameDisplaySource, ChannelNameEdit, ChannelOauthAppResponse,
    ChannelResolutionPolicySetDetailResponse, ChannelResolutionPolicySetResponse,
    ChannelResolutionRuleResponse, ChannelResponse, ChannelRuleFieldEdit, ChannelTargetResponse,
    CreateChannelInput, CreateChannelResolutionPolicySetInput, CreateChannelResolutionRuleInput,
    CreateChannelTargetInput, ModuleBindingState, ReorderChannelResolutionRulesInput,
    TargetEditState, TargetWriteExpectation, UpdateChannelInput, UpdateChannelResolutionRuleInput,
    UpdateChannelTargetInput,
};
use crate::entities::channel::{self, ActiveModel as ChannelActiveModel};
use crate::entities::channel_module_binding::{
    self, ActiveModel as ChannelModuleBindingActiveModel,
};
use crate::entities::channel_oauth_app::{self, ActiveModel as ChannelOauthAppActiveModel};
use crate::entities::channel_resolution_policy_rule::{
    self, ActiveModel as ChannelResolutionPolicyRuleActiveModel,
};
use crate::entities::channel_resolution_policy_set::{
    self, ActiveModel as ChannelResolutionPolicySetActiveModel,
};
use crate::entities::channel_target::{self, ActiveModel as ChannelTargetActiveModel};
use crate::entities::{
    channel_resolution_policy_set_translation as policy_translation, channel_translation,
};
use crate::error::{ChannelError, ChannelResult};
use crate::policy::{
    CHANNEL_RESOLUTION_POLICY_SCHEMA_VERSION, ChannelResolutionRuleDefinition, ResolutionAction,
    ResolutionPredicate, StoredChannelResolutionRule,
};
use crate::resolution::TargetSurface;
use crate::target_type::ChannelTargetType;
use crate::translation_journal::{self, NameKind};

mod public_module;
pub(crate) mod stored_admission;
pub use public_module::{
    in_process_public_module_read_port, in_process_public_module_transaction_read_port,
    in_process_storefront_module_admission_port,
};

/// Column widths the channel schema enforces.
///
/// PostgreSQL `varchar(n)` counts characters while Rust `str::len()` counts
/// bytes, so these limits are checked with `chars().count()`: using byte length
/// rejected valid multi-byte names and, worse, let ASCII values longer than the
/// column through to fail later as a database error.
const CHANNEL_SLUG_MAX_CHARS: usize = 100;
pub(crate) const CHANNEL_NAME_MAX_CHARS: usize = 255;
const CHANNEL_MODULE_SLUG_MAX_CHARS: usize = 100;
const CHANNEL_OAUTH_ROLE_MAX_CHARS: usize = 100;
const CHANNEL_POLICY_SET_SLUG_MAX_CHARS: usize = 100;
const CHANNEL_TARGET_VALUE_MAX_CHARS: usize = 500;
const CHANNEL_SETTINGS_MAX_BYTES: usize = 64 * 1024;

const ADMIN_CATALOG_PAGE_SIZE: u32 = 20;

fn channel_catalog(tenant_id: Uuid) -> sea_orm::Select<channel::Entity> {
    channel::Entity::find()
        .filter(channel::Column::TenantId.eq(tenant_id))
        .order_by_desc(channel::Column::IsDefault)
        .order_by_asc(channel::Column::CreatedAt)
        .order_by_asc(channel::Column::Id)
}

fn admin_catalog_page(requested: u32, total: u64) -> ChannelAdminPage {
    let last = total.div_ceil(u64::from(ADMIN_CATALOG_PAGE_SIZE)).max(1);
    let last = u32::try_from(last).unwrap_or(u32::MAX);
    ChannelAdminPage {
        page: requested.clamp(1, last),
        per_page: ADMIN_CATALOG_PAGE_SIZE,
        total,
    }
}

/// A host-admitted publication capability. The writer still selects the transport.
#[derive(Clone)]
pub struct SalesChannelIndexEventWriter(pub TransactionalEventBus);

pub(crate) enum ChannelLookupSelector<'a> {
    Id(Uuid),
    Slug(&'a str),
}

pub(crate) enum ChannelLookup {
    Found(Box<ChannelDetailResponse>),
    Inactive,
    Missing,
}

impl ChannelLookup {
    pub(crate) fn into_detail(self) -> Option<ChannelDetailResponse> {
        match self {
            Self::Found(detail) => Some(*detail),
            Self::Inactive | Self::Missing => None,
        }
    }
}

#[derive(Clone)]
pub struct ChannelService {
    pub(crate) db: DatabaseConnection,
    index_events: Option<TransactionalEventBus>,
    locale: Option<RuntimeLocale>,
    name_fallback_locale: Option<TenantLocale>,
}

impl std::fmt::Debug for ChannelService {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ChannelService")
            .field("index_events_enabled", &self.index_events.is_some())
            .finish_non_exhaustive()
    }
}

impl ChannelService {
    pub fn new(db: DatabaseConnection) -> Self {
        Self {
            db,
            index_events: None,
            locale: None,
            name_fallback_locale: None,
        }
    }

    pub fn for_mutation(
        db: DatabaseConnection,
        writer: Option<SalesChannelIndexEventWriter>,
    ) -> Self {
        Self {
            db,
            index_events: writer.map(|writer| writer.0),
            locale: None,
            name_fallback_locale: None,
        }
    }

    pub fn with_effective_locale(mut self, locale: RuntimeLocale) -> Self {
        self.locale = Some(locale);
        self
    }

    /// Reuse a tenant's display fallback without changing the write locale.
    /// The owner consumes only locale data, not a server transport extractor.
    pub fn with_name_fallback_locale(mut self, locale: impl Into<Option<TenantLocale>>) -> Self {
        if let Some(locale) = locale.into() {
            self.name_fallback_locale = Some(locale);
        }
        self
    }

    async fn write_locale(
        &self,
        db: &impl ConnectionTrait,
        tenant_id: Uuid,
    ) -> ChannelResult<RuntimeLocale> {
        if let Some(locale) = &self.locale {
            return Ok(locale.clone());
        }
        Ok(tenant_default_locale(db, tenant_id).await?.into())
    }

    async fn project_channel(
        &self,
        db: &impl ConnectionTrait,
        model: channel::Model,
    ) -> ChannelResult<ChannelResponse> {
        let mut names = channel_names(
            db,
            model.tenant_id,
            &[model.id],
            self.locale.as_ref(),
            self.name_fallback_locale.as_ref(),
        )
        .await?;
        let name = names.remove(&model.id).map(|name| name.value);
        Ok(to_channel_response(model, name))
    }

    async fn project_policy_set(
        &self,
        db: &impl ConnectionTrait,
        model: channel_resolution_policy_set::Model,
    ) -> ChannelResult<ChannelResolutionPolicySetResponse> {
        let mut names = policy_names(
            db,
            model.tenant_id,
            &[model.id],
            self.locale.as_ref(),
            self.name_fallback_locale.as_ref(),
        )
        .await?;
        let name = names.remove(&model.id).map(|name| name.value);
        Ok(to_channel_resolution_policy_set_response(model, name))
    }

    /// Opt in only when the host selected the canonical Events writer and admitted
    /// SalesChannel Index ingestion for this command surface.
    pub fn with_index_events(mut self, events: TransactionalEventBus) -> Self {
        self.index_events = Some(events);
        self
    }

    pub(crate) async fn publish_index_refresh(
        &self,
        txn: &DatabaseTransaction,
        tenant_id: Uuid,
        channel_id: Uuid,
        deleted: bool,
    ) -> ChannelResult<()> {
        let Some(events) = &self.index_events else {
            return Ok(());
        };
        let sql = if deleted {
            "SELECT source_version AS revision FROM channel_index_tombstones WHERE tenant_id = $1 AND channel_id = $2"
        } else {
            "SELECT index_revision AS revision FROM channels WHERE tenant_id = $1 AND id = $2"
        };
        if txn.get_database_backend() != DbBackend::Postgres {
            return Err(
                DbErr::Custom("SalesChannel Index publication requires PostgreSQL".into()).into(),
            );
        }
        let row = txn
            .query_one_raw(Statement::from_sql_and_values(
                DbBackend::Postgres,
                sql,
                [tenant_id.into(), channel_id.into()],
            ))
            .await?
            .ok_or_else(|| DbErr::Custom("SalesChannel Index revision unavailable".into()))?;
        let revision: i64 = row.try_get("", "revision")?;
        let source_version = u64::try_from(revision)
            .map_err(|_| DbErr::Custom("Invalid SalesChannel Index revision".into()))?;
        events
            .publish_contract_in_tx(
                txn,
                tenant_id,
                None,
                SalesChannelIndexRefreshEvent {
                    channel_id,
                    source_version,
                },
            )
            .await
            .map_err(|_| DbErr::Custom("SalesChannel Index publication failed".into()).into())
    }

    /// One committed snapshot for channel selection and all related details.
    pub(crate) async fn begin_resolution_snapshot(&self) -> ChannelResult<DatabaseTransaction> {
        Ok(match self.db.get_database_backend() {
            DbBackend::Postgres => {
                self.db
                    .begin_with_config(
                        Some(IsolationLevel::RepeatableRead),
                        Some(AccessMode::ReadOnly),
                    )
                    .await?
            }
            // SQLite holds the snapshot from the transaction's first read.
            _ => self.db.begin().await?,
        })
    }

    pub(crate) async fn begin_write_tx(
        &self,
        tenant_id: Uuid,
    ) -> ChannelResult<DatabaseTransaction> {
        // Reserve the SQLite writer before the first transaction read, rather
        // than upgrading a potentially stale deferred snapshot.
        let txn = self
            .db
            .begin_with_options(TransactionOptions {
                sqlite_transaction_mode: Some(SqliteTransactionMode::Immediate),
                ..Default::default()
            })
            .await?;
        if txn.get_database_backend() == DbBackend::Postgres {
            // A tenant DELETE owns the outer parent before cascading into
            // Channel. Admit the existing tenant before taking any lifecycle,
            // resource, generation or journal lock. KEY SHARE prevents deletion
            // and identity movement without blocking ordinary tenant settings.
            if !rustok_api::storage_namespace::pin_storage_namespace(
                &txn,
                tenant_id,
                rustok_api::storage_namespace::NamespaceLockWait::Wait,
            )
            .await?
            {
                return Err(ChannelError::NotFound(tenant_id));
            }
        }
        Ok(txn)
    }

    /// Order default election, channel deletion, target writes, and policy
    /// mutations for a tenant before taking any row locks.
    async fn begin_lifecycle_tx(&self, tenant_id: Uuid) -> ChannelResult<DatabaseTransaction> {
        let txn = self.begin_write_tx(tenant_id).await?;
        if txn.get_database_backend() == DbBackend::Postgres {
            txn.execute_raw(Statement::from_sql_and_values(
                DbBackend::Postgres,
                "SELECT pg_advisory_xact_lock(hashtextextended('rustok:channel:lifecycle:' || $1::uuid::text, 0))",
                [tenant_id.into()],
            ))
            .await?;
        }
        Ok(txn)
    }

    fn lock_channel_selection(
        txn: &DatabaseTransaction,
        selection: sea_orm::Select<channel::Entity>,
    ) -> sea_orm::Select<channel::Entity> {
        if txn.get_database_backend() == DbBackend::Postgres {
            selection.lock_exclusive()
        } else {
            selection
        }
    }

    pub(crate) async fn load_channel_for_write(
        txn: &DatabaseTransaction,
        tenant_id: Uuid,
        channel_id: Uuid,
    ) -> ChannelResult<channel::Model> {
        let query =
            channel::Entity::find_by_id(channel_id).filter(channel::Column::TenantId.eq(tenant_id));
        Self::lock_channel_selection(txn, query)
            .one(txn)
            .await?
            .ok_or(ChannelError::NotFound(channel_id))
    }

    /// Provisions the initial channel of an empty site. Existing channels (including
    /// sites deliberately left without a default) are not modified.
    pub async fn ensure_initial_default_channel(&self, tenant_id: Uuid) -> ChannelResult<()> {
        if tenant_id.is_nil() {
            return Err(ChannelError::Validation(
                "channel tenant_id must not be nil".to_string(),
            ));
        }
        // Avoid a write and statement-level resolution invalidation on a normal retry.
        // The INSERT checks again and the default index arbitrates concurrent creates.
        let channel_id_query = || {
            channel::Entity::find()
                .filter(channel::Column::TenantId.eq(tenant_id))
                .select_only()
                .column(channel::Column::Id)
                .into_tuple::<Uuid>()
        };
        if channel_id_query().one(&self.db).await?.is_some() {
            return Ok(());
        }
        let channel_id = generate_id();
        let txn = self.begin_lifecycle_tx(tenant_id).await?;
        let inserted = txn
            .execute_raw(Statement::from_sql_and_values(
                txn.get_database_backend(),
                "INSERT INTO channels (id, tenant_id, slug, is_active, is_default) \
                 SELECT $1, $2, $3, TRUE, TRUE \
                 WHERE NOT EXISTS (SELECT 1 FROM channels WHERE tenant_id = $2) \
                 ON CONFLICT DO NOTHING",
                [channel_id.into(), tenant_id.into(), "default".into()],
            ))
            .await?;
        if inserted.rows_affected() != 0 {
            // The authored label is English regardless of the operator's UI language.
            // Use the ordinary owner translation write rather than storing an English
            // string as an exact translation of some other locale.
            let locale = RuntimeLocale::new("en")
                .map_err(|error| ChannelError::Validation(error.to_string()))?;
            set_channel_name(
                &txn,
                tenant_id,
                channel_id,
                &locale,
                "Default Channel".into(),
            )
            .await?;
            self.publish_index_refresh(&txn, tenant_id, channel_id, false)
                .await?;
        } else if channel_id_query().one(&txn).await?.is_none() {
            return Err(ChannelError::Conflict(
                "initial channel insert conflicted without an existing tenant channel".into(),
            ));
        }
        txn.commit().await?;
        Ok(())
    }

    #[instrument(skip(self, input), fields(tenant_id = %input.tenant_id, slug = %input.slug))]
    pub async fn create_channel(
        &self,
        input: CreateChannelInput,
    ) -> ChannelResult<ChannelResponse> {
        self.create_channel_with_name_locale(input, None).await
    }

    /// The client may assert the language it saw, but cannot select the write language.
    pub async fn create_channel_with_name_locale(
        &self,
        input: CreateChannelInput,
        expected_name_locale: Option<&str>,
    ) -> ChannelResult<ChannelResponse> {
        if input.tenant_id.is_nil() {
            return Err(ChannelError::Validation(
                "channel tenant_id must not be nil".to_string(),
            ));
        }
        let slug = normalize_channel_slug(&input.slug)?;
        let name = normalize_channel_name(&input.name)?;

        if let Some(locale) = &self.locale {
            check_expected_name_locale(locale, expected_name_locale)?;
        }
        let now = chrono::Utc::now().into();
        let mut settings =
            normalize_channel_settings(input.settings.unwrap_or_else(|| serde_json::json!({})))?;
        if let Some(settings) = settings.as_object_mut() {
            settings.remove(crate::homepage_assignments::HOMEPAGE_ASSIGNMENTS_KEY);
        }
        let model = ChannelActiveModel {
            id: Set(generate_id()),
            tenant_id: Set(input.tenant_id),
            slug: Set(slug.clone()),
            is_active: Set(true),
            is_default: Set(false),
            settings: Set(settings),
            created_at: Set(now),
            updated_at: Set(now),
        };

        // Choose the default after the insert, not against a snapshot taken
        // before a concurrent deactivation or deletion can finish.
        let txn = self.begin_lifecycle_tx(input.tenant_id).await?;
        let model = model.insert(&txn).await.map_err(|error| {
            if is_unique_violation(&error) && is_channel_slug_conflict(&error) {
                ChannelError::SlugAlreadyExists(slug)
            } else {
                ChannelError::Database(error)
            }
        })?;
        let model = Self::claim_missing_default_after_write(&txn, model).await?;
        let locale = self.write_locale(&txn, model.tenant_id).await?;
        check_expected_name_locale(&locale, expected_name_locale)?;
        set_channel_name(&txn, model.tenant_id, model.id, &locale, name.clone()).await?;
        self.publish_index_refresh(&txn, model.tenant_id, model.id, false)
            .await?;
        txn.commit().await?;
        Ok(to_channel_response(model, Some(name)))
    }

    /// Applies a name/settings patch to an existing channel of the caller's tenant.
    ///
    /// The slug is immutable: it is the stable channel identity used by consumers
    /// and by persisted visibility relations, so renaming it would silently break
    /// stored references.
    #[instrument(skip(self, input), fields(tenant_id = %tenant_id, channel_id = %channel_id))]
    pub async fn update_channel(
        &self,
        tenant_id: Uuid,
        channel_id: Uuid,
        input: UpdateChannelInput,
    ) -> ChannelResult<ChannelResponse> {
        self.update_channel_with_name_edit(tenant_id, channel_id, input, None)
            .await
    }

    /// The precondition can only reject a write; it never chooses the write locale.
    #[instrument(skip(self, input, edit), fields(tenant_id = %tenant_id, channel_id = %channel_id))]
    pub async fn update_channel_with_name_edit(
        &self,
        tenant_id: Uuid,
        channel_id: Uuid,
        input: UpdateChannelInput,
        edit: Option<&ChannelNameEdit>,
    ) -> ChannelResult<ChannelResponse> {
        let name = input
            .name
            .as_deref()
            .map(normalize_channel_name)
            .transpose()?;
        if edit.is_some() && name.is_none() {
            return Err(ChannelError::Validation(
                "a name edit precondition requires a name patch".into(),
            ));
        }
        let settings = input.settings.map(normalize_channel_settings).transpose()?;
        if name.is_none() && settings.is_none() {
            return Err(ChannelError::Validation(
                "channel update requires at least one of name or settings".to_string(),
            ));
        }

        let txn = self.begin_write_tx(tenant_id).await?;
        let channel = Self::load_channel_for_write(&txn, tenant_id, channel_id).await?;
        let name_change = if let Some(name) = name {
            let locale = self.write_locale(&txn, tenant_id).await?;
            let current = current_name_for_edit(
                &txn,
                tenant_id,
                NameKind::Channel,
                channel_id,
                &locale,
                edit,
            )
            .await?;
            (current.as_deref() != Some(name.as_str())).then_some((locale, name))
        } else {
            None
        };
        let settings = settings
            .map(|mut settings| {
                if let Some(object) = settings.as_object_mut() {
                    let key = crate::homepage_assignments::HOMEPAGE_ASSIGNMENTS_KEY;
                    object.remove(key);
                    if let Some(profile) = channel.settings.get(key) {
                        object.insert(key.to_owned(), profile.clone());
                    }
                }
                settings
            })
            .filter(|settings| *settings != channel.settings);
        if name_change.is_none() && settings.is_none() {
            let response = self.project_channel(&txn, channel).await?;
            txn.commit().await?;
            return Ok(response);
        }

        let mut active: channel::ActiveModel = channel.into();
        if let Some(settings) = settings {
            active.settings = Set(settings);
        }
        active.updated_at = Set(chrono::Utc::now().into());
        let updated = active.update(&txn).await?;
        // The owner update takes the resolution-generation row before the name
        // writer takes the translation clock, as in create and delete.
        if let Some((locale, name)) = name_change {
            set_channel_name(&txn, tenant_id, channel_id, &locale, name).await?;
        }
        self.publish_index_refresh(&txn, tenant_id, channel_id, false)
            .await?;
        let response = self.project_channel(&txn, updated).await?;
        txn.commit().await?;
        Ok(response)
    }

    /// Activates or deactivates a channel.
    ///
    /// Deactivating the tenant default promotes the oldest remaining active
    /// channel instead of leaving a default that can never be resolved, and
    /// clears the default flag when the tenant has no active channel left. Both
    /// writes happen in one transaction so `is_default` never points at an
    /// inactive channel. Reactivation claims an empty default slot without
    /// replacing an existing default.
    #[instrument(skip(self), fields(tenant_id = %tenant_id, channel_id = %channel_id))]
    pub async fn set_channel_active(
        &self,
        tenant_id: Uuid,
        channel_id: Uuid,
        is_active: bool,
    ) -> ChannelResult<ChannelResponse> {
        let txn = self.begin_lifecycle_tx(tenant_id).await?;
        let channel = Self::load_channel_for_write(&txn, tenant_id, channel_id).await?;
        if channel.is_active == is_active {
            let response = self.project_channel(&txn, channel).await?;
            txn.commit().await?;
            return Ok(response);
        }

        let successor = if !is_active && channel.is_default {
            Self::lock_oldest_active_successor(&txn, tenant_id, channel_id).await?
        } else {
            None
        };
        let now = chrono::Utc::now().into();
        let mut active: channel::ActiveModel = channel.clone().into();
        active.is_active = Set(is_active);
        if !is_active && channel.is_default {
            active.is_default = Set(false);
        }
        active.updated_at = Set(now);
        let updated = active.update(&txn).await?;
        let updated = if is_active {
            Self::claim_missing_default_after_write(&txn, updated).await?
        } else {
            updated
        };
        self.publish_index_refresh(&txn, tenant_id, channel_id, false)
            .await?;
        if let Some(successor) = successor {
            self.promote_locked_channel(&txn, successor, now).await?;
        }

        let response = self.project_channel(&txn, updated).await?;
        txn.commit().await?;
        Ok(response)
    }

    /// Deletes a channel of the caller's tenant.
    ///
    /// Targets, module bindings, OAuth app bindings and resolution rules that
    /// point at the channel are removed by the schema's cascading foreign keys, and
    /// the PostgreSQL tombstone trigger records the deletion for the Sales Channel
    /// Index bridge. Deleting the tenant default promotes the oldest remaining
    /// active channel in the same transaction.
    #[instrument(skip(self), fields(tenant_id = %tenant_id, channel_id = %channel_id))]
    pub async fn delete_channel(
        &self,
        tenant_id: Uuid,
        channel_id: Uuid,
    ) -> ChannelResult<ChannelResponse> {
        let txn = self.begin_lifecycle_tx(tenant_id).await?;
        let channel = Self::load_channel_for_write(&txn, tenant_id, channel_id).await?;
        let id = channel.id;
        Self::pin_oauth_cascade_parents(&txn, tenant_id, id, None).await?;
        let successor = if channel.is_default {
            Self::lock_oldest_active_successor(&txn, tenant_id, id).await?
        } else {
            None
        };
        let response = self.project_channel(&txn, channel).await?;
        let deleted = channel::Entity::delete_many()
            .filter(channel::Column::Id.eq(id))
            .filter(channel::Column::TenantId.eq(tenant_id))
            .exec(&txn)
            .await?;
        if deleted.rows_affected != 1 {
            return Err(ChannelError::NotFound(id));
        }

        translation_journal::record(&txn, tenant_id, NameKind::Channel, id, None).await?;
        self.publish_index_refresh(&txn, tenant_id, id, true)
            .await?;
        if let Some(successor) = successor {
            self.promote_locked_channel(&txn, successor, chrono::Utc::now().into())
                .await?;
        }

        txn.commit().await?;
        Ok(response)
    }

    #[instrument(skip(self), fields(tenant_id = %tenant_id, channel_id = %channel_id))]
    pub async fn get_channel_for_tenant(
        &self,
        tenant_id: Uuid,
        channel_id: Uuid,
    ) -> ChannelResult<ChannelResponse> {
        if tenant_id.is_nil() || channel_id.is_nil() {
            return Err(ChannelError::NotFound(channel_id));
        }
        let txn = self.begin_resolution_snapshot().await?;
        let model = channel::Entity::find_by_id(channel_id)
            .filter(channel::Column::TenantId.eq(tenant_id))
            .one(&txn)
            .await?
            .ok_or(ChannelError::NotFound(channel_id))?;
        let response = self.project_channel(&txn, model).await?;
        txn.commit().await?;
        Ok(response)
    }

    /// Proves that a channel belongs to the caller's tenant and returns its model.
    ///
    /// Read-only identity observation, not write admission. Tenant-facing
    /// mutations must pass the authenticated tenant to the scoped writer.
    pub async fn ensure_channel_for_tenant(
        &self,
        tenant_id: Uuid,
        channel_id: Uuid,
    ) -> ChannelResult<channel::Model> {
        Self::ensure_channel_for_tenant_on(&self.db, tenant_id, channel_id).await
    }

    pub(crate) async fn ensure_channel_for_tenant_on(
        db: &impl ConnectionTrait,
        tenant_id: Uuid,
        channel_id: Uuid,
    ) -> ChannelResult<channel::Model> {
        if tenant_id.is_nil() || channel_id.is_nil() {
            return Err(ChannelError::NotFound(channel_id));
        }
        channel::Entity::find_by_id(channel_id)
            .filter(channel::Column::TenantId.eq(tenant_id))
            .one(db)
            .await?
            .ok_or(ChannelError::NotFound(channel_id))
    }

    #[instrument(skip(self), fields(channel_id = %channel_id))]
    pub async fn get_channel(&self, channel_id: Uuid) -> ChannelResult<ChannelResponse> {
        if channel_id.is_nil() {
            return Err(ChannelError::NotFound(channel_id));
        }
        let txn = self.begin_resolution_snapshot().await?;
        let model = channel::Entity::find_by_id(channel_id)
            .one(&txn)
            .await?
            .ok_or(ChannelError::NotFound(channel_id))?;
        let response = self.project_channel(&txn, model).await?;
        txn.commit().await?;
        Ok(response)
    }

    #[instrument(skip(self), fields(channel_id = %channel_id))]
    pub async fn get_channel_detail(
        &self,
        channel_id: Uuid,
    ) -> ChannelResult<ChannelDetailResponse> {
        if channel_id.is_nil() {
            return Err(ChannelError::NotFound(channel_id));
        }
        let txn = self.begin_resolution_snapshot().await?;
        let model = channel::Entity::find_by_id(channel_id)
            .one(&txn)
            .await?
            .ok_or(ChannelError::NotFound(channel_id))?;
        let detail = self.build_channel_detail(&txn, model).await?;
        txn.commit().await?;
        Ok(detail)
    }

    pub async fn get_channel_by_slug(
        &self,
        tenant_id: Uuid,
        slug: &str,
    ) -> ChannelResult<Option<ChannelResponse>> {
        let txn = self.begin_resolution_snapshot().await?;
        let response = match Self::find_channel_by_slug(&txn, tenant_id, slug).await? {
            Some(model) => Some(self.project_channel(&txn, model).await?),
            None => None,
        };
        txn.commit().await?;
        Ok(response)
    }

    pub async fn get_channel_detail_by_slug(
        &self,
        tenant_id: Uuid,
        slug: &str,
    ) -> ChannelResult<Option<ChannelDetailResponse>> {
        Ok(self
            .lookup_channel_detail(tenant_id, ChannelLookupSelector::Slug(slug), true)
            .await?
            .into_detail())
    }

    async fn find_channel_by_slug(
        db: &impl ConnectionTrait,
        tenant_id: Uuid,
        slug: &str,
    ) -> ChannelResult<Option<channel::Model>> {
        if tenant_id.is_nil() {
            return Ok(None);
        }
        let Ok(slug) = normalize_channel_slug(slug) else {
            return Ok(None);
        };
        Ok(channel::Entity::find()
            .filter(channel::Column::TenantId.eq(tenant_id))
            .filter(channel::Column::Slug.eq(&slug))
            .one(db)
            .await?)
    }

    /// Check tenancy and activity before loading names, targets, or bindings.
    /// A foreign id is indistinguishable from an absent id in request routing.
    pub(crate) async fn lookup_channel_detail(
        &self,
        tenant_id: Uuid,
        selector: ChannelLookupSelector<'_>,
        include_inactive: bool,
    ) -> ChannelResult<ChannelLookup> {
        if tenant_id.is_nil() {
            return Ok(ChannelLookup::Missing);
        }
        let txn = self.begin_resolution_snapshot().await?;
        let detail = self
            .lookup_channel_detail_on(&txn, tenant_id, selector, include_inactive)
            .await?;
        txn.commit().await?;
        Ok(detail)
    }

    pub(crate) async fn lookup_channel_detail_on(
        &self,
        db: &impl ConnectionTrait,
        tenant_id: Uuid,
        selector: ChannelLookupSelector<'_>,
        include_inactive: bool,
    ) -> ChannelResult<ChannelLookup> {
        let model = match selector {
            ChannelLookupSelector::Id(id) => {
                match Self::ensure_channel_for_tenant_on(db, tenant_id, id).await {
                    Ok(model) => Some(model),
                    Err(ChannelError::NotFound(_)) => None,
                    Err(error) => return Err(error),
                }
            }
            ChannelLookupSelector::Slug(slug) => {
                Self::find_channel_by_slug(db, tenant_id, slug).await?
            }
        };
        match model {
            Some(model) if !include_inactive && !model.is_active => Ok(ChannelLookup::Inactive),
            Some(model) => Ok(ChannelLookup::Found(Box::new(
                self.build_channel_detail(db, model).await?,
            ))),
            None => Ok(ChannelLookup::Missing),
        }
    }

    pub async fn get_channel_by_host_target_value(
        &self,
        tenant_id: Uuid,
        target_value: &str,
    ) -> ChannelResult<Option<ChannelDetailResponse>> {
        if tenant_id.is_nil() {
            return Ok(None);
        }
        let normalized = match ChannelTargetType::WebDomain.normalize_value(target_value) {
            Some(value) => value,
            None => return Ok(None),
        };
        let txn = self.begin_resolution_snapshot().await?;
        let detail = self
            .get_channel_by_canonical_host_on(&txn, tenant_id, &normalized)
            .await?;
        txn.commit().await?;
        Ok(detail)
    }

    pub(crate) async fn get_channel_by_canonical_host_on(
        &self,
        db: &impl ConnectionTrait,
        tenant_id: Uuid,
        canonical_host: &str,
    ) -> ChannelResult<Option<ChannelDetailResponse>> {
        let target = channel_target::Entity::find()
            .filter(channel_target::Column::TenantId.eq(tenant_id))
            .filter(channel_target::Column::TargetType.eq(ChannelTargetType::WebDomain.as_str()))
            .filter(channel_target::Column::Value.eq(canonical_host))
            .find_also_related(channel::Entity)
            .filter(channel::Column::TenantId.eq(tenant_id))
            .filter(channel::Column::IsActive.eq(true))
            .one(db)
            .await?;

        match target {
            Some((_, Some(model))) => Ok(Some(self.build_channel_detail(db, model).await?)),
            _ => Ok(None),
        }
    }

    pub async fn get_default_channel(
        &self,
        tenant_id: Uuid,
    ) -> ChannelResult<Option<ChannelDetailResponse>> {
        if tenant_id.is_nil() {
            return Ok(None);
        }
        let txn = self.begin_resolution_snapshot().await?;
        let detail = self.get_default_channel_on(&txn, tenant_id).await?;
        txn.commit().await?;
        Ok(detail)
    }

    pub(crate) async fn get_default_channel_on(
        &self,
        db: &impl ConnectionTrait,
        tenant_id: Uuid,
    ) -> ChannelResult<Option<ChannelDetailResponse>> {
        let model = channel::Entity::find()
            .filter(channel::Column::TenantId.eq(tenant_id))
            .filter(channel::Column::IsActive.eq(true))
            .filter(channel::Column::IsDefault.eq(true))
            .one(db)
            .await?;

        match model {
            Some(model) => Ok(Some(self.build_channel_detail(db, model).await?)),
            None => Ok(None),
        }
    }

    pub async fn list_channels(
        &self,
        tenant_id: Uuid,
        page: u64,
        per_page: u64,
    ) -> ChannelResult<(Vec<ChannelResponse>, u64)> {
        if tenant_id.is_nil() {
            return Err(ChannelError::Validation(
                "channel tenant_id must not be nil".to_string(),
            ));
        }
        super::validate_channel_page(page, per_page)
            .map_err(|message| ChannelError::Validation(message.to_string()))?;
        let txn = self.begin_resolution_snapshot().await?;
        let paginator = channel_catalog(tenant_id).paginate(&txn, per_page);
        let total = paginator.num_items().await?;
        let models = paginator.fetch_page(page - 1).await?;
        let items = self.project_channels(&txn, tenant_id, models).await?;
        txn.commit().await?;
        Ok((items, total))
    }

    /// Returns the tenant's channel option list for selectors and filters.
    ///
    /// Consumers used to call `list_channels(tenant, 1, 250)` and silently lost
    /// every channel past the 250th entry, while storefront selectors also offered
    /// inactive channels that can never resolve. This read is explicit instead:
    /// `include_inactive` states the intent, the order matches `list_channels`, and
    /// the result is never truncated — a channel row is a small administrative
    /// entity, so an option list is bounded by tenant configuration, not by a
    /// magic page size.
    pub async fn list_channel_options(
        &self,
        tenant_id: Uuid,
        include_inactive: bool,
    ) -> ChannelResult<Vec<ChannelResponse>> {
        if tenant_id.is_nil() {
            return Err(ChannelError::Validation(
                "channel tenant_id must not be nil".to_string(),
            ));
        }
        let query = channel_catalog(tenant_id);
        let query = if include_inactive {
            query
        } else {
            query.filter(channel::Column::IsActive.eq(true))
        };
        let txn = self.begin_resolution_snapshot().await?;
        let models = query.all(&txn).await?;
        let items = self.project_channels(&txn, tenant_id, models).await?;
        txn.commit().await?;
        Ok(items)
    }

    async fn project_channels(
        &self,
        db: &impl ConnectionTrait,
        tenant_id: Uuid,
        models: Vec<channel::Model>,
    ) -> ChannelResult<Vec<ChannelResponse>> {
        let ids: Vec<_> = models.iter().map(|model| model.id).collect();
        let mut names = channel_names(
            db,
            tenant_id,
            &ids,
            self.locale.as_ref(),
            self.name_fallback_locale.as_ref(),
        )
        .await?;
        Ok(models
            .into_iter()
            .map(|model| {
                let name = names.remove(&model.id).map(|name| name.value);
                to_channel_response(model, name)
            })
            .collect())
    }

    pub async fn list_channel_details_page(
        &self,
        tenant_id: Uuid,
        page: u64,
        per_page: u64,
        include_inactive: bool,
    ) -> ChannelResult<(Vec<ChannelDetailResponse>, u64)> {
        if tenant_id.is_nil() {
            return Err(ChannelError::Validation(
                "channel tenant_id must not be nil".to_string(),
            ));
        }
        super::validate_channel_page(page, per_page)
            .map_err(|message| ChannelError::Validation(message.to_string()))?;
        let query = channel_catalog(tenant_id);
        let query = if include_inactive {
            query
        } else {
            query.filter(channel::Column::IsActive.eq(true))
        };
        let txn = self.begin_resolution_snapshot().await?;
        let paginator = query.paginate(&txn, per_page);
        let total = paginator.num_items().await?;
        let models = paginator.fetch_page(page - 1).await?;

        let items = self.build_channel_details(&txn, models).await?;
        txn.commit().await?;
        Ok((items, total))
    }

    /// Reads the admin detail pages plus any explicitly requested off-page
    /// selection. The rule editor gets a separate, narrow selector projection.
    pub async fn read_admin_catalog(
        &self,
        tenant_id: Uuid,
        request: ChannelBootstrapRequest,
    ) -> ChannelResult<ChannelAdminCatalog> {
        if tenant_id.is_nil() {
            return Err(ChannelError::Validation(
                "channel tenant_id must not be nil".to_string(),
            ));
        }

        let txn = self.begin_resolution_snapshot().await?;
        let channel_query = channel_catalog(tenant_id);
        let channels = channel_query
            .clone()
            .paginate(&txn, u64::from(ADMIN_CATALOG_PAGE_SIZE));
        let channel_page = admin_catalog_page(request.channel_page, channels.num_items().await?);
        let mut channel_models = channels
            .fetch_page(u64::from(channel_page.page - 1))
            .await?;
        if let Some(id) = request.channel_id
            && !channel_models.iter().any(|channel| channel.id == id)
            && let Some(model) = channel::Entity::find_by_id(id)
                .filter(channel::Column::TenantId.eq(tenant_id))
                .one(&txn)
                .await?
        {
            channel_models.push(model);
        }
        let channel_ids: Vec<_> = channel_models.iter().map(|channel| channel.id).collect();
        let channels = self.build_channel_details(&txn, channel_models).await?;

        let policy_sets = channel_resolution_policy_set::Entity::find()
            .filter(channel_resolution_policy_set::Column::TenantId.eq(tenant_id))
            .order_by_desc(channel_resolution_policy_set::Column::IsActive)
            .order_by_asc(channel_resolution_policy_set::Column::CreatedAt)
            .order_by_asc(channel_resolution_policy_set::Column::Id)
            .paginate(&txn, u64::from(ADMIN_CATALOG_PAGE_SIZE));
        let policy_page = admin_catalog_page(request.policy_page, policy_sets.num_items().await?);
        let mut policy_models = policy_sets
            .fetch_page(u64::from(policy_page.page - 1))
            .await?;
        if let Some(id) = request.policy_set_id
            && !policy_models.iter().any(|policy| policy.id == id)
            && let Some(model) = channel_resolution_policy_set::Entity::find_by_id(id)
                .filter(channel_resolution_policy_set::Column::TenantId.eq(tenant_id))
                .one(&txn)
                .await?
        {
            policy_models.push(model);
        }
        let policy_ids: Vec<_> = policy_models.iter().map(|policy| policy.id).collect();
        let legacy_names = self
            .admin_names_at(
                &txn,
                tenant_id,
                &channel_ids,
                &policy_ids,
                rustok_api::UNKNOWN_PROVENANCE_LOCALE,
            )
            .await?;
        let locale = self.write_locale(&txn, tenant_id).await?;
        let split = |rows: Vec<(Uuid, String, String)>| {
            rows.into_iter()
                .map(|(id, name, revision)| {
                    let id = id.to_string();
                    ((id.clone(), name), (id, revision))
                })
                .unzip()
        };
        let (exact_channels, channel_revisions) = split(
            translation_journal::exact_names(
                &txn,
                tenant_id,
                NameKind::Channel,
                &channel_ids,
                locale.as_str(),
            )
            .await?,
        );
        let (policy_names, policy_set_revisions) = split(
            translation_journal::exact_names(
                &txn,
                tenant_id,
                NameKind::Policy,
                &policy_ids,
                locale.as_str(),
            )
            .await?,
        );
        let exact_names = ChannelAdminExactNames {
            locale: locale.as_str().to_string(),
            channels: exact_channels,
            policy_sets: policy_names,
            channel_revisions,
            policy_set_revisions,
        };
        let policy_sets = self.build_policy_set_details(&txn, policy_models).await?;
        let option_rows = channel_query
            .select_only()
            .column(channel::Column::Id)
            .column(channel::Column::Slug)
            .into_tuple::<(Uuid, String)>()
            .all(&txn)
            .await?;
        let option_ids: Vec<_> = option_rows.iter().map(|(id, _)| *id).collect();
        let mut names = channel_names(
            &txn,
            tenant_id,
            &option_ids,
            self.locale.as_ref(),
            self.name_fallback_locale.as_ref(),
        )
        .await?;
        let channel_options = option_rows
            .into_iter()
            .map(|(id, slug)| ChannelAdminOption {
                id,
                name: names
                    .remove(&id)
                    .map_or_else(|| slug.clone(), |name| name.value),
                slug,
            })
            .collect();

        txn.commit().await?;
        Ok(ChannelAdminCatalog {
            channels,
            channel_page,
            policy_sets,
            policy_page,
            channel_options,
            legacy_names,
            exact_names,
        })
    }

    async fn admin_names_at(
        &self,
        db: &impl ConnectionTrait,
        tenant_id: Uuid,
        channel_ids: &[Uuid],
        policy_ids: &[Uuid],
        locale: &str,
    ) -> ChannelResult<ChannelAdminLegacyNames> {
        let mut names = ChannelAdminLegacyNames::default();
        if !channel_ids.is_empty() {
            use channel_translation::Column;
            names.channels = channel_translation::Entity::find()
                .select_only()
                .columns([Column::ChannelId, Column::Name])
                .filter(Column::TenantId.eq(tenant_id))
                .filter(Column::Locale.eq(locale))
                .filter(Column::ChannelId.is_in(channel_ids.iter().copied()))
                .into_tuple::<(Uuid, String)>()
                .all(db)
                .await?
                .into_iter()
                .map(|(id, name)| (id.to_string(), name))
                .collect();
        }
        if !policy_ids.is_empty() {
            use policy_translation::Column;
            names.policy_sets = policy_translation::Entity::find()
                .select_only()
                .columns([Column::PolicySetId, Column::Name])
                .filter(Column::TenantId.eq(tenant_id))
                .filter(Column::Locale.eq(locale))
                .filter(Column::PolicySetId.is_in(policy_ids.iter().copied()))
                .into_tuple::<(Uuid, String)>()
                .all(db)
                .await?
                .into_iter()
                .map(|(id, name)| (id.to_string(), name))
                .collect();
        }
        Ok(names)
    }

    #[instrument(skip(self), fields(channel_id = %channel_id))]
    pub async fn set_default_channel(&self, channel_id: Uuid) -> ChannelResult<ChannelResponse> {
        if channel_id.is_nil() {
            return Err(ChannelError::NotFound(channel_id));
        }
        let channel = channel::Entity::find_by_id(channel_id)
            .one(&self.db)
            .await?
            .ok_or(ChannelError::NotFound(channel_id))?;
        self.replace_default_channel(channel.tenant_id, channel_id)
            .await
    }

    /// Sets the explicit default channel for a tenant, proving the channel scope
    /// first. Admin transports use this form so a leaked channel id cannot move
    /// another tenant's default pointer.
    #[instrument(skip(self), fields(tenant_id = %tenant_id, channel_id = %channel_id))]
    pub async fn set_default_channel_for_tenant(
        &self,
        tenant_id: Uuid,
        channel_id: Uuid,
    ) -> ChannelResult<ChannelResponse> {
        if tenant_id.is_nil() || channel_id.is_nil() {
            return Err(ChannelError::NotFound(channel_id));
        }
        self.replace_default_channel(tenant_id, channel_id).await
    }

    /// Module gate that trusts its channel id.
    ///
    /// Owner-internal only: it proves nothing about the caller's tenant. Every path
    /// where the channel id came from a request (HTTP, GraphQL, storefront, server
    /// function) must use [`Self::is_module_enabled_for_tenant`] instead.
    pub async fn is_module_enabled(
        &self,
        channel_id: Uuid,
        module_slug: &str,
    ) -> ChannelResult<bool> {
        if channel_id.is_nil() {
            return Err(ChannelError::NotFound(channel_id));
        }
        let module_slug = normalize_module_slug(module_slug)?;
        Self::read_module_availability(
            &self.db,
            channel::Entity::find_by_id(channel_id),
            &module_slug,
        )
        .await?
        .ok_or(ChannelError::NotFound(channel_id))
    }

    /// Verifies a set of channel slugs belongs to the selected tenant inside the
    /// caller's transaction. This is intended for consumer modules that persist
    /// slug-based visibility relations and cannot rely on a foreign key.
    pub async fn ensure_channel_slugs_exist_for_tenant_in_tx(
        &self,
        txn: &DatabaseTransaction,
        tenant_id: Uuid,
        channel_slugs: &[String],
    ) -> ChannelResult<()> {
        if tenant_id.is_nil() {
            return Err(ChannelError::Validation(
                "tenant_id must not be nil".to_string(),
            ));
        }
        let requested = channel_slugs
            .iter()
            .filter(|slug| !slug.trim().is_empty())
            .map(|slug| normalize_channel_slug(slug))
            .collect::<ChannelResult<std::collections::BTreeSet<_>>>()?;
        if requested.is_empty() {
            return Ok(());
        }

        let found = channel::Entity::find()
            .filter(channel::Column::TenantId.eq(tenant_id))
            .filter(channel::Column::Slug.is_in(requested.iter().cloned().collect::<Vec<_>>()))
            .all(txn)
            .await?;

        if found.len() != requested.len() {
            let missing = requested
                .into_iter()
                .find(|slug| !found.iter().any(|channel| channel.slug == *slug))
                .unwrap_or_default();
            return Err(ChannelError::InvalidTargetValue(format!(
                "channel slug {} does not exist for this tenant",
                missing
            )));
        }

        Ok(())
    }

    /// Checks module availability while proving that the channel belongs to the
    /// caller-selected tenant. Consumers must use this form whenever both tenant
    /// and channel identifiers cross a transport boundary.
    pub async fn is_module_enabled_for_tenant(
        &self,
        tenant_id: Uuid,
        channel_id: Uuid,
        module_slug: &str,
    ) -> ChannelResult<bool> {
        if tenant_id.is_nil() || channel_id.is_nil() {
            return Err(ChannelError::NotFound(channel_id));
        }
        let module_slug = normalize_module_slug(module_slug)?;
        let query =
            channel::Entity::find_by_id(channel_id).filter(channel::Column::TenantId.eq(tenant_id));
        Self::read_module_availability(&self.db, query, &module_slug)
            .await?
            .ok_or(ChannelError::NotFound(channel_id))
    }

    /// Read the active flag and explicit binding in one SQL observation.
    /// The caller supplies an already scoped channel selector.
    async fn read_module_availability(
        connection: &impl ConnectionTrait,
        query: sea_orm::Select<channel::Entity>,
        module_slug: &str,
    ) -> ChannelResult<Option<bool>> {
        use sea_orm::sea_query::{ExprTrait, Query};

        let disabled = Query::select()
            .column(channel_module_binding::Column::ChannelId)
            .from(channel_module_binding::Entity)
            .and_where(channel_module_binding::Column::ModuleSlug.eq(module_slug))
            .and_where(channel_module_binding::Column::IsEnabled.eq(false))
            .to_owned();
        let state = query
            .select_only()
            .column(channel::Column::IsActive)
            .expr_as(
                Expr::col((channel::Entity, channel::Column::Id)).not_in_subquery(disabled),
                "module_enabled",
            )
            .into_tuple::<(bool, bool)>()
            .one(connection)
            .await?;
        Ok(state.map(|(active, enabled)| active && enabled))
    }

    /// Adds a target to a channel.
    ///
    /// The database enforces both exclusive claims (`uq_channel_targets_tenant_host`
    /// for web hosts, `uq_channel_targets_channel_identity` for non-web identities
    /// and `uq_channel_targets_channel_primary` for the primary
    /// target), so a concurrent writer cannot slip a duplicate past a
    /// check-then-insert window: the insert is the claim, and a violated index is
    /// reported as the domain conflict instead of a `500`.
    pub async fn add_target(
        &self,
        channel_id: Uuid,
        input: CreateChannelTargetInput,
    ) -> ChannelResult<ChannelTargetResponse> {
        self.add_target_checked(channel_id, input, None).await
    }

    #[instrument(skip(self, input, expected), fields(channel_id = %channel_id, target_type = %input.target_type))]
    /// Trusted compatibility entry point. Request adapters must use the explicitly scoped variant.
    pub async fn add_target_checked(
        &self,
        channel_id: Uuid,
        input: CreateChannelTargetInput,
        expected: Option<TargetWriteExpectation>,
    ) -> ChannelResult<ChannelTargetResponse> {
        let tenant_id = self.ensure_channel_exists(channel_id).await?.tenant_id;
        self.add_target_for_tenant_checked(tenant_id, channel_id, input, expected)
            .await
    }

    /// Tenant-scoped write entry point for an admitted transport or module.
    /// The tenant identity is retained inside the owner transaction.
    pub async fn add_target_for_tenant_checked(
        &self,
        tenant_id: Uuid,
        channel_id: Uuid,
        input: CreateChannelTargetInput,
        expected: Option<TargetWriteExpectation>,
    ) -> ChannelResult<ChannelTargetResponse> {
        if channel_id.is_nil() {
            return Err(ChannelError::NotFound(channel_id));
        }
        let Some(target_type) = ChannelTargetType::parse(&input.target_type) else {
            return Err(ChannelError::InvalidTargetType(input.target_type));
        };
        let target_value = normalize_target_value(target_type, &input.value)
            .ok_or_else(|| ChannelError::InvalidTargetValue(input.value.clone()))?;
        let settings =
            normalize_channel_settings(input.settings.unwrap_or_else(|| serde_json::json!({})))?;
        let txn = self
            .begin_channel_child_write(tenant_id, channel_id)
            .await?;
        if let Some(expected) = expected {
            if expected.target.is_some() {
                return Err(ChannelError::stale_target_edit());
            }
            if input.is_primary {
                Self::require_primary_target(&txn, channel_id, expected.primary_id).await?;
            }
        }
        let now = chrono::Utc::now().into();
        if input.is_primary {
            clear_primary_target(&txn, channel_id, None, now).await?;
        }

        let inserted = ChannelTargetActiveModel {
            id: Set(generate_id()),
            channel_id: Set(channel_id),
            tenant_id: Set(tenant_id),
            target_type: Set(target_type.as_str().to_string()),
            value: Set(target_value.clone()),
            is_primary: Set(input.is_primary),
            settings: Set(settings),
            created_at: Set(now),
            updated_at: Set(now),
        }
        .insert(&txn)
        .await;

        let model = match inserted {
            Ok(model) => model,
            Err(error) if is_unique_violation(&error) => {
                txn.rollback().await?;
                return Err(classify_target_conflict(
                    &self.db,
                    tenant_id,
                    channel_id,
                    target_type,
                    target_value.as_str(),
                    None,
                    input.is_primary,
                )
                .await);
            }
            Err(error) => {
                txn.rollback().await?;
                return Err(ChannelError::Database(error));
            }
        };

        txn.commit().await?;
        Ok(to_channel_target_response(model))
    }

    pub async fn update_target(
        &self,
        channel_id: Uuid,
        target_id: Uuid,
        input: UpdateChannelTargetInput,
    ) -> ChannelResult<ChannelTargetResponse> {
        self.update_target_checked(channel_id, target_id, input, None)
            .await
    }

    #[instrument(skip(self, input, expected), fields(channel_id = %channel_id, target_id = %target_id))]
    /// Trusted compatibility entry point. Request adapters must use the explicitly scoped variant.
    pub async fn update_target_checked(
        &self,
        channel_id: Uuid,
        target_id: Uuid,
        input: UpdateChannelTargetInput,
        expected: Option<TargetWriteExpectation>,
    ) -> ChannelResult<ChannelTargetResponse> {
        let tenant_id = self.ensure_channel_exists(channel_id).await?.tenant_id;
        self.update_target_for_tenant_checked(tenant_id, channel_id, target_id, input, expected)
            .await
    }

    /// Tenant-scoped write entry point for an admitted transport or module.
    /// The tenant identity is retained inside the owner transaction.
    pub async fn update_target_for_tenant_checked(
        &self,
        tenant_id: Uuid,
        channel_id: Uuid,
        target_id: Uuid,
        input: UpdateChannelTargetInput,
        expected: Option<TargetWriteExpectation>,
    ) -> ChannelResult<ChannelTargetResponse> {
        if channel_id.is_nil() {
            return Err(ChannelError::NotFound(channel_id));
        }
        if target_id.is_nil() {
            return Err(ChannelError::NotFound(target_id));
        }
        let Some(target_type) = ChannelTargetType::parse(&input.target_type) else {
            return Err(ChannelError::InvalidTargetType(input.target_type));
        };
        let target_value = normalize_target_value(target_type, &input.value)
            .ok_or_else(|| ChannelError::InvalidTargetValue(input.value.clone()))?;

        let settings = input.settings.map(normalize_channel_settings).transpose()?;
        let txn = self
            .begin_channel_child_write(tenant_id, channel_id)
            .await?;
        let existing_target = Self::load_target_for_write(&txn, channel_id, target_id).await?;
        if let Some(expected) = expected {
            let current = target_edit_state(&existing_target);
            if expected.target.as_ref() != Some(&current) {
                return Err(ChannelError::stale_target_edit());
            }
            if input.is_primary && !existing_target.is_primary {
                Self::require_primary_target(&txn, channel_id, expected.primary_id).await?;
            }
        }
        let settings = settings.filter(|settings| *settings != existing_target.settings);
        if existing_target.target_type == target_type.as_str()
            && existing_target.value == target_value
            && existing_target.is_primary == input.is_primary
            && settings.is_none()
        {
            let response = to_channel_target_response(existing_target);
            txn.commit().await?;
            return Ok(response);
        }
        let now = chrono::Utc::now().into();
        if input.is_primary && !existing_target.is_primary {
            clear_primary_target(&txn, channel_id, Some(target_id), now).await?;
        }

        let type_changed =
            ChannelTargetType::parse(&existing_target.target_type) != Some(target_type);
        let mut active: channel_target::ActiveModel = existing_target.into();
        active.target_type = Set(target_type.as_str().to_string());
        active.value = Set(target_value.clone());
        active.is_primary = Set(input.is_primary);
        if let Some(settings) = settings {
            active.settings = Set(settings);
        }
        active.updated_at = Set(now);

        let updated = match active.update(&txn).await {
            Ok(model) => model,
            Err(error) if is_unique_violation(&error) => {
                txn.rollback().await?;
                return Err(classify_target_conflict(
                    &self.db,
                    tenant_id,
                    channel_id,
                    target_type,
                    target_value.as_str(),
                    Some(target_id),
                    input.is_primary,
                )
                .await);
            }
            Err(error) => {
                txn.rollback().await?;
                return Err(ChannelError::Database(error));
            }
        };

        if type_changed {
            self.remove_target_homepage_profile_on(&txn, tenant_id, channel_id, target_id)
                .await?;
        }
        txn.commit().await?;
        Ok(to_channel_target_response(updated))
    }

    pub async fn delete_target(
        &self,
        channel_id: Uuid,
        target_id: Uuid,
    ) -> ChannelResult<ChannelTargetResponse> {
        self.delete_target_checked(channel_id, target_id, None)
            .await
    }

    #[instrument(skip(self, expected), fields(channel_id = %channel_id, target_id = %target_id))]
    /// Trusted compatibility entry point. Request adapters must use the explicitly scoped variant.
    pub async fn delete_target_checked(
        &self,
        channel_id: Uuid,
        target_id: Uuid,
        expected: Option<TargetEditState>,
    ) -> ChannelResult<ChannelTargetResponse> {
        let tenant_id = self.ensure_channel_exists(channel_id).await?.tenant_id;
        self.delete_target_for_tenant_checked(tenant_id, channel_id, target_id, expected)
            .await
    }

    /// Tenant-scoped write entry point for an admitted transport or module.
    /// The tenant identity is retained inside the owner transaction.
    pub async fn delete_target_for_tenant_checked(
        &self,
        tenant_id: Uuid,
        channel_id: Uuid,
        target_id: Uuid,
        expected: Option<TargetEditState>,
    ) -> ChannelResult<ChannelTargetResponse> {
        if channel_id.is_nil() {
            return Err(ChannelError::NotFound(channel_id));
        }
        if target_id.is_nil() {
            return Err(ChannelError::NotFound(target_id));
        }
        let txn = self
            .begin_channel_child_write(tenant_id, channel_id)
            .await?;
        let target = Self::load_target_for_write(&txn, channel_id, target_id).await?;

        if let Some(expected) = expected
            && expected != target_edit_state(&target)
        {
            return Err(ChannelError::stale_target_edit());
        }
        let response = to_channel_target_response(target);
        let deleted = channel_target::Entity::delete_many()
            .filter(channel_target::Column::Id.eq(target_id))
            .filter(channel_target::Column::ChannelId.eq(channel_id))
            .exec(&txn)
            .await?;
        if deleted.rows_affected == 0 {
            return Err(ChannelError::NotFound(target_id));
        }
        self.remove_target_homepage_profile_on(&txn, tenant_id, channel_id, target_id)
            .await?;
        txn.commit().await?;
        Ok(response)
    }

    async fn begin_channel_child_write(
        &self,
        tenant_id: Uuid,
        channel_id: Uuid,
    ) -> ChannelResult<DatabaseTransaction> {
        if tenant_id.is_nil() || channel_id.is_nil() {
            return Err(ChannelError::NotFound(channel_id));
        }
        // Never discover or change the admitted tenant here. A parent moved
        // or replaced after an external lookup is indistinguishable from a
        // missing parent. Lock it before child or generation writes.
        let txn = self.begin_lifecycle_tx(tenant_id).await?;
        Self::load_channel_for_write(&txn, tenant_id, channel_id).await?;
        Ok(txn)
    }

    async fn require_primary_target(
        txn: &DatabaseTransaction,
        channel_id: Uuid,
        expected_id: Option<Uuid>,
    ) -> ChannelResult<()> {
        // The parent write fence serializes all owner target mutations.
        let query = channel_target::Entity::find()
            .filter(channel_target::Column::ChannelId.eq(channel_id))
            .filter(channel_target::Column::IsPrimary.eq(true));
        let current = Self::lock_channel_child_selection(txn, query)
            .one(txn)
            .await?
            .map(|row| row.id);
        if current != expected_id {
            return Err(ChannelError::stale_target_edit());
        }
        Ok(())
    }

    async fn load_target_for_write(
        txn: &DatabaseTransaction,
        channel_id: Uuid,
        target_id: Uuid,
    ) -> ChannelResult<channel_target::Model> {
        let query = channel_target::Entity::find_by_id(target_id)
            .filter(channel_target::Column::ChannelId.eq(channel_id));
        Self::lock_channel_child_selection(txn, query)
            .one(txn)
            .await?
            .ok_or(ChannelError::NotFound(target_id))
    }

    fn lock_channel_child_selection<E: EntityTrait>(
        txn: &DatabaseTransaction,
        query: sea_orm::Select<E>,
    ) -> sea_orm::Select<E> {
        if txn.get_database_backend() == DbBackend::Postgres {
            query.lock_exclusive()
        } else {
            // INVARIANT: SQLite transaction uses BEGIN IMMEDIATE.
            query
        }
    }

    /// Commerce admission is an input to the channel-scoped Product index.
    /// Use the existing Channel revision and sealed refresh in the binding transaction.
    async fn publish_commerce_binding_refresh(
        &self,
        txn: &DatabaseTransaction,
        tenant_id: Uuid,
        channel_id: Uuid,
    ) -> ChannelResult<()> {
        if self.index_events.is_none() {
            return Ok(());
        }
        if txn.get_database_backend() != DbBackend::Postgres {
            return Err(
                DbErr::Custom("SalesChannel Index publication requires PostgreSQL".into()).into(),
            );
        }

        // The parent is already locked. Touch only the revision column so the
        // owner trigger advances it without changing the route or its identity generation.
        let changed = txn
            .execute_raw(Statement::from_sql_and_values(
                DbBackend::Postgres,
                "UPDATE channels SET index_revision = index_revision
                 WHERE tenant_id = $1 AND id = $2",
                [tenant_id.into(), channel_id.into()],
            ))
            .await?;
        if changed.rows_affected() != 1 {
            return Err(ChannelError::NotFound(channel_id));
        }
        self.publish_index_refresh(txn, tenant_id, channel_id, false)
            .await
    }

    pub async fn bind_module(
        &self,
        channel_id: Uuid,
        input: BindChannelModuleInput,
    ) -> ChannelResult<ChannelModuleBindingResponse> {
        self.bind_module_checked(channel_id, input, None).await
    }

    #[instrument(skip(self, input, expected), fields(channel_id = %channel_id, module_slug = %input.module_slug))]
    /// Trusted compatibility entry point. Request adapters must use the explicitly scoped variant.
    pub async fn bind_module_checked(
        &self,
        channel_id: Uuid,
        input: BindChannelModuleInput,
        expected: Option<BindingExpectation<ModuleBindingState>>,
    ) -> ChannelResult<ChannelModuleBindingResponse> {
        let tenant_id = self.ensure_channel_exists(channel_id).await?.tenant_id;
        self.bind_module_for_tenant_checked(tenant_id, channel_id, input, expected)
            .await
    }

    /// Tenant-scoped write entry point for an admitted transport or module.
    /// The tenant identity is retained inside the owner transaction.
    pub async fn bind_module_for_tenant_checked(
        &self,
        tenant_id: Uuid,
        channel_id: Uuid,
        input: BindChannelModuleInput,
        expected: Option<BindingExpectation<ModuleBindingState>>,
    ) -> ChannelResult<ChannelModuleBindingResponse> {
        if channel_id.is_nil() {
            return Err(ChannelError::NotFound(channel_id));
        }

        let module_slug = normalize_module_slug(&input.module_slug)?;
        let settings = input.settings.map(normalize_channel_settings).transpose()?;

        // The binding is upserted in one statement: `idx_channel_module_bindings_unique`
        // makes the database the arbiter, so two concurrent bind requests cannot
        // both take the "row does not exist" branch and collide on insert. The
        // read-back runs in the same transaction, so a concurrent unbind cannot
        // delete the row between the upsert and the read and turn a successful
        // bind into a spurious storage error.
        let txn = self
            .begin_channel_child_write(tenant_id, channel_id)
            .await?;
        // Decide replay under the same parent fence as every binding mutation.
        // Even a redundant UPSERT fires the durable invalidation triggers.
        let selection = channel_module_binding::Entity::find()
            .filter(channel_module_binding::Column::ChannelId.eq(channel_id))
            .filter(channel_module_binding::Column::ModuleSlug.eq(&module_slug));
        let existing = Self::lock_channel_child_selection(&txn, selection.clone())
            .one(&txn)
            .await?;
        if let Some(expected) = expected {
            require_binding_expectation(
                expected,
                existing.as_ref().map(|row| {
                    (
                        row.id,
                        ModuleBindingState {
                            is_enabled: row.is_enabled,
                            settings: row.settings.clone(),
                        },
                    )
                }),
            )?;
        }
        // An absent local binding and an enabled one both defer to the tenant.
        let commerce_admission_changed = module_slug == "commerce"
            && existing.as_ref().is_none_or(|row| row.is_enabled) != input.is_enabled;
        if let Some(existing) = existing
            && existing.is_enabled == input.is_enabled
            && settings
                .as_ref()
                .is_none_or(|value| value == &existing.settings)
        {
            let response = to_channel_module_binding_response(existing);
            txn.commit().await?;
            return Ok(response);
        }
        let now = chrono::Utc::now().into();
        // On an existing binding omission is not a replacement. Let the
        // upsert preserve the stored document without a read/modify/write race.
        let mut conflict = OnConflict::columns([
            channel_module_binding::Column::ChannelId,
            channel_module_binding::Column::ModuleSlug,
        ]);
        conflict.update_columns([
            channel_module_binding::Column::IsEnabled,
            channel_module_binding::Column::UpdatedAt,
        ]);
        if settings.is_some() {
            conflict.update_column(channel_module_binding::Column::Settings);
        }
        let settings = settings.unwrap_or_else(|| serde_json::json!({}));
        channel_module_binding::Entity::insert(ChannelModuleBindingActiveModel {
            id: Set(generate_id()),
            channel_id: Set(channel_id),
            module_slug: Set(module_slug.clone()),
            is_enabled: Set(input.is_enabled),
            settings: Set(settings),
            created_at: Set(now),
            updated_at: Set(now),
        })
        .on_conflict(conflict.to_owned())
        .exec_without_returning(&txn)
        .await?;

        // The upsert above either inserted or updated the row, so a missing row here
        // is an owner defect rather than a missing channel: report it as such
        // instead of answering `404` for a channel that does exist.
        let model = selection
            .one(&txn)
            .await?
            .ok_or(ChannelError::Database(DbErr::RecordNotInserted))?;
        if commerce_admission_changed {
            self.publish_commerce_binding_refresh(&txn, tenant_id, channel_id)
                .await?;
        }
        txn.commit().await?;

        Ok(to_channel_module_binding_response(model))
    }

    pub async fn remove_module_binding(
        &self,
        channel_id: Uuid,
        binding_id: Uuid,
    ) -> ChannelResult<ChannelModuleBindingResponse> {
        self.remove_module_binding_checked(channel_id, binding_id, None)
            .await
    }

    #[instrument(skip(self, expected), fields(channel_id = %channel_id, binding_id = %binding_id))]
    /// Trusted compatibility entry point. Request adapters must use the explicitly scoped variant.
    pub async fn remove_module_binding_checked(
        &self,
        channel_id: Uuid,
        binding_id: Uuid,
        expected: Option<BindingExpectation<ModuleBindingState>>,
    ) -> ChannelResult<ChannelModuleBindingResponse> {
        let tenant_id = self.ensure_channel_exists(channel_id).await?.tenant_id;
        self.remove_module_binding_for_tenant_checked(tenant_id, channel_id, binding_id, expected)
            .await
    }

    /// Tenant-scoped write entry point for an admitted transport or module.
    /// The tenant identity is retained inside the owner transaction.
    pub async fn remove_module_binding_for_tenant_checked(
        &self,
        tenant_id: Uuid,
        channel_id: Uuid,
        binding_id: Uuid,
        expected: Option<BindingExpectation<ModuleBindingState>>,
    ) -> ChannelResult<ChannelModuleBindingResponse> {
        if channel_id.is_nil() {
            return Err(ChannelError::NotFound(channel_id));
        }
        if binding_id.is_nil() {
            return Err(ChannelError::NotFound(binding_id));
        }
        let txn = self
            .begin_channel_child_write(tenant_id, channel_id)
            .await?;
        let query = channel_module_binding::Entity::find_by_id(binding_id)
            .filter(channel_module_binding::Column::ChannelId.eq(channel_id));
        let binding = Self::lock_channel_child_selection(&txn, query)
            .one(&txn)
            .await?
            .ok_or(ChannelError::NotFound(binding_id))?;
        if let Some(expected) = expected {
            require_binding_expectation(
                expected,
                Some((
                    binding.id,
                    ModuleBindingState {
                        is_enabled: binding.is_enabled,
                        settings: binding.settings.clone(),
                    },
                )),
            )?;
        }
        let commerce_admission_changed = binding.module_slug == "commerce" && !binding.is_enabled;
        let response = to_channel_module_binding_response(binding);
        let deleted = channel_module_binding::Entity::delete_many()
            .filter(channel_module_binding::Column::Id.eq(binding_id))
            .filter(channel_module_binding::Column::ChannelId.eq(channel_id))
            .exec(&txn)
            .await?;
        if deleted.rows_affected == 0 {
            return Err(ChannelError::NotFound(binding_id));
        }
        if commerce_admission_changed {
            self.publish_commerce_binding_refresh(&txn, tenant_id, channel_id)
                .await?;
        }
        txn.commit().await?;
        Ok(response)
    }

    pub async fn bind_oauth_app(
        &self,
        channel_id: Uuid,
        input: BindChannelOauthAppInput,
    ) -> ChannelResult<ChannelOauthAppResponse> {
        self.bind_oauth_app_checked(channel_id, input, None).await
    }

    #[instrument(skip(self, input, expected), fields(channel_id = %channel_id, oauth_app_id = %input.oauth_app_id))]
    /// Trusted compatibility entry point. Request adapters must use the explicitly scoped variant.
    pub async fn bind_oauth_app_checked(
        &self,
        channel_id: Uuid,
        input: BindChannelOauthAppInput,
        expected: Option<BindingExpectation<Option<String>>>,
    ) -> ChannelResult<ChannelOauthAppResponse> {
        let tenant_id = self.ensure_channel_exists(channel_id).await?.tenant_id;
        self.bind_oauth_app_for_tenant_checked(tenant_id, channel_id, input, expected)
            .await
    }

    /// Tenant-scoped write entry point for an admitted transport or module.
    /// The tenant identity is retained inside the owner transaction.
    pub async fn bind_oauth_app_for_tenant_checked(
        &self,
        tenant_id: Uuid,
        channel_id: Uuid,
        input: BindChannelOauthAppInput,
        expected: Option<BindingExpectation<Option<String>>>,
    ) -> ChannelResult<ChannelOauthAppResponse> {
        if channel_id.is_nil() {
            return Err(ChannelError::NotFound(channel_id));
        }

        if input.oauth_app_id.is_nil() {
            return Err(ChannelError::Validation(
                "oauth_app_id must not be nil".to_string(),
            ));
        }

        if input.role.as_ref().is_some_and(|role| role.contains('\0')) {
            return Err(ChannelError::Validation(
                "role must not contain a NUL character".into(),
            ));
        }
        if input
            .role
            .as_ref()
            .is_some_and(|role| role.chars().count() > CHANNEL_OAUTH_ROLE_MAX_CHARS)
        {
            return Err(ChannelError::Validation(format!(
                "role must not exceed {CHANNEL_OAUTH_ROLE_MAX_CHARS} characters"
            )));
        }
        let txn = self
            .begin_channel_child_write(tenant_id, channel_id)
            .await?;
        Self::lock_active_oauth_app(&txn, tenant_id, input.oauth_app_id).await?;

        // Recheck Auth admission even on an exact replay, then compare the
        // stored association before any generation-advancing statement.
        let selection = channel_oauth_app::Entity::find()
            .filter(channel_oauth_app::Column::ChannelId.eq(channel_id))
            .filter(channel_oauth_app::Column::OauthAppId.eq(input.oauth_app_id));
        let existing = Self::lock_channel_child_selection(&txn, selection.clone())
            .one(&txn)
            .await?;
        if let Some(expected) = expected {
            require_binding_expectation(
                expected,
                existing.as_ref().map(|row| (row.id, row.role.clone())),
            )?;
        }
        if let Some(existing) = existing
            && existing.role == input.role
        {
            let response = to_channel_oauth_app_response(existing);
            txn.commit().await?;
            return Ok(response);
        }

        // Same upsert reasoning as `bind_module`: `idx_channel_oauth_apps_unique`
        // decides the winner, so a retried bind cannot create a duplicate row and
        // the stored role is always the last writer's value.
        let now = chrono::Utc::now().into();
        channel_oauth_app::Entity::insert(ChannelOauthAppActiveModel {
            id: Set(generate_id()),
            channel_id: Set(channel_id),
            oauth_app_id: Set(input.oauth_app_id),
            role: Set(input.role),
            created_at: Set(now),
        })
        .on_conflict(
            OnConflict::columns([
                channel_oauth_app::Column::ChannelId,
                channel_oauth_app::Column::OauthAppId,
            ])
            .update_columns([channel_oauth_app::Column::Role])
            .to_owned(),
        )
        .exec_without_returning(&txn)
        .await?;

        let model = selection
            .one(&txn)
            .await?
            .ok_or(ChannelError::Database(DbErr::RecordNotInserted))?;
        txn.commit().await?;

        Ok(to_channel_oauth_app_response(model))
    }

    /// Auth can cascade into the same binding rows as Channel deletion or unbinding.
    /// Pin the relevant FK parents before locking child rows or changing the
    /// resolution generation, without waiting on a competing Auth deletion.
    async fn pin_oauth_cascade_parents(
        txn: &DatabaseTransaction,
        tenant_id: Uuid,
        channel_id: Uuid,
        binding_id: Option<Uuid>,
    ) -> ChannelResult<()> {
        let backend = txn.get_database_backend();
        if backend != DbBackend::Postgres {
            // SQLite owner writes already reserve the single writer.
            return Ok(());
        }
        let mut selection = channel_oauth_app::Entity::find()
            .filter(channel_oauth_app::Column::ChannelId.eq(channel_id));
        if let Some(binding_id) = binding_id {
            selection = selection.filter(channel_oauth_app::Column::Id.eq(binding_id));
        }
        let app_ids = selection
            .select_only()
            .column(channel_oauth_app::Column::OauthAppId)
            .into_tuple::<Uuid>()
            .all(txn)
            .await?;
        let pinned = rustok_auth_ports::embedded::pin_oauth_application_references(
            txn, tenant_id, &app_ids,
        ).await.map_err(|error| {
            if PostgresTransactionConflict::classify(backend, &error)
                == Some(PostgresTransactionConflict::LockUnavailable)
            {
                ChannelError::Conflict(
                    "An OAuth application is being removed or its identity changed. Retry the Channel operation.".into(),
                )
            } else {
                ChannelError::Database(error)
            }
        })?;
        if !pinned {
            return Err(ChannelError::Conflict(
                "An OAuth application identity changed. Retry the Channel operation.".into(),
            ));
        }
        Ok(())
    }

    async fn lock_active_oauth_app(
        txn: &DatabaseTransaction,
        tenant_id: Uuid,
        oauth_app_id: Uuid,
    ) -> ChannelResult<()> {
        // Pin the existing Auth identity and its active/unrevoked tenant admission.
        // Auth still owns application lifecycle. A key-share lock would allow
        // an admission-changing update to commit before the Channel write.
        // Channel already owns lower-ranked resource/lifecycle locks, so never
        // wait for an Auth writer that may need those rows or their cascades.
        let backend = txn.get_database_backend();
        let active = rustok_auth_ports::embedded::lock_active_oauth_application(
            txn,
            tenant_id,
            oauth_app_id,
        )
        .await
        .map_err(|error| {
            if PostgresTransactionConflict::classify(backend, &error)
                == Some(PostgresTransactionConflict::LockUnavailable)
            {
                ChannelError::Conflict(
                    "OAuth application is being modified. Retry the Channel operation.".into(),
                )
            } else {
                ChannelError::Database(error)
            }
        })?;
        if !active {
            return Err(ChannelError::NotFound(oauth_app_id));
        }
        Ok(())
    }

    pub async fn revoke_oauth_app_binding(
        &self,
        channel_id: Uuid,
        binding_id: Uuid,
    ) -> ChannelResult<ChannelOauthAppResponse> {
        self.revoke_oauth_app_binding_checked(channel_id, binding_id, None)
            .await
    }

    #[instrument(skip(self, expected), fields(channel_id = %channel_id, binding_id = %binding_id))]
    /// Trusted compatibility entry point. Request adapters must use the explicitly scoped variant.
    pub async fn revoke_oauth_app_binding_checked(
        &self,
        channel_id: Uuid,
        binding_id: Uuid,
        expected: Option<BindingExpectation<Option<String>>>,
    ) -> ChannelResult<ChannelOauthAppResponse> {
        let tenant_id = self.ensure_channel_exists(channel_id).await?.tenant_id;
        self.revoke_oauth_app_binding_for_tenant_checked(
            tenant_id, channel_id, binding_id, expected,
        )
        .await
    }

    /// Tenant-scoped write entry point for an admitted transport or module.
    /// The tenant identity is retained inside the owner transaction.
    pub async fn revoke_oauth_app_binding_for_tenant_checked(
        &self,
        tenant_id: Uuid,
        channel_id: Uuid,
        binding_id: Uuid,
        expected: Option<BindingExpectation<Option<String>>>,
    ) -> ChannelResult<ChannelOauthAppResponse> {
        if channel_id.is_nil() {
            return Err(ChannelError::NotFound(channel_id));
        }
        if binding_id.is_nil() {
            return Err(ChannelError::NotFound(binding_id));
        }
        let txn = self
            .begin_channel_child_write(tenant_id, channel_id)
            .await?;
        // Unlike a new binding, removal is valid for inactive/revoked apps.
        // Pin only the selected parent, before the cascaded child row.
        Self::pin_oauth_cascade_parents(&txn, tenant_id, channel_id, Some(binding_id)).await?;
        let query = channel_oauth_app::Entity::find_by_id(binding_id)
            .filter(channel_oauth_app::Column::ChannelId.eq(channel_id));
        let binding = Self::lock_channel_child_selection(&txn, query)
            .one(&txn)
            .await?
            .ok_or(ChannelError::NotFound(binding_id))?;
        if let Some(expected) = expected {
            require_binding_expectation(expected, Some((binding.id, binding.role.clone())))?;
        }
        let response = to_channel_oauth_app_response(binding);
        let deleted = channel_oauth_app::Entity::delete_many()
            .filter(channel_oauth_app::Column::Id.eq(binding_id))
            .filter(channel_oauth_app::Column::ChannelId.eq(channel_id))
            .exec(&txn)
            .await?;
        if deleted.rows_affected == 0 {
            return Err(ChannelError::NotFound(binding_id));
        }
        txn.commit().await?;
        Ok(response)
    }

    #[instrument(skip(self, input), fields(tenant_id = %input.tenant_id, slug = %input.slug))]
    pub async fn create_resolution_policy_set(
        &self,
        input: CreateChannelResolutionPolicySetInput,
    ) -> ChannelResult<ChannelResolutionPolicySetResponse> {
        self.create_resolution_policy_set_with_name_locale(input, None)
            .await
    }

    /// The client may assert the language it saw, but cannot select the write language.
    pub async fn create_resolution_policy_set_with_name_locale(
        &self,
        input: CreateChannelResolutionPolicySetInput,
        expected_name_locale: Option<&str>,
    ) -> ChannelResult<ChannelResolutionPolicySetResponse> {
        if input.tenant_id.is_nil() {
            return Err(ChannelError::Validation(
                "policy set tenant_id must not be nil".to_string(),
            ));
        }
        let slug = input.slug.trim().to_ascii_lowercase();
        if slug.is_empty() {
            return Err(ChannelError::Validation(
                "policy set slug must not be empty".to_string(),
            ));
        }
        if slug.contains('\0') {
            return Err(ChannelError::Validation(
                "policy set slug must not contain a NUL character".into(),
            ));
        }
        if slug.chars().count() > CHANNEL_POLICY_SET_SLUG_MAX_CHARS {
            return Err(ChannelError::Validation(format!(
                "policy set slug must not exceed {CHANNEL_POLICY_SET_SLUG_MAX_CHARS} characters"
            )));
        }
        let name = normalize_policy_set_name(&input.name)?;

        if let Some(locale) = &self.locale {
            check_expected_name_locale(locale, expected_name_locale)?;
        }
        let txn = self.begin_lifecycle_tx(input.tenant_id).await?;
        let locale = self.write_locale(&txn, input.tenant_id).await?;
        check_expected_name_locale(&locale, expected_name_locale)?;

        // Lock the current active set before any write can acquire the shared
        // resolution generation. A rename may already hold this set's row.
        let previous = if input.is_active {
            Self::lock_active_policy_set(&txn, input.tenant_id).await?
        } else {
            None
        };
        let now = chrono::Utc::now().into();
        Self::demote_active_policy_set(&txn, previous, now).await?;
        let inserted = ChannelResolutionPolicySetActiveModel {
            id: Set(generate_id()),
            tenant_id: Set(input.tenant_id),
            slug: Set(slug.clone()),
            schema_version: Set(CHANNEL_RESOLUTION_POLICY_SCHEMA_VERSION),
            is_active: Set(input.is_active),
            created_at: Set(now),
            updated_at: Set(now),
        }
        .insert(&txn)
        .await
        .map_err(|error| {
            if is_unique_violation(&error) && is_policy_set_slug_conflict(&error) {
                ChannelError::PolicySetSlugAlreadyExists(slug)
            } else {
                map_unique_violation(error, "create the tenant resolution policy set")
            }
        })?;
        set_policy_name(&txn, inserted.tenant_id, inserted.id, &locale, name.clone()).await?;
        txn.commit().await?;
        Ok(to_channel_resolution_policy_set_response(
            inserted,
            Some(name),
        ))
    }

    pub async fn rename_resolution_policy_set(
        &self,
        tenant_id: Uuid,
        policy_set_id: Uuid,
        name: &str,
    ) -> ChannelResult<ChannelResolutionPolicySetResponse> {
        self.rename_resolution_policy_set_with_name_edit(tenant_id, policy_set_id, name, None)
            .await
    }

    pub async fn rename_resolution_policy_set_with_name_edit(
        &self,
        tenant_id: Uuid,
        policy_set_id: Uuid,
        name: &str,
        edit: Option<&ChannelNameEdit>,
    ) -> ChannelResult<ChannelResolutionPolicySetResponse> {
        let name = normalize_policy_set_name(name)?;
        let txn = self.begin_write_tx(tenant_id).await?;
        let model = Self::load_policy_for_write(&txn, tenant_id, policy_set_id).await?;
        let locale = self.write_locale(&txn, tenant_id).await?;
        let exact = current_name_for_edit(
            &txn,
            tenant_id,
            NameKind::Policy,
            policy_set_id,
            &locale,
            edit,
        )
        .await?;
        if exact.as_deref() == Some(name.as_str()) {
            txn.commit().await?;
            return Ok(to_channel_resolution_policy_set_response(model, Some(name)));
        }
        let mut active: channel_resolution_policy_set::ActiveModel = model.into();
        active.updated_at = Set(chrono::Utc::now().into());
        let updated = active.update(&txn).await?;
        set_policy_name(&txn, tenant_id, policy_set_id, &locale, name.clone()).await?;
        txn.commit().await?;
        Ok(to_channel_resolution_policy_set_response(
            updated,
            Some(name),
        ))
    }

    async fn policy_set_tenant_for_trusted_caller(
        &self,
        policy_set_id: Uuid,
    ) -> ChannelResult<Uuid> {
        if policy_set_id.is_nil() {
            return Err(ChannelError::NotFound(policy_set_id));
        }
        channel_resolution_policy_set::Entity::find_by_id(policy_set_id)
            .select_only()
            .column(channel_resolution_policy_set::Column::TenantId)
            .into_tuple::<Uuid>()
            .one(&self.db)
            .await?
            .ok_or(ChannelError::NotFound(policy_set_id))
    }

    async fn begin_policy_rule_write(
        &self,
        tenant_id: Uuid,
        policy_set_id: Uuid,
    ) -> ChannelResult<DatabaseTransaction> {
        if tenant_id.is_nil() || policy_set_id.is_nil() {
            return Err(ChannelError::NotFound(policy_set_id));
        }
        // The explicit admitted tenant cannot change between preflight and
        // the write. Pin the policy set itself even against non-owner SQL.
        let txn = self.begin_lifecycle_tx(tenant_id).await?;
        let policy_set = Self::load_policy_for_write(&txn, tenant_id, policy_set_id).await?;
        require_supported_policy_schema(&policy_set)?;
        Ok(txn)
    }

    fn lock_rule_selection(
        txn: &DatabaseTransaction,
        query: sea_orm::Select<channel_resolution_policy_rule::Entity>,
    ) -> sea_orm::Select<channel_resolution_policy_rule::Entity> {
        if txn.get_database_backend() == DbBackend::Postgres {
            query.lock_exclusive()
        } else {
            // INVARIANT: SQLite transaction uses BEGIN IMMEDIATE.
            query
        }
    }

    async fn load_rule_for_write(
        txn: &DatabaseTransaction,
        policy_set_id: Uuid,
        rule_id: Uuid,
    ) -> ChannelResult<channel_resolution_policy_rule::Model> {
        let query = channel_resolution_policy_rule::Entity::find_by_id(rule_id)
            .filter(channel_resolution_policy_rule::Column::PolicySetId.eq(policy_set_id));
        Self::lock_rule_selection(txn, query)
            .one(txn)
            .await?
            .ok_or(ChannelError::NotFound(rule_id))
    }

    #[instrument(skip(self, input), fields(policy_set_id = %policy_set_id, priority = input.priority))]
    /// Trusted compatibility entry point. Request adapters must use the explicitly scoped variant.
    pub async fn create_resolution_rule(
        &self,
        policy_set_id: Uuid,
        input: CreateChannelResolutionRuleInput,
    ) -> ChannelResult<ChannelResolutionRuleResponse> {
        let tenant_id = self
            .policy_set_tenant_for_trusted_caller(policy_set_id)
            .await?;
        self.create_resolution_rule_for_tenant(tenant_id, policy_set_id, input)
            .await
    }

    /// Tenant-scoped policy-rule write; use for every authenticated caller.
    pub async fn create_resolution_rule_for_tenant(
        &self,
        tenant_id: Uuid,
        policy_set_id: Uuid,
        input: CreateChannelResolutionRuleInput,
    ) -> ChannelResult<ChannelResolutionRuleResponse> {
        if policy_set_id.is_nil() {
            return Err(ChannelError::NotFound(policy_set_id));
        }
        let txn = self
            .begin_policy_rule_write(tenant_id, policy_set_id)
            .await?;
        let definition = input.definition.validated()?;
        for predicate in &definition.predicates {
            if let ResolutionPredicate::OAuthAppEquals(app_id) = predicate {
                Self::lock_active_oauth_app(&txn, tenant_id, *app_id).await?;
            }
        }
        let action_channel_id = definition.action_channel_id();
        Self::ensure_channel_for_tenant_on(&txn, tenant_id, action_channel_id).await?;

        let now = chrono::Utc::now().into();
        let model = ChannelResolutionPolicyRuleActiveModel {
            id: Set(generate_id()),
            policy_set_id: Set(policy_set_id),
            tenant_id: Set(tenant_id),
            priority: Set(input.priority),
            is_active: Set(input.is_active),
            action_channel_id: Set(action_channel_id),
            definition: Set(serde_json::to_value(&definition)?),
            created_at: Set(now),
            updated_at: Set(now),
        }
        .insert(&txn)
        .await?;

        let response = to_channel_resolution_rule_response(model)?;
        txn.commit().await?;
        Ok(response)
    }

    #[instrument(skip(self, input), fields(policy_set_id = %policy_set_id, rule_id = %rule_id))]
    /// Trusted compatibility entry point. Request adapters must use the explicitly scoped variant.
    pub async fn update_resolution_rule(
        &self,
        policy_set_id: Uuid,
        rule_id: Uuid,
        input: UpdateChannelResolutionRuleInput,
    ) -> ChannelResult<ChannelResolutionRuleResponse> {
        let tenant_id = self
            .policy_set_tenant_for_trusted_caller(policy_set_id)
            .await?;
        self.update_resolution_rule_for_tenant(tenant_id, policy_set_id, rule_id, input)
            .await
    }

    /// Tenant-scoped policy-rule write; use for every authenticated caller.
    pub async fn update_resolution_rule_for_tenant(
        &self,
        tenant_id: Uuid,
        policy_set_id: Uuid,
        rule_id: Uuid,
        input: UpdateChannelResolutionRuleInput,
    ) -> ChannelResult<ChannelResolutionRuleResponse> {
        if policy_set_id.is_nil() {
            return Err(ChannelError::NotFound(policy_set_id));
        }
        if rule_id.is_nil() {
            return Err(ChannelError::NotFound(rule_id));
        }
        let has_oauth_app_patch = input.oauth_app_id.is_some();
        let has_definition_patch = input.action_channel_id.is_some()
            || input.host_equals.is_some()
            || input.host_suffix.is_some()
            || input.oauth_app_id.is_some()
            || input.surface.is_some()
            || input.locale.is_some();

        if input.priority.is_none() && input.is_active.is_none() && !has_definition_patch {
            return Err(ChannelError::InvalidPolicyOperation(
                "provide at least one field to update (priority, is_active, action_channel_id, host_equals, host_suffix, oauth_app_id, surface, locale)".to_string(),
            ));
        }

        let txn = self
            .begin_policy_rule_write(tenant_id, policy_set_id)
            .await?;
        let rule = Self::load_rule_for_write(&txn, policy_set_id, rule_id).await?;
        // Compare only the fields in this edit against the locked row. A
        // change to an unrelated field does not invalidate this command.
        let priority = input
            .priority
            .map(|edit| {
                require_rule_field("priority", &rule.priority, &edit.expected)?;
                Ok::<_, ChannelError>(edit.value)
            })
            .transpose()?;
        let is_active = input
            .is_active
            .map(|edit| {
                require_rule_field("is_active", &rule.is_active, &edit.expected)?;
                Ok::<_, ChannelError>(edit.value)
            })
            .transpose()?;

        let mut next_definition =
            serde_json::from_value::<ChannelResolutionRuleDefinition>(rule.definition.clone())?
                .validated_for_read()?;

        if has_definition_patch {
            // The persisted FK is what the admin saw; an inconsistent JSON
            // action must not silently overwrite it during a predicate edit.
            if next_definition.action_channel_id() != rule.action_channel_id
                && input.action_channel_id.is_none()
            {
                return Err(ChannelError::InvalidPolicyOperation(
                    "policy action is inconsistent; explicitly select its channel before editing predicates".into(),
                ));
            }
            let mut host_equals =
                next_definition
                    .predicates
                    .iter()
                    .find_map(|predicate| match predicate {
                        ResolutionPredicate::HostEquals(value) => Some(value.clone()),
                        _ => None,
                    });
            let mut host_suffix =
                next_definition
                    .predicates
                    .iter()
                    .find_map(|predicate| match predicate {
                        ResolutionPredicate::HostSuffix(value) => Some(value.clone()),
                        _ => None,
                    });
            let mut oauth_app_id =
                next_definition
                    .predicates
                    .iter()
                    .find_map(|predicate| match predicate {
                        ResolutionPredicate::OAuthAppEquals(value) => Some(*value),
                        _ => None,
                    });
            let mut surface =
                next_definition
                    .predicates
                    .iter()
                    .find_map(|predicate| match predicate {
                        ResolutionPredicate::SurfaceIs(value) => Some(*value),
                        _ => None,
                    });
            let mut locale =
                next_definition
                    .predicates
                    .iter()
                    .find_map(|predicate| match predicate {
                        ResolutionPredicate::LocaleEquals(value) => Some(value.clone()),
                        _ => None,
                    });

            if let Some(edit) = input.action_channel_id {
                require_rule_field("action_channel_id", &rule.action_channel_id, &edit.expected)?;
                let channel_id = edit.value;
                if channel_id.is_nil() {
                    return Err(ChannelError::InvalidPolicyDefinition(
                        "action_channel_id must not be nil".to_string(),
                    ));
                }
                Self::ensure_channel_for_tenant_on(&txn, tenant_id, channel_id).await?;
                next_definition.action = ResolutionAction::ResolveToChannel { channel_id };
            }

            if let Some(edit) = input.host_equals {
                host_equals = apply_rule_text_edit("host_equals", host_equals.as_deref(), edit)?;
            }
            if let Some(edit) = input.host_suffix {
                host_suffix = apply_rule_text_edit("host_suffix", host_suffix.as_deref(), edit)?;
            }
            if let Some(edit) = input.oauth_app_id {
                require_rule_field(
                    "oauth_app_id",
                    &oauth_app_id,
                    &parse_optional_rule_oauth_app(edit.expected)?,
                )?;
                oauth_app_id = parse_optional_rule_oauth_app(edit.value)?;
            }
            if let Some(edit) = input.surface {
                let expected = normalize_optional_patch_text(edit.expected)
                    .map(|value| parse_target_surface(value.as_str()))
                    .transpose()?;
                require_rule_field("surface", &surface, &expected)?;
                surface = normalize_optional_patch_text(edit.value)
                    .map(|value| parse_target_surface(value.as_str()))
                    .transpose()?;
            }
            if let Some(edit) = input.locale {
                // Invalid stored locale predicates remain visible for repair.
                // Compare the exact catalog observation, not normalized text.
                require_rule_field(
                    "locale",
                    &locale.as_deref().unwrap_or_default(),
                    &edit.expected.as_str(),
                )?;
                locale = normalize_optional_patch_text(edit.value);
            }

            let mut predicates = Vec::new();
            if let Some(value) = host_equals {
                predicates.push(ResolutionPredicate::HostEquals(value));
            }
            if let Some(value) = host_suffix {
                predicates.push(ResolutionPredicate::HostSuffix(value));
            }
            if let Some(value) = oauth_app_id {
                predicates.push(ResolutionPredicate::OAuthAppEquals(value));
            }
            if let Some(value) = surface {
                predicates.push(ResolutionPredicate::SurfaceIs(value));
            }
            if let Some(value) = locale {
                predicates.push(ResolutionPredicate::LocaleEquals(value));
            }
            // Keep existing predicate order for partial updates. New kinds follow
            // existing ones in the same order used to build the patch above.
            predicates.sort_by_key(|predicate| {
                next_definition
                    .predicates
                    .iter()
                    .position(|existing| existing.kind() == predicate.kind())
                    .unwrap_or(next_definition.predicates.len())
            });
            next_definition.predicates = predicates;
            next_definition = next_definition.validated()?;
        }

        let priority = priority.filter(|value| *value != rule.priority);
        let is_active = is_active.filter(|value| *value != rule.is_active);
        let enabling = is_active == Some(true);
        if enabling {
            // A disabled legacy rule remains editable, but cannot be published
            // again without passing the same admission as a new rule.
            next_definition.clone().validated()?;
            if !has_definition_patch
                && next_definition.action_channel_id() != rule.action_channel_id
            {
                return Err(ChannelError::InvalidPolicyOperation(
                    "policy action is inconsistent; explicitly select its channel before enabling the rule".into(),
                ));
            }
            Self::ensure_channel_for_tenant_on(
                &txn,
                tenant_id,
                next_definition.action_channel_id(),
            )
            .await?;
        }
        if enabling || has_oauth_app_patch {
            for predicate in &next_definition.predicates {
                if let ResolutionPredicate::OAuthAppEquals(app_id) = predicate {
                    Self::lock_active_oauth_app(&txn, tenant_id, *app_id).await?;
                }
            }
        }

        let definition_change = if has_definition_patch {
            let value = serde_json::to_value(&next_definition)?;
            (rule.definition != value
                || rule.action_channel_id != next_definition.action_channel_id())
            .then_some(value)
        } else {
            None
        };
        if priority.is_none() && is_active.is_none() && definition_change.is_none() {
            let response = to_channel_resolution_rule_response(rule)?;
            txn.commit().await?;
            return Ok(response);
        }

        let now = chrono::Utc::now().into();
        let mut active: channel_resolution_policy_rule::ActiveModel = rule.into();
        if let Some(priority) = priority {
            active.priority = Set(priority);
        }
        if let Some(is_active) = is_active {
            active.is_active = Set(is_active);
        }
        if let Some(definition) = definition_change {
            active.action_channel_id = Set(next_definition.action_channel_id());
            active.definition = Set(definition);
        }
        active.updated_at = Set(now);

        let response = to_channel_resolution_rule_response(active.update(&txn).await?)?;
        txn.commit().await?;
        Ok(response)
    }

    #[instrument(skip(self, input), fields(policy_set_id = %policy_set_id))]
    /// Trusted compatibility entry point. Request adapters must use the explicitly scoped variant.
    pub async fn reorder_resolution_rules(
        &self,
        policy_set_id: Uuid,
        input: ReorderChannelResolutionRulesInput,
    ) -> ChannelResult<Vec<ChannelResolutionRuleResponse>> {
        let tenant_id = self
            .policy_set_tenant_for_trusted_caller(policy_set_id)
            .await?;
        self.reorder_resolution_rules_for_tenant(tenant_id, policy_set_id, input)
            .await
    }

    /// Tenant-scoped policy-rule write; use for every authenticated caller.
    pub async fn reorder_resolution_rules_for_tenant(
        &self,
        tenant_id: Uuid,
        policy_set_id: Uuid,
        input: ReorderChannelResolutionRulesInput,
    ) -> ChannelResult<Vec<ChannelResolutionRuleResponse>> {
        if policy_set_id.is_nil() {
            return Err(ChannelError::NotFound(policy_set_id));
        }
        validate_rule_permutation(&input.expected_rule_ids, &input.rule_ids)?;

        let txn = self
            .begin_policy_rule_write(tenant_id, policy_set_id)
            .await?;
        let query = channel_resolution_policy_rule::Entity::find()
            .filter(channel_resolution_policy_rule::Column::PolicySetId.eq(policy_set_id))
            .order_by_asc(channel_resolution_policy_rule::Column::Id);
        // Lock the whole permutation before the first UPDATE can take the
        // resolution-generation row. Keep validation and the response inside
        // the transaction that applies the order.
        let mut rules = Self::lock_rule_selection(&txn, query).all(&txn).await?;
        // Compare in the same order used for policy evaluation and admin
        // reads. Row locks were taken in ID order, independently of priority.
        rules.sort_unstable_by_key(|rule| (rule.priority, rule.created_at, rule.id));
        if !rules.iter().map(|rule| rule.id).eq(input.expected_rule_ids) {
            return Err(ChannelError::stale_rule_order());
        }

        let mut rules_by_id = rules
            .into_iter()
            .map(|rule| (rule.id, rule))
            .collect::<HashMap<_, _>>();
        let mut ordered = Vec::with_capacity(input.rule_ids.len());
        let mut priority = 0i32;
        for rule_id in input.rule_ids {
            let rule = rules_by_id.remove(&rule_id).ok_or_else(|| {
                DbErr::Custom(format!(
                    "validated policy permutation lost rule '{rule_id}'"
                ))
            })?;
            priority = priority.checked_add(10).ok_or_else(|| {
                ChannelError::InvalidPolicyOperation("too many rules to assign priorities".into())
            })?;
            ordered.push((rule, priority));
        }

        let now = chrono::Utc::now().into();
        let mut response = Vec::with_capacity(ordered.len());
        for (rule, priority) in ordered {
            let rule = if rule.priority == priority {
                rule
            } else {
                let mut active = ChannelResolutionPolicyRuleActiveModel::from(rule);
                active.priority = Set(priority);
                active.updated_at = Set(now);
                active.update(&txn).await?
            };
            response.push(to_channel_resolution_rule_response(rule)?);
        }
        txn.commit().await?;
        Ok(response)
    }

    #[instrument(skip(self), fields(policy_set_id = %policy_set_id))]
    pub async fn set_active_resolution_policy_set(
        &self,
        policy_set_id: Uuid,
    ) -> ChannelResult<ChannelResolutionPolicySetResponse> {
        if policy_set_id.is_nil() {
            return Err(ChannelError::NotFound(policy_set_id));
        }
        let policy_set = channel_resolution_policy_set::Entity::find_by_id(policy_set_id)
            .one(&self.db)
            .await?
            .ok_or(ChannelError::NotFound(policy_set_id))?;
        let tenant_id = policy_set.tenant_id;
        let txn = self.begin_lifecycle_tx(tenant_id).await?;
        let target = Self::load_policy_for_write(&txn, tenant_id, policy_set_id).await?;
        require_supported_policy_schema(&target)?;
        let target = if target.is_active {
            target
        } else {
            let previous = Self::lock_active_policy_set(&txn, tenant_id).await?;
            let now = chrono::Utc::now().into();
            Self::demote_active_policy_set(&txn, previous, now).await?;
            let mut active: channel_resolution_policy_set::ActiveModel = target.into();
            active.is_active = Set(true);
            active.updated_at = Set(now);
            active.update(&txn).await.map_err(|error| {
                map_unique_violation(error, "activate the tenant resolution policy set")
            })?
        };
        let response = self.project_policy_set(&txn, target).await?;
        txn.commit().await?;
        Ok(response)
    }

    /// Delete a retired policy set, never the currently active routing policy.
    /// The lifecycle lock serializes activation, rule writes and removal.
    #[instrument(skip(self), fields(tenant_id = %tenant_id, policy_set_id = %policy_set_id))]
    pub async fn delete_resolution_policy_set(
        &self,
        tenant_id: Uuid,
        policy_set_id: Uuid,
    ) -> ChannelResult<ChannelResolutionPolicySetResponse> {
        if tenant_id.is_nil() || policy_set_id.is_nil() {
            return Err(ChannelError::NotFound(policy_set_id));
        }
        let txn = self.begin_lifecycle_tx(tenant_id).await?;
        let policy = Self::load_policy_for_write(&txn, tenant_id, policy_set_id).await?;
        if policy.is_active {
            return Err(ChannelError::Conflict(
                "Activate another policy set before deleting the active one".into(),
            ));
        }
        let response = self.project_policy_set(&txn, policy).await?;
        let deleted = channel_resolution_policy_set::Entity::delete_many()
            .filter(channel_resolution_policy_set::Column::Id.eq(policy_set_id))
            .filter(channel_resolution_policy_set::Column::TenantId.eq(tenant_id))
            .filter(channel_resolution_policy_set::Column::IsActive.eq(false))
            .exec(&txn)
            .await?;
        if deleted.rows_affected != 1 {
            return Err(ChannelError::NotFound(policy_set_id));
        }
        // Rules and localized names cascade; inventory consumers need a tombstone.
        translation_journal::record(&txn, tenant_id, NameKind::Policy, policy_set_id, None).await?;
        txn.commit().await?;
        Ok(response)
    }

    pub async fn get_resolution_policy_set(
        &self,
        policy_set_id: Uuid,
    ) -> ChannelResult<ChannelResolutionPolicySetResponse> {
        if policy_set_id.is_nil() {
            return Err(ChannelError::NotFound(policy_set_id));
        }
        let txn = self.begin_resolution_snapshot().await?;
        let model = channel_resolution_policy_set::Entity::find_by_id(policy_set_id)
            .one(&txn)
            .await?
            .ok_or(ChannelError::NotFound(policy_set_id))?;
        let response = self.project_policy_set(&txn, model).await?;
        txn.commit().await?;
        Ok(response)
    }

    #[instrument(skip(self), fields(tenant_id = %tenant_id, policy_set_id = %policy_set_id))]
    pub async fn get_resolution_policy_set_for_tenant(
        &self,
        tenant_id: Uuid,
        policy_set_id: Uuid,
    ) -> ChannelResult<ChannelResolutionPolicySetResponse> {
        if tenant_id.is_nil() || policy_set_id.is_nil() {
            return Err(ChannelError::NotFound(policy_set_id));
        }
        let txn = self.begin_resolution_snapshot().await?;
        let model = channel_resolution_policy_set::Entity::find_by_id(policy_set_id)
            .filter(channel_resolution_policy_set::Column::TenantId.eq(tenant_id))
            .one(&txn)
            .await?
            .ok_or(ChannelError::NotFound(policy_set_id))?;
        let response = self.project_policy_set(&txn, model).await?;
        txn.commit().await?;
        Ok(response)
    }

    async fn build_policy_set_details(
        &self,
        db: &impl ConnectionTrait,
        policy_sets: Vec<channel_resolution_policy_set::Model>,
    ) -> ChannelResult<Vec<ChannelResolutionPolicySetDetailResponse>> {
        let policy_set_ids: Vec<Uuid> =
            policy_sets.iter().map(|policy_set| policy_set.id).collect();
        let mut rules_by_set: HashMap<Uuid, Vec<ChannelResolutionRuleResponse>> = HashMap::new();
        if !policy_set_ids.is_empty() {
            let rules = channel_resolution_policy_rule::Entity::find()
                .filter(channel_resolution_policy_rule::Column::PolicySetId.is_in(policy_set_ids))
                .order_by_asc(channel_resolution_policy_rule::Column::Priority)
                .order_by_asc(channel_resolution_policy_rule::Column::CreatedAt)
                .order_by_asc(channel_resolution_policy_rule::Column::Id)
                .all(db)
                .await?;
            for rule in rules {
                let policy_set_id = rule.policy_set_id;
                let response = to_channel_resolution_rule_response(rule)?;
                rules_by_set
                    .entry(policy_set_id)
                    .or_default()
                    .push(response);
            }
        }

        let mut names = if let Some(first) = policy_sets.first() {
            let ids: Vec<_> = policy_sets.iter().map(|model| model.id).collect();
            policy_names(
                db,
                first.tenant_id,
                &ids,
                self.locale.as_ref(),
                self.name_fallback_locale.as_ref(),
            )
            .await?
        } else {
            HashMap::new()
        };
        let items = policy_sets
            .into_iter()
            .map(|policy_set| {
                let policy_set_id = policy_set.id;
                let name = names.remove(&policy_set_id);
                ChannelResolutionPolicySetDetailResponse {
                    display_name_source: Some(name_display_source(name.as_ref())),
                    translation_resource: crate::translation_target::name_translation_resource(
                        NameKind::Policy,
                        policy_set_id,
                    )
                    .ok(),
                    policy_set: to_channel_resolution_policy_set_response(
                        policy_set,
                        name.map(|name| name.value),
                    ),
                    rules: rules_by_set.remove(&policy_set_id).unwrap_or_default(),
                }
            })
            .collect();

        Ok(items)
    }

    #[instrument(skip(self), fields(policy_set_id = %policy_set_id, rule_id = %rule_id))]
    /// Trusted compatibility entry point. Request adapters must use the explicitly scoped variant.
    pub async fn remove_resolution_rule(
        &self,
        policy_set_id: Uuid,
        rule_id: Uuid,
    ) -> ChannelResult<ChannelResolutionRuleResponse> {
        let tenant_id = self
            .policy_set_tenant_for_trusted_caller(policy_set_id)
            .await?;
        self.remove_resolution_rule_for_tenant(tenant_id, policy_set_id, rule_id)
            .await
    }

    /// Tenant-scoped policy-rule write; use for every authenticated caller.
    pub async fn remove_resolution_rule_for_tenant(
        &self,
        tenant_id: Uuid,
        policy_set_id: Uuid,
        rule_id: Uuid,
    ) -> ChannelResult<ChannelResolutionRuleResponse> {
        if policy_set_id.is_nil() {
            return Err(ChannelError::NotFound(policy_set_id));
        }
        if rule_id.is_nil() {
            return Err(ChannelError::NotFound(rule_id));
        }
        let txn = self
            .begin_policy_rule_write(tenant_id, policy_set_id)
            .await?;
        let rule = Self::load_rule_for_write(&txn, policy_set_id, rule_id).await?;

        let response = to_channel_resolution_rule_response(rule)?;

        // Scope deletion to the validated parent, just like the locked read.
        let deleted = channel_resolution_policy_rule::Entity::delete_many()
            .filter(channel_resolution_policy_rule::Column::Id.eq(rule_id))
            .filter(channel_resolution_policy_rule::Column::PolicySetId.eq(policy_set_id))
            .exec(&txn)
            .await?;
        if deleted.rows_affected == 0 {
            return Err(ChannelError::NotFound(rule_id));
        }

        txn.commit().await?;
        Ok(response)
    }

    pub async fn list_active_resolution_rules(
        &self,
        tenant_id: Uuid,
    ) -> ChannelResult<Vec<StoredChannelResolutionRule>> {
        if tenant_id.is_nil() {
            return Ok(Vec::new());
        }
        self.list_active_resolution_rules_on(&self.db, tenant_id)
            .await
    }

    pub(crate) async fn list_active_resolution_rules_on(
        &self,
        db: &impl ConnectionTrait,
        tenant_id: Uuid,
    ) -> ChannelResult<Vec<StoredChannelResolutionRule>> {
        let rows = channel_resolution_policy_rule::Entity::find()
            .filter(channel_resolution_policy_rule::Column::IsActive.eq(true))
            .find_also_related(channel_resolution_policy_set::Entity)
            .filter(channel_resolution_policy_set::Column::TenantId.eq(tenant_id))
            .filter(channel_resolution_policy_set::Column::IsActive.eq(true))
            .order_by_asc(channel_resolution_policy_rule::Column::Priority)
            .order_by_asc(channel_resolution_policy_rule::Column::CreatedAt)
            .order_by_asc(channel_resolution_policy_rule::Column::Id)
            .all(db)
            .await?;

        rows.into_iter()
            .map(|(rule, maybe_policy_set)| {
                let policy_set = maybe_policy_set.ok_or_else(|| {
                    ChannelError::InvalidPolicyDefinition(format!(
                        "policy rule '{}' is missing its policy set",
                        rule.id
                    ))
                })?;
                if policy_set.schema_version != CHANNEL_RESOLUTION_POLICY_SCHEMA_VERSION {
                    return Err(ChannelError::Database(DbErr::Custom(format!(
                        "unsupported active Channel policy schema version {} for set '{}'",
                        policy_set.schema_version, policy_set.id
                    ))));
                }
                Ok(StoredChannelResolutionRule {
                    id: rule.id,
                    policy_set_id: rule.policy_set_id,
                    policy_set_slug: policy_set.slug,
                    priority: rule.priority,
                    action_channel_id: rule.action_channel_id,
                    definition: serde_json::from_value::<ChannelResolutionRuleDefinition>(
                        rule.definition,
                    )?
                    .validated_for_read()?,
                })
            })
            .collect()
    }

    async fn ensure_channel_exists(&self, channel_id: Uuid) -> ChannelResult<channel::Model> {
        if channel_id.is_nil() {
            return Err(ChannelError::NotFound(channel_id));
        }
        channel::Entity::find_by_id(channel_id)
            .one(&self.db)
            .await?
            .ok_or(ChannelError::NotFound(channel_id))
    }

    /// Call only after writing the supplied active row in this transaction.
    /// PostgreSQL's invalidation trigger already holds the generation row;
    /// SQLite already holds the write lock. Decide after that serialization
    /// point, and only update the channel row already held by the writer.
    async fn claim_missing_default_after_write(
        txn: &DatabaseTransaction,
        channel: channel::Model,
    ) -> ChannelResult<channel::Model> {
        let existing = channel::Entity::find()
            .filter(channel::Column::TenantId.eq(channel.tenant_id))
            .filter(channel::Column::IsActive.eq(true))
            .filter(channel::Column::IsDefault.eq(true))
            .select_only()
            .column(channel::Column::Id)
            .into_tuple::<Uuid>()
            .one(txn)
            .await?;
        if existing.is_some() {
            return Ok(channel);
        }

        let mut promoted: channel::ActiveModel = channel.into();
        promoted.is_default = Set(true);
        promoted
            .update(txn)
            .await
            .map_err(|error| map_unique_violation(error, "promote the tenant default channel"))
    }

    /// Acquire the successor row before writes to avoid waiting on a row
    /// held by a settings edit that is itself waiting on cache invalidation.
    async fn lock_oldest_active_successor(
        txn: &DatabaseTransaction,
        tenant_id: Uuid,
        previous_id: Uuid,
    ) -> ChannelResult<Option<channel::Model>> {
        let selection = channel::Entity::find()
            .filter(channel::Column::TenantId.eq(tenant_id))
            .filter(channel::Column::Id.ne(previous_id))
            .filter(channel::Column::IsActive.eq(true))
            .order_by_asc(channel::Column::CreatedAt)
            .order_by_asc(channel::Column::Id);
        Ok(Self::lock_channel_selection(txn, selection)
            .one(txn)
            .await?)
    }

    async fn promote_locked_channel(
        &self,
        txn: &DatabaseTransaction,
        channel: channel::Model,
        now: chrono::DateTime<chrono::FixedOffset>,
    ) -> ChannelResult<channel::Model> {
        let (tenant_id, id) = (channel.tenant_id, channel.id);
        let mut active: channel::ActiveModel = channel.into();
        active.is_default = Set(true);
        active.updated_at = Set(now);
        let promoted = active
            .update(txn)
            .await
            .map_err(|error| map_unique_violation(error, "promote the tenant default channel"))?;
        self.publish_index_refresh(txn, tenant_id, id, false)
            .await?;
        Ok(promoted)
    }

    /// Moves the tenant default pointer in one transaction.
    ///
    /// The clear step runs before the set step because the partial unique index
    /// `uq_channels_tenant_default` rejects a second default row immediately, and
    /// a single `UPDATE ... SET is_default = (id = $1)` can visit rows in an order
    /// that trips it.
    async fn replace_default_channel(
        &self,
        tenant_id: Uuid,
        channel_id: Uuid,
    ) -> ChannelResult<ChannelResponse> {
        let now = chrono::Utc::now().fixed_offset();
        let txn = self.begin_lifecycle_tx(tenant_id).await?;

        let target = Self::load_channel_for_write(&txn, tenant_id, channel_id).await?;
        if !target.is_active {
            return Err(ChannelError::InactiveChannel(channel_id));
        }
        if target.is_default {
            let response = self.project_channel(&txn, target).await?;
            txn.commit().await?;
            return Ok(response);
        }

        let previous = channel::Entity::find()
            .filter(channel::Column::TenantId.eq(tenant_id))
            .filter(channel::Column::Id.ne(channel_id))
            .filter(channel::Column::IsDefault.eq(true));
        if let Some(previous) = Self::lock_channel_selection(&txn, previous)
            .one(&txn)
            .await?
        {
            let previous_id = previous.id;
            let mut demoted: channel::ActiveModel = previous.into();
            demoted.is_default = Set(false);
            demoted.updated_at = Set(now);
            demoted.update(&txn).await?;
            self.publish_index_refresh(&txn, tenant_id, previous_id, false)
                .await?;
        }

        let promoted = self.promote_locked_channel(&txn, target, now).await?;
        // Build the mutation receipt before releasing the lifecycle fence.
        // A failed projection must roll back the default change as well.
        let response = self.project_channel(&txn, promoted).await?;
        txn.commit().await?;
        Ok(response)
    }

    fn lock_policy_selection(
        txn: &DatabaseTransaction,
        query: sea_orm::Select<channel_resolution_policy_set::Entity>,
    ) -> sea_orm::Select<channel_resolution_policy_set::Entity> {
        if txn.get_database_backend() == DbBackend::Postgres {
            query.lock_exclusive()
        } else {
            // INVARIANT: SQLite transaction uses BEGIN IMMEDIATE.
            query
        }
    }

    pub(crate) async fn load_policy_for_write(
        txn: &DatabaseTransaction,
        tenant_id: Uuid,
        policy_set_id: Uuid,
    ) -> ChannelResult<channel_resolution_policy_set::Model> {
        let query = channel_resolution_policy_set::Entity::find_by_id(policy_set_id)
            .filter(channel_resolution_policy_set::Column::TenantId.eq(tenant_id));
        Self::lock_policy_selection(txn, query)
            .one(txn)
            .await?
            .ok_or(ChannelError::NotFound(policy_set_id))
    }

    async fn lock_active_policy_set(
        txn: &DatabaseTransaction,
        tenant_id: Uuid,
    ) -> ChannelResult<Option<channel_resolution_policy_set::Model>> {
        let query = channel_resolution_policy_set::Entity::find()
            .filter(channel_resolution_policy_set::Column::TenantId.eq(tenant_id))
            .filter(channel_resolution_policy_set::Column::IsActive.eq(true));
        Ok(Self::lock_policy_selection(txn, query).one(txn).await?)
    }

    async fn demote_active_policy_set(
        txn: &DatabaseTransaction,
        previous: Option<channel_resolution_policy_set::Model>,
        now: sea_orm::prelude::DateTimeWithTimeZone,
    ) -> ChannelResult<()> {
        if let Some(previous) = previous {
            let mut demoted: channel_resolution_policy_set::ActiveModel = previous.into();
            demoted.is_active = Set(false);
            demoted.updated_at = Set(now);
            demoted.update(txn).await?;
        }
        Ok(())
    }

    /// Loads complete channel details for a set of channels.
    ///
    /// Details are assembled with three set-based queries (targets, module
    /// bindings, OAuth app bindings) instead of three queries per channel, so the
    /// admin bootstrap and the tenant channel list stay O(1) in round trips
    /// instead of 3N+1.
    async fn build_channel_details(
        &self,
        db: &impl ConnectionTrait,
        channels: Vec<channel::Model>,
    ) -> ChannelResult<Vec<ChannelDetailResponse>> {
        if channels.is_empty() {
            return Ok(Vec::new());
        }

        let channel_ids: Vec<Uuid> = channels.iter().map(|channel| channel.id).collect();
        let channel_ids_for_names = channel_ids.clone();
        let targets = channel_target::Entity::find()
            .filter(channel_target::Column::ChannelId.is_in(channel_ids.clone()))
            .order_by_desc(channel_target::Column::IsPrimary)
            .order_by_asc(channel_target::Column::CreatedAt)
            .order_by_asc(channel_target::Column::Id)
            .all(db)
            .await?;
        let module_bindings = channel_module_binding::Entity::find()
            .filter(channel_module_binding::Column::ChannelId.is_in(channel_ids.clone()))
            .order_by_asc(channel_module_binding::Column::ModuleSlug)
            .all(db)
            .await?;
        let oauth_apps = channel_oauth_app::Entity::find()
            .filter(channel_oauth_app::Column::ChannelId.is_in(channel_ids))
            .order_by_asc(channel_oauth_app::Column::CreatedAt)
            .all(db)
            .await?;

        let mut targets_by_channel: HashMap<Uuid, Vec<ChannelTargetResponse>> = HashMap::new();
        for target in targets {
            targets_by_channel
                .entry(target.channel_id)
                .or_default()
                .push(to_channel_target_response(target));
        }
        let mut modules_by_channel: HashMap<Uuid, Vec<ChannelModuleBindingResponse>> =
            HashMap::new();
        for binding in module_bindings {
            modules_by_channel
                .entry(binding.channel_id)
                .or_default()
                .push(to_channel_module_binding_response(binding));
        }
        let mut oauth_apps_by_channel: HashMap<Uuid, Vec<ChannelOauthAppResponse>> = HashMap::new();
        for binding in oauth_apps {
            oauth_apps_by_channel
                .entry(binding.channel_id)
                .or_default()
                .push(to_channel_oauth_app_response(binding));
        }

        let mut names = channel_names(
            db,
            channels[0].tenant_id,
            &channel_ids_for_names,
            self.locale.as_ref(),
            self.name_fallback_locale.as_ref(),
        )
        .await?;

        Ok(channels
            .into_iter()
            .map(|model| {
                let id = model.id;
                let name = names.remove(&id);
                ChannelDetailResponse {
                    display_name_source: Some(name_display_source(name.as_ref())),
                    translation_resource: crate::translation_target::name_translation_resource(
                        NameKind::Channel,
                        id,
                    )
                    .ok(),
                    channel: to_channel_response(model, name.map(|name| name.value)),
                    targets: targets_by_channel.remove(&id).unwrap_or_default(),
                    module_bindings: modules_by_channel.remove(&id).unwrap_or_default(),
                    oauth_apps: oauth_apps_by_channel.remove(&id).unwrap_or_default(),
                }
            })
            .collect())
    }

    async fn build_channel_detail(
        &self,
        db: &impl ConnectionTrait,
        channel_model: channel::Model,
    ) -> ChannelResult<ChannelDetailResponse> {
        let channel_id = channel_model.id;
        self.build_channel_details(db, vec![channel_model])
            .await?
            .pop()
            .ok_or(ChannelError::NotFound(channel_id))
    }

    /// Admits a Channel identity for a co-located consumer write transaction.
    /// PostgreSQL pins both FK-parent identities until commit without waiting
    /// for a competing destructive writer under the consumer's own row locks.
    /// This guarantees admission through commit, not perpetual existence.
    pub(crate) async fn resolve_channel_identity_for_write_in_tx(
        txn: &DatabaseTransaction,
        tenant_id: Uuid,
        channel_id: Option<Uuid>,
        channel_slug: Option<&str>,
    ) -> ChannelResult<Option<ChannelIdentity>> {
        let identity =
            Self::resolve_channel_identity_in_conn(txn, tenant_id, channel_id, channel_slug)
                .await?;
        let Some(identity) = identity else {
            return Ok(None);
        };
        let backend = txn.get_database_backend();
        if backend == DbBackend::Postgres {
            // Recheck the entire observed identity under lock: the original
            // nonlocking read may have raced with deletion or key movement.
            let pinned = rustok_api::storage_namespace::pin_storage_namespace(
                txn,
                tenant_id,
                rustok_api::storage_namespace::NamespaceLockWait::NoWait,
            )
            .await
            .map_err(|error| {
                if PostgresTransactionConflict::classify(backend, &error).is_some() {
                    ChannelError::Conflict(
                        "Channel identity is being modified. Retry the entire write.".into(),
                    )
                } else {
                    ChannelError::Database(error)
                }
            })?;
            if !pinned {
                return Err(ChannelError::Conflict(
                    "Channel namespace changed before write admission. Reload and retry.".into(),
                ));
            }
            txn.query_one_raw(Statement::from_sql_and_values(
                backend,
                "SELECT id FROM channels WHERE tenant_id = $1 AND id = $2 AND slug = $3 FOR KEY SHARE NOWAIT",
                [tenant_id.into(), identity.id.into(), identity.slug.clone().into()],
            )).await
            .map_err(|error| {
                if PostgresTransactionConflict::classify(backend, &error).is_some() {
                    ChannelError::Conflict(
                        "Channel identity is being modified. Retry the entire write.".into(),
                    )
                } else {
                    ChannelError::Database(error)
                }
            })?
            .ok_or_else(|| {
                ChannelError::Conflict(
                    "Channel identity changed before write admission. Reload and retry.".into(),
                )
            })?;
        }
        // SQLite cannot commit an upgrade of a read snapshot invalidated by a
        // competing writer; existing consumer transactions retain that contract.
        Ok(Some(identity))
    }

    /// Resolves a tenant-scoped channel identity (`id`, `slug`) on any database connection
    /// or transaction without exposing `channel` entities to external modules.
    pub(crate) async fn resolve_channel_identity_in_conn<C: ConnectionTrait>(
        conn: &C,
        tenant_id: Uuid,
        channel_id: Option<Uuid>,
        channel_slug: Option<&str>,
    ) -> ChannelResult<Option<ChannelIdentity>> {
        if tenant_id.is_nil() {
            return Err(ChannelError::Validation(
                "tenant_id must not be a nil UUID".to_string(),
            ));
        }
        if channel_id.is_some_and(|id| id.is_nil()) {
            return Err(ChannelError::Validation(
                "channel_id must not be a nil UUID".to_string(),
            ));
        }
        let normalized_slug = channel_slug
            .filter(|slug| !slug.trim().is_empty())
            .map(normalize_channel_slug)
            .transpose()?;
        match channel_id {
            Some(channel_id) => {
                let row = channel::Entity::find_by_id(channel_id)
                    .select_only()
                    .column(channel::Column::Id)
                    .column(channel::Column::Slug)
                    .filter(channel::Column::TenantId.eq(tenant_id))
                    .into_tuple::<(Uuid, String)>()
                    .one(conn)
                    .await?
                    .ok_or_else(|| {
                        ChannelError::Validation(
                            "channel_id must reference a channel owned by the tenant".to_string(),
                        )
                    })?;
                if let Some(slug) = normalized_slug.as_deref()
                    && slug != row.1.trim().to_ascii_lowercase()
                {
                    return Err(ChannelError::Validation(
                        "channel_id and channel_slug must reference the same tenant channel"
                            .to_string(),
                    ));
                }
                Ok(Some(ChannelIdentity {
                    id: row.0,
                    slug: row.1,
                }))
            }
            None => {
                let Some(slug) = normalized_slug else {
                    return Ok(None);
                };
                let row = channel::Entity::find()
                    .select_only()
                    .column(channel::Column::Id)
                    .column(channel::Column::Slug)
                    .filter(channel::Column::TenantId.eq(tenant_id))
                    .filter(channel::Column::Slug.eq(&slug))
                    .into_tuple::<(Uuid, String)>()
                    .one(conn)
                    .await?
                    .ok_or_else(|| {
                        ChannelError::Validation(
                            "channel_slug must reference a channel owned by the tenant".to_string(),
                        )
                    })?;
                Ok(Some(ChannelIdentity {
                    id: row.0,
                    slug: row.1,
                }))
            }
        }
    }
}

async fn tenant_default_locale(
    db: &impl ConnectionTrait,
    tenant_id: Uuid,
) -> ChannelResult<TenantLocale> {
    let locale = rustok_api::storage_namespace::read_namespace_default_locale_on(db, tenant_id)
        .await?
        .ok_or_else(|| ChannelError::Validation("Channel namespace does not exist".to_string()))?;
    TenantLocale::new(&locale).map_err(|error| ChannelError::Validation(error.to_string()))
}

struct LocalizedName {
    locale: String,
    value: String,
}

fn name_display_source(name: Option<&LocalizedName>) -> ChannelNameDisplaySource {
    match name {
        Some(name) => ChannelNameDisplaySource::Translation {
            locale: name.locale.clone(),
        },
        None => ChannelNameDisplaySource::Slug,
    }
}

async fn localized_names(
    db: &impl ConnectionTrait,
    tenant_id: Uuid,
    requested: Option<&RuntimeLocale>,
    fallback: Option<&TenantLocale>,
    translations: Vec<(Uuid, String, String)>,
) -> ChannelResult<HashMap<Uuid, LocalizedName>> {
    let mut by_owner: HashMap<Uuid, Vec<(String, String)>> = HashMap::new();
    for (id, locale, value) in translations {
        if let Ok(locale) = RuntimeLocale::new(&locale) {
            by_owner
                .entry(id)
                .or_default()
                .push((locale.into_inner(), value));
        }
    }
    if by_owner.is_empty() {
        return Ok(HashMap::new());
    }
    let fallback = match fallback {
        Some(locale) => locale.clone(),
        None => tenant_default_locale(db, tenant_id).await?,
    };
    let requested = requested.map_or(fallback.as_str(), RuntimeLocale::as_str);
    Ok(by_owner
        .into_iter()
        .filter_map(|(id, names)| {
            resolve_by_locale_with_fallback(
                &names,
                requested,
                Some(fallback.as_str()),
                |(locale, _)| locale,
            )
            .item
            .map(|(locale, name)| {
                (
                    id,
                    LocalizedName {
                        locale: locale.clone(),
                        value: name.clone(),
                    },
                )
            })
        })
        .collect())
}

async fn channel_names(
    db: &impl ConnectionTrait,
    tenant_id: Uuid,
    ids: &[Uuid],
    requested: Option<&RuntimeLocale>,
    fallback: Option<&TenantLocale>,
) -> ChannelResult<HashMap<Uuid, LocalizedName>> {
    let mut translations = Vec::new();
    for ids in ids.chunks(250) {
        use channel_translation::Column;
        translations.extend(
            channel_translation::Entity::find()
                .select_only()
                .columns([Column::ChannelId, Column::Locale, Column::Name])
                .filter(Column::TenantId.eq(tenant_id))
                .filter(Column::ChannelId.is_in(ids.iter().copied()))
                .into_tuple::<(Uuid, String, String)>()
                .all(db)
                .await?,
        );
    }
    localized_names(db, tenant_id, requested, fallback, translations).await
}

async fn policy_names(
    db: &impl ConnectionTrait,
    tenant_id: Uuid,
    ids: &[Uuid],
    requested: Option<&RuntimeLocale>,
    fallback: Option<&TenantLocale>,
) -> ChannelResult<HashMap<Uuid, LocalizedName>> {
    let mut translations = Vec::new();
    for ids in ids.chunks(250) {
        use policy_translation::Column;
        translations.extend(
            policy_translation::Entity::find()
                .select_only()
                .columns([Column::PolicySetId, Column::Locale, Column::Name])
                .filter(Column::TenantId.eq(tenant_id))
                .filter(Column::PolicySetId.is_in(ids.iter().copied()))
                .into_tuple::<(Uuid, String, String)>()
                .all(db)
                .await?,
        );
    }
    localized_names(db, tenant_id, requested, fallback, translations).await
}

fn check_expected_name_locale(actual: &RuntimeLocale, expected: Option<&str>) -> ChannelResult<()> {
    if let Some(expected) = expected {
        let expected = RuntimeLocale::new(expected)
            .map_err(|error| ChannelError::Validation(error.to_string()))?;
        if &expected != actual {
            return Err(ChannelError::stale_name_edit());
        }
    }
    Ok(())
}

async fn current_name_for_edit(
    txn: &DatabaseTransaction,
    tenant: Uuid,
    kind: NameKind,
    id: Uuid,
    locale: &RuntimeLocale,
    edit: Option<&ChannelNameEdit>,
) -> ChannelResult<Option<String>> {
    check_expected_name_locale(locale, edit.map(|edit| edit.locale.as_str()))?;
    let row = translation_journal::exact_names(txn, tenant, kind, &[id], locale.as_str())
        .await?
        .pop();
    if let Some(edit) = edit
        && edit.revision.as_deref() != row.as_ref().map(|(_, _, revision)| revision.as_str())
    {
        return Err(ChannelError::stale_name_edit());
    }
    Ok(row.map(|(_, name, _)| name))
}

pub(crate) async fn set_channel_name(
    db: &DatabaseTransaction,
    tenant_id: Uuid,
    channel_id: Uuid,
    locale: &RuntimeLocale,
    name: String,
) -> ChannelResult<()> {
    use channel_translation::Column;
    channel_translation::Entity::insert(channel_translation::ActiveModel {
        tenant_id: Set(tenant_id),
        channel_id: Set(channel_id),
        locale: Set(locale.as_str().to_string()),
        name: Set(name),
    })
    .on_conflict(
        OnConflict::columns([Column::TenantId, Column::ChannelId, Column::Locale])
            .update_column(Column::Name)
            .to_owned(),
    )
    .exec_without_returning(db)
    .await?;
    translation_journal::record(
        db,
        tenant_id,
        NameKind::Channel,
        channel_id,
        Some(locale.as_str()),
    )
    .await?;
    Ok(())
}

pub(crate) async fn set_policy_name(
    db: &DatabaseTransaction,
    tenant_id: Uuid,
    policy_set_id: Uuid,
    locale: &RuntimeLocale,
    name: String,
) -> ChannelResult<()> {
    use policy_translation::Column;
    policy_translation::Entity::insert(policy_translation::ActiveModel {
        tenant_id: Set(tenant_id),
        policy_set_id: Set(policy_set_id),
        locale: Set(locale.as_str().to_string()),
        name: Set(name),
    })
    .on_conflict(
        OnConflict::columns([Column::TenantId, Column::PolicySetId, Column::Locale])
            .update_column(Column::Name)
            .to_owned(),
    )
    .exec_without_returning(db)
    .await?;
    translation_journal::record(
        db,
        tenant_id,
        NameKind::Policy,
        policy_set_id,
        Some(locale.as_str()),
    )
    .await?;
    Ok(())
}

fn to_channel_response(model: channel::Model, name: Option<String>) -> ChannelResponse {
    ChannelResponse {
        id: model.id,
        tenant_id: model.tenant_id,
        name: name.unwrap_or_else(|| model.slug.clone()),
        slug: model.slug,
        is_active: model.is_active,
        is_default: model.is_default,
        status: crate::ChannelStatus::from_is_active(model.is_active),
        settings: model.settings,
        created_at: model.created_at.into(),
        updated_at: model.updated_at.into(),
    }
}

fn to_channel_target_response(model: channel_target::Model) -> ChannelTargetResponse {
    ChannelTargetResponse {
        id: model.id,
        channel_id: model.channel_id,
        target_type: model.target_type,
        value: model.value,
        is_primary: model.is_primary,
        settings: model.settings,
        created_at: model.created_at.into(),
        updated_at: model.updated_at.into(),
    }
}

fn to_channel_module_binding_response(
    model: channel_module_binding::Model,
) -> ChannelModuleBindingResponse {
    ChannelModuleBindingResponse {
        id: model.id,
        channel_id: model.channel_id,
        module_slug: model.module_slug,
        is_enabled: model.is_enabled,
        settings: model.settings,
        created_at: model.created_at.into(),
        updated_at: model.updated_at.into(),
    }
}

fn to_channel_oauth_app_response(model: channel_oauth_app::Model) -> ChannelOauthAppResponse {
    ChannelOauthAppResponse {
        id: model.id,
        channel_id: model.channel_id,
        oauth_app_id: model.oauth_app_id,
        role: model.role,
        created_at: model.created_at.into(),
    }
}

fn to_channel_resolution_policy_set_response(
    model: channel_resolution_policy_set::Model,
    name: Option<String>,
) -> ChannelResolutionPolicySetResponse {
    ChannelResolutionPolicySetResponse {
        id: model.id,
        tenant_id: model.tenant_id,
        name: name.unwrap_or_else(|| model.slug.clone()),
        slug: model.slug,
        schema_version: model.schema_version,
        is_active: model.is_active,
        created_at: model.created_at.into(),
        updated_at: model.updated_at.into(),
    }
}

fn to_channel_resolution_rule_response(
    model: channel_resolution_policy_rule::Model,
) -> ChannelResult<ChannelResolutionRuleResponse> {
    Ok(ChannelResolutionRuleResponse {
        id: model.id,
        policy_set_id: model.policy_set_id,
        priority: model.priority,
        is_active: model.is_active,
        action_channel_id: model.action_channel_id,
        definition: serde_json::from_value::<ChannelResolutionRuleDefinition>(model.definition)?
            .validated_for_read()?,
        created_at: model.created_at.into(),
        updated_at: model.updated_at.into(),
    })
}

/// Clears the per-channel primary target flag inside the caller's transaction.
///
/// `uq_channel_targets_channel_primary` allows only one primary target per
/// channel, so the previous primary must be demoted in the same transaction that
/// promotes the new one.
async fn clear_primary_target(
    txn: &DatabaseTransaction,
    channel_id: Uuid,
    keep_target_id: Option<Uuid>,
    now: sea_orm::prelude::DateTimeWithTimeZone,
) -> ChannelResult<()> {
    let mut update = channel_target::Entity::update_many()
        .col_expr(channel_target::Column::IsPrimary, Expr::value(false))
        .col_expr(channel_target::Column::UpdatedAt, Expr::value(now))
        .filter(channel_target::Column::ChannelId.eq(channel_id))
        .filter(channel_target::Column::IsPrimary.eq(true));
    if let Some(keep_target_id) = keep_target_id {
        update = update.filter(channel_target::Column::Id.ne(keep_target_id));
    }
    update.exec(txn).await?;
    Ok(())
}

/// Normalize and validate a channel slug.
///
/// The channel slug is immutable and is the identity consumers persist, so the
/// owner validates it in exactly one place.
fn require_supported_policy_schema(
    policy_set: &channel_resolution_policy_set::Model,
) -> ChannelResult<()> {
    if policy_set.schema_version != CHANNEL_RESOLUTION_POLICY_SCHEMA_VERSION {
        return Err(ChannelError::InvalidPolicyOperation(format!(
            "unsupported policy schema version {}",
            policy_set.schema_version
        )));
    }
    Ok(())
}

fn normalize_module_slug(raw: &str) -> ChannelResult<String> {
    let slug = raw.trim().to_ascii_lowercase();
    if slug.is_empty() {
        return Err(ChannelError::Validation(
            "module_slug must not be empty".into(),
        ));
    }
    if slug.contains('\0') {
        return Err(ChannelError::Validation(
            "module_slug must not contain a NUL character".into(),
        ));
    }
    if slug.chars().count() > CHANNEL_MODULE_SLUG_MAX_CHARS {
        return Err(ChannelError::Validation(format!(
            "module_slug must not exceed {CHANNEL_MODULE_SLUG_MAX_CHARS} characters"
        )));
    }
    Ok(slug)
}

pub(crate) fn normalize_channel_slug(raw: &str) -> ChannelResult<String> {
    let slug = raw.trim().to_ascii_lowercase();
    if slug.is_empty() {
        return Err(ChannelError::Validation(
            "channel slug must not be empty".to_string(),
        ));
    }
    if slug.contains('\0') {
        return Err(ChannelError::Validation(
            "channel slug must not contain a NUL character".into(),
        ));
    }
    if slug.chars().count() > CHANNEL_SLUG_MAX_CHARS {
        return Err(ChannelError::Validation(format!(
            "channel slug must not exceed {CHANNEL_SLUG_MAX_CHARS} characters"
        )));
    }
    Ok(slug)
}

/// Validates the shape of an open-ended Channel-owned `settings` bag.
///
/// Channel settings carry module-owned values, so the owner does not validate
/// their content, but every consumer reads the field as a JSON object: an array
/// or a bare scalar would only fail later, at read time, in whichever module
/// happened to fetch the channel first. The size bound keeps a single JSONB
/// document from becoming an unbounded write.
fn normalize_channel_settings(settings: serde_json::Value) -> ChannelResult<serde_json::Value> {
    if !settings.is_object() {
        return Err(ChannelError::Validation(
            "channel settings must be a JSON object".to_string(),
        ));
    }
    let size = serde_json::to_vec(&settings)?.len();
    if size > CHANNEL_SETTINGS_MAX_BYTES {
        return Err(ChannelError::Validation(format!(
            "channel settings must not exceed {CHANNEL_SETTINGS_MAX_BYTES} bytes"
        )));
    }
    // PostgreSQL jsonb rejects U+0000 in object keys and string values,
    // although SQLite and serde_json accept it. Check decoded strings rather
    // than searching serialized escapes (a literal "\\u0000" is valid text).
    let mut pending = vec![&settings];
    while let Some(value) = pending.pop() {
        match value {
            serde_json::Value::String(value) if value.contains('\0') => {
                return Err(ChannelError::Validation(
                    "channel settings must not contain a NUL character".into(),
                ));
            }
            serde_json::Value::Object(object) => {
                if object.keys().any(|key| key.contains('\0')) {
                    return Err(ChannelError::Validation(
                        "channel settings must not contain a NUL character".into(),
                    ));
                }
                pending.extend(object.values());
            }
            serde_json::Value::Array(array) => pending.extend(array),
            _ => {}
        }
    }
    Ok(settings)
}

pub(crate) fn normalize_policy_set_name(name: &str) -> ChannelResult<String> {
    let name = name.trim().to_string();
    if name.is_empty() {
        return Err(ChannelError::Validation(
            "policy set name must not be empty".to_string(),
        ));
    }
    if name.contains('\0') {
        return Err(ChannelError::Validation(
            "policy set name must not contain a NUL character".into(),
        ));
    }
    if name.chars().count() > CHANNEL_NAME_MAX_CHARS {
        return Err(ChannelError::Validation(format!(
            "policy set name must not exceed {CHANNEL_NAME_MAX_CHARS} characters"
        )));
    }
    Ok(name)
}

pub(crate) fn normalize_channel_name(raw: &str) -> ChannelResult<String> {
    let name = raw.trim().to_string();
    if name.is_empty() {
        return Err(ChannelError::Validation(
            "channel name must not be empty".to_string(),
        ));
    }
    if name.contains('\0') {
        return Err(ChannelError::Validation(
            "channel name must not contain a NUL character".into(),
        ));
    }
    if name.chars().count() > CHANNEL_NAME_MAX_CHARS {
        return Err(ChannelError::Validation(format!(
            "channel name must not exceed {CHANNEL_NAME_MAX_CHARS} characters"
        )));
    }
    Ok(name)
}

/// Detects a database unique-constraint violation.
///
/// PostgreSQL reports SQLSTATE `23505`, SQLite reports
/// `UNIQUE constraint failed`, and sea-orm surfaces both as an opaque
/// `DbErr::Exec`/`DbErr::Query`, so the classification has to inspect the message.
fn is_unique_violation(error: &DbErr) -> bool {
    let message = error.to_string().to_ascii_lowercase();
    message.contains("23505")
        || message.contains("unique constraint")
        || message.contains("duplicate key value")
        || message.contains("unique_violation")
}

fn is_channel_slug_conflict(error: &DbErr) -> bool {
    let message = error.to_string().to_ascii_lowercase();
    message.contains("idx_channels_tenant_slug")
        || (message.contains("slug") && message.contains("channels"))
}

fn is_policy_set_slug_conflict(error: &DbErr) -> bool {
    let message = error.to_string().to_ascii_lowercase();
    message.contains("idx_channel_resolution_policy_sets_tenant_slug")
        || message.contains("channel_resolution_policy_sets.slug")
}

/// Classifies a unique violation on a target write by inspecting the state the
/// write collided with instead of matching index names in the driver message.
///
/// Web hosts are exclusive within the tenant; other identities are exclusive
/// only within the channel. The primary slot is independently unique.
/// PostgreSQL names indexes while SQLite names columns: classify from state.
async fn classify_target_conflict(
    db: &DatabaseConnection,
    tenant_id: Uuid,
    channel_id: Uuid,
    target_type: ChannelTargetType,
    target_value: &str,
    updated_target_id: Option<Uuid>,
    requested_primary: bool,
) -> ChannelError {
    let mut claim = channel_target::Entity::find()
        .filter(channel_target::Column::TenantId.eq(tenant_id))
        .filter(channel_target::Column::TargetType.eq(target_type.as_str()))
        .filter(channel_target::Column::Value.eq(target_value));
    if target_type != ChannelTargetType::WebDomain {
        claim = claim.filter(channel_target::Column::ChannelId.eq(channel_id));
    }
    if let Some(target_id) = updated_target_id {
        claim = claim.filter(channel_target::Column::Id.ne(target_id));
    }
    match claim.one(db).await {
        Ok(Some(_)) => {
            ChannelError::TargetAlreadyExists(
                target_type.as_str().to_string(),
                target_value.to_string(),
            )
        }
        Ok(_) if requested_primary => ChannelError::Conflict(
            "promote target to primary: a concurrent write won the primary slot; retry the operation"
                .to_string(),
        ),
        Ok(_) => ChannelError::Conflict(
            "write channel target: a concurrent write won the race; retry the operation".to_string(),
        ),
        Err(error) => ChannelError::Database(error),
    }
}

/// Maps an unexpected unique violation on an invariant write to a retryable
/// conflict instead of leaking a `500` for a race the caller can repeat.
fn map_unique_violation(error: DbErr, operation: &str) -> ChannelError {
    if is_unique_violation(&error) {
        ChannelError::Conflict(format!(
            "could not {operation}: a concurrent write won the race; retry the operation"
        ))
    } else {
        ChannelError::Database(error)
    }
}

/// Normalize a target value, rejecting anything the `channel_targets.value`
/// column cannot store.
///
/// Only the web-domain branch is bounded by hostname rules; every other target
/// type (mobile app, API client, embedded, external) is free-form text that went
/// straight into a `varchar(500)` column, so an over-long value surfaced as a
/// database error instead of a rejected input.
pub(crate) fn normalize_target_value(target_type: ChannelTargetType, raw: &str) -> Option<String> {
    target_type.normalize_value(raw).filter(|value| {
        !value.contains('\0') && value.chars().count() <= CHANNEL_TARGET_VALUE_MAX_CHARS
    })
}

fn validate_rule_permutation(expected: &[Uuid], desired: &[Uuid]) -> ChannelResult<()> {
    if expected.is_empty() || expected.len() != desired.len() {
        return Err(ChannelError::InvalidPolicyOperation(
            "expected_rule_ids and rule_ids must have the same nonzero length".into(),
        ));
    }
    let ids = |values: &[Uuid]| values.iter().copied().collect::<HashSet<_>>();
    let expected_ids = ids(expected);
    let desired_ids = ids(desired);
    if expected_ids.contains(&Uuid::nil())
        || expected_ids.len() != expected.len()
        || expected_ids != desired_ids
    {
        return Err(ChannelError::InvalidPolicyOperation(
            "expected_rule_ids and rule_ids must list the same non-nil rules exactly once".into(),
        ));
    }
    Ok(())
}

fn target_edit_state(row: &channel_target::Model) -> TargetEditState {
    TargetEditState {
        id: row.id,
        target_type: row.target_type.clone(),
        value: row.value.clone(),
        is_primary: row.is_primary,
        settings: row.settings.clone(),
    }
}

fn require_binding_expectation<T: PartialEq>(
    expected: BindingExpectation<T>,
    current: Option<(Uuid, T)>,
) -> ChannelResult<()> {
    let matches = match (expected, current) {
        (BindingExpectation::Missing, None) => true,
        (BindingExpectation::Existing { id, value }, Some((current_id, current_value))) => {
            id == current_id && value == current_value
        }
        _ => false,
    };
    if matches {
        Ok(())
    } else {
        Err(ChannelError::stale_binding_edit())
    }
}

fn require_rule_field<T: PartialEq>(
    field: &'static str,
    current: &T,
    expected: &T,
) -> ChannelResult<()> {
    if current != expected {
        return Err(ChannelError::stale_rule_field(field));
    }
    Ok(())
}

fn apply_rule_text_edit(
    field: &'static str,
    current: Option<&str>,
    edit: ChannelRuleFieldEdit<String>,
) -> ChannelResult<Option<String>> {
    require_rule_field(field, &current.unwrap_or_default(), &edit.expected.trim())?;
    Ok(normalize_optional_patch_text(edit.value))
}

fn parse_optional_rule_oauth_app(raw: String) -> ChannelResult<Option<Uuid>> {
    normalize_optional_patch_text(raw)
        .map(|value| {
            let parsed = Uuid::parse_str(&value).map_err(|error| {
                ChannelError::InvalidPolicyDefinition(format!(
                    "oauth_app_id must be a valid UUID: {error}"
                ))
            })?;
            if parsed.is_nil() {
                return Err(ChannelError::InvalidPolicyDefinition(
                    "oauth_app_id must not be a nil UUID".into(),
                ));
            }
            Ok(parsed)
        })
        .transpose()
}

fn normalize_optional_patch_text(raw: String) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        None
    } else {
        Some(trimmed.to_string())
    }
}

fn parse_target_surface(raw: &str) -> ChannelResult<TargetSurface> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "http" => Ok(TargetSurface::Http),
        other => Err(ChannelError::InvalidPolicyDefinition(format!(
            "unsupported surface `{other}`; only `http` is currently supported"
        ))),
    }
}

#[cfg(test)]
mod tests {
    use super::ChannelService;
    use crate::dto::{
        BindChannelOauthAppInput, ChannelRuleFieldEdit, CreateChannelInput,
        CreateChannelResolutionPolicySetInput, CreateChannelResolutionRuleInput,
        CreateChannelTargetInput, ReorderChannelResolutionRulesInput,
        UpdateChannelResolutionRuleInput, UpdateChannelTargetInput,
    };
    use crate::{
        ChannelBootstrapRequest, ChannelError, ChannelResolutionRuleDefinition, ResolutionAction,
        ResolutionPredicate,
    };
    use crate::{entities::channel_resolution_policy_rule, migrations};
    use rustok_test_utils::setup_test_db;
    use sea_orm::{ConnectionTrait, DatabaseConnection, EntityTrait, Statement};
    use sea_orm_migration::SchemaManager;
    use uuid::Uuid;

    async fn setup_channel_db() -> DatabaseConnection {
        let db = setup_test_db().await;
        db.execute_raw(Statement::from_string(
            db.get_database_backend(),
            r#"
            CREATE TABLE tenants (
                id TEXT PRIMARY KEY NOT NULL,
                name TEXT NOT NULL,
                slug TEXT NOT NULL UNIQUE,
                domain TEXT NULL UNIQUE,
                settings TEXT NOT NULL DEFAULT '{}',
                default_locale TEXT NOT NULL DEFAULT 'en',
                is_active BOOLEAN NOT NULL DEFAULT 1,
                created_at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP,
                updated_at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP
            )
            "#,
        ))
        .await
        .expect("tenants table should exist for channel foreign keys");
        db.execute_raw(Statement::from_string(
            db.get_database_backend(),
            r#"
            CREATE TABLE oauth_apps (
                id TEXT PRIMARY KEY NOT NULL,
                tenant_id TEXT NOT NULL,
                name TEXT NOT NULL,
                slug TEXT NOT NULL,
                app_type TEXT NOT NULL DEFAULT 'machine',
                is_active BOOLEAN NOT NULL DEFAULT 1,
                revoked_at TEXT NULL,
                created_at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP,
                updated_at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP
            )
            "#,
        ))
        .await
        .expect("oauth_apps table should exist for channel foreign keys");
        let manager = SchemaManager::new(&db);
        for migration in migrations::migrations()
            .into_iter()
            .take_while(|migration| {
                migration.name() != crate::migrations::MODULE_BINDING_RETIREMENT_MIGRATION
            })
        {
            migration
                .up(&manager)
                .await
                .expect("channel migration should apply");
        }
        db
    }

    async fn seed_tenant(db: &DatabaseConnection, tenant_id: Uuid, slug: &str) {
        db.execute_raw(Statement::from_sql_and_values(
            db.get_database_backend(),
            "INSERT INTO tenants (id, name, slug, settings, default_locale, is_active, created_at, updated_at) VALUES (?, ?, ?, ?, ?, ?, CURRENT_TIMESTAMP, CURRENT_TIMESTAMP)",
            [
                tenant_id.into(),
                format!("{slug} tenant").into(),
                slug.to_string().into(),
                "{}".to_string().into(),
                "en".to_string().into(),
                true.into(),
            ],
        ))
        .await
        .expect("tenant should be inserted");
    }

    async fn create_channel(service: &ChannelService, tenant_id: Uuid, slug: &str) -> Uuid {
        service
            .create_channel(CreateChannelInput {
                tenant_id,
                slug: slug.to_string(),
                name: slug.to_string(),
                settings: None,
            })
            .await
            .expect("channel should be created")
            .id
    }

    #[tokio::test]
    async fn first_channel_becomes_explicit_default() {
        let db = setup_channel_db().await;
        let tenant_id = Uuid::new_v4();
        seed_tenant(&db, tenant_id, "tenant").await;
        let service = ChannelService::new(db);

        let first_channel_id = create_channel(&service, tenant_id, "web").await;
        let second_channel_id = create_channel(&service, tenant_id, "blog").await;

        let first = service
            .get_channel(first_channel_id)
            .await
            .expect("first channel should load");
        let second = service
            .get_channel(second_channel_id)
            .await
            .expect("second channel should load");
        let default = service
            .get_default_channel(tenant_id)
            .await
            .expect("default channel should load")
            .expect("default channel should exist");

        assert!(first.is_default, "first channel should become default");
        assert!(
            !second.is_default,
            "subsequent channels must not auto-steal default"
        );
        assert_eq!(default.channel.id, first_channel_id);
    }

    #[tokio::test]
    async fn set_default_channel_reassigns_tenant_default() {
        let db = setup_channel_db().await;
        let tenant_id = Uuid::new_v4();
        seed_tenant(&db, tenant_id, "tenant").await;
        let service = ChannelService::new(db);

        let first_channel_id = create_channel(&service, tenant_id, "web").await;
        let second_channel_id = create_channel(&service, tenant_id, "blog").await;

        let updated = service
            .set_default_channel(second_channel_id)
            .await
            .expect("default channel should be reassigned");
        let first = service
            .get_channel(first_channel_id)
            .await
            .expect("first channel should load");
        let second = service
            .get_channel(second_channel_id)
            .await
            .expect("second channel should load");
        let (listed, _) = service
            .list_channel_details_page(tenant_id, 1, 20, true)
            .await
            .expect("channel list should load");
        let default = service
            .get_default_channel(tenant_id)
            .await
            .expect("default channel should load")
            .expect("default channel should exist");

        assert_eq!(updated.id, second_channel_id);
        assert!(updated.is_default);
        assert!(!first.is_default, "old default must be cleared");
        assert!(second.is_default, "new default must be marked");
        assert_eq!(listed[0].channel.id, second_channel_id);
        assert_eq!(default.channel.id, second_channel_id);
    }

    #[tokio::test]
    async fn default_change_rolls_back_if_response_projection_fails() {
        let db = setup_channel_db().await;
        let tenant_id = Uuid::new_v4();
        seed_tenant(&db, tenant_id, "default-rollback").await;
        let service = ChannelService::new(db.clone());
        let first = create_channel(&service, tenant_id, "first").await;
        let second = create_channel(&service, tenant_id, "second").await;
        let generation = crate::read_resolution_invalidation_generation(&db)
            .await
            .unwrap();

        // The mutation itself does not need localized names; its response does.
        // A missing projection source must not leave a committed default switch.
        db.execute_unprepared(
            "ALTER TABLE channel_translations RENAME TO unavailable_channel_translations",
        )
        .await
        .unwrap();
        assert!(
            service
                .set_default_channel_for_tenant(tenant_id, second)
                .await
                .is_err()
        );
        assert!(service.set_default_channel(second).await.is_err());
        db.execute_unprepared(
            "ALTER TABLE unavailable_channel_translations RENAME TO channel_translations",
        )
        .await
        .unwrap();

        assert_eq!(
            service
                .get_default_channel(tenant_id)
                .await
                .unwrap()
                .unwrap()
                .channel
                .id,
            first
        );
        assert!(
            !service
                .get_channel_for_tenant(tenant_id, second)
                .await
                .unwrap()
                .is_default
        );
        assert_eq!(
            crate::read_resolution_invalidation_generation(&db)
                .await
                .unwrap(),
            generation
        );
        let promoted = service
            .set_default_channel_for_tenant(tenant_id, second)
            .await
            .unwrap();
        assert!(promoted.is_default);
        assert_eq!(promoted.id, second);
        let generation = crate::read_resolution_invalidation_generation(&db)
            .await
            .unwrap();
        assert_eq!(service.set_default_channel(second).await.unwrap(), promoted);
        assert_eq!(
            crate::read_resolution_invalidation_generation(&db)
                .await
                .unwrap(),
            generation
        );
    }

    #[tokio::test]
    async fn rejects_nul_in_channel_storage_values_before_mutation() {
        use serde_json::json;

        let db = setup_channel_db().await;
        let tenant_id = Uuid::new_v4();
        seed_tenant(&db, tenant_id, "nul-validation").await;
        let service = ChannelService::new(db.clone());
        let channel_id = create_channel(&service, tenant_id, "web").await;
        let app_id = seed_oauth_app(&db, tenant_id, "app").await;
        let generation = crate::read_resolution_invalidation_generation(&db)
            .await
            .unwrap();
        for (slug, name, settings) in [
            ("bad\0slug", "Name", None),
            ("other", "Bad\0name", None),
            ("other", "Name", Some(json!({"nested": ["bad\0value"]}))),
            ("other", "Name", Some(json!({"nested": {"bad\0key": true}}))),
        ] {
            assert!(matches!(
                service
                    .create_channel(CreateChannelInput {
                        tenant_id,
                        slug: slug.into(),
                        name: name.into(),
                        settings,
                    })
                    .await,
                Err(ChannelError::Validation(_))
            ));
        }
        for (slug, name) in [("bad\0slug", "Name"), ("policy", "Bad\0name")] {
            assert!(matches!(
                service
                    .create_resolution_policy_set(CreateChannelResolutionPolicySetInput {
                        tenant_id,
                        slug: slug.into(),
                        name: name.into(),
                        is_active: true,
                    })
                    .await,
                Err(ChannelError::Validation(_))
            ));
        }
        assert!(matches!(
            service
                .bind_module(
                    channel_id,
                    crate::dto::BindChannelModuleInput {
                        module_slug: "bad\0module".into(),
                        is_enabled: true,
                        settings: None,
                    }
                )
                .await,
            Err(ChannelError::Validation(_))
        ));
        assert!(matches!(
            service
                .bind_oauth_app(
                    channel_id,
                    BindChannelOauthAppInput {
                        oauth_app_id: app_id,
                        role: Some("bad\0role".into()),
                    }
                )
                .await,
            Err(ChannelError::Validation(_))
        ));
        assert!(matches!(
            service
                .add_target(
                    channel_id,
                    CreateChannelTargetInput {
                        target_type: "mobile_app".into(),
                        value: "bad\0target".into(),
                        is_primary: false,
                        settings: None,
                    }
                )
                .await,
            Err(ChannelError::InvalidTargetValue(_))
        ));
        assert!(
            service
                .get_channel_by_slug(tenant_id, "web\0")
                .await
                .unwrap()
                .is_none()
        );
        assert!(matches!(
            ChannelService::resolve_channel_identity_in_conn(&db, tenant_id, None, Some("web\0"))
                .await,
            Err(ChannelError::Validation(_))
        ));
        assert_eq!(
            crate::read_resolution_invalidation_generation(&db)
                .await
                .unwrap(),
            generation
        );

        // A literal escape is not a NUL character and remains valid JSON.
        let settings = json!({"value": "\\u0000"});
        let channel = service
            .create_channel(CreateChannelInput {
                tenant_id,
                slug: "literal-escape".into(),
                name: "Valid".into(),
                settings: Some(settings.clone()),
            })
            .await
            .unwrap();
        assert_eq!(channel.settings, settings);
    }

    #[tokio::test]
    async fn rejects_slug_beyond_the_column_width_and_counts_characters() {
        let db = setup_channel_db().await;
        let tenant_id = Uuid::new_v4();
        seed_tenant(&db, tenant_id, "limits").await;
        let service = ChannelService::new(db);

        // `channels.slug` is varchar(100): 101 characters must be rejected here
        // rather than reaching the insert and failing as a database error.
        let error = service
            .create_channel(CreateChannelInput {
                tenant_id,
                slug: "a".repeat(101),
                name: "Too long".to_string(),
                settings: None,
            })
            .await
            .expect_err("a slug beyond the column width must be rejected");
        assert!(matches!(error, ChannelError::Validation(_)), "{error:?}");

        // Exactly at the limit is accepted: the check must not be off by one.
        service
            .create_channel(CreateChannelInput {
                tenant_id,
                slug: "a".repeat(100),
                name: "At limit".to_string(),
                settings: None,
            })
            .await
            .expect("a slug of exactly 100 characters must be accepted");

        // Channel translation names are varchar(255) counted in characters, so a 200-char
        // Cyrillic name (400 bytes) is valid and must not be rejected on byte
        // length alone.
        let multi_byte_name = "я".repeat(200);
        assert_eq!(
            multi_byte_name.len(),
            400,
            "test premise: two bytes per Cyrillic character"
        );
        service
            .create_channel(CreateChannelInput {
                tenant_id,
                slug: "cyrillic".to_string(),
                name: multi_byte_name,
                settings: None,
            })
            .await
            .expect("a 200-character multi-byte name must be accepted");

        // One character past the name width is still rejected.
        let error = service
            .create_channel(CreateChannelInput {
                tenant_id,
                slug: "too-many-chars".to_string(),
                name: "я".repeat(256),
                settings: None,
            })
            .await
            .expect_err("a name beyond 255 characters must be rejected");
        assert!(matches!(error, ChannelError::Validation(_)), "{error:?}");
    }

    #[tokio::test]
    async fn rejects_unknown_target_type() {
        let db = setup_channel_db().await;
        let tenant_id = Uuid::new_v4();
        seed_tenant(&db, tenant_id, "tenant").await;
        let service = ChannelService::new(db);
        let channel_id = create_channel(&service, tenant_id, "web").await;

        let error = service
            .add_target(
                channel_id,
                CreateChannelTargetInput {
                    target_type: "desktop_app".to_string(),
                    value: "desktop".to_string(),
                    is_primary: true,
                    settings: None,
                },
            )
            .await
            .expect_err("unknown target type must be rejected");

        assert!(matches!(error, ChannelError::InvalidTargetType(_)));
    }

    #[tokio::test]
    async fn normalizes_web_domain_and_ignores_non_web_targets_for_host_lookup() {
        let db = setup_channel_db().await;
        let tenant_id = Uuid::new_v4();
        seed_tenant(&db, tenant_id, "tenant").await;
        let service = ChannelService::new(db);
        let web_channel_id = create_channel(&service, tenant_id, "web").await;
        let mobile_channel_id = create_channel(&service, tenant_id, "mobile").await;

        service
            .add_target(
                web_channel_id,
                CreateChannelTargetInput {
                    target_type: "web_domain".to_string(),
                    value: " https://Example.TEST:443/ ".to_string(),
                    is_primary: true,
                    settings: None,
                },
            )
            .await
            .expect("web target should be accepted");

        service
            .add_target(
                mobile_channel_id,
                CreateChannelTargetInput {
                    target_type: "mobile_app".to_string(),
                    value: "example.test".to_string(),
                    is_primary: true,
                    settings: None,
                },
            )
            .await
            .expect("mobile target should be accepted");

        let detail = service
            .get_channel_by_host_target_value(tenant_id, "example.test")
            .await
            .expect("host lookup should succeed")
            .expect("web channel must be resolved");

        assert_eq!(detail.channel.id, web_channel_id);
        assert_eq!(detail.targets[0].value, "example.test");
    }

    #[tokio::test]
    async fn rejects_invalid_web_domain_target_value() {
        let db = setup_channel_db().await;
        let tenant_id = Uuid::new_v4();
        seed_tenant(&db, tenant_id, "tenant").await;
        let service = ChannelService::new(db);
        let channel_id = create_channel(&service, tenant_id, "web").await;

        let error = service
            .add_target(
                channel_id,
                CreateChannelTargetInput {
                    target_type: "web_domain".to_string(),
                    value: "bad host".to_string(),
                    is_primary: true,
                    settings: None,
                },
            )
            .await
            .expect_err("invalid web domain must be rejected");

        assert!(matches!(error, ChannelError::InvalidTargetValue(_)));
    }

    #[tokio::test]
    async fn rejects_duplicate_web_domain_within_same_tenant() {
        let db = setup_channel_db().await;
        let tenant_id = Uuid::new_v4();
        seed_tenant(&db, tenant_id, "tenant").await;
        let service = ChannelService::new(db);
        let first_channel_id = create_channel(&service, tenant_id, "web").await;
        let second_channel_id = create_channel(&service, tenant_id, "blog").await;

        service
            .add_target(
                first_channel_id,
                CreateChannelTargetInput {
                    target_type: "web_domain".to_string(),
                    value: "example.test".to_string(),
                    is_primary: true,
                    settings: None,
                },
            )
            .await
            .expect("first web target should be accepted");

        let error = service
            .add_target(
                second_channel_id,
                CreateChannelTargetInput {
                    target_type: "web_domain".to_string(),
                    value: "EXAMPLE.TEST".to_string(),
                    is_primary: true,
                    settings: None,
                },
            )
            .await
            .expect_err("duplicate host target must be rejected");

        assert!(matches!(error, ChannelError::TargetAlreadyExists(_, _)));
    }

    #[tokio::test]
    async fn non_web_targets_are_unique_only_within_channel_and_type() {
        use crate::read_resolution_invalidation_generation;

        let db = setup_channel_db().await;
        let tenant = Uuid::new_v4();
        seed_tenant(&db, tenant, "target-identity").await;
        let service = ChannelService::new(db.clone());
        let first = create_channel(&service, tenant, "first").await;
        let second = create_channel(&service, tenant, "second").await;
        let create = |kind: &str, value: &str, is_primary| CreateChannelTargetInput {
            target_type: kind.into(),
            value: value.into(),
            is_primary,
            settings: None,
        };
        let primary = service
            .add_target(first, create("mobile_app", "App.Example", true))
            .await
            .unwrap();
        let candidate = service
            .add_target(first, create("mobile_app", "Other.App", false))
            .await
            .unwrap();
        service
            .add_target(second, create("mobile_app", "App.Example", true))
            .await
            .unwrap();
        service
            .add_target(first, create("external", "App.Example", false))
            .await
            .unwrap();
        service
            .add_target(first, create("mobile_app", "app.example", false))
            .await
            .unwrap();
        let generation = read_resolution_invalidation_generation(&db).await.unwrap();
        assert!(matches!(
            service
                .add_target(first, create(" MOBILE_APP ", " App.Example ", true))
                .await,
            Err(ChannelError::TargetAlreadyExists(_, _))
        ));
        assert!(matches!(
            service
                .update_target(
                    first,
                    candidate.id,
                    UpdateChannelTargetInput {
                        target_type: "mobile_app".into(),
                        value: "App.Example".into(),
                        is_primary: true,
                        settings: None,
                    }
                )
                .await,
            Err(ChannelError::TargetAlreadyExists(_, _))
        ));
        assert_eq!(
            read_resolution_invalidation_generation(&db).await.unwrap(),
            generation
        );
        let detail = service.get_channel_detail(first).await.unwrap();
        assert_eq!(
            detail
                .targets
                .iter()
                .filter(|row| row.is_primary)
                .map(|row| row.id)
                .collect::<Vec<_>>(),
            vec![primary.id]
        );
        assert!(
            detail
                .targets
                .iter()
                .any(|row| row.id == candidate.id && row.value == "Other.App")
        );
    }

    #[tokio::test]
    async fn target_expectations_protect_edits_and_primary_promotion() {
        use crate::{
            TargetEditState, TargetWriteExpectation, read_resolution_invalidation_generation,
        };
        let db = setup_channel_db().await;
        let tenant = Uuid::new_v4();
        seed_tenant(&db, tenant, "target-expectations").await;
        let service = ChannelService::new(db.clone());
        let channel_id = create_channel(&service, tenant, "web").await;
        let create = |value: &str, is_primary| CreateChannelTargetInput {
            target_type: "web_domain".into(),
            value: value.into(),
            is_primary,
            settings: None,
        };
        let edit = |value: &str, is_primary| UpdateChannelTargetInput {
            target_type: "web_domain".into(),
            value: value.into(),
            is_primary,
            settings: None,
        };
        let initial = TargetWriteExpectation {
            target: None,
            primary_id: None,
        };
        let first = service
            .add_target_checked(
                channel_id,
                create("first.example.test", true),
                Some(initial.clone()),
            )
            .await
            .unwrap();
        let generation = read_resolution_invalidation_generation(&db).await.unwrap();
        assert!(matches!(
            service.add_target_checked(channel_id, create("second.example.test", true), Some(initial)).await,
            Err(error) if error.is_stale_target_edit()
        ));
        assert_eq!(
            read_resolution_invalidation_generation(&db).await.unwrap(),
            generation
        );
        let second = service
            .add_target(channel_id, create("second.example.test", false))
            .await
            .unwrap();
        let observed = TargetWriteExpectation {
            target: Some(TargetEditState {
                id: second.id,
                target_type: second.target_type.clone(),
                value: second.value.clone(),
                is_primary: second.is_primary,
                settings: second.settings.clone(),
            }),
            primary_id: Some(first.id),
        };
        let third = service
            .add_target(channel_id, create("third.example.test", true))
            .await
            .unwrap();
        let generation = read_resolution_invalidation_generation(&db).await.unwrap();
        assert!(matches!(
            service.update_target_checked(channel_id, second.id, edit("second.example.test", true), Some(observed.clone())).await,
            Err(error) if error.is_stale_target_edit()
        ));
        assert_eq!(
            read_resolution_invalidation_generation(&db).await.unwrap(),
            generation
        );
        // An unrelated primary change does not prevent an ordinary non-primary edit.
        let changed = service
            .update_target_checked(
                channel_id,
                second.id,
                edit("renamed.example.test", false),
                Some(observed.clone()),
            )
            .await
            .unwrap();
        assert_eq!(changed.value, "renamed.example.test");
        let generation = read_resolution_invalidation_generation(&db).await.unwrap();
        assert!(matches!(
            service.update_target_checked(channel_id, second.id, edit("stale.example.test", false), Some(observed)).await,
            Err(error) if error.is_stale_target_edit()
        ));
        assert_eq!(
            read_resolution_invalidation_generation(&db).await.unwrap(),
            generation
        );
        let stale = TargetEditState {
            id: second.id,
            target_type: second.target_type.clone(),
            value: second.value.clone(),
            is_primary: second.is_primary,
            settings: second.settings.clone(),
        };
        assert!(matches!(
            service.delete_target_checked(channel_id, second.id, Some(stale)).await,
            Err(error) if error.is_stale_target_edit()
        ));
        assert_eq!(
            read_resolution_invalidation_generation(&db).await.unwrap(),
            generation
        );
        service
            .delete_target_checked(
                channel_id,
                changed.id,
                Some(TargetEditState {
                    id: changed.id,
                    target_type: changed.target_type,
                    value: changed.value,
                    is_primary: changed.is_primary,
                    settings: changed.settings,
                }),
            )
            .await
            .unwrap();
        let detail = service.get_channel_detail(channel_id).await.unwrap();
        assert_eq!(
            detail
                .targets
                .iter()
                .filter(|row| row.is_primary)
                .map(|row| row.id)
                .collect::<Vec<_>>(),
            vec![third.id]
        );
        assert!(!detail.targets.iter().any(|row| row.id == second.id));
    }

    #[tokio::test]
    async fn updates_target_and_promotes_it_to_primary() {
        let db = setup_channel_db().await;
        let tenant_id = Uuid::new_v4();
        seed_tenant(&db, tenant_id, "tenant").await;
        let service = ChannelService::new(db);
        let channel_id = create_channel(&service, tenant_id, "web").await;

        let first = service
            .add_target(
                channel_id,
                CreateChannelTargetInput {
                    target_type: "web_domain".to_string(),
                    value: "example.test".to_string(),
                    is_primary: true,
                    settings: None,
                },
            )
            .await
            .expect("first target should be created");
        let second = service
            .add_target(
                channel_id,
                CreateChannelTargetInput {
                    target_type: "mobile_app".to_string(),
                    value: "com.example.app".to_string(),
                    is_primary: false,
                    settings: None,
                },
            )
            .await
            .expect("second target should be created");

        let updated = service
            .update_target(
                channel_id,
                second.id,
                UpdateChannelTargetInput {
                    target_type: "web_domain".to_string(),
                    value: "blog.example.test".to_string(),
                    is_primary: true,
                    settings: None,
                },
            )
            .await
            .expect("target should be updated");

        assert_eq!(updated.target_type, "web_domain");
        assert_eq!(updated.value, "blog.example.test");
        assert!(updated.is_primary);

        let detail = service
            .get_default_channel(tenant_id)
            .await
            .expect("channel detail should load")
            .expect("channel should exist");
        let first_after = detail
            .targets
            .iter()
            .find(|target| target.id == first.id)
            .expect("first target should still exist");
        assert!(
            !first_after.is_primary,
            "previous primary target must be demoted"
        );
    }

    #[tokio::test]
    async fn module_availability_uses_the_binding_slug_and_tenant() {
        let db = setup_channel_db().await;
        let tenant_id = Uuid::new_v4();
        let other_tenant = Uuid::new_v4();
        seed_tenant(&db, tenant_id, "tenant").await;
        seed_tenant(&db, other_tenant, "other").await;
        let service = ChannelService::new(db);
        let channel_id = create_channel(&service, tenant_id, "web").await;
        service
            .bind_module(
                channel_id,
                crate::dto::BindChannelModuleInput {
                    module_slug: " Pages ".into(),
                    is_enabled: false,
                    settings: None,
                },
            )
            .await
            .unwrap();
        assert!(
            !service
                .is_module_enabled(channel_id, " PAGES ")
                .await
                .unwrap()
        );
        assert!(
            !service
                .is_module_enabled_for_tenant(tenant_id, channel_id, "PAGES")
                .await
                .unwrap()
        );
        assert!(
            service
                .is_module_enabled_for_tenant(tenant_id, channel_id, "blog")
                .await
                .unwrap()
        );
        assert!(matches!(
            service.is_module_enabled_for_tenant(other_tenant, channel_id, "pages").await,
            Err(ChannelError::NotFound(id)) if id == channel_id
        ));
        assert!(matches!(
            service.is_module_enabled(channel_id, " ").await,
            Err(ChannelError::Validation(_))
        ));
        service
            .set_channel_active(tenant_id, channel_id, false)
            .await
            .unwrap();
        assert!(
            !service
                .is_module_enabled_for_tenant(tenant_id, channel_id, "blog")
                .await
                .unwrap()
        );
    }

    #[tokio::test]
    async fn target_and_binding_settings_preserve_omitted_values_and_validate_replacements() {
        use crate::dto::BindChannelModuleInput;
        use serde_json::json;

        let db = setup_channel_db().await;
        let tenant_id = Uuid::new_v4();
        seed_tenant(&db, tenant_id, "tenant").await;
        let service = ChannelService::new(db);
        let channel_id = create_channel(&service, tenant_id, "web").await;
        let settings = json!({"module_owned": {"key": "value"}});
        let target_input = |settings| CreateChannelTargetInput {
            target_type: "web_domain".into(),
            value: "example.test".into(),
            is_primary: true,
            settings,
        };
        let target = service
            .add_target(channel_id, target_input(Some(settings.clone())))
            .await
            .unwrap();
        let target_patch = |settings| UpdateChannelTargetInput {
            target_type: "web_domain".into(),
            value: "changed.test".into(),
            is_primary: true,
            settings,
        };
        let updated = service
            .update_target(channel_id, target.id, target_patch(None))
            .await
            .unwrap();
        assert_eq!(updated.settings, settings);
        let generation = crate::read_resolution_invalidation_generation(&service.db)
            .await
            .unwrap();
        let unchanged = service
            .update_target(channel_id, target.id, target_patch(Some(settings.clone())))
            .await
            .unwrap();
        assert_eq!(unchanged, updated);
        assert_eq!(
            crate::read_resolution_invalidation_generation(&service.db)
                .await
                .unwrap(),
            generation
        );

        let binding_input = |is_enabled, settings| BindChannelModuleInput {
            module_slug: "pages".into(),
            is_enabled,
            settings,
        };
        let binding = service
            .bind_module(channel_id, binding_input(true, Some(settings.clone())))
            .await
            .unwrap();
        let updated = service
            .bind_module(channel_id, binding_input(false, None))
            .await
            .unwrap();
        assert_eq!(updated.id, binding.id);
        assert!(!updated.is_enabled);
        assert_eq!(updated.settings, settings);
        let generation = crate::read_resolution_invalidation_generation(&service.db)
            .await
            .unwrap();
        for replay_settings in [None, Some(settings.clone())] {
            let replay = service
                .bind_module(channel_id, binding_input(false, replay_settings))
                .await
                .unwrap();
            assert_eq!(replay, updated);
            assert_eq!(
                crate::read_resolution_invalidation_generation(&service.db)
                    .await
                    .unwrap(),
                generation
            );
        }

        for invalid in [
            json!([]),
            json!(true),
            json!({"large": "x".repeat(64 * 1024)}),
        ] {
            assert!(matches!(
                service
                    .add_target(channel_id, target_input(Some(invalid.clone())))
                    .await,
                Err(ChannelError::Validation(_))
            ));
            assert!(matches!(
                service
                    .update_target(channel_id, target.id, target_patch(Some(invalid.clone())))
                    .await,
                Err(ChannelError::Validation(_))
            ));
            assert!(matches!(
                service
                    .bind_module(channel_id, binding_input(true, Some(invalid)))
                    .await,
                Err(ChannelError::Validation(_))
            ));
        }
        let detail = service.get_channel_detail(channel_id).await.unwrap();
        assert_eq!(detail.targets[0].settings, settings);
        assert_eq!(detail.module_bindings[0].settings, settings);
        assert!(!detail.module_bindings[0].is_enabled);

        let updated = service
            .update_target(channel_id, target.id, target_patch(Some(json!({}))))
            .await
            .unwrap();
        assert_eq!(updated.settings, json!({}));
        let updated = service
            .bind_module(channel_id, binding_input(false, Some(json!({}))))
            .await
            .unwrap();
        assert_eq!(updated.settings, json!({}));
    }

    #[tokio::test]
    async fn binding_expectations_reject_stale_creates_edits_and_replacements() {
        use crate::{
            BindChannelModuleInput, BindingExpectation, ModuleBindingState,
            read_resolution_invalidation_generation,
        };

        let db = setup_channel_db().await;
        let tenant = Uuid::new_v4();
        seed_tenant(&db, tenant, "binding-expectations").await;
        let service = ChannelService::new(db.clone());
        let channel_id = create_channel(&service, tenant, "web").await;
        let app_id = seed_oauth_app(&db, tenant, "app").await;
        let module_input = |is_enabled, settings| BindChannelModuleInput {
            module_slug: "pages".into(),
            is_enabled,
            settings,
        };
        let oauth_input = |role: Option<&str>| BindChannelOauthAppInput {
            oauth_app_id: app_id,
            role: role.map(str::to_owned),
        };
        let module = service
            .bind_module_checked(
                channel_id,
                module_input(true, Some(serde_json::json!({"key": "value"}))),
                Some(BindingExpectation::Missing),
            )
            .await
            .unwrap();
        let oauth = service
            .bind_oauth_app_checked(
                channel_id,
                oauth_input(Some("reader")),
                Some(BindingExpectation::Missing),
            )
            .await
            .unwrap();
        let module_expected = || BindingExpectation::Existing {
            id: module.id,
            value: ModuleBindingState {
                is_enabled: module.is_enabled,
                settings: module.settings.clone(),
            },
        };
        let oauth_expected = || BindingExpectation::Existing {
            id: oauth.id,
            value: oauth.role.clone(),
        };
        let generation = read_resolution_invalidation_generation(&db).await.unwrap();
        assert!(matches!(
            service
                .bind_module_checked(
                    channel_id,
                    module_input(false, None),
                    Some(BindingExpectation::Missing)
                )
                .await,
            Err(ChannelError::Conflict(_))
        ));
        assert!(matches!(
            service
                .bind_oauth_app_checked(
                    channel_id,
                    oauth_input(None),
                    Some(BindingExpectation::Missing)
                )
                .await,
            Err(ChannelError::Conflict(_))
        ));
        assert_eq!(
            read_resolution_invalidation_generation(&db).await.unwrap(),
            generation
        );
        service
            .bind_module_checked(
                channel_id,
                module_input(false, None),
                Some(module_expected()),
            )
            .await
            .unwrap();
        service
            .bind_oauth_app_checked(channel_id, oauth_input(None), Some(oauth_expected()))
            .await
            .unwrap();
        let generation = read_resolution_invalidation_generation(&db).await.unwrap();
        assert!(matches!(
            service
                .bind_module_checked(
                    channel_id,
                    module_input(true, None),
                    Some(module_expected())
                )
                .await,
            Err(ChannelError::Conflict(_))
        ));
        assert!(matches!(
            service
                .bind_oauth_app_checked(
                    channel_id,
                    oauth_input(Some("reader")),
                    Some(oauth_expected())
                )
                .await,
            Err(ChannelError::Conflict(_))
        ));
        assert_eq!(
            read_resolution_invalidation_generation(&db).await.unwrap(),
            generation
        );
        assert!(matches!(
            service.remove_module_binding_checked(channel_id, module.id, Some(module_expected())).await,
            Err(error) if error.is_stale_binding_edit()
        ));
        assert!(matches!(
            service.revoke_oauth_app_binding_checked(channel_id, oauth.id, Some(oauth_expected())).await,
            Err(error) if error.is_stale_binding_edit()
        ));
        assert_eq!(
            read_resolution_invalidation_generation(&db).await.unwrap(),
            generation
        );
        service
            .remove_module_binding_checked(
                channel_id,
                module.id,
                Some(BindingExpectation::Existing {
                    id: module.id,
                    value: ModuleBindingState {
                        is_enabled: false,
                        settings: module.settings.clone(),
                    },
                }),
            )
            .await
            .unwrap();
        service
            .revoke_oauth_app_binding_checked(
                channel_id,
                oauth.id,
                Some(BindingExpectation::Existing {
                    id: oauth.id,
                    value: None,
                }),
            )
            .await
            .unwrap();
        let new_module = service
            .bind_module_checked(
                channel_id,
                module_input(true, Some(module.settings.clone())),
                Some(BindingExpectation::Missing),
            )
            .await
            .unwrap();
        let new_oauth = service
            .bind_oauth_app_checked(
                channel_id,
                oauth_input(Some("reader")),
                Some(BindingExpectation::Missing),
            )
            .await
            .unwrap();
        assert_ne!(new_module.id, module.id);
        assert_ne!(new_oauth.id, oauth.id);
        let generation = read_resolution_invalidation_generation(&db).await.unwrap();
        assert!(matches!(
            service
                .bind_module_checked(
                    channel_id,
                    module_input(false, None),
                    Some(module_expected())
                )
                .await,
            Err(ChannelError::Conflict(_))
        ));
        assert!(matches!(
            service
                .bind_oauth_app_checked(channel_id, oauth_input(None), Some(oauth_expected()))
                .await,
            Err(ChannelError::Conflict(_))
        ));
        assert_eq!(
            read_resolution_invalidation_generation(&db).await.unwrap(),
            generation
        );
    }

    #[tokio::test]
    async fn deletes_target_and_bindings() {
        let db = setup_channel_db().await;
        let tenant_id = Uuid::new_v4();
        seed_tenant(&db, tenant_id, "tenant").await;
        let service = ChannelService::new(db);
        let channel_id = create_channel(&service, tenant_id, "web").await;

        let target = service
            .add_target(
                channel_id,
                CreateChannelTargetInput {
                    target_type: "web_domain".to_string(),
                    value: "example.test".to_string(),
                    is_primary: true,
                    settings: None,
                },
            )
            .await
            .expect("target should be created");
        let module_binding = service
            .bind_module(
                channel_id,
                crate::dto::BindChannelModuleInput {
                    module_slug: "pages".to_string(),
                    is_enabled: false,
                    settings: None,
                },
            )
            .await
            .expect("module binding should be created");
        let oauth_binding = service
            .bind_oauth_app(
                channel_id,
                crate::dto::BindChannelOauthAppInput {
                    oauth_app_id: seed_oauth_app(&service.db, tenant_id, "storefront-app").await,
                    role: Some("storefront".to_string()),
                },
            )
            .await
            .expect("oauth binding should be created");

        service
            .delete_target(channel_id, target.id)
            .await
            .expect("target should be deleted");
        service
            .remove_module_binding(channel_id, module_binding.id)
            .await
            .expect("module binding should be deleted");
        service
            .revoke_oauth_app_binding(channel_id, oauth_binding.id)
            .await
            .expect("oauth binding should be deleted");

        let detail = service
            .get_default_channel(tenant_id)
            .await
            .expect("channel detail should load")
            .expect("channel should exist");
        assert!(detail.targets.is_empty());
        assert!(detail.module_bindings.is_empty());
        assert!(detail.oauth_apps.is_empty());
    }

    #[tokio::test]
    async fn creates_resolution_policy_set_and_rule_with_validated_definition() {
        let db = setup_channel_db().await;
        let tenant_id = Uuid::new_v4();
        seed_tenant(&db, tenant_id, "tenant").await;
        let service = ChannelService::new(db.clone());
        let channel_id = create_channel(&service, tenant_id, "policy-target").await;

        let policy_set = service
            .create_resolution_policy_set(CreateChannelResolutionPolicySetInput {
                tenant_id,
                slug: "default".to_string(),
                name: "Default".to_string(),
                is_active: true,
            })
            .await
            .expect("policy set should be created");
        let rule = service
            .create_resolution_rule(
                policy_set.id,
                CreateChannelResolutionRuleInput {
                    priority: 10,
                    is_active: true,
                    definition: ChannelResolutionRuleDefinition {
                        predicates: vec![
                            ResolutionPredicate::HostSuffix(" SHOP.EXAMPLE.TEST ".to_string()),
                            ResolutionPredicate::LocaleEquals(" RU_BY ".to_string()),
                        ],
                        action: ResolutionAction::ResolveToChannel { channel_id },
                    },
                },
            )
            .await
            .expect("policy rule should be created");
        let listed = service
            .read_admin_catalog(tenant_id, ChannelBootstrapRequest::default())
            .await
            .expect("policy sets should load")
            .policy_sets;
        let active_rules = service
            .list_active_resolution_rules(tenant_id)
            .await
            .expect("active policy rules should load");

        assert!(policy_set.is_active);
        assert_eq!(rule.action_channel_id, channel_id);
        assert_eq!(
            rule.definition.predicates,
            vec![
                ResolutionPredicate::HostSuffix("shop.example.test".to_string()),
                ResolutionPredicate::LocaleEquals("ru-by".to_string()),
            ]
        );
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].rules.len(), 1);
        assert_eq!(active_rules.len(), 1);
        assert_eq!(active_rules[0].policy_set_slug, "default");
    }

    #[tokio::test]
    async fn deleting_policy_set_is_tenant_scoped_and_preserves_active_policy() {
        let db = setup_channel_db().await;
        let tenant = Uuid::new_v4();
        let other = Uuid::new_v4();
        seed_tenant(&db, tenant, "tenant").await;
        seed_tenant(&db, other, "other").await;
        let service = ChannelService::new(db.clone());
        let channel_id = create_channel(&service, tenant, "web").await;
        let input = |slug: &str, is_active| CreateChannelResolutionPolicySetInput {
            tenant_id: tenant,
            slug: slug.into(),
            name: slug.into(),
            is_active,
        };
        let active = service
            .create_resolution_policy_set(input("active", true))
            .await
            .unwrap();
        let retired = service
            .create_resolution_policy_set(input("retired", false))
            .await
            .unwrap();
        let rule = service
            .create_resolution_rule(
                retired.id,
                CreateChannelResolutionRuleInput {
                    priority: 10,
                    is_active: true,
                    definition: ChannelResolutionRuleDefinition {
                        predicates: vec![ResolutionPredicate::HostSuffix("example.test".into())],
                        action: ResolutionAction::ResolveToChannel { channel_id },
                    },
                },
            )
            .await
            .unwrap();
        let generation = crate::read_resolution_invalidation_generation(&db)
            .await
            .unwrap();
        assert!(
            matches!(service.delete_resolution_policy_set(other, retired.id).await,
            Err(ChannelError::NotFound(id)) if id == retired.id)
        );
        assert!(matches!(
            service
                .delete_resolution_policy_set(tenant, active.id)
                .await,
            Err(ChannelError::Conflict(_))
        ));
        assert_eq!(
            crate::read_resolution_invalidation_generation(&db)
                .await
                .unwrap(),
            generation
        );

        assert_eq!(
            service
                .delete_resolution_policy_set(tenant, retired.id)
                .await
                .unwrap()
                .id,
            retired.id
        );
        assert!(
            channel_resolution_policy_rule::Entity::find_by_id(rule.id)
                .one(&db)
                .await
                .unwrap()
                .is_none()
        );
        assert!(
            matches!(service.delete_resolution_policy_set(tenant, retired.id).await,
            Err(ChannelError::NotFound(id)) if id == retired.id)
        );
        assert!(
            service
                .get_resolution_policy_set_for_tenant(tenant, active.id)
                .await
                .unwrap()
                .is_active
        );
    }

    #[tokio::test]
    async fn policy_reads_break_priority_and_timestamp_ties_by_id() {
        let db = setup_channel_db().await;
        let tenant_id = Uuid::new_v4();
        seed_tenant(&db, tenant_id, "tenant-policy-order").await;
        let service = ChannelService::new(db.clone());
        let channel_id = create_channel(&service, tenant_id, "policy-target").await;
        let policy_set = service
            .create_resolution_policy_set(CreateChannelResolutionPolicySetInput {
                tenant_id,
                slug: "default".to_string(),
                name: "Default".to_string(),
                is_active: true,
            })
            .await
            .expect("policy set");

        let mut expected = Vec::new();
        for host in ["www.example.test", "shop.example.test"] {
            let rule = service
                .create_resolution_rule(
                    policy_set.id,
                    CreateChannelResolutionRuleInput {
                        priority: 10,
                        is_active: true,
                        definition: ChannelResolutionRuleDefinition {
                            predicates: vec![ResolutionPredicate::HostEquals(host.to_string())],
                            action: ResolutionAction::ResolveToChannel { channel_id },
                        },
                    },
                )
                .await
                .expect("policy rule");
            expected.push(rule.id);
        }
        expected.sort();
        db.execute_unprepared(
            "UPDATE channel_resolution_policy_rules SET created_at = CURRENT_TIMESTAMP",
        )
        .await
        .expect("align rule timestamps");

        let sets = service
            .read_admin_catalog(tenant_id, ChannelBootstrapRequest::default())
            .await
            .expect("admin policy read")
            .policy_sets;
        let admin_ids: Vec<_> = sets[0].rules.iter().map(|rule| rule.id).collect();
        let runtime_ids: Vec<_> = service
            .list_active_resolution_rules(tenant_id)
            .await
            .expect("runtime policy read")
            .into_iter()
            .map(|rule| rule.id)
            .collect();
        assert_eq!(admin_ids, expected);
        assert_eq!(runtime_ids, expected);
    }

    #[tokio::test]
    async fn oauth_rule_and_binding_admission_requires_active_unrevoked_tenant_app() {
        let db = setup_channel_db().await;
        let tenant = Uuid::new_v4();
        let other = Uuid::new_v4();
        seed_tenant(&db, tenant, "tenant").await;
        seed_tenant(&db, other, "other").await;
        let service = ChannelService::new(db.clone());
        let channel_id = create_channel(&service, tenant, "web").await;
        let app = seed_oauth_app(&db, tenant, "app").await;
        let foreign = seed_oauth_app(&db, other, "foreign").await;
        let revoked = seed_oauth_app(&db, tenant, "revoked").await;
        db.execute_raw(Statement::from_sql_and_values(
            db.get_database_backend(),
            "UPDATE oauth_apps SET revoked_at = CURRENT_TIMESTAMP WHERE id = ?",
            [revoked.into()],
        ))
        .await
        .unwrap();

        let policy = service
            .create_resolution_policy_set(CreateChannelResolutionPolicySetInput {
                tenant_id: tenant,
                slug: "policy".into(),
                name: "Policy".into(),
                is_active: true,
            })
            .await
            .unwrap();
        let rule_input = |id| CreateChannelResolutionRuleInput {
            priority: 10,
            is_active: true,
            definition: ChannelResolutionRuleDefinition {
                predicates: vec![ResolutionPredicate::OAuthAppEquals(id)],
                action: ResolutionAction::ResolveToChannel { channel_id },
            },
        };
        let rule = service
            .create_resolution_rule(policy.id, rule_input(app))
            .await
            .unwrap();
        for denied in [foreign, revoked, Uuid::new_v4()] {
            assert!(matches!(
                service.create_resolution_rule(policy.id, rule_input(denied)).await,
                Err(ChannelError::NotFound(id)) if id == denied
            ));
            let patch = UpdateChannelResolutionRuleInput {
                priority: None,
                is_active: None,
                action_channel_id: None,
                host_equals: None,
                host_suffix: None,
                oauth_app_id: Some(ChannelRuleFieldEdit::new(
                    app.to_string(),
                    denied.to_string(),
                )),
                surface: None,
                locale: None,
            };
            assert!(matches!(
                service.update_resolution_rule(policy.id, rule.id, patch).await,
                Err(ChannelError::NotFound(id)) if id == denied
            ));
            assert!(matches!(
                service.bind_oauth_app(channel_id, crate::dto::BindChannelOauthAppInput {
                    oauth_app_id: denied,
                    role: None,
                }).await,
                Err(ChannelError::NotFound(id)) if id == denied
            ));
        }
        let rules = service.list_active_resolution_rules(tenant).await.unwrap();
        assert_eq!(rules.len(), 1);
        assert_eq!(
            rules[0].definition.predicates,
            vec![ResolutionPredicate::OAuthAppEquals(app)]
        );

        let toggle = |expected, value| UpdateChannelResolutionRuleInput {
            priority: None,
            is_active: Some(ChannelRuleFieldEdit::new(expected, value)),
            action_channel_id: None,
            host_equals: None,
            host_suffix: None,
            oauth_app_id: None,
            surface: None,
            locale: None,
        };
        service
            .update_resolution_rule(policy.id, rule.id, toggle(true, false))
            .await
            .unwrap();
        db.execute_raw(Statement::from_sql_and_values(
            db.get_database_backend(),
            "UPDATE oauth_apps SET revoked_at = CURRENT_TIMESTAMP WHERE id = ?",
            [app.into()],
        ))
        .await
        .unwrap();
        let generation = crate::read_resolution_invalidation_generation(&db)
            .await
            .unwrap();
        assert!(matches!(
            service.update_resolution_rule(policy.id, rule.id, toggle(false, true)).await,
            Err(ChannelError::NotFound(id)) if id == app
        ));
        assert!(
            service
                .list_active_resolution_rules(tenant)
                .await
                .unwrap()
                .is_empty()
        );
        assert_eq!(
            crate::read_resolution_invalidation_generation(&db)
                .await
                .unwrap(),
            generation
        );
        // Removing the revoked predicate and supplying a valid replacement
        // in the same command is allowed.
        let mut repair = toggle(false, true);
        repair.oauth_app_id = Some(ChannelRuleFieldEdit::new(app.to_string(), String::new()));
        repair.surface = Some(ChannelRuleFieldEdit::new(String::new(), "http".into()));
        let repaired = service
            .update_resolution_rule(policy.id, rule.id, repair)
            .await
            .unwrap();
        assert!(repaired.is_active);
        assert_eq!(
            repaired.definition.predicates,
            vec![ResolutionPredicate::SurfaceIs(crate::TargetSurface::Http)]
        );
    }

    #[tokio::test]
    async fn scoped_child_and_rule_writes_never_adopt_resource_owner_namespace() {
        let db = setup_channel_db().await;
        let admitted = Uuid::new_v4();
        let foreign = Uuid::new_v4();
        seed_tenant(&db, admitted, "admitted").await;
        seed_tenant(&db, foreign, "foreign").await;
        let service = ChannelService::new(db.clone());
        let channel_id = create_channel(&service, foreign, "channel").await;
        let set = service
            .create_resolution_policy_set(CreateChannelResolutionPolicySetInput {
                tenant_id: foreign,
                slug: "policy".into(),
                name: "Policy".into(),
                is_active: true,
            })
            .await
            .unwrap();
        let rule_input = || CreateChannelResolutionRuleInput {
            priority: 10,
            is_active: true,
            definition: ChannelResolutionRuleDefinition {
                predicates: vec![ResolutionPredicate::SurfaceIs(crate::TargetSurface::Http)],
                action: ResolutionAction::ResolveToChannel { channel_id },
            },
        };
        let rule = service
            .create_resolution_rule_for_tenant(foreign, set.id, rule_input())
            .await
            .unwrap();
        let target = service
            .add_target_for_tenant_checked(
                foreign,
                channel_id,
                CreateChannelTargetInput {
                    target_type: "web_domain".into(),
                    value: "scope.example.test".into(),
                    is_primary: true,
                    settings: None,
                },
                None,
            )
            .await
            .unwrap();
        let module = service
            .bind_module_for_tenant_checked(
                foreign,
                channel_id,
                BindChannelModuleInput {
                    module_slug: "pages".into(),
                    is_enabled: true,
                    settings: None,
                },
                None,
            )
            .await
            .unwrap();
        let before = crate::read_resolution_invalidation_generation(&db)
            .await
            .unwrap();
        let random_id = Uuid::new_v4();
        macro_rules! denied {
            ($call:expr, $id:expr) => {
                assert!(matches!($call.await, Err(ChannelError::NotFound(id)) if id == $id));
            };
        }
        denied!(
            service.add_target_for_tenant_checked(
                admitted,
                channel_id,
                CreateChannelTargetInput {
                    target_type: "web_domain".into(),
                    value: "other.example.test".into(),
                    is_primary: true,
                    settings: None,
                },
                None
            ),
            channel_id
        );
        denied!(
            service.update_target_for_tenant_checked(
                admitted,
                channel_id,
                target.id,
                UpdateChannelTargetInput {
                    target_type: "web_domain".into(),
                    value: "other.example.test".into(),
                    is_primary: true,
                    settings: None,
                },
                None
            ),
            channel_id
        );
        denied!(
            service.delete_target_for_tenant_checked(admitted, channel_id, target.id, None),
            channel_id
        );
        denied!(
            service.bind_module_for_tenant_checked(
                admitted,
                channel_id,
                BindChannelModuleInput {
                    module_slug: "pages".into(),
                    is_enabled: false,
                    settings: None,
                },
                None
            ),
            channel_id
        );
        denied!(
            service.remove_module_binding_for_tenant_checked(admitted, channel_id, module.id, None),
            channel_id
        );
        denied!(
            service.bind_oauth_app_for_tenant_checked(
                admitted,
                channel_id,
                BindChannelOauthAppInput {
                    oauth_app_id: random_id,
                    role: None,
                },
                None
            ),
            channel_id
        );
        denied!(
            service
                .revoke_oauth_app_binding_for_tenant_checked(admitted, channel_id, random_id, None),
            channel_id
        );
        denied!(
            service.create_resolution_rule_for_tenant(admitted, set.id, rule_input()),
            set.id
        );
        denied!(
            service.update_resolution_rule_for_tenant(
                admitted,
                set.id,
                rule.id,
                UpdateChannelResolutionRuleInput {
                    priority: Some(ChannelRuleFieldEdit::new(10, 20)),
                    is_active: None,
                    action_channel_id: None,
                    host_equals: None,
                    host_suffix: None,
                    oauth_app_id: None,
                    surface: None,
                    locale: None,
                }
            ),
            set.id
        );
        denied!(
            service.reorder_resolution_rules_for_tenant(
                admitted,
                set.id,
                ReorderChannelResolutionRulesInput {
                    expected_rule_ids: vec![rule.id],
                    rule_ids: vec![rule.id],
                }
            ),
            set.id
        );
        denied!(
            service.remove_resolution_rule_for_tenant(admitted, set.id, rule.id),
            set.id
        );
        assert_eq!(
            crate::read_resolution_invalidation_generation(&db)
                .await
                .unwrap(),
            before
        );
        let detail = service
            .lookup_channel_detail(foreign, ChannelLookupSelector::Id(channel_id), false)
            .await
            .unwrap()
            .into_detail()
            .unwrap();
        assert_eq!(detail.targets, vec![target]);
        assert_eq!(detail.module_bindings, vec![module]);
        let current = service.list_active_resolution_rules(foreign).await.unwrap();
        assert_eq!(current.len(), 1);
        assert_eq!(current[0].id, rule.id);
        assert_eq!(current[0].priority, 10);
    }

    #[tokio::test]
    async fn rejects_policy_rule_that_targets_channel_from_another_tenant() {
        let db = setup_channel_db().await;
        let tenant_id = Uuid::new_v4();
        let other_tenant_id = Uuid::new_v4();
        seed_tenant(&db, tenant_id, "tenant").await;
        seed_tenant(&db, other_tenant_id, "other").await;
        let service = ChannelService::new(db.clone());
        let foreign_channel_id = create_channel(&service, other_tenant_id, "foreign").await;
        let policy_set = service
            .create_resolution_policy_set(CreateChannelResolutionPolicySetInput {
                tenant_id,
                slug: "default".to_string(),
                name: "Default".to_string(),
                is_active: true,
            })
            .await
            .expect("policy set should be created");

        let error = service
            .create_resolution_rule(
                policy_set.id,
                CreateChannelResolutionRuleInput {
                    priority: 10,
                    is_active: true,
                    definition: ChannelResolutionRuleDefinition {
                        predicates: vec![ResolutionPredicate::SurfaceIs(
                            crate::TargetSurface::Http,
                        )],
                        action: ResolutionAction::ResolveToChannel {
                            channel_id: foreign_channel_id,
                        },
                    },
                },
            )
            .await
            .expect_err("cross-tenant channel should be rejected");

        assert!(matches!(error, ChannelError::NotFound(id) if id == foreign_channel_id));
    }

    #[tokio::test]
    async fn updates_resolution_rule_priority_and_active_state() {
        let db = setup_channel_db().await;
        let tenant_id = Uuid::new_v4();
        seed_tenant(&db, tenant_id, "tenant").await;
        let service = ChannelService::new(db.clone());
        let channel_id = create_channel(&service, tenant_id, "policy-target").await;

        let policy_set = service
            .create_resolution_policy_set(CreateChannelResolutionPolicySetInput {
                tenant_id,
                slug: "default".to_string(),
                name: "Default".to_string(),
                is_active: true,
            })
            .await
            .expect("policy set should be created");
        let rule = service
            .create_resolution_rule(
                policy_set.id,
                CreateChannelResolutionRuleInput {
                    priority: 10,
                    is_active: true,
                    definition: ChannelResolutionRuleDefinition {
                        predicates: vec![ResolutionPredicate::SurfaceIs(
                            crate::TargetSurface::Http,
                        )],
                        action: ResolutionAction::ResolveToChannel { channel_id },
                    },
                },
            )
            .await
            .expect("policy rule should be created");

        let updated = service
            .update_resolution_rule(
                policy_set.id,
                rule.id,
                UpdateChannelResolutionRuleInput {
                    priority: Some(ChannelRuleFieldEdit::new(10, 40)),
                    is_active: Some(ChannelRuleFieldEdit::new(true, false)),
                    action_channel_id: None,
                    host_equals: None,
                    host_suffix: None,
                    oauth_app_id: None,
                    surface: None,
                    locale: None,
                },
            )
            .await
            .expect("policy rule should be updated");
        let active_rules = service
            .list_active_resolution_rules(tenant_id)
            .await
            .expect("active rules should load");

        assert_eq!(updated.priority, 40);
        assert!(!updated.is_active);
        assert!(active_rules.is_empty());

        let generation = crate::read_resolution_invalidation_generation(&db)
            .await
            .unwrap();
        let unchanged = service
            .update_resolution_rule(
                policy_set.id,
                rule.id,
                UpdateChannelResolutionRuleInput {
                    priority: Some(ChannelRuleFieldEdit::new(40, 40)),
                    is_active: Some(ChannelRuleFieldEdit::new(false, false)),
                    action_channel_id: Some(ChannelRuleFieldEdit::new(channel_id, channel_id)),
                    host_equals: None,
                    host_suffix: None,
                    oauth_app_id: None,
                    surface: Some(ChannelRuleFieldEdit::new("http".into(), "http".into())),
                    locale: None,
                },
            )
            .await
            .unwrap();
        assert_eq!(unchanged.updated_at, updated.updated_at);
        assert_eq!(unchanged.definition, updated.definition);
        assert_eq!(
            crate::read_resolution_invalidation_generation(&db)
                .await
                .unwrap(),
            generation
        );

        let stale = service
            .update_resolution_rule(
                policy_set.id,
                rule.id,
                UpdateChannelResolutionRuleInput {
                    priority: Some(ChannelRuleFieldEdit::new(40, 50)),
                    is_active: Some(ChannelRuleFieldEdit::new(true, false)),
                    action_channel_id: None,
                    host_equals: None,
                    host_suffix: None,
                    oauth_app_id: None,
                    surface: None,
                    locale: None,
                },
            )
            .await
            .unwrap_err();
        assert!(stale.is_stale_rule_field());
        assert!(stale.to_string().contains("is_active"));
        assert_eq!(
            crate::read_resolution_invalidation_generation(&db)
                .await
                .unwrap(),
            generation
        );
    }

    #[tokio::test]
    async fn updates_resolution_rule_definition_and_action_channel() {
        let db = setup_channel_db().await;
        let tenant_id = Uuid::new_v4();
        seed_tenant(&db, tenant_id, "tenant").await;
        let service = ChannelService::new(db.clone());
        let first_channel_id = create_channel(&service, tenant_id, "policy-target-a").await;
        let second_channel_id = create_channel(&service, tenant_id, "policy-target-b").await;
        let oauth_app_id = seed_oauth_app(&db, tenant_id, "channel-app").await;

        let policy_set = service
            .create_resolution_policy_set(CreateChannelResolutionPolicySetInput {
                tenant_id,
                slug: "default".to_string(),
                name: "Default".to_string(),
                is_active: true,
            })
            .await
            .expect("policy set should be created");
        let rule = service
            .create_resolution_rule(
                policy_set.id,
                CreateChannelResolutionRuleInput {
                    priority: 10,
                    is_active: true,
                    definition: ChannelResolutionRuleDefinition {
                        predicates: vec![
                            ResolutionPredicate::LocaleEquals("ru-by".to_string()),
                            ResolutionPredicate::HostSuffix("example.test".to_string()),
                        ],
                        action: ResolutionAction::ResolveToChannel {
                            channel_id: first_channel_id,
                        },
                    },
                },
            )
            .await
            .expect("rule should be created");

        let action_only = service
            .update_resolution_rule(
                policy_set.id,
                rule.id,
                UpdateChannelResolutionRuleInput {
                    priority: None,
                    is_active: None,
                    action_channel_id: Some(ChannelRuleFieldEdit::new(
                        first_channel_id,
                        second_channel_id,
                    )),
                    host_equals: None,
                    host_suffix: None,
                    oauth_app_id: None,
                    surface: None,
                    locale: None,
                },
            )
            .await
            .expect("action-only patch should succeed");
        assert_eq!(action_only.action_channel_id, second_channel_id);
        assert_eq!(
            action_only.definition.predicates,
            rule.definition.predicates
        );

        let updated = service
            .update_resolution_rule(
                policy_set.id,
                rule.id,
                UpdateChannelResolutionRuleInput {
                    priority: None,
                    is_active: Some(ChannelRuleFieldEdit::new(true, false)),
                    action_channel_id: None,
                    host_equals: Some(ChannelRuleFieldEdit::new(
                        String::new(),
                        " SHOP.EXAMPLE.TEST ".into(),
                    )),
                    host_suffix: Some(ChannelRuleFieldEdit::new("example.test".into(), " ".into())),
                    oauth_app_id: Some(ChannelRuleFieldEdit::new(
                        String::new(),
                        oauth_app_id.to_string(),
                    )),
                    surface: Some(ChannelRuleFieldEdit::new(String::new(), " HTTP ".into())),
                    locale: Some(ChannelRuleFieldEdit::new("ru-by".into(), " EN_US ".into())),
                },
            )
            .await
            .expect("rule should be updated");

        assert!(!updated.is_active);
        assert_eq!(updated.action_channel_id, second_channel_id);
        assert_eq!(
            updated.definition.predicates,
            vec![
                ResolutionPredicate::LocaleEquals("en-us".to_string()),
                ResolutionPredicate::HostEquals("shop.example.test".to_string()),
                ResolutionPredicate::OAuthAppEquals(oauth_app_id),
                ResolutionPredicate::SurfaceIs(crate::TargetSurface::Http),
            ]
        );
    }

    #[tokio::test]
    async fn rejects_resolution_rule_action_channel_update_for_other_tenant() {
        let db = setup_channel_db().await;
        let tenant_id = Uuid::new_v4();
        let other_tenant_id = Uuid::new_v4();
        seed_tenant(&db, tenant_id, "tenant").await;
        seed_tenant(&db, other_tenant_id, "other").await;
        let service = ChannelService::new(db.clone());
        let channel_id = create_channel(&service, tenant_id, "policy-target").await;
        let foreign_channel_id = create_channel(&service, other_tenant_id, "foreign-target").await;

        let policy_set = service
            .create_resolution_policy_set(CreateChannelResolutionPolicySetInput {
                tenant_id,
                slug: "default".to_string(),
                name: "Default".to_string(),
                is_active: true,
            })
            .await
            .expect("policy set should be created");
        let rule = service
            .create_resolution_rule(
                policy_set.id,
                CreateChannelResolutionRuleInput {
                    priority: 10,
                    is_active: true,
                    definition: ChannelResolutionRuleDefinition {
                        predicates: vec![ResolutionPredicate::SurfaceIs(
                            crate::TargetSurface::Http,
                        )],
                        action: ResolutionAction::ResolveToChannel { channel_id },
                    },
                },
            )
            .await
            .expect("rule should be created");

        let error = service
            .update_resolution_rule(
                policy_set.id,
                rule.id,
                UpdateChannelResolutionRuleInput {
                    priority: None,
                    is_active: None,
                    action_channel_id: Some(ChannelRuleFieldEdit::new(
                        channel_id,
                        foreign_channel_id,
                    )),
                    host_equals: None,
                    host_suffix: None,
                    oauth_app_id: None,
                    surface: None,
                    locale: None,
                },
            )
            .await
            .expect_err("cross-tenant action channel update should be rejected");

        assert!(matches!(error, ChannelError::NotFound(id) if id == foreign_channel_id));
    }

    #[tokio::test]
    async fn rejects_resolution_rule_update_with_invalid_surface_patch() {
        let db = setup_channel_db().await;
        let tenant_id = Uuid::new_v4();
        seed_tenant(&db, tenant_id, "tenant").await;
        let service = ChannelService::new(db.clone());
        let channel_id = create_channel(&service, tenant_id, "policy-target").await;

        let policy_set = service
            .create_resolution_policy_set(CreateChannelResolutionPolicySetInput {
                tenant_id,
                slug: "default".to_string(),
                name: "Default".to_string(),
                is_active: true,
            })
            .await
            .expect("policy set should be created");
        let rule = service
            .create_resolution_rule(
                policy_set.id,
                CreateChannelResolutionRuleInput {
                    priority: 10,
                    is_active: true,
                    definition: ChannelResolutionRuleDefinition {
                        predicates: vec![ResolutionPredicate::SurfaceIs(
                            crate::TargetSurface::Http,
                        )],
                        action: ResolutionAction::ResolveToChannel { channel_id },
                    },
                },
            )
            .await
            .expect("rule should be created");

        let error = service
            .update_resolution_rule(
                policy_set.id,
                rule.id,
                UpdateChannelResolutionRuleInput {
                    priority: None,
                    is_active: None,
                    action_channel_id: None,
                    host_equals: None,
                    host_suffix: None,
                    oauth_app_id: None,
                    surface: Some(ChannelRuleFieldEdit::new("http".into(), "grpc".into())),
                    locale: None,
                },
            )
            .await
            .expect_err("invalid surface patch should be rejected");

        assert!(matches!(error, ChannelError::InvalidPolicyDefinition(_)));
    }

    #[tokio::test]
    async fn reorders_resolution_rules_inside_policy_set() {
        let db = setup_channel_db().await;
        let tenant_id = Uuid::new_v4();
        seed_tenant(&db, tenant_id, "tenant").await;
        let service = ChannelService::new(db.clone());
        let channel_id = create_channel(&service, tenant_id, "policy-target").await;

        let policy_set = service
            .create_resolution_policy_set(CreateChannelResolutionPolicySetInput {
                tenant_id,
                slug: "default".to_string(),
                name: "Default".to_string(),
                is_active: true,
            })
            .await
            .expect("policy set should be created");

        let first = service
            .create_resolution_rule(
                policy_set.id,
                CreateChannelResolutionRuleInput {
                    priority: 10,
                    is_active: true,
                    definition: ChannelResolutionRuleDefinition {
                        predicates: vec![ResolutionPredicate::HostEquals(
                            "shop.example.test".to_string(),
                        )],
                        action: ResolutionAction::ResolveToChannel { channel_id },
                    },
                },
            )
            .await
            .expect("first rule should be created");
        let second = service
            .create_resolution_rule(
                policy_set.id,
                CreateChannelResolutionRuleInput {
                    priority: 20,
                    is_active: true,
                    definition: ChannelResolutionRuleDefinition {
                        predicates: vec![ResolutionPredicate::HostSuffix(
                            "example.test".to_string(),
                        )],
                        action: ResolutionAction::ResolveToChannel { channel_id },
                    },
                },
            )
            .await
            .expect("second rule should be created");
        let third = service
            .create_resolution_rule(
                policy_set.id,
                CreateChannelResolutionRuleInput {
                    priority: 30,
                    is_active: true,
                    definition: ChannelResolutionRuleDefinition {
                        predicates: vec![ResolutionPredicate::LocaleEquals("ru-by".to_string())],
                        action: ResolutionAction::ResolveToChannel { channel_id },
                    },
                },
            )
            .await
            .expect("third rule should be created");

        let reordered = service
            .reorder_resolution_rules(
                policy_set.id,
                ReorderChannelResolutionRulesInput {
                    expected_rule_ids: vec![first.id, second.id, third.id],
                    rule_ids: vec![third.id, first.id, second.id],
                },
            )
            .await
            .expect("rules should be reordered");

        let reordered_ids = reordered.iter().map(|rule| rule.id).collect::<Vec<_>>();
        let reordered_priorities = reordered
            .iter()
            .map(|rule| rule.priority)
            .collect::<Vec<_>>();

        assert_eq!(reordered_ids, vec![third.id, first.id, second.id]);
        assert_eq!(reordered_priorities, vec![10, 20, 30]);

        let generation = crate::read_resolution_invalidation_generation(&db)
            .await
            .unwrap();
        // Another editor still requesting a move from the original order
        // has the right membership, but is no longer based on the live order.
        let error = service
            .reorder_resolution_rules(
                policy_set.id,
                ReorderChannelResolutionRulesInput {
                    expected_rule_ids: vec![first.id, second.id, third.id],
                    rule_ids: vec![second.id, first.id, third.id],
                },
            )
            .await
            .unwrap_err();
        assert!(error.is_stale_rule_order());
        assert_eq!(
            crate::read_resolution_invalidation_generation(&db)
                .await
                .unwrap(),
            generation
        );
    }

    #[tokio::test]
    async fn rejects_reorder_payload_with_missing_rule_ids() {
        let db = setup_channel_db().await;
        let tenant_id = Uuid::new_v4();
        seed_tenant(&db, tenant_id, "tenant").await;
        let service = ChannelService::new(db.clone());
        let channel_id = create_channel(&service, tenant_id, "policy-target").await;

        let policy_set = service
            .create_resolution_policy_set(CreateChannelResolutionPolicySetInput {
                tenant_id,
                slug: "default".to_string(),
                name: "Default".to_string(),
                is_active: true,
            })
            .await
            .expect("policy set should be created");

        let rule = service
            .create_resolution_rule(
                policy_set.id,
                CreateChannelResolutionRuleInput {
                    priority: 10,
                    is_active: true,
                    definition: ChannelResolutionRuleDefinition {
                        predicates: vec![ResolutionPredicate::HostEquals(
                            "shop.example.test".to_string(),
                        )],
                        action: ResolutionAction::ResolveToChannel { channel_id },
                    },
                },
            )
            .await
            .expect("rule should be created");

        let error = service
            .reorder_resolution_rules(
                policy_set.id,
                ReorderChannelResolutionRulesInput {
                    expected_rule_ids: vec![rule.id],
                    rule_ids: vec![],
                },
            )
            .await
            .expect_err("empty reorder payload should be rejected");

        assert!(matches!(error, ChannelError::InvalidPolicyOperation(_)));
        assert_eq!(rule.priority, 10);
    }

    async fn seed_oauth_app(db: &DatabaseConnection, tenant_id: Uuid, slug: &str) -> Uuid {
        let oauth_app_id = Uuid::new_v4();
        db.execute_raw(Statement::from_sql_and_values(
            db.get_database_backend(),
            "INSERT INTO oauth_apps (id, tenant_id, name, slug, app_type, is_active, created_at, updated_at) VALUES (?, ?, ?, ?, ?, ?, CURRENT_TIMESTAMP, CURRENT_TIMESTAMP)",
            [
                oauth_app_id.into(),
                tenant_id.into(),
                format!("{slug} name").into(),
                slug.to_string().into(),
                "machine".to_string().into(),
                true.into(),
            ],
        ))
        .await
        .expect("oauth app should be inserted");
        oauth_app_id
    }

    #[tokio::test]
    async fn list_channels_rejects_invalid_pagination() {
        let db = setup_channel_db().await;
        let tenant_id = Uuid::new_v4();
        seed_tenant(&db, tenant_id, "tenant-a").await;
        let service = ChannelService::new(db);

        for (page, per_page) in [(0, 10), (1, 0), (1, 251), (u64::MAX, 1), (u64::MAX, 2)] {
            let error = service
                .list_channels(tenant_id, page, per_page)
                .await
                .expect_err("invalid pagination must be rejected");
            assert!(matches!(error, ChannelError::Validation(_)));
        }
    }

    #[tokio::test]
    async fn list_channels_returns_paginated_results() {
        let db = setup_channel_db().await;
        let tenant_id = Uuid::new_v4();
        seed_tenant(&db, tenant_id, "tenant-b").await;
        let service = ChannelService::new(db);

        service
            .create_channel(CreateChannelInput {
                tenant_id,
                slug: "first".to_string(),
                name: "First Channel".to_string(),
                settings: None,
            })
            .await
            .expect("first channel");

        service
            .create_channel(CreateChannelInput {
                tenant_id,
                slug: "second".to_string(),
                name: "Second Channel".to_string(),
                settings: None,
            })
            .await
            .expect("second channel");

        let (items, total) = service
            .list_channels(tenant_id, 1, 10)
            .await
            .expect("list channels");
        assert_eq!(total, 2);
        assert_eq!(items.len(), 2);

        let (page1, total) = service
            .list_channels(tenant_id, 1, 1)
            .await
            .expect("page 1");
        assert_eq!(total, 2);
        assert_eq!(page1.len(), 1);

        let (page2, total) = service
            .list_channels(tenant_id, 2, 1)
            .await
            .expect("page 2");
        assert_eq!(total, 2);
        assert_eq!(page2.len(), 1);
        assert_ne!(page1[0].id, page2[0].id);
    }

    #[tokio::test]
    async fn channel_catalog_reads_break_timestamp_ties_by_id() {
        let db = setup_channel_db().await;
        let tenant_id = Uuid::new_v4();
        seed_tenant(&db, tenant_id, "tenant-page-order").await;
        let service = ChannelService::new(db.clone());
        let default = create_channel(&service, tenant_id, "default").await;
        let mut tied = [
            create_channel(&service, tenant_id, "one").await,
            create_channel(&service, tenant_id, "two").await,
        ];
        tied.sort();
        db.execute_unprepared("UPDATE channels SET created_at = CURRENT_TIMESTAMP")
            .await
            .expect("align channel timestamps");

        for (page, id) in [(1, default), (2, tied[0]), (3, tied[1])] {
            let (items, total) = service
                .list_channels(tenant_id, page, 1)
                .await
                .expect("channel page");
            assert_eq!(total, 3);
            assert_eq!(items[0].id, id);

            let (details, total) = service
                .list_channel_details_page(tenant_id, page, 1, true)
                .await
                .expect("channel detail page");
            assert_eq!(total, 3);
            assert_eq!(details[0].channel.id, id);
        }
    }

    #[tokio::test]
    async fn admin_catalog_pages_details_but_keeps_tenant_selections_and_rule_choices() {
        let db = setup_channel_db().await;
        let tenant_id = Uuid::new_v4();
        let other_tenant = Uuid::new_v4();
        seed_tenant(&db, tenant_id, "admin-catalog").await;
        seed_tenant(&db, other_tenant, "another-catalog").await;
        let service = ChannelService::new(db);
        let mut channel_ids = Vec::new();
        let mut policy_ids = Vec::new();

        for index in 0..=super::ADMIN_CATALOG_PAGE_SIZE {
            channel_ids
                .push(create_channel(&service, tenant_id, &format!("channel-{index}")).await);
            policy_ids.push(
                service
                    .create_resolution_policy_set(CreateChannelResolutionPolicySetInput {
                        tenant_id,
                        slug: format!("policy-{index}"),
                        name: format!("Policy {index}"),
                        is_active: index == 0,
                    })
                    .await
                    .expect("catalog policy")
                    .id,
            );
        }
        let foreign_channel = create_channel(&service, other_tenant, "foreign").await;
        let foreign_policy = service
            .create_resolution_policy_set(CreateChannelResolutionPolicySetInput {
                tenant_id: other_tenant,
                slug: "foreign".to_string(),
                name: "Foreign".to_string(),
                is_active: true,
            })
            .await
            .expect("foreign policy");

        let first = service
            .read_admin_catalog(
                tenant_id,
                ChannelBootstrapRequest {
                    channel_id: Some(foreign_channel),
                    policy_set_id: Some(foreign_policy.id),
                    ..ChannelBootstrapRequest::default()
                },
            )
            .await
            .expect("first page with foreign selections");
        let page_size = super::ADMIN_CATALOG_PAGE_SIZE as usize;
        assert_eq!(first.channels.len(), page_size);
        assert_eq!(first.policy_sets.len(), page_size);
        assert_eq!(first.channel_page.total, (page_size + 1) as u64);
        assert_eq!(first.policy_page.total, (page_size + 1) as u64);
        assert_eq!(first.channel_options.len(), page_size + 1);
        assert!(
            !first
                .channel_options
                .iter()
                .any(|option| option.id == foreign_channel)
        );

        let last = service
            .read_admin_catalog(
                tenant_id,
                ChannelBootstrapRequest {
                    channel_page: u32::MAX,
                    policy_page: 2,
                    channel_id: Some(channel_ids[0]),
                    policy_set_id: Some(policy_ids[0]),
                },
            )
            .await
            .expect("last page with pinned selections");
        assert_eq!(last.channel_page.page, 2);
        assert_eq!(last.policy_page.page, 2);
        assert_eq!(last.channels.len(), 2);
        assert_eq!(last.policy_sets.len(), 2);
        assert_eq!(last.channels[1].channel.id, channel_ids[0]);
        assert_eq!(last.policy_sets[1].policy_set.id, policy_ids[0]);

        service
            .delete_channel(tenant_id, last.channels[0].channel.id)
            .await
            .expect("delete last-page entry");
        let after_delete = service
            .read_admin_catalog(
                tenant_id,
                ChannelBootstrapRequest {
                    channel_page: 2,
                    ..ChannelBootstrapRequest::default()
                },
            )
            .await
            .expect("clamp after deletion");
        assert_eq!(after_delete.channel_page.page, 1);
        assert_eq!(after_delete.channels.len(), page_size);
    }

    #[tokio::test]
    async fn create_channel_rejects_nil_tenant_or_empty_slug_or_name() {
        let db = setup_channel_db().await;
        let tenant_id = Uuid::new_v4();
        seed_tenant(&db, tenant_id, "tenant-validation").await;
        let service = ChannelService::new(db);

        // Nil tenant_id
        let err_nil_tenant = service
            .create_channel(CreateChannelInput {
                tenant_id: Uuid::nil(),
                slug: "web".to_string(),
                name: "Web".to_string(),
                settings: None,
            })
            .await
            .unwrap_err();
        assert!(
            matches!(err_nil_tenant, ChannelError::Validation(msg) if msg.contains("tenant_id"))
        );

        // Empty slug
        let err_empty_slug = service
            .create_channel(CreateChannelInput {
                tenant_id,
                slug: "   ".to_string(),
                name: "Web".to_string(),
                settings: None,
            })
            .await
            .unwrap_err();
        assert!(matches!(err_empty_slug, ChannelError::Validation(msg) if msg.contains("slug")));

        // Empty name
        let err_empty_name = service
            .create_channel(CreateChannelInput {
                tenant_id,
                slug: "web".to_string(),
                name: "   ".to_string(),
                settings: None,
            })
            .await
            .unwrap_err();
        assert!(matches!(err_empty_name, ChannelError::Validation(msg) if msg.contains("name")));
    }

    #[tokio::test]
    async fn create_channel_normalizes_slug_and_name_and_queries_case_insensitively() {
        let db = setup_channel_db().await;
        let tenant_id = Uuid::new_v4();
        seed_tenant(&db, tenant_id, "tenant-norm").await;
        let service = ChannelService::new(db);

        let channel = service
            .create_channel(CreateChannelInput {
                tenant_id,
                slug: "  STOREFRONT_WEB  ".to_string(),
                name: "  Main Storefront  ".to_string(),
                settings: None,
            })
            .await
            .expect("channel should be created with normalized values");

        assert_eq!(channel.slug, "storefront_web");
        assert_eq!(channel.name, "Main Storefront");

        // Case-insensitive query
        let by_upper = service
            .get_channel_by_slug(tenant_id, "  STOREFRONT_WEB  ")
            .await
            .unwrap()
            .expect("should find by uppercase with whitespace");
        assert_eq!(by_upper.id, channel.id);

        let detail = service
            .get_channel_detail_by_slug(tenant_id, "storefront_web")
            .await
            .unwrap()
            .expect("should find detail");
        assert_eq!(detail.channel.id, channel.id);
    }

    #[tokio::test]
    async fn create_resolution_policy_set_rejects_nil_tenant_or_empty_slug_or_name() {
        let db = setup_channel_db().await;
        let tenant_id = Uuid::new_v4();
        seed_tenant(&db, tenant_id, "tenant-policy-val").await;
        let service = ChannelService::new(db);

        let err_nil_tenant = service
            .create_resolution_policy_set(CreateChannelResolutionPolicySetInput {
                tenant_id: Uuid::nil(),
                slug: "default".to_string(),
                name: "Default".to_string(),
                is_active: true,
            })
            .await
            .unwrap_err();
        assert!(
            matches!(err_nil_tenant, ChannelError::Validation(msg) if msg.contains("tenant_id"))
        );

        let err_empty_slug = service
            .create_resolution_policy_set(CreateChannelResolutionPolicySetInput {
                tenant_id,
                slug: "   ".to_string(),
                name: "Default".to_string(),
                is_active: true,
            })
            .await
            .unwrap_err();
        assert!(matches!(err_empty_slug, ChannelError::Validation(msg) if msg.contains("slug")));

        let err_empty_name = service
            .create_resolution_policy_set(CreateChannelResolutionPolicySetInput {
                tenant_id,
                slug: "default".to_string(),
                name: "  ".to_string(),
                is_active: true,
            })
            .await
            .unwrap_err();
        assert!(matches!(err_empty_name, ChannelError::Validation(msg) if msg.contains("name")));
    }

    #[tokio::test]
    async fn oauth_binding_requires_an_active_app_of_the_same_tenant() {
        let db = setup_channel_db().await;
        let tenant_id = Uuid::new_v4();
        let other_tenant_id = Uuid::new_v4();
        seed_tenant(&db, tenant_id, "bindings").await;
        seed_tenant(&db, other_tenant_id, "other-bindings").await;
        let service = ChannelService::new(db.clone());
        let channel_id = create_channel(&service, tenant_id, "channel").await;
        let active = seed_oauth_app(&db, tenant_id, "active").await;
        let inactive = seed_oauth_app(&db, tenant_id, "inactive").await;
        let foreign = seed_oauth_app(&db, other_tenant_id, "foreign").await;
        db.execute_raw(Statement::from_sql_and_values(
            db.get_database_backend(),
            "UPDATE oauth_apps SET is_active = FALSE WHERE id = ?",
            [inactive.into()],
        ))
        .await
        .unwrap();

        for app_id in [foreign, inactive, Uuid::new_v4()] {
            let error = service
                .bind_oauth_app(
                    channel_id,
                    BindChannelOauthAppInput {
                        oauth_app_id: app_id,
                        role: None,
                    },
                )
                .await
                .unwrap_err();
            assert!(matches!(error, ChannelError::NotFound(id) if id == app_id));
        }
        let role = "é".repeat(100);
        let binding = service
            .bind_oauth_app(
                channel_id,
                BindChannelOauthAppInput {
                    oauth_app_id: active,
                    role: Some(role.clone()),
                },
            )
            .await
            .unwrap();
        let error = service
            .bind_oauth_app(
                channel_id,
                BindChannelOauthAppInput {
                    oauth_app_id: active,
                    role: Some(format!("{role}é")),
                },
            )
            .await
            .unwrap_err();
        assert!(matches!(error, ChannelError::Validation(message) if message.contains("role")));
        let generation = crate::read_resolution_invalidation_generation(&db)
            .await
            .unwrap();
        let replay = service
            .bind_oauth_app(
                channel_id,
                BindChannelOauthAppInput {
                    oauth_app_id: active,
                    role: Some(role.clone()),
                },
            )
            .await
            .unwrap();
        assert_eq!(replay, binding);
        assert_eq!(
            crate::read_resolution_invalidation_generation(&db)
                .await
                .unwrap(),
            generation
        );
        db.execute_raw(Statement::from_sql_and_values(
            db.get_database_backend(),
            "UPDATE oauth_apps SET is_active = FALSE WHERE id = ?",
            [active.into()],
        ))
        .await
        .unwrap();
        assert!(matches!(
            service.bind_oauth_app(
                channel_id,
                BindChannelOauthAppInput {
                    oauth_app_id: active,
                    role: Some(role.clone()),
                },
            ).await,
            Err(ChannelError::NotFound(id)) if id == active
        ));
        let removed = service
            .revoke_oauth_app_binding_checked(
                channel_id,
                binding.id,
                Some(crate::BindingExpectation::Existing {
                    id: binding.id,
                    value: Some(role.clone()),
                }),
            )
            .await
            .unwrap();
        assert_eq!(removed.role.as_deref(), Some(role.as_str()));
        let detail = service.get_channel_detail(channel_id).await.unwrap();
        assert!(detail.oauth_apps.is_empty());
    }

    #[tokio::test]
    async fn bind_module_rejects_empty_slug_and_bind_oauth_app_rejects_nil_id() {
        let db = setup_channel_db().await;
        let tenant_id = Uuid::new_v4();
        seed_tenant(&db, tenant_id, "tenant-bindings").await;
        let service = ChannelService::new(db);
        let channel_id = create_channel(&service, tenant_id, "binding-test").await;

        let err_empty_module = service
            .bind_module(
                channel_id,
                crate::dto::BindChannelModuleInput {
                    module_slug: "  ".to_string(),
                    is_enabled: true,
                    settings: None,
                },
            )
            .await
            .unwrap_err();
        assert!(
            matches!(err_empty_module, ChannelError::Validation(msg) if msg.contains("module_slug"))
        );

        let err_nil_oauth = service
            .bind_oauth_app(
                channel_id,
                crate::dto::BindChannelOauthAppInput {
                    oauth_app_id: Uuid::nil(),
                    role: None,
                },
            )
            .await
            .unwrap_err();
        assert!(
            matches!(err_nil_oauth, ChannelError::Validation(msg) if msg.contains("oauth_app_id"))
        );
    }
}
