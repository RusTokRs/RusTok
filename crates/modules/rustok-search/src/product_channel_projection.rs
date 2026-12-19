//! Search-owned, internal persistence for explicitly admitted Product cohorts.
//! Ordinary discovery never reads this storage.

use std::{collections::BTreeSet, future::Future, pin::Pin, sync::Arc};

use rustok_api::locale::MAX_LOCALE_TAG_LEN;
use rustok_core::{Error, Result};
use sea_orm::{
    ConnectionTrait, DatabaseConnection, DatabaseTransaction, DbBackend, IsolationLevel,
    QueryResult, Statement, TransactionTrait, Value,
};
use uuid::Uuid;

use crate::SearchProjectionDocument;

pub const MAX_PRODUCT_CHANNEL_REFRESH_BATCH: usize = 16;

/// Optional composed listener. Without a selected provider, Search does not
/// subscribe to the private named Product projection.
pub struct NamedProductSearchEventListener(pub Arc<dyn rustok_core::events::EventHandler>);

#[derive(Clone, Debug)]
pub struct ProductChannelProjectionScope {
    pub tenant_id: Uuid,
    pub channel_id: Uuid,
    pub channel_slug: String,
    pub locale: String,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct ProductChannelRefreshResult {
    pub present: usize,
    pub absent: usize,
}

pub type ProductChannelDocumentFuture<'tx> =
    Pin<Box<dyn Future<Output = Result<Option<SearchProjectionDocument>>> + Send + 'tx>>;

/// Reindex just the supplied Product IDs in one exact channel and locale.
/// The composing host supplies the authorized cohort and current owner read.
/// `None` removes that exact copy; any error rolls back the whole batch.
/// Neither success nor an empty stored corpus proves coverage outside these IDs.
pub async fn reindex_product_channel_batch<F>(
    db: &DatabaseConnection,
    scope: &ProductChannelProjectionScope,
    products: &[Uuid],
    mut project: F,
) -> Result<ProductChannelRefreshResult>
where
    F: for<'tx> FnMut(&'tx DatabaseTransaction, Uuid) -> ProductChannelDocumentFuture<'tx>,
{
    validate_scope(db, scope)?;
    if products.is_empty()
        || products.len() > MAX_PRODUCT_CHANNEL_REFRESH_BATCH
        || products.iter().any(Uuid::is_nil)
        || products.iter().collect::<BTreeSet<_>>().len() != products.len()
    {
        return Err(Error::Validation(
            "Invalid Product channel Search batch".into(),
        ));
    }
    let tx = begin(db).await?;
    let result = async {
        lock_scope(&tx, scope).await?;
        reindex_in(&tx, scope, products, &mut project).await
    }
    .await;
    finish(tx, result).await
}

const MANAGED_SCOPES_PAGE_SIZE: i64 = 32;

pub type ProductChannelPageFuture<'tx> =
    Pin<Box<dyn Future<Output = Result<Vec<Uuid>>> + Send + 'tx>>;

/// Atomically replace an explicitly authorized channel/locale from a complete
/// owner-provided keyset stream. The first page must prove live Channel admission,
/// including when empty. No successful batch or generation alone enrolls a scope.
pub async fn rebuild_product_channel_scope<P, F>(
    db: &DatabaseConnection,
    scope: &ProductChannelProjectionScope,
    mut page: P,
    mut project: F,
) -> Result<ProductChannelRefreshResult>
where
    P: for<'tx> FnMut(&'tx DatabaseTransaction, Option<Uuid>) -> ProductChannelPageFuture<'tx>,
    F: for<'tx> FnMut(&'tx DatabaseTransaction, Uuid) -> ProductChannelDocumentFuture<'tx>,
{
    validate_scope(db, scope)?;
    let tx = begin(db).await?;
    let result = async {
        // First statement: if a delivery wins after this snapshot was taken,
        // PostgreSQL refuses this rebuild before it reads any owner facts.
        advance_enrollment_fence(&tx, scope.tenant_id).await?;
        lock_scope(&tx, scope).await?;
        let first = page(&tx, None).await?;
        replace_scope_in(&tx, scope, first, &mut page, &mut project).await
    }
    .await;
    finish(tx, result).await
}

