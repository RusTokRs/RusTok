//! Business logic wrapper for OAuth apps

use rustok_api::{
    PLATFORM_FALLBACK_LOCALE, Permission, locale::resolve_by_locale_with_fallback,
    normalize_locale_tag,
};
use rustok_auth::{
    OAuthAppTranslationLifecycle, oauth_app_translation_lifecycle,
    oauth_app_translation_resource_revision,
};
use sea_orm::sea_query::{Alias, OnConflict, Query};
use sea_orm::{
    ActiveModelTrait, ActiveValue, ColumnTrait, Condition, ConnectionTrait, DatabaseConnection,
    DatabaseTransaction, DbBackend, DbErr, EntityTrait, QueryFilter, QueryOrder, Set, Statement,
    TransactionTrait, TryIntoModel, entity::prelude::*,
};
use std::{future::Future, str::FromStr};
use uuid::Uuid;

use super::_entities::oauth_app_translations;
use super::_entities::oauth_apps::ActiveModel as DatabaseActiveModel;
pub use super::_entities::oauth_apps::{Column, Entity, Model, Relation};
use super::tenants;

const LEGACY_UNDETERMINED_LOCALE: &str = "und";
const MANIFEST_GENERATED_COPY_LOCALE: &str = "en";

tokio::task_local! {
    static OAUTH_RUNTIME_COPY_LOCALE: String;
}

#[derive(Clone, Debug, Default)]
pub struct ActiveModel {
    pub id: ActiveValue<Uuid>,
    pub tenant_id: ActiveValue<Uuid>,
    pub name: ActiveValue<String>,
    pub slug: ActiveValue<String>,
    pub description: ActiveValue<Option<String>>,
    pub app_type: ActiveValue<String>,
    pub icon_url: ActiveValue<Option<String>>,
    pub client_id: ActiveValue<Uuid>,
    pub client_secret_hash: ActiveValue<Option<String>>,
    pub redirect_uris: ActiveValue<Json>,
    pub scopes: ActiveValue<Json>,
    pub grant_types: ActiveValue<Json>,
    pub granted_permissions: ActiveValue<Json>,
    pub manifest_ref: ActiveValue<Option<String>>,
    pub auto_created: ActiveValue<bool>,
    pub is_active: ActiveValue<bool>,
    pub revoked_at: ActiveValue<Option<DateTimeWithTimeZone>>,
    pub last_used_at: ActiveValue<Option<DateTimeWithTimeZone>>,
    pub metadata: ActiveValue<Json>,
    pub created_at: ActiveValue<DateTimeWithTimeZone>,
    pub updated_at: ActiveValue<DateTimeWithTimeZone>,
}

#[async_trait::async_trait]
pub trait OAuthAppUpdateConnection: ConnectionTrait {
    async fn update_oauth_app_model(&self, model: ActiveModel) -> Result<Model, DbErr>;
}

#[async_trait::async_trait]
impl OAuthAppUpdateConnection for DatabaseConnection {
    async fn update_oauth_app_model(&self, model: ActiveModel) -> Result<Model, DbErr> {
        let transaction = self.begin().await?;
        let model = model.update_in_transaction(&transaction).await?;
        transaction.commit().await?;
        Ok(model)
    }
}

#[async_trait::async_trait]
impl OAuthAppUpdateConnection for DatabaseTransaction {
    async fn update_oauth_app_model(&self, model: ActiveModel) -> Result<Model, DbErr> {
        model.update_in_transaction(self).await
    }
}

impl From<Model> for ActiveModel {
    fn from(model: Model) -> Self {
        Self {
            id: Set(model.id),
            tenant_id: Set(model.tenant_id),
            name: ActiveValue::NotSet,
            slug: Set(model.slug),
            description: ActiveValue::NotSet,
            app_type: Set(model.app_type),
            icon_url: Set(model.icon_url),
            client_id: Set(model.client_id),
            client_secret_hash: Set(model.client_secret_hash),
            redirect_uris: Set(model.redirect_uris),
            scopes: Set(model.scopes),
            grant_types: Set(model.grant_types),
            granted_permissions: Set(model.granted_permissions),
            manifest_ref: Set(model.manifest_ref),
            auto_created: Set(model.auto_created),
            is_active: Set(model.is_active),
            revoked_at: Set(model.revoked_at),
            last_used_at: Set(model.last_used_at),
            metadata: Set(model.metadata),
            created_at: Set(model.created_at),
            updated_at: Set(model.updated_at),
        }
    }
}

impl ActiveModel {
    pub async fn insert(self, db: &DatabaseConnection) -> Result<Model, DbErr> {
        let transaction = db.begin().await?;
        let model = self.insert_in_transaction(&transaction).await?;
        transaction.commit().await?;
        Ok(model)
    }

