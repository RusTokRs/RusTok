/*
 * Copyright (c) 2026 RusTokRs.
 *
 * This file is part of RusTok
 * Licensed under the Business Source License 1.1 with RusTok Additional Use Grant.
 * See the LICENSE file in the project root for full license terms.
 *
 * You may not remove or alter this copyright notice or license header.
 */

use super::*;
use crate::ports::taxonomy::BlogTaxonomyPort;
use sea_orm::{ConnectionTrait, DatabaseBackend, Statement};

/// Enter Blog's tag write transaction before locking a post or Taxonomy term.
/// Replacing relations and recounting usage take place under the same lock.
pub async fn lock_tag_attachments_writer_in_tx(
    txn: &DatabaseTransaction,
    storage: rustok_api::StorageScope,
) -> BlogResult<()> {
    if txn.get_database_backend() == DatabaseBackend::Postgres {
        txn.execute_raw(Statement::from_sql_and_values(
            DatabaseBackend::Postgres,
            "SELECT pg_advisory_xact_lock(hashtextextended($1, 0))",
            [format!("blog-tag-attachments:{}", storage.for_adapter()).into()],
        ))
        .await?;
    }
    // SQLite serializes relation writes before the projection is recounted.
    Ok(())
}

pub(super) async fn bump_posts_for_tag_relation_removal_in_tx(
    txn: &DatabaseTransaction,
    storage: rustok_api::StorageScope,
    tag_id: Uuid,
) -> BlogResult<()> {
    use sea_orm::{ExprTrait, QueryTrait};

    let valid_post_ids = blog_post::Entity::find()
        .select_only()
        .column(blog_post::Column::Id)
        .filter(storage.predicate::<blog_post::Entity>())
        .filter(blog_post::Column::Version.gt(0))
        .filter(blog_post::Column::Version.ne(i32::MAX))
        .into_query();

    let relation_filter = blog_post_tag::Entity::find()
        .select_only()
        .column(blog_post_tag::Column::PostId)
        .filter(storage.predicate::<blog_post_tag::Entity>())
        .filter(blog_post_tag::Column::TagId.eq(tag_id))
        .into_query();

    let relation_count = storage
        .rows::<blog_post_tag::Entity>()
        .filter(blog_post_tag::Column::TagId.eq(tag_id))
        .count(txn)
        .await?;

    let valid_relation_count = storage
        .rows::<blog_post_tag::Entity>()
        .filter(blog_post_tag::Column::TagId.eq(tag_id))
        .filter(blog_post_tag::Column::PostId.in_subquery(valid_post_ids))
        .count(txn)
        .await?;

    if relation_count != valid_relation_count {
        tracing::warn!(
            storage = ?storage,
            tag_id = %tag_id,
            relation_count,
            valid_relation_count,
            "Blog tag removal skips the revision bump for posts without a valid persisted version"
        );
    }

    let now = Utc::now();
    let updated = blog_post::Entity::update_many()
        .col_expr(
            blog_post::Column::Version,
            Expr::col(blog_post::Column::Version).add(1),
        )
        .col_expr(blog_post::Column::UpdatedAt, Expr::value(now))
        .filter(storage.predicate::<blog_post::Entity>())
        .filter(blog_post::Column::Id.in_subquery(relation_filter))
        .filter(blog_post::Column::Version.gt(0))
        .filter(blog_post::Column::Version.ne(i32::MAX))
        .exec(txn)
        .await?;

    if updated.rows_affected as u64 != valid_relation_count {
        return Err(BlogError::conflict(format!(
            "Blog tag {tag_id} invalidated {} post(s), expected {valid_relation_count}",
            updated.rows_affected
        )));
    }

    Ok(())
}

pub(crate) async fn list_tag_post_ids(
    txn: &DatabaseTransaction,
    storage: rustok_api::StorageScope,
    tag_id: Uuid,
    after: Option<Uuid>,
    limit: u64,
) -> Result<Vec<Uuid>, sea_orm::DbErr> {
    let mut query = storage
        .rows::<blog_post_tag::Entity>()
        .filter(blog_post_tag::Column::TagId.eq(tag_id));
    if let Some(after) = after {
        query = query.filter(blog_post_tag::Column::PostId.gt(after));
    }
    query
        .select_only()
        .column(blog_post_tag::Column::PostId)
        .order_by_asc(blog_post_tag::Column::PostId)
        .limit(limit)
        .into_tuple()
        .all(txn)
        .await
}

