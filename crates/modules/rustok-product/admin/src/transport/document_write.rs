/*
 * Copyright (c) 2026 RusTokRs.
 * Licensed under the Business Source License 1.1 with RusTok Additional Use Grant.
 * See the LICENSE file in the project root for full license terms.
 */

//! Use the existing owner receipt gateway; the mounted caller fences settlement after IO.
use super::{product_lifecycle_graphql, write_journal};
use crate::core::document_write::DocumentWriteRecord;
use crate::core::write_journal::{JournalState, WriteJournalError, valid_uuid};
use crate::model::{ProductDetail, ProductDraft};

pub(crate) fn prepare(
    saved: &DocumentWriteRecord,
    draft: ProductDraft,
) -> Result<DocumentWriteRecord, WriteJournalError> {
    write_journal::verify(saved)?;
    if saved
        .state
        .blocks_new_write(saved.scope.product_id.is_none())
    {
        return Err(WriteJournalError::Changed);
    }
    let ready = if saved.state.is_terminal() {
        saved.fresh(draft.locale.clone())?
    } else {
        saved.clone()
    };
    let pending = ready.begin_document(draft)?;
    // Validate the complete candidate before rotating the terminal generation.
    pending.encode()?;
    if saved != &ready {
        write_journal::store(saved, &ready)?;
    }
    write_journal::store(&ready, &pending)?;
    Ok(pending)
}

pub(crate) enum DocumentWriteOutcome {
    Confirmed(DocumentWriteRecord, ProductDetail),
    Rejected(DocumentWriteRecord, String),
    Unknown(String),
}

pub(crate) async fn send(
    token: Option<String>,
    tenant: Option<String>,
    pending: &DocumentWriteRecord,
) -> Result<DocumentWriteOutcome, WriteJournalError> {
    write_journal::verify(pending)?;
    let scope = &pending.scope;
    let draft = pending
        .state
        .pending()
        .ok_or(WriteJournalError::Changed)?
        .clone();
    let key = pending.intent.to_string();
    let result = match scope.product_id.as_ref() {
        Some(id) => {
            product_lifecycle_graphql::update_product(
                token,
                tenant,
                scope.tenant_id.clone(),
                scope.actor_id.clone(),
                id.clone(),
                key,
                draft,
            )
            .await
        }
        None => {
            product_lifecycle_graphql::create_product(
                token,
                tenant,
                scope.tenant_id.clone(),
                scope.actor_id.clone(),
                key,
                draft,
            )
            .await
        }
    };
    match result {
        Ok(detail)
            if valid_uuid(&detail.id)
                && scope.product_id.as_ref().is_none_or(|id| id == &detail.id) =>
        {
            let settled = pending.settle_document(Some(detail.id.clone()))?;
            Ok(DocumentWriteOutcome::Confirmed(settled, detail))
        }
        Ok(_) => Ok(DocumentWriteOutcome::Unknown(
            "Product acknowledgement did not identify the requested document.".into(),
        )),
        Err(error) => {
            if error.extensions.as_ref().is_some_and(|extensions| {
                extensions.outcome.as_deref() == Some("rejected")
                    && extensions.retryable == Some(false)
            }) {
                Ok(DocumentWriteOutcome::Rejected(
                    pending.settle_document(None)?,
                    error.error.to_string(),
                ))
            } else {
                Ok(DocumentWriteOutcome::Unknown(error.error.to_string()))
            }
        }
    }
}