    /// Keep the app, localized copy and change journal on the caller's transaction.
    pub(crate) async fn insert_in_transaction(
        self,
        transaction: &DatabaseTransaction,
    ) -> Result<Model, DbErr> {
        let name = active_value(&self.name)
            .ok_or_else(|| DbErr::Custom("OAuth app name is required".to_string()))?;
        let description = active_value(&self.description).unwrap_or(None);
        let tenant_id = active_value(&self.tenant_id)
            .ok_or_else(|| DbErr::Custom("OAuth app tenant_id is required".to_string()))?;
        let app_id = active_value(&self.id)
            .ok_or_else(|| DbErr::Custom("OAuth app id is required".to_string()))?;
        let auto_created = active_value(&self.auto_created).unwrap_or(false);
        let locale = copy_write_locale(auto_created)?;

        let pending = database_active(self);
        let mut expected: Model = pending.clone().try_into_model()?;
        let backend = transaction.get_database_backend();
        expected.created_at = persisted_app_timestamp(backend, expected.created_at)?;
        expected.updated_at = persisted_app_timestamp(backend, expected.updated_at)?;
        expected.revoked_at = expected
            .revoked_at
            .map(|at| persisted_app_timestamp(backend, at))
            .transpose()?;
        expected.last_used_at = expected
            .last_used_at
            .map(|at| persisted_app_timestamp(backend, at))
            .transpose()?;

        pending.insert(transaction).await?;
        upsert_translation(
            transaction,
            tenant_id,
            app_id,
            locale.as_str(),
            name.clone(),
            description.clone(),
        )
        .await?;
        record_translation_change(transaction, &expected, rustok_core::generate_id()).await?;
        verify_created_app(
            transaction,
            &expected,
            &locale,
            &name,
            description.as_deref(),
        )
        .await?;
        expected.name = name;
        expected.description = description;
        Ok(expected)
    }

    pub async fn update<C>(self, db: &C) -> Result<Model, DbErr>
    where
        C: OAuthAppUpdateConnection,
    {
        db.update_oauth_app_model(self).await
    }

    async fn update_in_transaction(self, db: &DatabaseTransaction) -> Result<Model, DbErr> {
        let name = active_value(&self.name);
        let description_changed = !matches!(self.description, ActiveValue::NotSet);
        let description = active_value(&self.description).unwrap_or(None);
        let tenant_id = active_value(&self.tenant_id)
            .ok_or_else(|| DbErr::Custom("OAuth app tenant_id is required".to_string()))?;
        let app_id = active_value(&self.id)
            .ok_or_else(|| DbErr::Custom("OAuth app id is required".to_string()))?;
        let auto_created = active_value(&self.auto_created).unwrap_or(false);
        let before = Entity::find_by_id(app_id)
            .filter(Column::TenantId.eq(tenant_id))
            .one(db)
            .await?
            .ok_or_else(|| DbErr::RecordNotFound(format!("OAuth app {app_id}")))?;
        let desired_is_active = active_value(&self.is_active).unwrap_or(before.is_active);
        let desired_revoked_at = active_value(&self.revoked_at).unwrap_or(before.revoked_at);
        let lifecycle_changed = translation_lifecycle(&before)
            != oauth_app_translation_lifecycle(desired_is_active, desired_revoked_at.is_some());

        let localized_update = if name.is_some() || description_changed {
            let locale = copy_write_locale(auto_created)?;
            let existing = resolve_translation(db, tenant_id, app_id, locale.as_str()).await?;
            let resolved_name = name
                .clone()
                .or_else(|| existing.as_ref().map(|row| row.name.clone()))
                .ok_or_else(|| {
                    DbErr::Custom(format!(
                        "OAuth app translation name is required for locale `{locale}`"
                    ))
                })?;
            let resolved_description = if description_changed {
                description.clone()
            } else {
                existing.as_ref().and_then(|row| row.description.clone())
            };
            let copy_changed = existing.as_ref().is_none_or(|row| {
                row.name != resolved_name || row.description != resolved_description
            });
            Some((locale, resolved_name, resolved_description, copy_changed))
        } else {
            None
        };

        let mut model = database_active(self).update(db).await?;
        let copy_changed = localized_update
            .as_ref()
            .is_some_and(|(_, _, _, changed)| *changed);
        if let Some((locale, name, description, true)) = &localized_update {
            upsert_translation(
                db,
                tenant_id,
                app_id,
                locale,
                name.clone(),
                description.clone(),
            )
            .await?;
        }
        if copy_changed || lifecycle_changed {
            record_translation_change(db, &model, rustok_core::generate_id()).await?;
        }
        if let Some((locale, name, description, _)) = localized_update {
            let copy = verify_translation(
                db,
                tenant_id,
                app_id,
                &locale,
                &name,
                description.as_deref(),
            )
            .await?;
            model.name = copy.name;
            model.description = copy.description;
        }
        Ok(model)
    }
}