#[tracing::instrument(skip(events, txn))]
pub(crate) async fn publish_tag_post_refreshes_in_tx(
    events: &TransactionalEventBus,
    txn: &DatabaseTransaction,
    storage: rustok_api::StorageScope,
    tag_id: Uuid,
    actor_id: Option<Uuid>,
) -> BlogResult<()> {
    const BATCH_SIZE: u64 = 100;
    let mut after = None;
    loop {
        let post_ids = list_tag_post_ids(txn, storage, tag_id, after, BATCH_SIZE).await?;
        for &post_id in &post_ids {
            events
                .publish_bound_in_tx(
                    txn,
                    storage,
                    actor_id,
                    DomainEvent::ReindexRequested {
                        target_type: crate::services::search_projection::BLOG_SOURCE_MODULE
                            .to_string(),
                        target_id: Some(post_id),
                    },
                )
                .await?;
        }
        if post_ids.len() < BATCH_SIZE as usize {
            return Ok(());
        }
        after = post_ids.last().copied();
    }
}

pub(crate) async fn sync_post_tags_in_tx(
    port: &dyn BlogTaxonomyPort,
    txn: &DatabaseTransaction,
    storage: rustok_api::StorageScope,
    post_id: Uuid,
    tag_names: &[String],
    locale: &str,
    allow_create: bool,
) -> BlogResult<()> {
    let normalized_locale = normalize_locale(locale)?;
    let normalized_names = normalize_tag_names(tag_names);
    for name in &normalized_names {
        validate_tag_name(name)?;
    }

    if normalized_names.is_empty() {
        return remove_post_tag_links_with_port_in_tx(Some(port), txn, storage, post_id).await;
    }

    let term_ids = port
        .ensure_module_tags_in_tx(
            txn,
            storage,
            &normalized_locale,
            &normalized_names,
            allow_create,
        )
        .await?;

    validate_post_tag_terms_in_tx(port, txn, storage, &term_ids, &normalized_locale).await?;
    replace_post_tag_links_with_port_in_tx(Some(port), txn, storage, post_id, &term_ids).await
}

async fn validate_post_tag_terms_in_tx(
    port: &dyn BlogTaxonomyPort,
    txn: &DatabaseTransaction,
    storage: rustok_api::StorageScope,
    tag_ids: &[Uuid],
    locale: &str,
) -> BlogResult<()> {
    if tag_ids.is_empty() {
        return Ok(());
    }

    let terms = port
        .load_tags_by_ids(
            txn.into(),
            storage,
            tag_ids,
            locale,
            Some(PLATFORM_FALLBACK_LOCALE),
        )
        .await?;

    if terms.len() != tag_ids.iter().copied().collect::<HashSet<_>>().len() {
        return Err(BlogError::invariant(
            "Blog post tag mutation references missing or duplicate Taxonomy terms",
        ));
    }

    for term in terms.values() {
        if term.scope_type == "module" && term.scope_value.as_deref() == Some(BLOG_SCOPE_VALUE) {
            validate_tag_name(&term.name)?;
        }
    }

    Ok(())
}

fn checked_tag_usage_count(count: u64) -> BlogResult<i32> {
    i32::try_from(count).map_err(|_| {
        BlogError::invariant("Blog tag usage count exceeds the supported storage range")
    })
}

