//! Embedded data access for bound owner tables.
//! The model describes business columns only. The physical partition column,
//! connection, queries and transaction handles stay inside this adapter.

use std::marker::PhantomData;

use axum::{
    extract::{FromRef, FromRequestParts},
    http::{StatusCode, request::Parts},
};
use sea_orm::{
    ActiveModelTrait, ColumnTrait, ConnectionTrait, DatabaseConnection, DbBackend, DbErr,
    EntityTrait, IdenStatic, IsolationLevel, Iterable, ModelTrait, PaginatorTrait,
    PrimaryKeyToColumn, PrimaryKeyTrait, QueryFilter, QueryOrder, QuerySelect,
    SqliteTransactionMode, Statement, TransactionOptions, TransactionTrait, Value,
    sea_query::{Alias, Expr, ExprTrait, Query},
};
use uuid::Uuid;

use crate::{
    AuthContextExtension, HostRuntimeContext, PortActor, PortContext, StorageScope, TenantContext,
    TenantContextExt,
};

/// Reserved physical column for shared native storage.
pub const PARTITION: &str = "tenant_id";

/// Shared by single-table access and event-bearing aggregate transactions.
pub fn partition_filter(partition: Uuid) -> Expr {
    Expr::col(Alias::new(PARTITION)).eq(partition)
}

/// Infrastructure discovery and correlated subqueries. Never select an
/// application row by an untrusted routing hint.
pub fn partition_key<E: EntityTrait>() -> Expr {
    Expr::col((E::default(), Alias::new(PARTITION)))
}

pub fn same_partition<E: EntityTrait, F: EntityTrait>() -> Expr {
    partition_key::<E>().eq(partition_key::<F>())
}

/// Resolve a globally unique, opaque bearer credential and its binding in
/// one read. The caller must verify expiry and current admission before
/// serving data. A request binding, when present, is always restrictive.
pub async fn lookup_credential<E: EntityTrait>(
    db: &DatabaseConnection,
    expected: Option<StorageScope>,
    digest_column: E::Column,
    digest: String,
) -> Result<Option<(StorageScope, E::Model)>, DbErr> {
    use sea_orm::{FromQueryResult, QueryTrait};
    if digest.is_empty() {
        return Ok(None);
    }
    let mut query = E::find()
        .filter(digest_column.eq(digest))
        .expr_as(partition_key::<E>(), PARTITION)
        .limit(1);
    if let Some(scope) = expected {
        query = query.filter(scope.predicate::<E>());
    }
    let Some(row) = db
        .query_one_raw(query.build(db.get_database_backend()))
        .await?
    else {
        return Ok(None);
    };
    let scope = StorageScope::try_from(row.try_get::<Uuid>("", PARTITION)?)
        .map_err(|_| DbErr::Custom("Invalid credential binding".into()))?;
    Ok(Some((scope, E::Model::from_query_result(&row, "")?)))
}

/// Ordered bindings for an explicit operator sweep. Background workers use
/// next_work_partition to avoid materializing the full set.
pub async fn work_partitions<E: EntityTrait>(
    db: &DatabaseConnection,
    query: sea_orm::Select<E>,
) -> Result<Vec<StorageScope>, DbErr> {
    let key = partition_key::<E>();
    query
        .select_only()
        .expr(key.clone())
        .distinct()
        .order_by_asc(key)
        .into_tuple::<Uuid>()
        .all(db)
        .await?
        .into_iter()
        .map(|id| {
            StorageScope::try_from(id).map_err(|_| DbErr::Custom("Invalid work binding".into()))
        })
        .collect()
}

/// Discover only the routing key of the next work item. Start in owner
/// order, then rotate across partitions and wrap around when necessary.
pub async fn next_work_partition<E: EntityTrait>(
    db: &DatabaseConnection,
    query: sea_orm::Select<E>,
    after: Option<Uuid>,
    first_order: &[E::Column],
) -> Result<Option<Uuid>, DbErr> {
    let key = partition_key::<E>();
    let mut query = query
        .select_only()
        .expr(key.clone())
        .filter(key.clone().is_not_null());
    if let Some(after) = after {
        query = query.order_by_asc(key.clone());
        if let Some(id) = query
            .clone()
            .filter(key.gt(after))
            .into_tuple::<Uuid>()
            .one(db)
            .await?
        {
            return Ok(Some(id));
        }
    } else if first_order.is_empty() {
        query = query.order_by_asc(key);
    } else {
        for col in first_order {
            query = query.order_by_asc(*col);
        }
    }
    query.into_tuple::<Uuid>().one(db).await
}