pub(crate) fn persisted_app_timestamp(
    backend: DbBackend,
    value: DateTimeWithTimeZone,
) -> Result<DateTimeWithTimeZone, DbErr> {
    match backend {
        DbBackend::Postgres => {
            chrono::DateTime::<chrono::Utc>::from_timestamp_micros(value.timestamp_micros())
                .map(|at| at.fixed_offset())
                .ok_or_else(|| DbErr::Custom("Invalid OAuth app settlement timestamp".to_string()))
        }
        DbBackend::Sqlite => Ok(value),
        _ => Err(DbErr::Custom("Unsupported OAuth app database".to_string())),
    }
}

/// Read the app and its initial source copy after the verified journal write.
/// An insert's returned row alone does not include later database-side effects.
async fn verify_created_app(
    db: &DatabaseTransaction,
    expected: &Model,
    locale: &str,
    name: &str,
    description: Option<&str>,
) -> Result<(), DbErr> {
    let stored = Entity::find_by_id(expected.id)
        .filter(Column::TenantId.eq(expected.tenant_id))
        .one(db)
        .await?;
    if stored.as_ref() != Some(expected) {
        return Err(DbErr::Custom("New OAuth app did not settle".to_string()));
    }
    let translations = load_translations(db, expected.tenant_id, expected.id).await?;
    if !matches!(
        translations.as_slice(),
        [copy] if copy.locale == locale && copy.name == name && copy.description.as_deref() == description
    ) {
        return Err(DbErr::Custom(
            "New OAuth app copy did not settle".to_string(),
        ));
    }
    Ok(())
}

fn database_active(model: ActiveModel) -> DatabaseActiveModel {
    DatabaseActiveModel {
        id: model.id,
        tenant_id: model.tenant_id,
        slug: model.slug,
        app_type: model.app_type,
        icon_url: model.icon_url,
        client_id: model.client_id,
        client_secret_hash: model.client_secret_hash,
        redirect_uris: model.redirect_uris,
        scopes: model.scopes,
        grant_types: model.grant_types,
        granted_permissions: model.granted_permissions,
        manifest_ref: model.manifest_ref,
        auto_created: model.auto_created,
        is_active: model.is_active,
        revoked_at: model.revoked_at,
        last_used_at: model.last_used_at,
        metadata: model.metadata,
        created_at: model.created_at,
        updated_at: model.updated_at,
    }
}

fn active_value<T>(value: &ActiveValue<T>) -> Option<T>
where
    T: Clone + Into<sea_orm::Value>,
{
    match value {
        ActiveValue::Set(value) | ActiveValue::Unchanged(value) => Some(value.clone()),
        ActiveValue::NotSet => None,
    }
}

pub fn normalize_runtime_copy_locale(value: &str) -> Result<String, DbErr> {
    let locale = normalize_locale_tag(value).ok_or_else(|| {
        DbErr::Custom(
            "OAuth app locale must be a normalized BCP47-like tag with at most 32 bytes"
                .to_string(),
        )
    })?;
    if locale == LEGACY_UNDETERMINED_LOCALE {
        return Err(DbErr::Custom(
            "OAuth runtime copy cannot use storage-only locale `und`".to_string(),
        ));
    }
    Ok(locale)
}

pub async fn scope_runtime_copy_locale<F>(locale: String, future: F) -> F::Output
where
    F: Future,
{
    OAUTH_RUNTIME_COPY_LOCALE.scope(locale, future).await
}

fn copy_write_locale(auto_created: bool) -> Result<String, DbErr> {
    if auto_created {
        return Ok(MANIFEST_GENERATED_COPY_LOCALE.to_string());
    }
    OAUTH_RUNTIME_COPY_LOCALE
        .try_with(Clone::clone)
        .map_err(|_| {
            DbErr::Custom(
                "manual OAuth app display writes require a request-scoped effective locale"
                    .to_string(),
            )
        })
}

pub(crate) async fn upsert_translation(
    db: &DatabaseTransaction,
    tenant_id: Uuid,
    app_id: Uuid,
    locale: &str,
    name: String,
    description: Option<String>,
) -> Result<oauth_app_translations::Model, DbErr> {
    let locale = normalize_runtime_copy_locale(locale)?;
    let now: DateTimeWithTimeZone = chrono::Utc::now().into();
    let mut insert = Query::insert();
    insert
        .into_table(Alias::new("oauth_app_translations"))
        .columns([
            Alias::new("id"),
            Alias::new("tenant_id"),
            Alias::new("app_id"),
            Alias::new("locale"),
            Alias::new("name"),
            Alias::new("description"),
            Alias::new("created_at"),
            Alias::new("updated_at"),
        ])
        .values_panic([
            Uuid::new_v4().into(),
            tenant_id.into(),
            app_id.into(),
            locale.clone().into(),
            name.clone().into(),
            description.clone().into(),
            now.into(),
            now.into(),
        ])
        .on_conflict(
            OnConflict::columns([
                Alias::new("tenant_id"),
                Alias::new("app_id"),
                Alias::new("locale"),
            ])
            .update_column(Alias::new("name"))
            .update_column(Alias::new("description"))
            .update_column(Alias::new("updated_at"))
            .to_owned(),
        );
    db.execute_raw(db.get_database_backend().build(&insert))
        .await?;

    verify_translation(
        db,
        tenant_id,
        app_id,
        &locale,
        &name,
        description.as_deref(),
    )
    .await
}

