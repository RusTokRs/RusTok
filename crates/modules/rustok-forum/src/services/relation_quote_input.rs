use std::collections::BTreeSet;

use sea_orm::{
    ColumnTrait, ConnectionTrait, DatabaseConnection, DatabaseTransaction, DbBackend, EntityTrait,
    QueryFilter, QueryOrder, QuerySelect, Statement,
};

use crate::dto::{ForumQuoteReferenceInput, ForumQuoteTargetKindInput};
use crate::entities::{forum_quote, forum_relation_revision};
use crate::error::{ForumError, ForumResult};
use crate::mentions::{
    FORUM_MAX_QUOTE_REFERENCES_PER_REVISION, ForumContentTarget, ForumQuoteReference,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum InlineQuoteExpectation {
    Any,
    Exact(Option<i64>),
}

impl InlineQuoteExpectation {
    /// The editor token uses canonical nonnegative decimal strings, so no
    /// GraphQL Int or JavaScript number can truncate the i64 identifier.
    pub(crate) fn from_editor(value: Option<&str>) -> ForumResult<Option<Self>> {
        let Some(value) = value else {
            return Ok(None);
        };
        let invalid = || ForumError::Validation("Invalid expected Forum source revision".into());
        if value.is_empty() || value.len() > 19 || !value.bytes().all(|b| b.is_ascii_digit()) {
            return Err(invalid());
        }
        let revision = value.parse::<i64>().map_err(|_| invalid())?;
        if revision.to_string() != value {
            return Err(invalid());
        }
        Ok(Some(Self::Exact((revision > 0).then_some(revision))))
    }
}

pub(crate) struct ResolvedInlineUpdateQuotes {
    quotes: Vec<ForumQuoteReference>,
    expectation: InlineQuoteExpectation,
}

impl ResolvedInlineUpdateQuotes {
    pub(crate) fn into_parts(self) -> (Vec<ForumQuoteReference>, InlineQuoteExpectation) {
        (self.quotes, self.expectation)
    }
}

pub(crate) fn normalize_quote_inputs(
    inputs: Vec<ForumQuoteReferenceInput>,
) -> ForumResult<Vec<ForumQuoteReference>> {
    if inputs.len() > FORUM_MAX_QUOTE_REFERENCES_PER_REVISION {
        return Err(ForumError::Validation(format!(
            "Forum revision exceeds the {FORUM_MAX_QUOTE_REFERENCES_PER_REVISION}-quote limit"
        )));
    }

    inputs
        .into_iter()
        .collect::<BTreeSet<_>>()
        .into_iter()
        .map(|input| {
            let target = match input.target_kind {
                ForumQuoteTargetKindInput::Topic => ForumContentTarget::topic(input.target_id),
                ForumQuoteTargetKindInput::Reply => ForumContentTarget::reply(input.target_id),
            };
            ForumQuoteReference::new(target, input.revision_id)
        })
        .collect()
}

pub(crate) async fn resolve_inline_update_quotes(
    db: &DatabaseConnection,
    tenant_id: uuid::Uuid,
    source: ForumContentTarget,
    locale: &str,
    input: Option<Vec<ForumQuoteReferenceInput>>,
) -> ForumResult<ResolvedInlineUpdateQuotes> {
    match input {
        Some(input) => Ok(ResolvedInlineUpdateQuotes {
            quotes: normalize_quote_inputs(input)?,
            expectation: InlineQuoteExpectation::Any,
        }),
        None => {
            let (revision_id, quotes) = load_latest_quotes(db, tenant_id, source, locale).await?;
            Ok(ResolvedInlineUpdateQuotes {
                quotes,
                expectation: InlineQuoteExpectation::Exact(revision_id),
            })
        }
    }
}

/// Subtract only references already attached to the exact asserted source revision.
/// Target revision IDs are globally unique (the relation revision primary key).
/// This operation cannot admit a new target or replace an unrelated reference.
pub(crate) async fn resolve_inline_quote_removals(
    db: &DatabaseConnection,
    tenant_id: uuid::Uuid,
    source: ForumContentTarget,
    locale: &str,
    expected: Option<InlineQuoteExpectation>,
    removals: Vec<String>,
) -> ForumResult<ResolvedInlineUpdateQuotes> {
    let Some(InlineQuoteExpectation::Exact(Some(expected_id))) = expected else {
        return Err(ForumError::Validation(
            "Removing saved quotes requires an existing source revision assertion".into(),
        ));
    };
    if removals.is_empty() || removals.len() > FORUM_MAX_QUOTE_REFERENCES_PER_REVISION {
        return Err(ForumError::Validation(
            "Invalid saved quote removal count".into(),
        ));
    }
    let mut ids = BTreeSet::new();
    for removal in &removals {
        let Some(InlineQuoteExpectation::Exact(Some(id))) =
            InlineQuoteExpectation::from_editor(Some(removal.as_str()))?
        else {
            return Err(ForumError::Validation(
                "Invalid saved quote revision ID".into(),
            ));
        };
        if !ids.insert(id) {
            return Err(ForumError::Validation(
                "Duplicate saved quote removal".into(),
            ));
        }
    }
    let (actual, quotes) = load_latest_quotes(db, tenant_id, source, locale).await?;
    if actual != Some(expected_id) {
        return Err(ForumError::RelationRevisionConflict);
    }
    let quotes = subtract_saved_quotes(quotes, ids)?;
    Ok(ResolvedInlineUpdateQuotes {
        quotes,
        expectation: InlineQuoteExpectation::Exact(actual),
    })
}

fn subtract_saved_quotes(
    quotes: Vec<ForumQuoteReference>,
    mut removals: BTreeSet<i64>,
) -> ForumResult<Vec<ForumQuoteReference>> {
    let retained = quotes
        .into_iter()
        .filter(|quote| !removals.remove(&quote.revision_id()))
        .collect();
    if !removals.is_empty() {
        return Err(ForumError::Validation(
            "Quote removal is not attached to the asserted source revision".into(),
        ));
    }
    Ok(retained)
}

pub(crate) async fn lock_source_and_assert_latest_in_tx(
    txn: &DatabaseTransaction,
    tenant_id: uuid::Uuid,
    source: ForumContentTarget,
    locale: &str,
    expectation: InlineQuoteExpectation,
) -> ForumResult<()> {
    lock_active_source_in_tx(txn, tenant_id, source).await?;
    let InlineQuoteExpectation::Exact(expected) = expectation else {
        return Ok(());
    };
    let actual = forum_relation_revision::Entity::find()
        .filter(forum_relation_revision::Column::TenantId.eq(tenant_id))
        .filter(forum_relation_revision::Column::TargetKind.eq(source_kind(source)))
        .filter(forum_relation_revision::Column::TargetId.eq(source.id()))
        .filter(forum_relation_revision::Column::Locale.eq(locale))
        .order_by_desc(forum_relation_revision::Column::RevisionId)
        .one(txn)
        .await?
        .map(|revision| revision.revision_id);
    if actual != expected {
        return Err(ForumError::RelationRevisionConflict);
    }
    Ok(())
}

async fn load_latest_quotes(
    db: &DatabaseConnection,
    tenant_id: uuid::Uuid,
    source: ForumContentTarget,
    locale: &str,
) -> ForumResult<(Option<i64>, Vec<ForumQuoteReference>)> {
    let source_kind = source_kind(source);
    let Some(revision) = forum_relation_revision::Entity::find()
        .filter(forum_relation_revision::Column::TenantId.eq(tenant_id))
        .filter(forum_relation_revision::Column::TargetKind.eq(source_kind))
        .filter(forum_relation_revision::Column::TargetId.eq(source.id()))
        .filter(forum_relation_revision::Column::Locale.eq(locale))
        .order_by_desc(forum_relation_revision::Column::RevisionId)
        .one(db)
        .await?
    else {
        return Ok((None, Vec::new()));
    };

    let rows = forum_quote::Entity::find()
        .filter(forum_quote::Column::TenantId.eq(tenant_id))
        .filter(forum_quote::Column::SourceKind.eq(source_kind))
        .filter(forum_quote::Column::SourceId.eq(source.id()))
        .filter(forum_quote::Column::SourceLocale.eq(locale))
        .filter(forum_quote::Column::SourceRevisionId.eq(revision.revision_id))
        .order_by_asc(forum_quote::Column::QuotedKind)
        .order_by_asc(forum_quote::Column::QuotedId)
        .order_by_asc(forum_quote::Column::QuotedRevisionId)
        .limit((FORUM_MAX_QUOTE_REFERENCES_PER_REVISION + 1) as u64)
        .all(db)
        .await?;
    if rows.len() > FORUM_MAX_QUOTE_REFERENCES_PER_REVISION {
        return Err(ForumError::Validation(
            "Persisted Forum quote snapshot exceeds owner command limits".to_string(),
        ));
    }

    let quotes = rows
        .into_iter()
        .map(|row| {
            let target = match row.quoted_kind.as_str() {
                "topic" => ForumContentTarget::topic(row.quoted_id),
                "reply" => ForumContentTarget::reply(row.quoted_id),
                _ => return Err(ForumError::relation_revision_unavailable()),
            };
            ForumQuoteReference::new(target, row.quoted_revision_id)
        })
        .collect::<ForumResult<Vec<_>>>()?;
    Ok((Some(revision.revision_id), quotes))
}

async fn lock_active_source_in_tx(
    txn: &DatabaseTransaction,
    tenant_id: uuid::Uuid,
    source: ForumContentTarget,
) -> ForumResult<()> {
    let (table, id_column, deleted_error) = match source.kind() {
        crate::mentions::ForumContentTargetKind::Topic => {
            ("forum_topics", "id", ForumError::TopicDeleted)
        }
        crate::mentions::ForumContentTargetKind::Reply => {
            ("forum_replies", "id", ForumError::ReplyDeleted)
        }
    };
    let found = match txn.get_database_backend() {
        DbBackend::Sqlite => {
            txn.execute_raw(Statement::from_sql_and_values(
                DbBackend::Sqlite,
                format!(
                    "UPDATE {table} SET updated_at = updated_at \
                     WHERE tenant_id = ? AND {id_column} = ? AND deleted_at IS NULL"
                ),
                [tenant_id.into(), source.id().into()],
            ))
            .await?
            .rows_affected()
                == 1
        }
        backend => {
            let placeholders = if backend == DbBackend::Postgres {
                ("$1", "$2")
            } else {
                ("?", "?")
            };
            txn.query_one_raw(Statement::from_sql_and_values(
                backend,
                format!(
                    "SELECT {id_column} FROM {table} \
                     WHERE tenant_id = {} AND {id_column} = {} \
                       AND deleted_at IS NULL FOR UPDATE",
                    placeholders.0, placeholders.1
                ),
                [tenant_id.into(), source.id().into()],
            ))
            .await?
            .is_some()
        }
    };
    if !found {
        return Err(deleted_error);
    }
    Ok(())
}

fn source_kind(source: ForumContentTarget) -> &'static str {
    match source.kind() {
        crate::mentions::ForumContentTargetKind::Topic => "topic",
        crate::mentions::ForumContentTargetKind::Reply => "reply",
    }
}