/// An admitted native request. Only display defaults and the routing
/// receipt needed to detect a changed browser session leave the host.
pub struct RequestStorage {
    pub scope: StorageScope,
    pub default_locale: String,
    pub slug: String,
}

fn admitted_request(parts: &Parts) -> Result<&TenantContext, (StatusCode, &'static str)> {
    let active = parts
        .tenant_context()
        .ok_or((StatusCode::FORBIDDEN, "Missing storage admission"))?;
    if parts
        .extensions
        .get::<AuthContextExtension>()
        .is_some_and(|auth| !active.matches_actor(&auth.0))
    {
        return Err((StatusCode::FORBIDDEN, "Storage admission changed"));
    }
    Ok(active)
}

impl<S: Send + Sync> FromRequestParts<S> for RequestStorage {
    type Rejection = (StatusCode, &'static str);

    async fn from_request_parts(parts: &mut Parts, _: &S) -> Result<Self, Self::Rejection> {
        let active = admitted_request(parts)?;
        Ok(Self {
            scope: StorageScope::from_active(active)
                .map_err(|_| (StatusCode::FORBIDDEN, "Storage admission refused"))?,
            default_locale: active.default_locale.clone(),
            slug: active.slug.clone(),
        })
    }
}

impl StorageScope {
    pub fn from_active(active: &TenantContext) -> Result<Self, crate::PortError> {
        if !active.is_active {
            return Err(crate::PortError::forbidden(
                "storage.inactive",
                "Inactive storage binding",
            ));
        }
        Self::try_from(active.id)
    }

    pub fn admitted(
        active: &TenantContext,
        actor: Option<&crate::AuthContext>,
        hint: Option<Uuid>,
    ) -> Result<Self, crate::PortError> {
        let scope = Self::from_active(active)?;
        if hint.is_some_and(|id| !scope.matches(id))
            || actor.is_some_and(|auth| !active.matches_actor(auth))
        {
            return Err(crate::PortError::forbidden(
                "storage.changed",
                "Storage admission changed",
            ));
        }
        Ok(scope)
    }

    pub fn matches_actor(self, actor: &crate::AuthContext) -> bool {
        !actor.user_id.is_nil() && self.matches(actor.tenant_id)
    }

    /// Stored grant check for existing native adapters. Host admission still
    /// checks effective policy, including dependencies and maintenance.
    pub async fn module_enabled(
        self,
        db: &DatabaseConnection,
        module: &str,
    ) -> Result<bool, DbErr> {
        crate::is_tenant_module_enabled(db, self.for_adapter(), module).await
    }

    /// Read the active binding before GraphQL field resolution, e.g. for
    /// rate limiting. Field resolvers must still check caller admission.
    pub fn graphql_extension(
        ctx: &async_graphql::extensions::ExtensionContext<'_>,
    ) -> Option<Self> {
        Self::from_active(ctx.data_opt::<TenantContext>()?).ok()
    }

    /// Optional legacy request hints may confirm, but never select, the binding.
    pub fn graphql<'a>(
        ctx: &'a async_graphql::Context<'_>,
        hint: Option<Uuid>,
    ) -> async_graphql::Result<(Self, &'a str)> {
        let active = ctx.data::<TenantContext>()?;
        let denied = || {
            <async_graphql::FieldError as crate::graphql::GraphQLError>::permission_denied(
                "Storage admission changed",
            )
        };
        let scope = Self::admitted(active, ctx.data_opt::<crate::AuthContext>(), hint)
            .map_err(|_| denied())?;
        Ok((scope, active.default_locale.as_str()))
    }

    /// Qualified predicate for joined selects, conditional updates and deletes.
    pub fn predicate<E: EntityTrait>(self) -> Expr {
        partition_key::<E>().eq(self.for_adapter())
    }