async fn verify_translation(
    db: &DatabaseTransaction,
    tenant_id: Uuid,
    app_id: Uuid,
    locale: &str,
    name: &str,
    description: Option<&str>,
) -> Result<oauth_app_translations::Model, DbErr> {
    resolve_translation(db, tenant_id, app_id, locale)
        .await?
        .filter(|copy| copy.name == name && copy.description.as_deref() == description)
        .ok_or_else(|| {
            DbErr::Custom(format!(
                "OAuth app translation did not settle: app {app_id}, locale `{locale}`"
            ))
        })
}

pub async fn resolve_translation<C>(
    db: &C,
    tenant_id: Uuid,
    app_id: Uuid,
    locale: &str,
) -> Result<Option<oauth_app_translations::Model>, DbErr>
where
    C: ConnectionTrait,
{
    let locale = normalize_runtime_copy_locale(locale)?;
    oauth_app_translations::Entity::find()
        .filter(oauth_app_translations::Column::TenantId.eq(tenant_id))
        .filter(oauth_app_translations::Column::AppId.eq(app_id))
        .filter(oauth_app_translations::Column::Locale.eq(locale))
        .one(db)
        .await
}

pub async fn load_translations<C>(
    db: &C,
    tenant_id: Uuid,
    app_id: Uuid,
) -> Result<Vec<oauth_app_translations::Model>, DbErr>
where
    C: ConnectionTrait,
{
    oauth_app_translations::Entity::find()
        .filter(oauth_app_translations::Column::TenantId.eq(tenant_id))
        .filter(oauth_app_translations::Column::AppId.eq(app_id))
        .order_by_asc(oauth_app_translations::Column::Locale)
        .all(db)
        .await
}

pub async fn load_batch_translations<C>(
    db: &C,
    tenant_id: Uuid,
    app_ids: &[Uuid],
) -> Result<std::collections::HashMap<Uuid, Vec<oauth_app_translations::Model>>, DbErr>
where
    C: ConnectionTrait,
{
    if app_ids.is_empty() {
        return Ok(std::collections::HashMap::new());
    }
    let rows = oauth_app_translations::Entity::find()
        .filter(oauth_app_translations::Column::TenantId.eq(tenant_id))
        .filter(oauth_app_translations::Column::AppId.is_in(app_ids.to_vec()))
        .order_by_asc(oauth_app_translations::Column::Locale)
        .all(db)
        .await?;
    let mut map: std::collections::HashMap<Uuid, Vec<oauth_app_translations::Model>> =
        std::collections::HashMap::with_capacity(app_ids.len());
    for row in rows {
        map.entry(row.app_id).or_default().push(row);
    }
    Ok(map)
}

pub fn translation_lifecycle(app: &Model) -> OAuthAppTranslationLifecycle {
    oauth_app_translation_lifecycle(app.is_active, app.revoked_at.is_some())
}

pub fn translation_resource_revision(
    app: &Model,
    translations: &[oauth_app_translations::Model],
) -> String {
    oauth_app_translation_resource_revision(
        app.tenant_id,
        app.id,
        translations.iter().map(|translation| {
            (
                translation.locale.as_str(),
                translation.name.as_str(),
                translation.description.clone(),
            )
        }),
    )
}

