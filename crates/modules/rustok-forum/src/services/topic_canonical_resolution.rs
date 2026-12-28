use std::collections::HashSet;

use rustok_api::{StorageScope, bound_table::PARTITION};
use sea_orm::{ConnectionTrait, DatabaseBackend, DatabaseConnection, Statement};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::error::{ForumError, ForumResult};

pub const MAX_FORUM_TOPIC_CANONICAL_REDIRECT_HOPS: usize = 32;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ForumTopicCanonicalResolution {
    pub requested_topic_id: Uuid,
    pub canonical_topic_id: Uuid,
    pub redirected: bool,
    pub hop_count: u32,
    pub merge_operation_ids: Vec<Uuid>,
}

#[derive(Clone, Copy)]
struct ForumTopicCanonicalEdge {
    operation_id: Uuid,
    target_topic_id: Uuid,
}

struct ForumTopicCanonicalStep {
    topic_exists: bool,
    edges: Vec<ForumTopicCanonicalEdge>,
}

pub(crate) struct ForumTopicCanonicalResolutionService {
    db: DatabaseConnection,
}

impl ForumTopicCanonicalResolutionService {
    pub(crate) fn new(db: DatabaseConnection) -> Self {
        Self { db }
    }

    pub(crate) async fn resolve_unchecked(
        &self,
        storage: StorageScope,
        requested_topic_id: Uuid,
    ) -> ForumResult<ForumTopicCanonicalResolution> {
        Self::resolve_unchecked_in(&self.db, storage, requested_topic_id).await
    }

    /// Resolves redirects on a caller-owned connection so visibility decisions
    /// can share the same transaction and locks as a dependent write.
    pub(crate) async fn resolve_unchecked_in<C: ConnectionTrait>(
        db: &C,
        storage: StorageScope,
        requested_topic_id: Uuid,
    ) -> ForumResult<ForumTopicCanonicalResolution> {
        let mut canonical_topic_id = requested_topic_id;
        let mut merge_operation_ids = Vec::new();
        let mut visited = HashSet::from([requested_topic_id]);

        loop {
            let step =
                load_resolution_step(db, storage, canonical_topic_id, requested_topic_id).await?;

            match step.edges.as_slice() {
                [] => {
                    if !step.topic_exists {
                        return Err(ForumError::TopicNotFound(requested_topic_id));
                    }
                    break;
                }
                [edge] => {
                    if merge_operation_ids.len() >= MAX_FORUM_TOPIC_CANONICAL_REDIRECT_HOPS
                        || !visited.insert(edge.target_topic_id)
                    {
                        return Err(ForumError::TopicCanonicalResolutionConflict(
                            requested_topic_id,
                        ));
                    }
                    merge_operation_ids.push(edge.operation_id);
                    canonical_topic_id = edge.target_topic_id;
                }
                _ => {
                    return Err(ForumError::TopicCanonicalResolutionConflict(
                        requested_topic_id,
                    ));
                }
            }
        }

        Ok(ForumTopicCanonicalResolution {
            requested_topic_id,
            canonical_topic_id,
            redirected: requested_topic_id != canonical_topic_id,
            hop_count: u32::try_from(merge_operation_ids.len())
                .map_err(|_| ForumError::TopicCanonicalResolutionConflict(requested_topic_id))?,
            merge_operation_ids,
        })
    }
}