#[cfg(test)]
mod tests {
    use super::{InlineQuoteExpectation, normalize_quote_inputs};
    use crate::dto::{ForumQuoteReferenceInput, ForumQuoteTargetKindInput};
    use crate::mentions::FORUM_MAX_QUOTE_REFERENCES_PER_REVISION;
    use uuid::Uuid;

    #[test]
    fn inline_quote_inputs_are_deduplicated_inside_the_raw_bound() {
        let quote = ForumQuoteReferenceInput {
            target_kind: ForumQuoteTargetKindInput::Reply,
            target_id: Uuid::new_v4(),
            revision_id: 7,
        };
        let normalized = normalize_quote_inputs(vec![quote.clone(), quote])
            .expect("duplicate quotes should normalize");
        assert_eq!(normalized.len(), 1);
    }

    #[test]
    fn inline_quote_inputs_reject_oversized_raw_payloads() {
        let oversized = (0..=FORUM_MAX_QUOTE_REFERENCES_PER_REVISION)
            .map(|index| ForumQuoteReferenceInput {
                target_kind: ForumQuoteTargetKindInput::Topic,
                target_id: Uuid::new_v4(),
                revision_id: index as i64 + 1,
            })
            .collect();
        assert!(normalize_quote_inputs(oversized).is_err());
    }