/// Publish the exact copy revision and lifecycle in the caller's transaction.
pub(crate) async fn record_translation_change(
    db: &DatabaseTransaction,
    app: &Model,
    operation_id: Uuid,
) -> Result<(), DbErr> {
    let translations = load_translations(db, app.tenant_id, app.id).await?;
    if translations.is_empty() {
        // An app without presentation copy has no Translation resource to publish.
        return Ok(());
    }
    let revision = translation_resource_revision(app, &translations);
    let lifecycle = translation_lifecycle(app);
    let backend = db.get_database_backend();
    let (insert, select) = match backend {
        DbBackend::Postgres => (
            "INSERT INTO oauth_app_translation_change_journal (operation_id, tenant_id, app_id, resource_revision, lifecycle)
             VALUES ($1, $2, $3, $4, $5)",
            "SELECT resource_revision, lifecycle FROM oauth_app_translation_change_journal
             WHERE operation_id = $1 AND tenant_id = $2 AND app_id = $3",
        ),
        DbBackend::Sqlite => (
            "INSERT INTO oauth_app_translation_change_journal (operation_id, tenant_id, app_id, resource_revision, lifecycle)
             VALUES (?, ?, ?, ?, ?)",
            "SELECT resource_revision, lifecycle FROM oauth_app_translation_change_journal
             WHERE operation_id = ? AND tenant_id = ? AND app_id = ?",
        ),
        _ => return Err(DbErr::Custom("Unsupported OAuth app database".to_string())),
    };
    let written = db
        .execute_raw(Statement::from_sql_and_values(
            backend,
            insert,
            [
                operation_id.into(),
                app.tenant_id.into(),
                app.id.into(),
                revision.clone().into(),
                lifecycle.as_str().into(),
            ],
        ))
        .await?;
    let unsettled =
        || DbErr::Custom("OAuth app translation journal entry did not settle".to_string());
    if written.rows_affected() != 1 {
        return Err(unsettled());
    }
    let journal = db
        .query_one_raw(Statement::from_sql_and_values(
            backend,
            select,
            [operation_id.into(), app.tenant_id.into(), app.id.into()],
        ))
        .await?
        .ok_or_else(unsettled)?;
    if journal.try_get::<String>("", "resource_revision")? != revision
        || journal.try_get::<String>("", "lifecycle")? != lifecycle.as_str()
    {
        return Err(unsettled());
    }
    let stored = Entity::find_by_id(app.id)
        .filter(Column::TenantId.eq(app.tenant_id))
        .one(db)
        .await?
        .ok_or_else(unsettled)?;
    let settled_copy = load_translations(db, app.tenant_id, app.id).await?;
    if translation_lifecycle(&stored) != lifecycle
        || translation_resource_revision(&stored, &settled_copy) != revision
    {
        return Err(unsettled());
    }
    Ok(())
}

pub fn hydrate_with_translations_for_locale(
    mut model: Model,
    translations: &[oauth_app_translations::Model],
    requested_locale: Option<&str>,
    tenant_default_locale: Option<&str>,
) -> Model {
    let requested = requested_locale
        .and_then(normalize_locale_tag)
        .filter(|locale| locale != LEGACY_UNDETERMINED_LOCALE);
    let tenant_default = tenant_default_locale
        .and_then(normalize_locale_tag)
        .filter(|locale| locale != LEGACY_UNDETERMINED_LOCALE);
    let non_und_translations = translations
        .iter()
        .filter(|row| {
            normalize_locale_tag(&row.locale).as_deref() != Some(LEGACY_UNDETERMINED_LOCALE)
        })
        .cloned()
        .collect::<Vec<_>>();

    if non_und_translations.is_empty() {
        model.name = model.slug.clone();
        model.description = None;
        return model;
    }

    let primary = requested
        .as_deref()
        .or(tenant_default.as_deref())
        .unwrap_or(PLATFORM_FALLBACK_LOCALE);
    let resolved = resolve_by_locale_with_fallback(
        &non_und_translations,
        primary,
        tenant_default.as_deref(),
        |row| row.locale.as_str(),
    );

    if let Some(translation) = resolved.item {
        model.name = translation.name.clone();
        model.description = translation.description.clone();
    } else {
        model.name = model.slug.clone();
        model.description = None;
    }
    model
}

pub async fn hydrate_exact_translation<C>(
    db: &C,
    mut model: Model,
    locale: &str,
) -> Result<Model, DbErr>
where
    C: ConnectionTrait,
{
    let locale = normalize_runtime_copy_locale(locale)?;
    let translation = resolve_translation(db, model.tenant_id, model.id, locale.as_str())
        .await?
        .ok_or_else(|| {
            DbErr::Custom(format!(
                "OAuth app translation missing: app {}, locale `{locale}`",
                model.id
            ))
        })?;
    model.name = translation.name;
    model.description = translation.description;
    Ok(model)
}

async fn hydrate_tenant_default_or_identifier(
    db: &DatabaseConnection,
    mut model: Model,
) -> Result<Model, DbErr> {
    let tenant = tenants::find_by_id(db, model.tenant_id).await?;
    if let Some(locale) = tenant
        .as_ref()
        .and_then(|tenant| normalize_locale_tag(tenant.default_locale.as_str()))
        .filter(|locale| locale != LEGACY_UNDETERMINED_LOCALE)
        && let Some(translation) =
            resolve_translation(db, model.tenant_id, model.id, &locale).await?
    {
        model.name = translation.name;
        model.description = translation.description;
        return Ok(model);
    }

    // OAuth security identity must remain usable even when presentation copy for the
    // tenant policy locale is missing. The stable slug is an identifier, not a
    // localized fallback row, and `und` is never returned at runtime.
    model.name = model.slug.clone();
    model.description = None;
    Ok(model)
}

impl Entity {
    /// Security-only OAuth client lookup for token authentication scoped to a tenant.
    pub async fn find_active_security_by_client_id_scoped(
        db: &impl ConnectionTrait,
        tenant_id: Uuid,
        client_id: Uuid,
    ) -> Result<Option<Model>, DbErr> {
        Entity::find()
            .filter(
                Condition::all()
                    .add(Column::TenantId.eq(tenant_id))
                    .add(Column::ClientId.eq(client_id))
                    .add(Column::IsActive.eq(true))
                    .add(Column::RevokedAt.is_null()),
            )
            .one(db)
            .await
    }

