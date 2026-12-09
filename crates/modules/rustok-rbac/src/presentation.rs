use async_trait::async_trait;
use chrono::Utc;
use rustok_api::{RuntimeLocale, StoredLocale, TenantRbacCatalog};
use sea_orm::entity::prelude::*;
use sea_orm::sea_query::Expr;
use sea_orm::{
    ActiveModelTrait, ConnectionTrait, DatabaseConnection, DatabaseTransaction, DbBackend,
    EntityTrait, QueryFilter, QueryOrder, Set, SqlErr, TransactionTrait,
};
use thiserror::Error;
use uuid::Uuid;

use crate::BuiltinTenantRbacCatalog;

const ROLE_KIND: &str = "role";
const PERMISSION_KIND: &str = "permission";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RbacPresentationResourceKind {
    Role,
    Permission,
}

impl RbacPresentationResourceKind {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Role => ROLE_KIND,
            Self::Permission => PERMISSION_KIND,
        }
    }

    fn from_stored(value: &str) -> Option<Self> {
        match value {
            ROLE_KIND => Some(Self::Role),
            PERMISSION_KIND => Some(Self::Permission),
            _ => None,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct RbacLocalizedPresentation {
    pub tenant_id: Uuid,
    pub resource_kind: RbacPresentationResourceKind,
    pub resource_key: String,
    pub locale: StoredLocale,
    pub name: String,
    pub description: Option<String>,
    pub copy_revision: i64,
    pub created_at: DateTimeWithTimeZone,
    pub updated_at: DateTimeWithTimeZone,
}

#[derive(Clone, Debug, PartialEq, DeriveEntityModel)]
#[sea_orm(table_name = "rbac_localized_presentations")]
struct Model {
    #[sea_orm(primary_key, auto_increment = false)]
    tenant_id: Uuid,
    #[sea_orm(primary_key, auto_increment = false)]
    resource_kind: String,
    #[sea_orm(primary_key, auto_increment = false)]
    resource_key: String,
    #[sea_orm(primary_key, auto_increment = false)]
    locale: String,
    name: String,
    description: Option<String>,
    copy_revision: i64,
    created_at: DateTimeWithTimeZone,
    updated_at: DateTimeWithTimeZone,
}

#[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
enum Relation {}

impl ActiveModelBehavior for ActiveModel {}

#[derive(Debug, Error)]
pub enum RbacPresentationStoreError {
    #[error("RBAC presentation resource is not part of the admitted owner catalog")]
    UnknownResource,
    #[error("RBAC presentation row was not found")]
    NotFound,
    #[error("RBAC presentation row already exists")]
    AlreadyExists,
    #[error("RBAC presentation revision conflict; expected {expected}")]
    RevisionConflict { expected: i64 },
    #[error("RBAC presentation row contains an invalid stored resource kind")]
    InvalidStoredResourceKind,
    #[error("RBAC presentation row contains an invalid stored locale")]
    InvalidStoredLocale,
    #[error("RBAC presentation storage failed: {0}")]
    Storage(String),
}

impl From<DbErr> for RbacPresentationStoreError {
    fn from(error: DbErr) -> Self {
        Self::Storage(error.to_string())
    }
}

#[async_trait]
pub trait RbacPresentationStore: Send + Sync {
    async fn find_exact(
        &self,
        tenant_id: Uuid,
        resource_kind: RbacPresentationResourceKind,
        resource_key: &str,
        locale: &StoredLocale,
    ) -> Result<Option<RbacLocalizedPresentation>, RbacPresentationStoreError>;

    async fn list_for_resource(
        &self,
        tenant_id: Uuid,
        resource_kind: RbacPresentationResourceKind,
        resource_key: &str,
    ) -> Result<Vec<RbacLocalizedPresentation>, RbacPresentationStoreError>;

    async fn create_source(
        &self,
        tenant_id: Uuid,
        resource_kind: RbacPresentationResourceKind,
        resource_key: &str,
        source_locale: RuntimeLocale,
        name: String,
        description: Option<String>,
    ) -> Result<RbacLocalizedPresentation, RbacPresentationStoreError>;

    async fn compare_and_set_source(
        &self,
        tenant_id: Uuid,
        resource_kind: RbacPresentationResourceKind,
        resource_key: &str,
        source_locale: &RuntimeLocale,
        expected_copy_revision: i64,
        name: String,
        description: Option<String>,
    ) -> Result<RbacLocalizedPresentation, RbacPresentationStoreError>;
}

fn next_copy_revision(revision: i64) -> Result<i64, DbErr> {
    revision
        .checked_add(1)
        .ok_or_else(|| DbErr::Custom("RBAC presentation copy revision exhausted".into()))
}

#[cfg(feature = "graphql")]
pub(crate) struct RoleCopyPatch<'a> {
    pub name: Option<&'a str>,
    pub description: Option<Option<&'a str>>,
    pub fallback_name: &'a str,
    pub fallback_description: Option<&'a str>,
}

#[cfg(feature = "graphql")]
#[derive(Debug, Error)]
pub(crate) enum RoleCopyWriteError {
    #[error("RBAC localized role copy changed")]
    Conflict,
    #[error(transparent)]
    Database(#[from] DbErr),
}

#[derive(Clone)]
pub struct SeaOrmRbacPresentationStore {
    db: DatabaseConnection,
}

impl SeaOrmRbacPresentationStore {
    pub fn new(db: DatabaseConnection) -> Self {
        Self { db }
    }

    fn ensure_known_resource(
        tenant_id: Uuid,
        resource_kind: RbacPresentationResourceKind,
        resource_key: &str,
    ) -> Result<(), RbacPresentationStoreError> {
        let catalog = BuiltinTenantRbacCatalog;
        let known = match resource_kind {
            RbacPresentationResourceKind::Role => catalog
                .roles(tenant_id)
                .into_iter()
                .any(|role| role.slug == resource_key),
            RbacPresentationResourceKind::Permission => catalog
                .permissions(tenant_id)
                .into_iter()
                .any(|permission| permission.slug == resource_key),
        };
        if known {
            Ok(())
        } else {
            Err(RbacPresentationStoreError::UnknownResource)
        }
    }

    async fn load_model_on<C>(
        connection: &C,
        tenant_id: Uuid,
        resource_kind: RbacPresentationResourceKind,
        resource_key: &str,
        locale: &StoredLocale,
    ) -> Result<Option<Model>, DbErr>
    where
        C: ConnectionTrait,
    {
        Entity::find_by_id((
            tenant_id,
            resource_kind.as_str().to_owned(),
            resource_key.to_owned(),
            locale.as_str().to_owned(),
        ))
        .one(connection)
        .await
    }

    async fn find_exact_on<C>(
        connection: &C,
        tenant_id: Uuid,
        resource_kind: RbacPresentationResourceKind,
        resource_key: &str,
        locale: &StoredLocale,
    ) -> Result<Option<RbacLocalizedPresentation>, RbacPresentationStoreError>
    where
        C: ConnectionTrait,
    {
        Self::load_model_on(connection, tenant_id, resource_kind, resource_key, locale)
            .await?
            .map(try_into_domain)
            .transpose()
    }

    async fn create_source_on<C>(
        connection: &C,
        tenant_id: Uuid,
        resource_kind: RbacPresentationResourceKind,
        resource_key: &str,
        source_locale: RuntimeLocale,
        name: String,
        description: Option<String>,
    ) -> Result<RbacLocalizedPresentation, RbacPresentationStoreError>
    where
        C: ConnectionTrait,
    {
        Self::ensure_known_resource(tenant_id, resource_kind, resource_key)?;
        let locale = StoredLocale::from(source_locale);
        let row = Self::insert_copy_on(
            connection,
            tenant_id,
            resource_kind,
            resource_key,
            &locale,
            name,
            description,
        )
        .await
        .map_err(|error| match error.sql_err() {
            Some(SqlErr::UniqueConstraintViolation(_)) => RbacPresentationStoreError::AlreadyExists,
            _ => error.into(),
        })?;
        try_into_domain(row)
    }

    // Both the translation store and the role control plane use these
    // transaction-local copy writers. Keep driver errors intact for the
    // control plane's rollback-only retry boundary.
    async fn insert_copy_on<C: ConnectionTrait>(
        connection: &C,
        tenant_id: Uuid,
        resource_kind: RbacPresentationResourceKind,
        resource_key: &str,
        locale: &StoredLocale,
        name: String,
        description: Option<String>,
    ) -> Result<Model, DbErr> {
        let now = Utc::now().fixed_offset();
        ActiveModel {
            tenant_id: Set(tenant_id),
            resource_kind: Set(resource_kind.as_str().to_owned()),
            resource_key: Set(resource_key.to_owned()),
            locale: Set(locale.as_str().to_owned()),
            name: Set(name.clone()),
            description: Set(description.clone()),
            copy_revision: Set(1),
            created_at: Set(now),
            updated_at: Set(now),
        }
        .insert(connection)
        .await?;

        Self::verify_copy_on(
            connection,
            tenant_id,
            resource_kind,
            resource_key,
            locale,
            1,
            &name,
            description.as_deref(),
        )
        .await
    }

    async fn verify_copy_on<C: ConnectionTrait>(
        connection: &C,
        tenant_id: Uuid,
        resource_kind: RbacPresentationResourceKind,
        resource_key: &str,
        locale: &StoredLocale,
        revision: i64,
        name: &str,
        description: Option<&str>,
    ) -> Result<Model, DbErr> {
        let persisted =
            Self::load_model_on(connection, tenant_id, resource_kind, resource_key, locale)
                .await?
                .ok_or_else(|| DbErr::Custom("RBAC presentation copy is missing".into()))?;
        if persisted.copy_revision != revision
            || persisted.name != name
            || persisted.description.as_deref() != description
        {
            return Err(DbErr::Custom(
                "RBAC presentation write did not persist the requested copy".into(),
            ));
        }
        Ok(persisted)
    }

    async fn update_copy_on(
        connection: &DatabaseTransaction,
        current: &Model,
        next_revision: i64,
        name: &str,
        description: Option<&str>,
    ) -> Result<u64, DbErr> {
        let result = Entity::update_many()
            .col_expr(Column::Name, Expr::value(name.to_owned()))
            .col_expr(
                Column::Description,
                Expr::value(description.map(str::to_owned)),
            )
            .col_expr(Column::CopyRevision, Expr::value(next_revision))
            .col_expr(Column::UpdatedAt, Expr::value(Utc::now().fixed_offset()))
            .filter(Column::TenantId.eq(current.tenant_id))
            .filter(Column::ResourceKind.eq(current.resource_kind.clone()))
            .filter(Column::ResourceKey.eq(current.resource_key.clone()))
            .filter(Column::Locale.eq(current.locale.clone()))
            .filter(Column::CopyRevision.eq(current.copy_revision))
            .exec(connection)
            .await?;
        Ok(result.rows_affected)
    }

    /// The caller holds the role mutation fence and owns commit/rollback.
    /// Merge against the exact locale copy; absence and a stored NULL
    /// description are distinct. A concurrent translation edit must not be
    /// overwritten by a stale partial patch.
    #[cfg(feature = "graphql")]
    pub(crate) async fn sync_builtin_role_copy_on(
        connection: &DatabaseTransaction,
        tenant_id: Uuid,
        resource_key: &str,
        builtin: &rustok_core::UserRole,
        locale: &StoredLocale,
        patch: RoleCopyPatch<'_>,
        observation: &crate::control_plane::RoleCopyObservation,
    ) -> Result<(), RoleCopyWriteError> {
        let kind = RbacPresentationResourceKind::Role;
        let current =
            Self::load_model_on(connection, tenant_id, kind, resource_key, locale).await?;
        if current.as_ref().map(|copy| copy.copy_revision) != observation.exact_revision {
            return Err(RoleCopyWriteError::Conflict);
        }
        let name = match (patch.name, &current) {
            (Some(name), _) => name.to_owned(),
            (None, Some(copy)) => copy.name.clone(),
            (None, None) => crate::control_plane::builtin_role_display_name(
                builtin,
                patch.fallback_name,
                None,
                observation.source_name.clone(),
            ),
        };
        let description = patch.description.unwrap_or_else(|| {
            current.as_ref().map_or(patch.fallback_description, |copy| {
                copy.description.as_deref()
            })
        });

        match current.as_ref() {
            None => {
                Self::insert_copy_on(
                    connection,
                    tenant_id,
                    kind,
                    resource_key,
                    locale,
                    name,
                    description.map(str::to_owned),
                )
                .await
                .map_err(|error| {
                    if matches!(error.sql_err(), Some(SqlErr::UniqueConstraintViolation(_))) {
                        RoleCopyWriteError::Conflict
                    } else {
                        RoleCopyWriteError::Database(error)
                    }
                })?;
            }
            Some(copy) => {
                if copy.name == name && copy.description.as_deref() == description {
                    return Ok(());
                }
                let revision = next_copy_revision(copy.copy_revision)?;
                if Self::update_copy_on(connection, copy, revision, &name, description).await? != 1
                {
                    if Self::load_model_on(connection, tenant_id, kind, resource_key, locale)
                        .await?
                        .as_ref()
                        .map(|latest| latest.copy_revision)
                        != observation.exact_revision
                    {
                        return Err(RoleCopyWriteError::Conflict);
                    }
                    return Err(
                        DbErr::Custom("RBAC presentation update was not persisted".into()).into(),
                    );
                }
                Self::verify_copy_on(
                    connection,
                    tenant_id,
                    kind,
                    resource_key,
                    locale,
                    revision,
                    &name,
                    description,
                )
                .await?;
            }
        }
        Ok(())
    }

    async fn compare_and_set_source_on(
        connection: &DatabaseTransaction,
        tenant_id: Uuid,
        resource_kind: RbacPresentationResourceKind,
        resource_key: &str,
        source_locale: &RuntimeLocale,
        expected_copy_revision: i64,
        name: String,
        description: Option<String>,
    ) -> Result<RbacLocalizedPresentation, RbacPresentationStoreError> {
        Self::ensure_known_resource(tenant_id, resource_kind, resource_key)?;
        let locale = StoredLocale::from(source_locale.clone());
        // SQLite cannot upgrade a stale read snapshot to a writer. Admit the
        // write transaction before observing the revision, even for a replay.
        if connection.get_database_backend() == DbBackend::Sqlite {
            connection
                .execute_unprepared(
                    "UPDATE rbac_localized_presentations SET copy_revision = copy_revision WHERE 0",
                )
                .await?;
        }
        let current =
            Self::load_model_on(connection, tenant_id, resource_kind, resource_key, &locale)
                .await?
                .ok_or(RbacPresentationStoreError::NotFound)?;
        if current.copy_revision < 1 {
            return Err(RbacPresentationStoreError::Storage(
                "invalid RBAC presentation copy revision".into(),
            ));
        }
        if current.copy_revision != expected_copy_revision {
            return Err(RbacPresentationStoreError::RevisionConflict {
                expected: expected_copy_revision,
            });
        }
        if current.name == name && current.description == description {
            return try_into_domain(current);
        }

        let next_revision = next_copy_revision(current.copy_revision)?;
        let rows_affected = Self::update_copy_on(
            connection,
            &current,
            next_revision,
            &name,
            description.as_deref(),
        )
        .await?;

        if rows_affected == 0 {
            return match Self::load_model_on(
                connection,
                tenant_id,
                resource_kind,
                resource_key,
                &locale,
            )
            .await?
            {
                Some(_) => Err(RbacPresentationStoreError::RevisionConflict {
                    expected: expected_copy_revision,
                }),
                None => Err(RbacPresentationStoreError::NotFound),
            };
        }

        if rows_affected != 1 {
            return Err(RbacPresentationStoreError::Storage(
                "RBAC presentation update affected an unexpected number of rows".into(),
            ));
        }
        // Keep the write lock through readback and commit. A later writer
        // cannot substitute its revision or copy for this operation's result.
        let updated = Self::verify_copy_on(
            connection,
            tenant_id,
            resource_kind,
            resource_key,
            &locale,
            next_revision,
            &name,
            description.as_deref(),
        )
        .await?;
        try_into_domain(updated)
    }
}

#[async_trait]
impl RbacPresentationStore for SeaOrmRbacPresentationStore {
    async fn find_exact(
        &self,
        tenant_id: Uuid,
        resource_kind: RbacPresentationResourceKind,
        resource_key: &str,
        locale: &StoredLocale,
    ) -> Result<Option<RbacLocalizedPresentation>, RbacPresentationStoreError> {
        Self::find_exact_on(&self.db, tenant_id, resource_kind, resource_key, locale).await
    }

    async fn list_for_resource(
        &self,
        tenant_id: Uuid,
        resource_kind: RbacPresentationResourceKind,
        resource_key: &str,
    ) -> Result<Vec<RbacLocalizedPresentation>, RbacPresentationStoreError> {
        Entity::find()
            .filter(Column::TenantId.eq(tenant_id))
            .filter(Column::ResourceKind.eq(resource_kind.as_str()))
            .filter(Column::ResourceKey.eq(resource_key))
            .order_by_asc(Column::Locale)
            .all(&self.db)
            .await?
            .into_iter()
            .map(try_into_domain)
            .collect()
    }

    async fn create_source(
        &self,
        tenant_id: Uuid,
        resource_kind: RbacPresentationResourceKind,
        resource_key: &str,
        source_locale: RuntimeLocale,
        name: String,
        description: Option<String>,
    ) -> Result<RbacLocalizedPresentation, RbacPresentationStoreError> {
        let tx = self.db.begin().await?;
        let result = Self::create_source_on(
            &tx,
            tenant_id,
            resource_kind,
            resource_key,
            source_locale,
            name,
            description,
        )
        .await;
        finish_presentation_write(tx, result).await
    }

    async fn compare_and_set_source(
        &self,
        tenant_id: Uuid,
        resource_kind: RbacPresentationResourceKind,
        resource_key: &str,
        source_locale: &RuntimeLocale,
        expected_copy_revision: i64,
        name: String,
        description: Option<String>,
    ) -> Result<RbacLocalizedPresentation, RbacPresentationStoreError> {
        let tx = self.db.begin().await?;
        let result = Self::compare_and_set_source_on(
            &tx,
            tenant_id,
            resource_kind,
            resource_key,
            source_locale,
            expected_copy_revision,
            name,
            description,
        )
        .await;
        finish_presentation_write(tx, result).await
    }
}

async fn finish_presentation_write(
    tx: DatabaseTransaction,
    result: Result<RbacLocalizedPresentation, RbacPresentationStoreError>,
) -> Result<RbacLocalizedPresentation, RbacPresentationStoreError> {
    match result {
        Ok(value) => {
            tx.commit().await?;
            Ok(value)
        }
        Err(error) => {
            tx.rollback().await.map_err(|rollback_error| {
                RbacPresentationStoreError::Storage(format!(
                    "RBAC presentation write failed: {error}; rollback failed: {rollback_error}"
                ))
            })?;
            Err(error)
        }
    }
}

fn try_into_domain(model: Model) -> Result<RbacLocalizedPresentation, RbacPresentationStoreError> {
    if model.copy_revision < 1 {
        return Err(RbacPresentationStoreError::Storage(
            "invalid RBAC presentation copy revision".into(),
        ));
    }
    let resource_kind = RbacPresentationResourceKind::from_stored(&model.resource_kind)
        .ok_or(RbacPresentationStoreError::InvalidStoredResourceKind)?;
    let locale = StoredLocale::new(&model.locale)
        .map_err(|_| RbacPresentationStoreError::InvalidStoredLocale)?;
    Ok(RbacLocalizedPresentation {
        tenant_id: model.tenant_id,
        resource_kind,
        resource_key: model.resource_key,
        locale,
        name: model.name,
        description: model.description,
        copy_revision: model.copy_revision,
        created_at: model.created_at,
        updated_at: model.updated_at,
    })
}

#[cfg(test)]
mod tests {
    use sea_orm::Database;
    use sea_orm_migration::prelude::{MigrationTrait, SchemaManager};

    use super::*;

    async fn store() -> SeaOrmRbacPresentationStore {
        let database = Database::connect("sqlite::memory:")
            .await
            .expect("SQLite RBAC presentation database should connect");
        let manager = SchemaManager::new(&database);
        crate::m20260914_000001_localized_presentations::Migration
            .up(&manager)
            .await
            .expect("RBAC presentation migration should apply");
        SeaOrmRbacPresentationStore::new(database)
    }

    #[test]
    fn canonical_source_writes_reject_unknown_provenance() {
        assert!(RuntimeLocale::new("und").is_err());
    }

    #[tokio::test]
    async fn source_copy_is_identity_bound_and_uses_copy_only_cas() {
        let store = store().await;
        let tenant_id = Uuid::new_v4();
        let source_locale = RuntimeLocale::new("en").expect("concrete source locale");
        let stored_locale = StoredLocale::from(source_locale.clone());

        assert!(matches!(
            store
                .create_source(
                    tenant_id,
                    RbacPresentationResourceKind::Role,
                    "not-a-role",
                    source_locale.clone(),
                    "Unknown".to_string(),
                    None,
                )
                .await,
            Err(RbacPresentationStoreError::UnknownResource)
        ));

        let created = store
            .create_source(
                tenant_id,
                RbacPresentationResourceKind::Role,
                "admin",
                source_locale.clone(),
                "Administrator".to_string(),
                Some("Tenant administrator".to_string()),
            )
            .await
            .expect("known role presentation should persist");
        assert_eq!(created.copy_revision, 1);

        let replay = store
            .compare_and_set_source(
                tenant_id,
                RbacPresentationResourceKind::Role,
                "admin",
                &source_locale,
                1,
                "Administrator".to_string(),
                Some("Tenant administrator".to_string()),
            )
            .await
            .expect("exact presentation replay should be idempotent");
        assert_eq!(replay.copy_revision, 1);

        let changed = store
            .compare_and_set_source(
                tenant_id,
                RbacPresentationResourceKind::Role,
                "admin",
                &source_locale,
                1,
                "Admin".to_string(),
                Some("Tenant administrator".to_string()),
            )
            .await
            .expect("copy-only update should succeed");
        assert_eq!(changed.copy_revision, 2);
        assert_eq!(changed.locale, stored_locale);
        assert!(matches!(
            store
                .compare_and_set_source(
                    tenant_id,
                    RbacPresentationResourceKind::Role,
                    "admin",
                    &source_locale,
                    1,
                    "Stale".into(),
                    None,
                )
                .await,
            Err(RbacPresentationStoreError::RevisionConflict { expected: 1 })
        ));
        assert!(matches!(
            store
                .create_source(
                    tenant_id,
                    RbacPresentationResourceKind::Role,
                    "admin",
                    source_locale,
                    "Duplicate".into(),
                    None,
                )
                .await,
            Err(RbacPresentationStoreError::AlreadyExists)
        ));
        assert_eq!(
            store
                .find_exact(
                    tenant_id,
                    RbacPresentationResourceKind::Role,
                    "admin",
                    &stored_locale
                )
                .await
                .unwrap()
                .unwrap(),
            changed
        );
    }

    #[tokio::test]
    async fn exhausted_copy_revision_rejects_changes_without_corrupting_storage() {
        let store = store().await;
        let tenant_id = Uuid::new_v4();
        let locale = RuntimeLocale::new("en").unwrap();
        let kind = RbacPresentationResourceKind::Role;
        store
            .create_source(
                tenant_id,
                kind,
                "admin",
                locale.clone(),
                "Original".into(),
                None,
            )
            .await
            .unwrap();
        store
            .db
            .execute_unprepared(
                "UPDATE rbac_localized_presentations SET copy_revision = 9223372036854775807",
            )
            .await
            .unwrap();

        assert!(matches!(
            store
                .compare_and_set_source(
                    tenant_id,
                    kind,
                    "admin",
                    &locale,
                    i64::MAX,
                    "Changed".into(),
                    None,
                )
                .await,
            Err(RbacPresentationStoreError::Storage(_))
        ));
        let unchanged = store
            .compare_and_set_source(
                tenant_id,
                kind,
                "admin",
                &locale,
                i64::MAX,
                "Original".into(),
                None,
            )
            .await
            .unwrap();
        assert_eq!(unchanged.copy_revision, i64::MAX);
        assert_eq!(unchanged.name, "Original");
    }

    #[tokio::test]
    async fn rewritten_copy_readback_rolls_back_creation() {
        let store = store().await;
        let tenant_id = Uuid::new_v4();
        let locale = RuntimeLocale::new("en").unwrap();
        let kind = RbacPresentationResourceKind::Role;
        store.db.execute_unprepared(
            "CREATE TRIGGER rewrite_new_copy AFTER INSERT ON rbac_localized_presentations \
             BEGIN UPDATE rbac_localized_presentations SET name = 'Rewritten' WHERE tenant_id = NEW.tenant_id; END",
        ).await.unwrap();
        assert!(matches!(
            store
                .create_source(
                    tenant_id,
                    kind,
                    "admin",
                    locale.clone(),
                    "Requested".into(),
                    None
                )
                .await,
            Err(RbacPresentationStoreError::Storage(_))
        ));
        assert!(
            store
                .find_exact(tenant_id, kind, "admin", &StoredLocale::from(locale))
                .await
                .unwrap()
                .is_none()
        );
    }

    #[tokio::test]
    async fn rewritten_copy_readback_rolls_back_the_update() {
        let store = store().await;
        let tenant_id = Uuid::new_v4();
        let locale = RuntimeLocale::new("en").unwrap();
        let kind = RbacPresentationResourceKind::Role;
        let original = store
            .create_source(
                tenant_id,
                kind,
                "admin",
                locale.clone(),
                "Original".into(),
                None,
            )
            .await
            .unwrap();
        store.db.execute_unprepared(
            "CREATE TRIGGER rewrite_rbac_copy AFTER UPDATE OF name ON rbac_localized_presentations \
             BEGIN UPDATE rbac_localized_presentations SET name = 'Rewritten' WHERE tenant_id = NEW.tenant_id; END",
        ).await.unwrap();
        assert!(matches!(
            store
                .compare_and_set_source(
                    tenant_id,
                    kind,
                    "admin",
                    &locale,
                    1,
                    "Changed".into(),
                    None,
                )
                .await,
            Err(RbacPresentationStoreError::Storage(_))
        ));
        assert_eq!(
            store
                .find_exact(tenant_id, kind, "admin", &StoredLocale::from(locale))
                .await
                .unwrap()
                .unwrap(),
            original
        );
    }
}