/// Recomputes the `blog_tag_usage` projection of `tag_ids` from the relation
/// table inside the caller's transaction.
pub(super) async fn refresh_tag_usage_in_tx(
    port: Option<&dyn BlogTaxonomyPort>,
    txn: &DatabaseTransaction,
    storage: rustok_api::StorageScope,
    tag_ids: &[Uuid],
) -> BlogResult<()> {
    if tag_ids.is_empty() {
        return Ok(());
    }
    let mut unique_ids = tag_ids.to_vec();
    unique_ids.sort_unstable();
    unique_ids.dedup();

    let terms = if let Some(port) = port {
        port.load_tags_by_ids(
            txn.into(),
            storage,
            &unique_ids,
            PLATFORM_FALLBACK_LOCALE,
            None,
        )
        .await?
    } else {
        HashMap::new()
    };

    if !terms.is_empty() && terms.len() != unique_ids.len() {
        return Err(BlogError::invariant(
            "Blog tag usage refresh references a missing or wrong-kind Taxonomy term",
        ));
    }

    for tag_id in unique_ids {
        let term = terms.get(&tag_id);
        if let Some(term) = term
            && term.scope_type == "module"
            && term.scope_value.as_deref() != Some(BLOG_SCOPE_VALUE)
        {
            return Err(BlogError::invariant(format!(
                "Blog post tag {} references a Taxonomy term outside the Blog/module scope",
                term.id
            )));
        }

        let use_count = storage
            .rows::<blog_post_tag::Entity>()
            .filter(blog_post_tag::Column::TagId.eq(tag_id))
            .count(txn)
            .await?;
        let use_count = checked_tag_usage_count(use_count)?;

        let is_global = term.map(|t| t.scope_type == "global").unwrap_or(false);
        if use_count == 0 && is_global {
            blog_tag_usage::Entity::delete_many()
                .filter(storage.predicate::<blog_tag_usage::Entity>())
                .filter(blog_tag_usage::Column::TagId.eq(tag_id))
                .exec(txn)
                .await?;
            continue;
        }

        let canonical_key = term
            .map(|t| t.canonical_key.clone())
            .unwrap_or_else(|| tag_id.to_string());

        storage
            .upsert_on::<blog_tag_usage::Entity>(
                txn,
                blog_tag_usage::Model {
                    tag_id,
                    canonical_key,
                    use_count,
                    created_at: term
                        .map(|snapshot| snapshot.created_at.fixed_offset())
                        .unwrap_or_else(|| Utc::now().fixed_offset()),
                },
                &[
                    blog_tag_usage::Column::UseCount,
                    blog_tag_usage::Column::CanonicalKey,
                ],
            )
            .await
            .map_err(BlogError::from)?;
    }
    Ok(())
}

/// Replaces the whole tag set of a post inside the caller's transaction with optional taxonomy port.
pub async fn replace_post_tag_links_with_port_in_tx(
    port: Option<&dyn BlogTaxonomyPort>,
    txn: &DatabaseTransaction,
    storage: rustok_api::StorageScope,
    post_id: Uuid,
    tag_ids: &[Uuid],
) -> BlogResult<()> {
    if post_id.is_nil() {
        return Err(BlogError::validation("Post ID must not be nil"));
    }

    let previous_relations = storage
        .rows::<blog_post_tag::Entity>()
        .filter(blog_post_tag::Column::PostId.eq(post_id))
        .all(txn)
        .await?;
    let previous_tag_ids = previous_relations
        .into_iter()
        .map(|relation| relation.tag_id)
        .collect::<Vec<_>>();

    blog_post_tag::Entity::delete_many()
        .filter(storage.predicate::<blog_post_tag::Entity>())
        .filter(blog_post_tag::Column::PostId.eq(post_id))
        .exec(txn)
        .await?;

    let mut unique_tag_ids = tag_ids.to_vec();
    unique_tag_ids.sort_unstable();
    unique_tag_ids.dedup();
    let now = Utc::now();
    storage
        .insert_on::<blog_post_tag::Entity>(
            txn,
            unique_tag_ids
                .iter()
                .map(|&tag_id| blog_post_tag::Model {
                    post_id,
                    tag_id,
                    created_at: now.into(),
                })
                .collect::<Vec<_>>(),
        )
        .await?;

    let mut affected = previous_tag_ids;
    affected.extend(unique_tag_ids);
    refresh_tag_usage_in_tx(port, txn, storage, &affected).await
}

pub async fn replace_post_tag_links_in_tx(
    txn: &DatabaseTransaction,
    storage: rustok_api::StorageScope,
    post_id: Uuid,
    tag_ids: &[Uuid],
) -> BlogResult<()> {
    replace_post_tag_links_with_port_in_tx(None, txn, storage, post_id, tag_ids).await
}