async fn replace_scope_in<P, F>(
    tx: &DatabaseTransaction,
    scope: &ProductChannelProjectionScope,
    mut ids: Vec<Uuid>,
    page: &mut P,
    project: &mut F,
) -> Result<ProductChannelRefreshResult>
where
    P: for<'tx> FnMut(&'tx DatabaseTransaction, Option<Uuid>) -> ProductChannelPageFuture<'tx>,
    F: for<'tx> FnMut(&'tx DatabaseTransaction, Uuid) -> ProductChannelDocumentFuture<'tx>,
{
    tx.execute_raw(pg(
        "DELETE FROM search_product_channel_documents
             WHERE tenant_id = $1 AND channel_id = $2 AND locale = $3",
        identity(scope),
    ))
    .await
    .map_err(Error::Database)?;
    let mut after = None;
    let mut totals = ProductChannelRefreshResult::default();
    loop {
        if ids.len() > MAX_PRODUCT_CHANNEL_REFRESH_BATCH
            || ids.iter().any(Uuid::is_nil)
            || ids.windows(2).any(|pair| pair[0] >= pair[1])
            || after
                .zip(ids.first())
                .is_some_and(|(previous, first)| previous >= *first)
        {
            return Err(Error::Validation(
                "Product channel Search rebuild page did not advance".into(),
            ));
        }
        let outcome = reindex_in(tx, scope, &ids, project).await?;
        totals.present += outcome.present;
        totals.absent += outcome.absent;
        if ids.len() < MAX_PRODUCT_CHANNEL_REFRESH_BATCH {
            break;
        }
        after = ids.last().copied();
        ids = page(tx, after).await?;
    }
    let mut values = identity(scope);
    values.push(scope.channel_slug.clone().into());
    tx.execute_raw(pg(
        "UPDATE search_product_channel_scopes SET managed_slug = $4
             WHERE tenant_id = $1 AND channel_id = $2 AND locale = $3",
        values,
    ))
    .await
    .map_err(Error::Database)?;
    Ok(totals)
}

pub type ProductChannelSlugFuture<'tx> =
    Pin<Box<dyn Future<Output = Result<Option<String>>> + Send + 'tx>>;

fn bind_managed_slug<F>(
    scope: ProductChannelProjectionScope,
    project: &mut F,
) -> impl for<'tx> FnMut(&'tx DatabaseTransaction, Uuid) -> ProductChannelDocumentFuture<'tx>
where
    F: for<'tx> FnMut(
        &'tx DatabaseTransaction,
        ProductChannelProjectionScope,
        Uuid,
    ) -> ProductChannelDocumentFuture<'tx>,
{
    move |tx, product| project(tx, scope.clone(), product)
}

/// Exact completed enrollment, not inferred from individual named copies.
pub async fn is_product_channel_scope_enrolled(
    db: &DatabaseConnection,
    scope: &ProductChannelProjectionScope,
) -> Result<bool> {
    validate_scope(db, scope)?;
    let tx = begin(db).await?;
    let result = read_managed_slug(&tx, scope)
        .await
        .map(|slug| slug.as_deref() == Some(scope.channel_slug.as_str()));
    finish(tx, result).await
}

pub(crate) async fn read_managed_slug(
    tx: &DatabaseTransaction,
    scope: &ProductChannelProjectionScope,
) -> Result<Option<String>> {
    let Some(row) = tx
        .query_one_raw(pg(
            "SELECT managed_slug FROM search_product_channel_scopes
         WHERE tenant_id = $1 AND channel_id = $2 AND locale = $3",
            identity(scope),
        ))
        .await
        .map_err(Error::Database)?
    else {
        return Ok(None);
    };
    row.try_get("", "managed_slug").map_err(Error::Database)
}