    /// Native owner selection with a mandatory partition predicate.
    pub fn rows<E: EntityTrait>(self) -> sea_orm::Select<E> {
        E::find().filter(self.predicate::<E>())
    }

    /// Repeat the binding when reading children, even after an earlier
    /// scoped lookup. A root may have been removed and recreated in between.
    pub fn children<E, C>(self) -> sea_orm::Select<C>
    where
        E: EntityTrait,
        C: EntityTrait + sea_orm::Related<E>,
    {
        C::find()
            .inner_join(E::default())
            .filter(self.predicate::<E>())
    }

    /// Insert complete business rows, including composite-key associations.
    /// An empty batch is valid when all links are being removed.
    pub async fn insert_on<E: EntityTrait>(
        self,
        tx: &sea_orm::DatabaseTransaction,
        rows: impl IntoIterator<Item = E::Model, IntoIter: Send>,
    ) -> Result<(), DbErr> {
        self.write_rows::<E>(tx, rows, None).await.map(|_| ())
    }

    /// Insert through an existing owner model that still exposes the physical
    /// partition column. The adapter supplies the binding and SeaORM returns the
    /// saved row with its database-generated values.
    pub async fn insert_legacy_on<E: EntityTrait>(
        self,
        tx: &sea_orm::DatabaseTransaction,
        mut row: E::ActiveModel,
    ) -> Result<E::Model, DbErr>
    where
        E::ActiveModel: sea_orm::ActiveModelBehavior + Send,
        E::Model: sea_orm::IntoActiveModel<E::ActiveModel>,
    {
        let partition = E::Column::iter()
            .find(|column| column.as_str() == PARTITION)
            .ok_or_else(|| DbErr::Custom("Legacy model has no storage partition column".into()))?;
        if !row.is_not_set(partition) {
            return Err(DbErr::Custom(
                "Storage partition must be supplied by the binding".into(),
            ));
        }
        row.set(partition, self.for_adapter().into());
        row.insert(tx).await
    }

    /// Append a row with a database-generated key. Unset columns use the
    /// database defaults, including timestamps. The caller owns the transaction.
    pub async fn insert_generated_on<E: EntityTrait>(
        self,
        tx: &sea_orm::DatabaseTransaction,
        mut row: E::ActiveModel,
    ) -> Result<(), DbErr> {
        if !E::PrimaryKey::auto_increment()
            || E::PrimaryKey::iter().any(|key| !row.is_not_set(key.into_column()))
        {
            return Err(DbErr::Custom(
                "Expected an unset generated storage key".into(),
            ));
        }
        let mut columns = vec![Alias::new(PARTITION)];
        let mut values = vec![Expr::val(self.for_adapter())];
        for column in E::Column::iter() {
            if column.as_str().eq_ignore_ascii_case(PARTITION) {
                return Err(DbErr::Custom(
                    "Reserved storage column in business model".into(),
                ));
            }
            match row.take(column) {
                sea_orm::ActiveValue::NotSet => continue,
                sea_orm::ActiveValue::Set(value) | sea_orm::ActiveValue::Unchanged(value) => {
                    columns.push(Alias::new(column.as_str()));
                    values.push(column.save_as(Expr::val(value)));
                }
            }
        }
        let mut insert = Query::insert();
        insert
            .into_table(E::default().table_ref())
            .columns(columns)
            .values(values)
            .map_err(|error| DbErr::Custom(error.to_string()))?;
        if tx.execute(&insert).await?.rows_affected() != 1 {
            return Err(DbErr::Custom("Unexpected insert cardinality".into()));
        }
        Ok(())
    }

    /// Upsert by the local primary key within this binding. Empty updates
    /// mean insert-if-missing. Never replace a key or the binding itself.
    pub async fn upsert_on<E: EntityTrait>(
        self,
        tx: &sea_orm::DatabaseTransaction,
        row: E::Model,
        updates: &[E::Column],
    ) -> Result<(), DbErr> {
        self.upsert_row::<E>(tx, row, updates, None)
            .await
            .map(|_| ())
    }