    /// Security-only OAuth client lookup for token authentication.
    ///
    /// Unlike presentation-oriented `find_active_by_client_id`, this method never
    /// resolves tenant locale or translation rows. Authentication must depend only
    /// on security/configuration state so presentation-data failures cannot reject
    /// an otherwise valid bearer token.
    pub async fn find_active_security_by_client_id(
        db: &DatabaseConnection,
        client_id: Uuid,
    ) -> Result<Option<Model>, DbErr> {
        Entity::find()
            .filter(
                Condition::all()
                    .add(Column::ClientId.eq(client_id))
                    .add(Column::IsActive.eq(true))
                    .add(Column::RevokedAt.is_null()),
            )
            .one(db)
            .await
    }

    pub async fn find_active_by_client_id_scoped(
        db: &DatabaseConnection,
        tenant_id: Uuid,
        client_id: Uuid,
    ) -> Result<Option<Model>, DbErr> {
        let model = Entity::find()
            .filter(
                Condition::all()
                    .add(Column::TenantId.eq(tenant_id))
                    .add(Column::ClientId.eq(client_id))
                    .add(Column::IsActive.eq(true))
                    .add(Column::RevokedAt.is_null()),
            )
            .one(db)
            .await?;
        match model {
            Some(model) => Ok(Some(hydrate_tenant_default_or_identifier(db, model).await?)),
            None => Ok(None),
        }
    }

    pub async fn find_active_by_client_id(
        db: &DatabaseConnection,
        client_id: Uuid,
    ) -> Result<Option<Model>, DbErr> {
        let model = Entity::find()
            .filter(
                Condition::all()
                    .add(Column::ClientId.eq(client_id))
                    .add(Column::IsActive.eq(true))
                    .add(Column::RevokedAt.is_null()),
            )
            .one(db)
            .await?;
        match model {
            Some(model) => Ok(Some(hydrate_tenant_default_or_identifier(db, model).await?)),
            None => Ok(None),
        }
    }

    pub async fn find_by_tenant(
        db: &DatabaseConnection,
        tenant_id: Uuid,
    ) -> Result<Vec<Model>, DbErr> {
        Entity::find()
            .filter(Column::TenantId.eq(tenant_id))
            .all(db)
            .await
    }

    pub async fn find_active_by_tenant(
        db: &DatabaseConnection,
        tenant_id: Uuid,
    ) -> Result<Vec<Model>, DbErr> {
        Entity::find()
            .filter(
                Condition::all()
                    .add(Column::TenantId.eq(tenant_id))
                    .add(Column::IsActive.eq(true))
                    .add(Column::RevokedAt.is_null()),
            )
            .all(db)
            .await
    }

    pub async fn find_active_hydrated_for_locale_by_tenant(
        db: &DatabaseConnection,
        tenant_id: Uuid,
        requested_locale: Option<&str>,
        tenant_default_locale: Option<&str>,
    ) -> Result<Vec<Model>, DbErr> {
        let apps = Self::find_active_by_tenant(db, tenant_id).await?;
        if apps.is_empty() {
            return Ok(apps);
        }

        let app_ids = apps.iter().map(|app| app.id).collect::<Vec<_>>();
        let mut translations_by_app = load_batch_translations(db, tenant_id, &app_ids).await?;

        Ok(apps
            .into_iter()
            .map(|app| {
                let translations = translations_by_app.remove(&app.id).unwrap_or_default();
                hydrate_with_translations_for_locale(
                    app,
                    &translations,
                    requested_locale,
                    tenant_default_locale,
                )
            })
            .collect())
    }
}

#[derive(Debug, thiserror::Error)]
pub enum OAuthPermissionPolicyError {
    #[error("stored OAuth permissions are not a JSON string array")]
    InvalidJson,
    #[error("stored OAuth permission is invalid")]
    InvalidPermission,
}

impl Model {
    pub fn is_active(&self) -> bool {
        self.is_active && self.revoked_at.is_none()
    }

    pub fn is_manual(&self) -> bool {
        !self.auto_created
    }

    pub fn managed_by_manifest(&self) -> bool {
        self.auto_created && self.manifest_ref.is_some()
    }

    pub fn decoded_scopes(&self) -> Result<Vec<String>, serde_json::Error> {
        serde_json::from_value(self.scopes.clone())
    }

    pub fn scopes_list(&self) -> Vec<String> {
        self.decoded_scopes().unwrap_or_else(|_| {
            tracing::warn!(app_id = %self.id, "Failed to decode persisted OAuth scopes JSON array; defaulting to empty list");
            Vec::new()
        })
    }