/// Reconcile only a previously enrolled scope. Re-resolve Channel after taking
/// the same fence as Product refreshes. An authoritative withdrawal clears the
/// scope, but retains enrollment so reactivation can rebuild it.
pub async fn reconcile_managed_product_channel_scope<A, P, F>(
    db: &DatabaseConnection,
    scope: &ProductChannelProjectionScope,
    resolve: A,
    mut page: P,
    mut project: F,
) -> Result<()>
where
    A: for<'tx> FnOnce(&'tx DatabaseTransaction) -> ProductChannelSlugFuture<'tx>,
    P: for<'tx> FnMut(&'tx DatabaseTransaction, Option<Uuid>) -> ProductChannelPageFuture<'tx>,
    F: for<'tx> FnMut(
        &'tx DatabaseTransaction,
        ProductChannelProjectionScope,
        Uuid,
    ) -> ProductChannelDocumentFuture<'tx>,
{
    validate_scope(db, scope)?;
    let tx = begin(db).await?;
    let outcome = async {
        lock_scope(&tx, scope).await?;
        if read_managed_slug(&tx, scope).await?.is_none() {
            return Ok(());
        }
        let Some(slug) = resolve(&tx).await? else {
            tx.execute_raw(pg(
                "DELETE FROM search_product_channel_documents
                 WHERE tenant_id = $1 AND channel_id = $2 AND locale = $3",
                identity(scope),
            ))
            .await
            .map_err(Error::Database)?;
            return Ok(());
        };
        let current = ProductChannelProjectionScope {
            channel_slug: slug,
            ..scope.clone()
        };
        validate_scope(db, &current)?;
        let first = page(&tx, None).await?;
        let mut scoped_project = bind_managed_slug(current.clone(), &mut project);
        replace_scope_in(&tx, &current, first, &mut page, &mut scoped_project).await?;
        Ok(())
    }
    .await;
    finish(tx, outcome).await
}

/// Event fanout may have enumerated an older slug. Resolve the enrollment
/// again under the write fence rather than losing updates across a rename.
pub async fn refresh_managed_product_channel_copy<F>(
    db: &DatabaseConnection,
    scope: &ProductChannelProjectionScope,
    product_id: Uuid,
    mut project: F,
) -> Result<()>
where
    F: for<'tx> FnMut(
        &'tx DatabaseTransaction,
        ProductChannelProjectionScope,
        Uuid,
    ) -> ProductChannelDocumentFuture<'tx>,
{
    validate_scope(db, scope)?;
    if product_id.is_nil() {
        return Err(Error::Validation(
            "Invalid managed Product Search identity".into(),
        ));
    }
    let tx = begin(db).await?;
    let outcome = async {
        lock_scope(&tx, scope).await?;
        if let Some(slug) = read_managed_slug(&tx, scope).await? {
            let current = ProductChannelProjectionScope {
                channel_slug: slug,
                ..scope.clone()
            };
            validate_scope(db, &current)?;
            let mut scoped_project = bind_managed_slug(current.clone(), &mut project);
            reindex_in(&tx, &current, &[product_id], &mut scoped_project).await?;
        }
        Ok(())
    }
    .await;
    finish(tx, outcome).await
}

/// Acknowledge fanout eligibility only after crossing the tenant's enrollment
/// fence. Run once per committed owner notification, before reading any page.
/// If a rebuild holds the fence, this waits until its enrollment is visible.
/// If the delivery wins, any successful later rebuild must read a snapshot
/// that already includes the committed owner change. The autocommit write
/// releases the fence before taking any per-scope locks.
pub async fn fence_product_channel_event_fanout(
    db: &DatabaseConnection,
    tenant_id: Uuid,
) -> Result<()> {
    if db.get_database_backend() != DbBackend::Postgres || tenant_id.is_nil() {
        return Err(Error::Validation(
            "Invalid Product Search enrollment fence identity".into(),
        ));
    }
    advance_enrollment_fence(db, tenant_id).await
}

