//! Transactional edits of an existing, UUID-keyed aggregate. The application
//! can only finish by handing the event to the selected transactional writer.

use crate::events::TransactionalEventBus;
use rustok_api::StorageScope;
use rustok_api::bound_table::{PARTITION, begin_storage_write, partition_filter};
use rustok_events::DomainEvent;
use sea_orm::{
    ActiveModelTrait, ColumnTrait, ConnectionTrait, DatabaseConnection, DatabaseTransaction,
    DbBackend, DbErr, EntityTrait, IdenStatic, Identity, Iterable, ModelTrait, PrimaryKeyToColumn,
    PrimaryKeyTrait, QueryFilter, QuerySelect, Related, sea_query::OnConflict,
};
use uuid::Uuid;

#[derive(Debug, thiserror::Error)]
pub enum WriteError {
    #[error(transparent)]
    Storage(#[from] DbErr),
    #[error("transactional publication failed: {0}")]
    Publication(#[source] crate::Error),
}

/// A locked root and its owned records. The caller cannot replace the
/// connection, partition, actor or root after admission.
pub struct BoundWrite<E: EntityTrait> {
    tx: DatabaseTransaction,
    events: TransactionalEventBus,
    partition: StorageScope,
    actor: Uuid,
    id: Uuid,
    root: E::Model,
    changed: bool,
}

fn invalid(message: &str) -> DbErr {
    DbErr::Custom(message.into())
}

fn column<E: EntityTrait>(name: &str) -> Option<E::Column> {
    E::Column::iter().find(|col| col.as_str() == name)
}

impl<E> BoundWrite<E>
where
    E: EntityTrait,
    E::PrimaryKey: PrimaryKeyTrait<ValueType = Uuid>,
{
    /// Bridge for trusted native facades that already validated the request.
    /// A foreign row and a missing row have the same result.
    pub async fn lock(
        db: &DatabaseConnection,
        events: &TransactionalEventBus,
        partition: StorageScope,
        actor: Uuid,
        id: Uuid,
    ) -> Result<Option<Self>, DbErr> {
        if actor.is_nil() {
            return Err(invalid("Missing aggregate actor"));
        }
        let tx = begin_storage_write(db).await?;
        let Some(root) = Self::lock_on(&tx, partition, id).await? else {
            tx.rollback().await?;
            return Ok(None);
        };
        Ok(Some(Self {
            tx,
            events: events.clone(),
            partition,
            actor,
            id,
            root,
            changed: false,
        }))
    }

    /// Existing native transactions (provisioning and account lifecycle)
    /// keep their own commit and event responsibilities.
    pub async fn lock_on(
        tx: &DatabaseTransaction,
        partition: StorageScope,
        id: Uuid,
    ) -> Result<Option<E::Model>, DbErr> {
        if id.is_nil() || column::<E>(PARTITION).is_some() {
            return Err(invalid("Invalid aggregate binding"));
        }
        let mut query = partition.rows::<E>().filter(Self::primary_key()?.eq(id));
        if tx.get_database_backend() == DbBackend::Postgres {
            query = query.lock_exclusive();
        }
        query.one(tx).await
    }

    pub fn root(&self) -> &E::Model {
        &self.root
    }

    /// Insert a complete new root and read it back through the same binding.
    pub async fn insert_on(
        tx: &DatabaseTransaction,
        partition: StorageScope,
        row: E::Model,
    ) -> Result<E::Model, DbErr> {
        let id = <Uuid as sea_orm::sea_query::ValueType>::try_from(row.get(Self::primary_key()?))
            .map_err(|_| invalid("Invalid root key"))?;
        if id.is_nil() {
            return Err(invalid("Missing root key"));
        }
        partition.insert_on::<E>(tx, [row]).await?;
        Self::lock_on(tx, partition, id)
            .await?
            .ok_or_else(|| invalid("Inserted root missing"))
    }

    /// Inspect a partitioned association using the locked root's identity.
    pub async fn has_links<C: EntityTrait>(&self, parent: C::Column) -> Result<bool, DbErr> {
        if column::<C>(PARTITION).is_some() {
            return Err(invalid("Reserved association column"));
        }
        Ok(self
            .partition
            .rows::<C>()
            .filter(parent.eq(self.id))
            .one(&self.tx)
            .await?
            .is_some())
    }

    fn primary_key() -> Result<E::Column, DbErr> {
        E::PrimaryKey::iter()
            .next()
            .map(|key| key.into_column())
            .ok_or_else(|| invalid("Missing root key"))
    }

    /// Allow only direct children whose partition is inherited through a
    /// foreign key to the globally unique root. Reject indirect relations.
    fn child_key<C: EntityTrait + Related<E>>() -> Result<C::Column, DbErr> {
        let relation = C::to();
        if C::via().is_some()
            || relation.is_owner
            || relation.on_condition.is_some()
            || relation.from_tbl != C::default().table_ref()
            || relation.to_tbl != E::default().table_ref()
            || column::<C>(PARTITION).is_some()
        {
            return Err(invalid("Unsupported child relationship"));
        }
        let (Identity::Unary(from), Identity::Unary(to)) = (relation.from_col, relation.to_col)
        else {
            return Err(invalid("Expected a direct parent reference"));
        };
        if to.inner() != Self::primary_key()?.as_str() {
            return Err(invalid("Child must reference the root primary key"));
        }
        column::<C>(&from.inner()).ok_or_else(|| invalid("Invalid child key"))
    }

    pub async fn has_child<C: EntityTrait + Related<E>>(
        &self,
        key: C::Column,
        candidates: Vec<String>,
    ) -> Result<bool, DbErr> {
        Self::has_child_on::<C>(&self.tx, &self.root, key, candidates).await
    }

    /// Native caller owns the transaction and supplies its locked root.
    pub async fn has_child_on<C: EntityTrait + Related<E>>(
        tx: &DatabaseTransaction,
        root: &E::Model,
        key: C::Column,
        candidates: Vec<String>,
    ) -> Result<bool, DbErr> {
        let parent = Self::child_key::<C>()?;
        Ok(C::find()
            .filter(parent.eq(root.get(Self::primary_key()?)))
            .filter(key.is_in(candidates))
            .one(tx)
            .await?
            .is_some())
    }

    /// Insert or update by the unique (parent, business key) pair. The
    /// parent is supplied by storage and cannot be redirected on conflict.
    pub async fn upsert_child<C: EntityTrait + Related<E>>(
        self,
        row: C::ActiveModel,
        key: C::Column,
        updates: &[C::Column],
    ) -> Result<Self, DbErr> {
        Self::upsert_child_on::<C>(&self.tx, &self.root, row, key, updates).await?;
        Ok(self)
    }

    /// Used by provisioning with a root just inserted or locked in this transaction.
    pub async fn upsert_child_on<C: EntityTrait + Related<E>>(
        tx: &DatabaseTransaction,
        root: &E::Model,
        mut row: C::ActiveModel,
        key: C::Column,
        updates: &[C::Column],
    ) -> Result<(), DbErr> {
        let parent = Self::child_key::<C>()?;
        if !row.is_not_set(parent)
            || row.is_not_set(key)
            || updates.is_empty()
            || updates.iter().any(|c| {
                c.as_str() == parent.as_str()
                    || c.as_str() == key.as_str()
                    || row.is_not_set(*c)
                    || C::PrimaryKey::iter().any(|pk| pk.into_column().as_str() == c.as_str())
            })
        {
            return Err(invalid("Invalid child update"));
        }
        row.try_set(parent, root.get(Self::primary_key()?))?;
        let changed = C::insert(row)
            .on_conflict(
                OnConflict::columns([parent, key])
                    .update_columns(updates.iter().copied())
                    .to_owned(),
            )
            .exec_without_returning(tx)
            .await?;
        if changed != 1 {
            return Err(invalid("Expected a single saved child"));
        }
        Ok(())
    }

    /// Only explicitly changed business columns are written. Consume the
    /// handle on failure so a partial operation can never be committed.
    pub async fn update(mut self, changes: E::ActiveModel) -> Result<Self, DbErr> {
        self.root = match Self::update_on(&self.tx, self.partition, self.id, changes).await {
            Ok(root) => root,
            Err(error) => {
                // A caller may immediately need to resolve a unique-key race.
                self.tx.rollback().await?;
                return Err(error);
            }
        };
        self.changed = true;
        Ok(self)
    }

    /// Update a previously locked row in a trusted caller's transaction.
    /// Repeat both predicates even if the earlier lookup was scoped.
    pub async fn update_on(
        tx: &DatabaseTransaction,
        partition: StorageScope,
        id: Uuid,
        changes: E::ActiveModel,
    ) -> Result<E::Model, DbErr> {
        let pk = Self::primary_key()?;
        if column::<E>(PARTITION).is_some() || id.is_nil() || !changes.is_not_set(pk) {
            return Err(invalid("Aggregate identity is immutable"));
        }
        let changed = E::update_many()
            .set(changes)
            .filter(partition_filter(partition.for_adapter()))
            .filter(pk.eq(id))
            .exec(tx)
            .await?;
        if changed.rows_affected != 1 {
            return Err(invalid("Expected a single aggregate root"));
        }
        partition
            .rows::<E>()
            .filter(pk.eq(id))
            .one(tx)
            .await?
            .ok_or_else(|| invalid("Updated root missing"))
    }

    pub async fn commit_with_event(self, event: DomainEvent) -> Result<(), WriteError> {
        if !self.changed {
            return Err(invalid("Cannot publish without a root update").into());
        }
        if let Err(error) = self
            .events
            .publish_bound_in_tx(&self.tx, self.partition, Some(self.actor), event)
            .await
        {
            self.tx.rollback().await?;
            return Err(WriteError::Publication(error));
        }
        self.tx.commit().await?;
        Ok(())
    }
}