    /// Insert, or update only when the stored comparison column differs.
    /// The comparison column must be non-null and part of the update.
    /// False means the existing row was left untouched by this statement.
    pub async fn upsert_if_changed_on<E: EntityTrait>(
        self,
        tx: &sea_orm::DatabaseTransaction,
        row: E::Model,
        updates: &[E::Column],
        compare: E::Column,
    ) -> Result<bool, DbErr> {
        if !updates
            .iter()
            .any(|column| column.as_str() == compare.as_str())
        {
            return Err(DbErr::Custom("Missing bound comparison column".into()));
        }
        let value = row.get(compare);
        if value == value.as_null() {
            return Err(DbErr::Custom("Null bound comparison value".into()));
        }
        let changed = Expr::col(Alias::new(compare.as_str())).ne(value);
        self.upsert_row::<E>(tx, row, updates, Some(changed)).await
    }

    async fn upsert_row<E: EntityTrait>(
        self,
        tx: &sea_orm::DatabaseTransaction,
        row: E::Model,
        updates: &[E::Column],
        condition: Option<Expr>,
    ) -> Result<bool, DbErr> {
        use sea_orm::sea_query::OnConflict;
        let keys = E::PrimaryKey::iter()
            .map(|key| key.into_column().as_str())
            .collect::<Vec<_>>();
        if keys.is_empty() || updates.iter().any(|c| keys.contains(&c.as_str())) {
            return Err(DbErr::Custom("Invalid bound upsert key".into()));
        }
        let mut conflict =
            OnConflict::columns(std::iter::once(PARTITION).chain(keys).map(Alias::new));
        if updates.is_empty() {
            conflict.do_nothing();
        } else {
            conflict.update_columns(updates.iter().map(|c| Alias::new(c.as_str())));
        }
        let allow_skip = updates.is_empty() || condition.is_some();
        if let Some(condition) = condition {
            conflict.action_and_where(condition);
        }
        self.write_rows::<E>(tx, [row], Some((conflict, allow_skip)))
            .await
    }

    async fn write_rows<E: EntityTrait>(
        self,
        tx: &sea_orm::DatabaseTransaction,
        rows: impl IntoIterator<Item = E::Model, IntoIter: Send>,
        conflict: Option<(sea_orm::sea_query::OnConflict, bool)>,
    ) -> Result<bool, DbErr> {
        if E::Column::iter().any(|c| c.as_str().eq_ignore_ascii_case(PARTITION)) {
            return Err(DbErr::Custom(
                "Reserved storage column in business model".into(),
            ));
        }
        // Stay below the conservative SQLite variable limit and PostgreSQL's
        // protocol limit. All chunks participate in the caller's transaction.
        let columns = E::Column::iter().count() + 1;
        let max_params = match tx.get_database_backend() {
            DbBackend::Sqlite => 999,
            DbBackend::Postgres => 65535,
            _ => return Err(DbErr::Custom("Unsupported bound storage backend".into())),
        };
        let batch_size = max_params / columns;
        if batch_size == 0 {
            return Err(DbErr::Custom("Too many storage columns".into()));
        }
        let mut changed = false;
        let mut rows = rows.into_iter().peekable();
        while rows.peek().is_some() {
            let mut insert = Query::insert();
            insert.into_table(E::default().table_ref()).columns(
                std::iter::once(Alias::new(PARTITION))
                    .chain(E::Column::iter().map(|c| Alias::new(c.as_str()))),
            );
            let mut count = 0;
            for row in rows.by_ref().take(batch_size) {
                insert
                    .values(
                        std::iter::once(Expr::val(self.for_adapter()))
                            .chain(E::Column::iter().map(|c| c.save_as(Expr::val(row.get(c))))),
                    )
                    .map_err(|error| DbErr::Custom(error.to_string()))?;
                count += 1;
            }
            if let Some((policy, _)) = &conflict {
                insert.on_conflict(policy.clone());
            }
            let affected = tx.execute(&insert).await?.rows_affected();
            if affected != count && !(affected == 0 && matches!(conflict, Some((_, true)))) {
                return Err(DbErr::Custom("Unexpected insert cardinality".into()));
            }
            changed |= affected != 0;
        }
        Ok(changed)
    }