async fn advance_enrollment_fence(
    connection: &impl ConnectionTrait,
    tenant_id: Uuid,
) -> Result<()> {
    connection
        .execute_raw(pg(
            "INSERT INTO search_product_enrollment_fences (tenant_id, generation)
             VALUES ($1, 1) ON CONFLICT (tenant_id)
             DO UPDATE SET generation = search_product_enrollment_fences.generation + 1",
            vec![tenant_id.into()],
        ))
        .await
        .map_err(Error::Database)?;
    Ok(())
}

/// Only completed, explicitly enrolled scopes receive Product event refreshes.
/// Use a keyset so a bounded read never silently truncates the fanout.
pub async fn page_managed_product_channel_scopes(
    db: &DatabaseConnection,
    tenant_id: Uuid,
    after: Option<(Uuid, &str)>,
) -> Result<Vec<ProductChannelProjectionScope>> {
    page_managed_scopes(db, tenant_id, after, None).await
}

pub async fn page_managed_product_search_channel(
    db: &DatabaseConnection,
    tenant_id: Uuid,
    channel_id: Uuid,
    after: Option<&str>,
) -> Result<Vec<ProductChannelProjectionScope>> {
    if channel_id.is_nil() {
        return Err(Error::Validation("Invalid managed Search channel".into()));
    }
    page_managed_scopes(
        db,
        tenant_id,
        after.map(|locale| (channel_id, locale)),
        Some(channel_id),
    )
    .await
}

async fn page_managed_scopes(
    db: &DatabaseConnection,
    tenant_id: Uuid,
    after: Option<(Uuid, &str)>,
    channel_id: Option<Uuid>,
) -> Result<Vec<ProductChannelProjectionScope>> {
    if db.get_database_backend() != DbBackend::Postgres || tenant_id.is_nil() {
        return Err(Error::Validation(
            "Invalid managed Product channel scope lookup".into(),
        ));
    }
    let mut values = vec![tenant_id.into(), MANAGED_SCOPES_PAGE_SIZE.into()];
    let seek = if let Some((channel_id, locale)) = after {
        values.push(channel_id.into());
        values.push(locale.to_owned().into());
        r#"AND (channel_id, locale COLLATE "C") > ($3, $4)"#
    } else {
        ""
    };
    let channel_filter = if let Some(channel_id) = channel_id {
        values.push(channel_id.into());
        format!(" AND channel_id = ${}", values.len())
    } else {
        String::new()
    };
    let sql = format!(
        r#"SELECT channel_id, locale, managed_slug FROM search_product_channel_scopes
           WHERE tenant_id = $1 AND managed_slug IS NOT NULL {seek}{channel_filter}
           ORDER BY channel_id, locale COLLATE "C" LIMIT $2"#
    );
    let rows = db
        .query_all_raw(pg(&sql, values))
        .await
        .map_err(Error::Database)?;
    rows.into_iter()
        .map(|row: QueryResult| {
            Ok(ProductChannelProjectionScope {
                tenant_id,
                channel_id: row.try_get("", "channel_id").map_err(Error::Database)?,
                channel_slug: row.try_get("", "managed_slug").map_err(Error::Database)?,
                locale: row.try_get("", "locale").map_err(Error::Database)?,
            })
        })
        .collect()
}

pub(crate) fn validate_scope(
    db: &DatabaseConnection,
    scope: &ProductChannelProjectionScope,
) -> Result<()> {
    if db.get_database_backend() != DbBackend::Postgres {
        return Err(Error::External(
            "Product channel Search requires PostgreSQL".into(),
        ));
    }
    if scope.tenant_id.is_nil()
        || scope.channel_id.is_nil()
        || scope.channel_slug.is_empty()
        || scope.channel_slug.len() > 100
        || scope.channel_slug.chars().any(char::is_control)
        || scope.locale.len() > MAX_LOCALE_TAG_LEN
        || rustok_api::normalize_locale_tag(&scope.locale).as_deref() != Some(scope.locale.as_str())
    {
        return Err(Error::Validation(
            "Invalid Product channel Search scope".into(),
        ));
    }
    Ok(())
}