    #[test]
    fn editor_revision_token_is_lossless_and_distinguishes_missing_locale() {
        assert_eq!(InlineQuoteExpectation::from_editor(None).unwrap(), None);
        assert_eq!(
            InlineQuoteExpectation::from_editor(Some("0")).unwrap(),
            Some(InlineQuoteExpectation::Exact(None))
        );
        assert_eq!(
            InlineQuoteExpectation::from_editor(Some("9223372036854775807")).unwrap(),
            Some(InlineQuoteExpectation::Exact(Some(i64::MAX)))
        );
        for value in ["", "-1", "+1", "01", " 1", "1.0", "9223372036854775808"] {
            assert!(
                InlineQuoteExpectation::from_editor(Some(value)).is_err(),
                "{value}"
            );
        }
    }

    #[test]
    fn exact_expectation_distinguishes_empty_stream_from_any_revision() {
        assert_ne!(
            InlineQuoteExpectation::Any,
            InlineQuoteExpectation::Exact(None)
        );
    }
}

#[cfg(test)]
mod removal_tests {
    use super::*;

    #[test]
    fn removal_only_subtracts_the_selected_existing_revision() {
        let target = ForumContentTarget::topic(uuid::Uuid::new_v4());
        let first = ForumQuoteReference::new(target, 7).unwrap();
        let second = ForumQuoteReference::new(target, i64::MAX).unwrap();
        assert_eq!(
            subtract_saved_quotes(vec![first.clone(), second.clone()], BTreeSet::from([7]))
                .unwrap(),
            vec![second.clone()]
        );
        assert!(subtract_saved_quotes(vec![first.clone()], BTreeSet::from([8])).is_err());
        assert!(
            subtract_saved_quotes(vec![first, second], BTreeSet::from([7, i64::MAX]))
                .unwrap()
                .is_empty()
        );
    }
}