/// Removes every tag link of a post inside the caller's transaction and
/// refreshes the usage projection of the tags it pointed at.
pub async fn remove_post_tag_links_with_port_in_tx(
    port: Option<&dyn BlogTaxonomyPort>,
    txn: &DatabaseTransaction,
    storage: rustok_api::StorageScope,
    post_id: Uuid,
) -> BlogResult<()> {
    if post_id.is_nil() {
        return Err(BlogError::validation("Post ID must not be nil"));
    }

    let previous_relations = storage
        .rows::<blog_post_tag::Entity>()
        .filter(blog_post_tag::Column::PostId.eq(post_id))
        .all(txn)
        .await?;
    let previous_tag_ids = previous_relations
        .into_iter()
        .map(|relation| relation.tag_id)
        .collect::<Vec<_>>();

    blog_post_tag::Entity::delete_many()
        .filter(storage.predicate::<blog_post_tag::Entity>())
        .filter(blog_post_tag::Column::PostId.eq(post_id))
        .exec(txn)
        .await?;

    refresh_tag_usage_in_tx(port, txn, storage, &previous_tag_ids).await
}

pub async fn remove_post_tag_links_in_tx(
    txn: &DatabaseTransaction,
    storage: rustok_api::StorageScope,
    post_id: Uuid,
) -> BlogResult<()> {
    remove_post_tag_links_with_port_in_tx(None, txn, storage, post_id).await
}

pub(crate) async fn initialize_tag_usage_in_tx(
    txn: &DatabaseTransaction,
    storage: rustok_api::StorageScope,
    tag_id: Uuid,
    canonical_key: &str,
) -> BlogResult<()> {
    storage
        .upsert_on::<blog_tag_usage::Entity>(
            txn,
            blog_tag_usage::Model {
                tag_id,
                canonical_key: canonical_key.to_string(),
                use_count: 0,
                created_at: Utc::now().fixed_offset(),
            },
            &[],
        )
        .await
        .map_err(BlogError::from)?;
    Ok(())
}

pub(crate) async fn load_post_tags_map(
    port: &dyn BlogTaxonomyPort,
    db: &DatabaseConnection,
    storage: rustok_api::StorageScope,
    post_ids: &[Uuid],
    locale: &str,
    fallback_locale: Option<&str>,
) -> BlogResult<HashMap<Uuid, Vec<String>>> {
    if post_ids.is_empty() {
        return Ok(HashMap::new());
    }

    let mut tags_by_post = post_ids
        .iter()
        .copied()
        .map(|post_id| (post_id, Vec::new()))
        .collect::<HashMap<_, _>>();

    let relations = storage
        .rows::<blog_post_tag::Entity>()
        .filter(blog_post_tag::Column::PostId.is_in(post_ids.to_vec()))
        .order_by_asc(blog_post_tag::Column::CreatedAt)
        .all(db)
        .await?;

    if relations.is_empty() {
        return Ok(tags_by_post);
    }

    let term_ids = relations.iter().map(|item| item.tag_id).collect::<Vec<_>>();
    let names = port
        .load_tags_by_ids(db.into(), storage, &term_ids, locale, fallback_locale)
        .await?;

    for relation in relations {
        // A relation can point at a Taxonomy term that no longer exists (a term
        // deleted outside Blog, or a partial cleanup after a crash). A single
        // orphan row must not take down every post-list read: degrade by
        // skipping the missing tag and logging it, keeping the rest of the
        // projection intact.
        let Some(term) = names.get(&relation.tag_id) else {
            tracing::warn!(
                post_id = %relation.post_id,
                tag_id = %relation.tag_id,
                "Blog post references a missing Taxonomy tag; skipping it in the tag projection"
            );
            continue;
        };
        tags_by_post
            .entry(relation.post_id)
            .or_default()
            .push(term.name.clone());
    }

    Ok(tags_by_post)
}

pub(crate) async fn resolve_tag_id_for_posts(
    port: &dyn BlogTaxonomyPort,
    db: &DatabaseConnection,
    storage: rustok_api::StorageScope,
    tag: &str,
    locale: &str,
    fallback_locale: Option<&str>,
) -> BlogResult<Option<Uuid>> {
    port.resolve_tag_id_for_module(db.into(), storage, tag, locale, fallback_locale)
        .await
}

#[cfg(test)]
mod tag_usage_count_tests {
    use super::checked_tag_usage_count;

    #[test]
    fn tag_usage_count_accepts_the_storage_limit() {
        assert_eq!(checked_tag_usage_count(i32::MAX as u64).unwrap(), i32::MAX);
    }

    #[test]
    fn tag_usage_count_rejects_overflow_instead_of_saturating() {
        assert!(checked_tag_usage_count(i32::MAX as u64 + 1).is_err());
    }
}