async fn begin(db: &DatabaseConnection) -> Result<DatabaseTransaction> {
    db.begin_with_config(Some(IsolationLevel::RepeatableRead), None)
        .await
        .map_err(Error::Database)
}

async fn finish<T>(tx: DatabaseTransaction, result: Result<T>) -> Result<T> {
    match result {
        Ok(result) => {
            tx.commit().await.map_err(Error::Database)?;
            Ok(result)
        }
        Err(error) => {
            if let Err(rollback_error) = tx.rollback().await {
                tracing::warn!(%rollback_error, "Product channel Search refresh rollback failed");
            }
            Err(error)
        }
    }
}

fn identity(scope: &ProductChannelProjectionScope) -> Vec<Value> {
    vec![
        scope.tenant_id.into(),
        scope.channel_id.into(),
        scope.locale.clone().into(),
    ]
}

async fn lock_scope(tx: &DatabaseTransaction, scope: &ProductChannelProjectionScope) -> Result<()> {
    // Write the scope fence before reading owners. At repeatable read a
    // competing committed replacement makes the stale transaction fail
    // serialization, including when the winning batch removed the last copy.
    // The caller retries with a fresh transaction, not stale projected facts.
    tx.execute_raw(pg(
        "INSERT INTO search_product_channel_scopes (tenant_id, channel_id, locale, generation)
         VALUES ($1, $2, $3, 1) ON CONFLICT (tenant_id, channel_id, locale)
         DO UPDATE SET generation = search_product_channel_scopes.generation + 1",
        identity(scope),
    ))
    .await
    .map_err(Error::Database)?;

    Ok(())
}

async fn reindex_in<F>(
    tx: &DatabaseTransaction,
    scope: &ProductChannelProjectionScope,
    products: &[Uuid],
    project: &mut F,
) -> Result<ProductChannelRefreshResult>
where
    F: for<'tx> FnMut(&'tx DatabaseTransaction, Uuid) -> ProductChannelDocumentFuture<'tx>,
{
    let mut result = ProductChannelRefreshResult::default();
    for &product_id in products {
        let mut values = identity(scope);
        values.push(product_id.into());
        if let Some(document) = project(tx, product_id).await? {
            if document.is_public
                || document.tenant_id != scope.tenant_id
                || document.document_id != product_id
                || document.source_module != "commerce"
                || document.entity_type != "product"
                || document.locale != scope.locale
                || document.status != "active"
                || document.published_at.is_none()
                || document.document_key
                    != rustok_search_ports::product_channel_document_key(
                        scope.tenant_id,
                        product_id,
                        scope.channel_id,
                        &scope.locale,
                    )
            {
                return Err(Error::Validation(
                    "Product channel Search copy does not match its identity".into(),
                ));
            }
            values.push(scope.channel_slug.clone().into());
            values.push(
                serde_json::to_value(document)
                    .map_err(|error| Error::Internal(error.to_string()))?
                    .into(),
            );
            tx.execute_raw(pg(
                "INSERT INTO search_product_channel_documents
                    (tenant_id, channel_id, locale, product_id, channel_slug, document)
                 VALUES ($1, $2, $3, $4, $5, $6)
                 ON CONFLICT (tenant_id, channel_id, locale, product_id)
                 DO UPDATE SET channel_slug = EXCLUDED.channel_slug, document = EXCLUDED.document",
                values,
            ))
            .await
            .map_err(Error::Database)?;
            result.present += 1;
        } else {
            // Retrying a request with an obsolete slug must not erase a copy
            // already rebuilt with the Channel's current name.
            values.push(scope.channel_slug.clone().into());
            tx.execute_raw(pg(
                "DELETE FROM search_product_channel_documents
                 WHERE tenant_id = $1 AND channel_id = $2 AND locale = $3 AND product_id = $4
                   AND channel_slug = $5",
                values,
            ))
            .await
            .map_err(Error::Database)?;
            result.absent += 1;
        }
    }
    Ok(result)
}

fn pg(sql: &str, values: Vec<Value>) -> Statement {
    Statement::from_sql_and_values(DbBackend::Postgres, sql, values)
}