/// The caller holds the merge lock for this storage scope. Every existing predecessor of the
/// source gains exactly one hop when the new edge is appended. Reject the
/// write if that would exceed the same limit used by the reader. UNION (rather
/// than UNION ALL) and the depth fence also bound traversal of corrupt cycles.
/// The target and source must still be terminal nodes.
pub(super) async fn ensure_merge_redirect_capacity_in<C: ConnectionTrait>(
    db: &C,
    storage: StorageScope,
    source_topic_id: Uuid,
    target_topic_id: Uuid,
) -> ForumResult<()> {
    for topic_id in [source_topic_id, target_topic_id] {
        let step = load_resolution_step(db, storage, topic_id, topic_id).await?;
        if !step.topic_exists || !step.edges.is_empty() {
            return Err(ForumError::TopicCanonicalResolutionConflict(topic_id));
        }
    }

    // The target-history index starts with (partition, target_topic_id).
    // Traverse only incoming edges of the source, not the entire graph.
    let sql = match db.get_database_backend() {
        DatabaseBackend::Postgres => format!(
            r#"
            WITH RECURSIVE predecessors(topic_id, depth) AS (
                SELECT CAST($2 AS UUID), 0
                UNION
                SELECT edge.source_topic_id, predecessor.depth + 1
                FROM predecessors predecessor
                JOIN forum_topic_merge_operations edge
                  ON edge.{PARTITION} = $1 AND edge.target_topic_id = predecessor.topic_id
                WHERE predecessor.depth < $3
            )
            SELECT EXISTS (
                SELECT 1 FROM predecessors WHERE depth >= $3
            ) AS exceeds_limit
        "#
        ),
        DatabaseBackend::Sqlite => format!(
            r#"
            WITH RECURSIVE predecessors(topic_id, depth) AS (
                SELECT ?2, 0
                UNION
                SELECT edge.source_topic_id, predecessor.depth + 1
                FROM predecessors predecessor
                JOIN forum_topic_merge_operations edge
                  ON edge.{PARTITION} = ?1 AND edge.target_topic_id = predecessor.topic_id
                WHERE predecessor.depth < ?3
            )
            SELECT EXISTS (
                SELECT 1 FROM predecessors WHERE depth >= ?3
            ) AS exceeds_limit
        "#
        ),
        backend => {
            return Err(ForumError::Validation(format!(
                "Forum topic merge redirect capacity does not support {backend:?}"
            )));
        }
    };
    let limit = MAX_FORUM_TOPIC_CANONICAL_REDIRECT_HOPS as i32;
    let row = db
        .query_one_raw(Statement::from_sql_and_values(
            db.get_database_backend(),
            sql,
            vec![
                storage.for_adapter().into(),
                source_topic_id.into(),
                limit.into(),
            ],
        ))
        .await?
        .ok_or(ForumError::TopicCanonicalResolutionConflict(
            source_topic_id,
        ))?;
    if row.try_get::<bool>("", "exceeds_limit")? {
        return Err(ForumError::Validation(format!(
            "Forum topic merge would exceed the canonical redirect limit of {limit} hops"
        )));
    }
    Ok(())
}

async fn load_resolution_step<C: ConnectionTrait>(
    db: &C,
    storage: StorageScope,
    topic_id: Uuid,
    requested_topic_id: Uuid,
) -> ForumResult<ForumTopicCanonicalStep> {
    let statement = match db.get_database_backend() {
        DatabaseBackend::Postgres => Statement::from_sql_and_values(
            DatabaseBackend::Postgres,
            format!(
                r#"
            SELECT
                EXISTS (
                    SELECT 1
                    FROM forum_topics topic
                    WHERE topic.{PARTITION} = $1
                      AND topic.id = $2
                      AND topic.deleted_at IS NULL
                ) AS topic_exists,
                edge.operation_id,
                edge.target_topic_id
            FROM (SELECT 1) AS seed
            LEFT JOIN (
                SELECT operation_id, target_topic_id
                FROM forum_topic_merge_operations
                WHERE {PARTITION} = $1
                  AND source_topic_id = $2
                ORDER BY operation_id
                LIMIT 2
            ) AS edge ON TRUE
            "#
            ),
            vec![storage.for_adapter().into(), topic_id.into()],
        ),
        DatabaseBackend::Sqlite => Statement::from_sql_and_values(
            DatabaseBackend::Sqlite,
            format!(
                r#"
            SELECT
                EXISTS (
                    SELECT 1
                    FROM forum_topics topic
                    WHERE topic.{PARTITION} = ?
                      AND topic.id = ?
                      AND topic.deleted_at IS NULL
                ) AS topic_exists,
                edge.operation_id,
                edge.target_topic_id
            FROM (SELECT 1) AS seed
            LEFT JOIN (
                SELECT operation_id, target_topic_id
                FROM forum_topic_merge_operations
                WHERE {PARTITION} = ?
                  AND source_topic_id = ?
                ORDER BY operation_id
                LIMIT 2
            ) AS edge ON 1 = 1
            "#
            ),
            vec![
                storage.for_adapter().into(),
                topic_id.into(),
                storage.for_adapter().into(),
                topic_id.into(),
            ],
        ),
        backend => {
            return Err(ForumError::Validation(format!(
                "Forum topic canonical resolution does not support database backend {backend:?}"
            )));
        }
    };

    let rows = db.query_all_raw(statement).await?;
    let Some(first) = rows.first() else {
        return Err(ForumError::TopicCanonicalResolutionConflict(
            requested_topic_id,
        ));
    };
    let topic_exists = first.try_get("", "topic_exists")?;
    let mut edges = Vec::new();
    for row in rows {
        let operation_id: Option<Uuid> = row.try_get("", "operation_id")?;
        let target_topic_id: Option<Uuid> = row.try_get("", "target_topic_id")?;
        match (operation_id, target_topic_id) {
            (Some(operation_id), Some(target_topic_id)) => edges.push(ForumTopicCanonicalEdge {
                operation_id,
                target_topic_id,
            }),
            (None, None) => {}
            _ => {
                return Err(ForumError::TopicCanonicalResolutionConflict(
                    requested_topic_id,
                ));
            }
        }
    }

    Ok(ForumTopicCanonicalStep {
        topic_exists,
        edges,
    })
}