    pub fn grant_types_list(&self) -> Vec<String> {
        // INVARIANT: Grant types are validated as a JSON array of strings before application persistence.
        serde_json::from_value(self.grant_types.clone()).unwrap_or_else(|error| {
            tracing::warn!(app_id = %self.id, %error, "Failed to decode persisted OAuth grant types JSON array; defaulting to empty list");
            Vec::new()
        })
    }

    pub fn granted_permissions_list(&self) -> Vec<String> {
        // INVARIANT: Granted permissions are validated as a JSON array of strings before application persistence.
        serde_json::from_value(self.granted_permissions.clone()).unwrap_or_else(|_| {
            tracing::warn!(app_id = %self.id, "Failed to decode persisted OAuth granted permissions JSON array; defaulting to empty list");
            Vec::new()
        })
    }

    pub fn parsed_granted_permissions(
        &self,
    ) -> Result<Vec<Permission>, OAuthPermissionPolicyError> {
        let permissions: Vec<String> = serde_json::from_value(self.granted_permissions.clone())
            .map_err(|_| OAuthPermissionPolicyError::InvalidJson)?;
        permissions
            .iter()
            .map(|value| {
                Permission::from_str(value)
                    .map_err(|_| OAuthPermissionPolicyError::InvalidPermission)
            })
            .collect()
    }

    pub fn redirect_uris_list(&self) -> Vec<String> {
        // INVARIANT: Redirect URIs are validated as a JSON array of strings before application persistence.
        serde_json::from_value(self.redirect_uris.clone()).unwrap_or_else(|error| {
            tracing::warn!(app_id = %self.id, %error, "Failed to decode persisted OAuth redirect URIs JSON array; defaulting to empty list");
            Vec::new()
        })
    }

    /// Runtime admission, not merely membership in the stored grant array.
    /// Embedded clients use direct sessions and never acquire OAuth grants.
    pub fn supports_grant_type(&self, grant_type: &str) -> bool {
        let compatible = match grant_type {
            "authorization_code" | "refresh_token" => {
                matches!(
                    self.app_type.as_str(),
                    "first_party" | "mobile" | "third_party"
                )
            }
            "client_credentials" => matches!(self.app_type.as_str(), "first_party" | "service"),
            _ => false,
        };
        if !compatible {
            return false;
        }
        let grants = self.grant_types_list();
        grants.iter().any(|value| value == grant_type)
            && (grant_type != "refresh_token"
                || grants.iter().any(|value| value == "authorization_code"))
    }

    pub fn can_edit(&self) -> bool {
        self.is_manual() && matches!(self.app_type.as_str(), "third_party" | "mobile" | "service")
    }

    pub fn can_rotate_secret(&self) -> bool {
        // First-party apps are public PKCE clients by default. Operators may
        // add a confidential credential later for server-side client_credentials.
        // Third-party and service apps can use confidential client credentials.
        // Mobile apps are public PKCE clients: token and revocation endpoints
        // deliberately do not authenticate them with a client secret.
        // Revocation is terminal for this credential-management operation.
        self.revoked_at.is_none()
            && matches!(
                self.app_type.as_str(),
                "first_party" | "third_party" | "service"
            )
    }

    pub fn can_revoke(&self) -> bool {
        self.is_manual() && matches!(self.app_type.as_str(), "third_party" | "mobile" | "service")
    }

    pub fn requires_user_consent(&self) -> bool {
        self.app_type == "third_party"
    }
}

#[cfg(test)]
mod tests {
    use super::Model;
    use sea_orm::prelude::DateTimeWithTimeZone;
    use uuid::Uuid;

    fn app(auto_created: bool, grants: serde_json::Value) -> Model {
        let now: DateTimeWithTimeZone = chrono::Utc::now().into();
        Model {
            id: Uuid::new_v4(),
            tenant_id: Uuid::new_v4(),
            name: "test".to_string(),
            slug: "test".to_string(),
            description: None,
            app_type: "third_party".to_string(),
            icon_url: None,
            client_id: Uuid::new_v4(),
            client_secret_hash: Some("hash".to_string()),
            redirect_uris: serde_json::json!([]),
            scopes: serde_json::json!([]),
            grant_types: grants,
            granted_permissions: serde_json::json!([]),
            manifest_ref: auto_created.then(|| "manifest".to_string()),
            auto_created,
            is_active: true,
            revoked_at: None,
            last_used_at: None,
            metadata: serde_json::json!({}),
            created_at: now,
            updated_at: now,
        }
    }

    #[test]
    fn parsed_permissions_distinguish_empty_from_malformed_policy() {
        use super::OAuthPermissionPolicyError;

        let mut app = app(false, serde_json::json!(["client_credentials"]));
        assert!(app.parsed_granted_permissions().unwrap().is_empty());
        app.granted_permissions = serde_json::json!(["modules:list"]);
        assert_eq!(
            app.parsed_granted_permissions().unwrap(),
            vec![rustok_api::Permission::MODULES_LIST]
        );

        for malformed in [
            serde_json::json!(null),
            serde_json::json!(["modules:list", 42]),
            serde_json::json!("modules:list"),
        ] {
            app.granted_permissions = malformed;
            assert!(matches!(
                app.parsed_granted_permissions(),
                Err(OAuthPermissionPolicyError::InvalidJson)
            ));
        }
        app.granted_permissions = serde_json::json!(["modules:list", "invalid"]);
        assert!(matches!(
            app.parsed_granted_permissions(),
            Err(OAuthPermissionPolicyError::InvalidPermission)
        ));
    }