    pub async fn delete_links_on<E: EntityTrait>(
        self,
        tx: &sea_orm::DatabaseTransaction,
        parent: E::Column,
        id: Uuid,
    ) -> Result<(), DbErr> {
        if id.is_nil() || parent.as_str().eq_ignore_ascii_case(PARTITION) {
            return Err(DbErr::Custom("Invalid association parent".into()));
        }
        E::delete_many()
            .filter(partition_filter(self.for_adapter()))
            .filter(parent.eq(id))
            .exec(tx)
            .await?;
        Ok(())
    }
}

/// Platform adapters must obtain SQLite writer ownership before reading
/// a decision and use a fresh PostgreSQL snapshot after any lock wait.
pub async fn begin_storage_write(
    db: &DatabaseConnection,
) -> Result<sea_orm::DatabaseTransaction, DbErr> {
    let backend = db.get_database_backend();
    let options = match backend {
        DbBackend::Sqlite => TransactionOptions {
            sqlite_transaction_mode: Some(SqliteTransactionMode::Immediate),
            ..Default::default()
        },
        // The count after the lock must observe the preceding writer's commit.
        DbBackend::Postgres => TransactionOptions {
            isolation_level: Some(IsolationLevel::ReadCommitted),
            ..Default::default()
        },
        _ => return Err(DbErr::Custom("Unsupported bound storage backend".into())),
    };
    db.begin_with_options(options).await
}

/// Router state installed once at composition. Has no query operations.
#[derive(Clone)]
pub struct TableSource<E> {
    db: DatabaseConnection,
    entity: PhantomData<E>,
}

impl<E> TableSource<E> {
    pub fn from_host(host: &HostRuntimeContext) -> Self {
        Self {
            db: host.db_clone(),
            entity: PhantomData,
        }
    }
}

/// One request's immutable binding. No raw SQL or connection accessor.
#[derive(Clone)]
pub struct BoundTable<E: EntityTrait> {
    db: DatabaseConnection,
    scope: StorageScope,
    key: E::Column,
}

/// Restricted to parameterized comparisons on the owner's columns.
pub enum RowFilter<C> {
    Equal(C, Value),
    NotEqual(C, Value),
    AtLeast(C, Value),
}

/// Serialize inserts for one business key and reject when the matching
/// population already reaches the limit. The platform scopes the lock.
pub struct InsertLimit<C> {
    pub key: String,
    pub maximum: u64,
    pub filters: Vec<RowFilter<C>>,
}