    #[test]
    fn first_party_pkce_apps_without_a_secret_can_enable_server_side_credentials() {
        let mut app = app(
            true,
            serde_json::json!(["authorization_code", "refresh_token", "client_credentials"]),
        );
        app.app_type = "first_party".to_string();
        app.client_secret_hash = None;

        assert!(app.can_rotate_secret());
    }

    #[test]
    fn embedded_apps_cannot_rotate_client_secrets() {
        let mut app = app(true, serde_json::json!([]));
        app.app_type = "embedded".to_string();
        app.client_secret_hash = None;

        assert!(!app.can_rotate_secret());
    }

    #[test]
    fn revoked_apps_cannot_rotate_client_secrets() {
        let mut app = app(false, serde_json::json!(["authorization_code"]));
        app.revoked_at = Some(chrono::Utc::now().into());
        assert!(!app.can_rotate_secret());
    }

    #[test]
    fn runtime_grant_admission_enforces_application_type_and_dependencies() {
        let mut candidate = app(
            true,
            serde_json::json!([
                "authorization_code",
                "refresh_token",
                "client_credentials",
                "password"
            ]),
        );
        for (app_type, delegated, service) in [
            ("first_party", true, true),
            ("mobile", true, false),
            ("third_party", true, false),
            ("service", false, true),
            ("embedded", false, false),
            ("unknown", false, false),
            ("", false, false),
        ] {
            candidate.app_type = app_type.to_string();
            assert_eq!(
                candidate.supports_grant_type("authorization_code"),
                delegated
            );
            assert_eq!(candidate.supports_grant_type("refresh_token"), delegated);
            assert_eq!(candidate.supports_grant_type("client_credentials"), service);
            assert!(!candidate.supports_grant_type("password"));
        }

        candidate.app_type = "first_party".to_string();
        candidate.grant_types = serde_json::json!(["refresh_token"]);
        assert!(!candidate.supports_grant_type("refresh_token"));
        candidate.grant_types = serde_json::json!(["authorization_code", "refresh_token", 1]);
        assert!(!candidate.supports_grant_type("authorization_code"));
        assert!(!candidate.supports_grant_type("refresh_token"));
    }

    #[test]
    fn manual_apps_require_explicit_refresh_grant() {
        let app = app(false, serde_json::json!(["authorization_code"]));
        assert!(!app.supports_grant_type("refresh_token"));
    }

    #[test]
    fn auto_created_apps_require_explicit_refresh_grant() {
        let code_only_app = app(true, serde_json::json!(["authorization_code"]));
        assert!(!code_only_app.supports_grant_type("refresh_token"));

        let refresh_app = app(
            true,
            serde_json::json!(["authorization_code", "refresh_token"]),
        );
        assert!(refresh_app.supports_grant_type("refresh_token"));
    }

    #[test]
    fn hydrate_with_translations_falls_back_gracefully_and_ignores_und() {
        use super::super::_entities::oauth_app_translations;
        use super::hydrate_with_translations_for_locale;

        let now: DateTimeWithTimeZone = chrono::Utc::now().into();
        let mut candidate = app(false, serde_json::json!(["client_credentials"]));
        candidate.name = String::new();
        candidate.slug = "mobile-app".to_string();

        let tenant_id = candidate.tenant_id;
        let app_id = candidate.id;
        let translation = |locale: &str, name: &str| oauth_app_translations::Model {
            id: Uuid::new_v4(),
            tenant_id,
            app_id,
            locale: locale.to_string(),
            name: name.to_string(),
            description: None,
            created_at: now,
            updated_at: now,
        };

        let hydrated = hydrate_with_translations_for_locale(
            candidate.clone(),
            &[
                translation("en", "Mobile EN"),
                translation("ru", "Мобильное"),
            ],
            Some("ru"),
            Some("en"),
        );
        assert_eq!(hydrated.name, "Мобильное");

        let fallback_to_tenant_default = hydrate_with_translations_for_locale(
            candidate.clone(),
            &[
                translation("en", "Mobile EN"),
                translation("fr", "Mobile FR"),
            ],
            Some("de"),
            Some("fr"),
        );
        assert_eq!(fallback_to_tenant_default.name, "Mobile FR");

        let fallback_ignores_und_to_slug = hydrate_with_translations_for_locale(
            candidate,
            &[translation("und", "Legacy Und")],
            Some("und"),
            Some("und"),
        );
        assert_eq!(fallback_ignores_und_to_slug.name, "mobile-app");
    }
}