impl<E, S> FromRequestParts<S> for BoundTable<E>
where
    S: Send + Sync,
    E: EntityTrait,
    E::PrimaryKey: PrimaryKeyTrait<ValueType = Uuid>,
    TableSource<E>: FromRef<S>,
{
    type Rejection = (StatusCode, &'static str);

    async fn from_request_parts(parts: &mut Parts, state: &S) -> Result<Self, Self::Rejection> {
        let active = admitted_request(parts)?;
        Self::bind(TableSource::<E>::from_ref(state).db, active)
            .map_err(|_| (StatusCode::FORBIDDEN, "Storage admission refused"))
    }
}

impl<E> BoundTable<E>
where
    E: EntityTrait,
    E::PrimaryKey: PrimaryKeyTrait<ValueType = Uuid>,
{
    /// Trusted composition only. Admission and permissions are host obligations.
    pub fn bind(db: DatabaseConnection, active: &TenantContext) -> Result<Self, DbErr> {
        if E::Column::iter().any(|column| column.as_str().eq_ignore_ascii_case(PARTITION)) {
            return Err(DbErr::Custom(
                "Reserved storage column in business model".into(),
            ));
        }
        let key = E::PrimaryKey::iter()
            .next()
            .ok_or_else(|| DbErr::Custom("Missing primary key".into()))?
            .into_column();
        Ok(Self {
            db,
            scope: StorageScope::from_active(active)
                .map_err(|_| DbErr::Custom("Storage requires an active binding".into()))?,
            key,
        })
    }

    pub fn from_graphql(ctx: &async_graphql::Context<'_>) -> async_graphql::Result<Self> {
        let active = ctx.data::<TenantContext>()?;
        if !active.matches_actor(ctx.data::<crate::AuthContext>()?) {
            return Err(async_graphql::Error::new("Storage admission changed"));
        }
        Self::bind(ctx.data::<DatabaseConnection>()?.clone(), active)
            .map_err(|_| async_graphql::Error::new("Storage admission refused"))
    }

    pub fn port_context(&self, actor: PortActor, locale: &str, correlation: &str) -> PortContext {
        self.scope.port_context(actor, locale, correlation)
    }

    fn select(&self, filters: Vec<RowFilter<E::Column>>) -> sea_orm::Select<E> {
        let mut query = self.scope.rows::<E>();
        for filter in filters {
            query = query.filter(match filter {
                RowFilter::Equal(column, value) => column.eq(value),
                RowFilter::NotEqual(column, value) => column.ne(value),
                RowFilter::AtLeast(column, value) => column.gte(value),
            });
        }
        query
    }

    pub async fn page_descending(
        &self,
        filters: Vec<RowFilter<E::Column>>,
        order: E::Column,
        offset: u64,
        limit: u64,
    ) -> Result<Vec<E::Model>, DbErr> {
        self.select(filters)
            .order_by_desc(order)
            .order_by_desc(self.key)
            .offset(offset)
            .limit(limit)
            .all(&self.db)
            .await
    }

    async fn find_on(
        &self,
        db: &impl ConnectionTrait,
        id: Uuid,
    ) -> Result<Option<E::Model>, DbErr> {
        self.select(Vec::new())
            .filter(self.key.eq(id))
            .one(db)
            .await
    }

    pub async fn find(&self, id: Uuid) -> Result<Option<E::Model>, DbErr> {
        self.find_on(&self.db, id).await
    }

    /// Returns None only when the business limit was reached. A failed write
    /// or inconsistent post-write read is a storage error.
    pub async fn insert(
        &self,
        row: E::Model,
        limit: Option<InsertLimit<E::Column>>,
    ) -> Result<Option<E::Model>, DbErr>
    where
        E::Model: Send + Sync,
    {
        let id = <Uuid as sea_orm::sea_query::ValueType>::try_from(row.get(self.key))
            .map_err(|_| DbErr::Custom("Expected a UUID primary key".into()))?;
        let backend = self.db.get_database_backend();
        let tx = begin_storage_write(&self.db).await?;
        if let Some(limit) = limit {
            if backend == DbBackend::Postgres {
                let key = format!(
                    "rustok:insert:{}:{}:{}",
                    E::default().table_name(),
                    self.scope.for_adapter(),
                    limit.key
                );
                tx.execute_raw(Statement::from_sql_and_values(
                    backend,
                    "SELECT pg_advisory_xact_lock(hashtextextended($1, 0))",
                    [key.into()],
                ))
                .await?;
            }
            if self.select(limit.filters).count(&tx).await? >= limit.maximum {
                tx.rollback().await?;
                return Ok(None);
            }
        }
        self.scope.insert_on::<E>(&tx, [row]).await?;
        let saved = self
            .find_on(&tx, id)
            .await?
            .ok_or_else(|| DbErr::Custom("Inserted row missing".into()))?;
        tx.commit().await?;
        Ok(Some(saved))
    }

    /// Compare and update one row. A stale predecessor or a foreign ID
    /// returns None without revealing another partition's record.
    pub async fn update_if(
        &self,
        id: Uuid,
        expected: (E::Column, Value),
        changes: E::ActiveModel,
    ) -> Result<Option<E::Model>, DbErr> {
        if !changes.is_not_set(self.key) {
            return Err(DbErr::Custom("Primary key changes are forbidden".into()));
        }
        let tx = self.db.begin().await?;
        let result = E::update_many()
            .set(changes)
            .filter(partition_filter(self.scope.for_adapter()))
            .filter(self.key.eq(id))
            .filter(expected.0.eq(expected.1))
            .exec(&tx)
            .await?;
        match result.rows_affected {
            0 => {
                tx.rollback().await?;
                return Ok(None);
            }
            1 => {}
            _ => return Err(DbErr::Custom("Unexpected update cardinality".into())),
        }
        let saved = self
            .find_on(&tx, id)
            .await?
            .ok_or_else(|| DbErr::Custom("Updated row missing".into()))?;
        tx.commit().await?;
        Ok(Some(saved))
    }
}
