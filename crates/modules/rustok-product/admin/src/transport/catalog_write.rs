/*
 * Copyright (c) 2026 RusTokRs.
 * Licensed under the Business Source License 1.1 with RusTok Additional Use Grant.
 * See the LICENSE file in the project root for full license terms.
 */

//! Serial Product owner commands; no browser settlement after async IO.
use super::{product_lifecycle_graphql, write_journal};
use crate::core::{
    catalog_write::{CatalogOperation, CatalogWritePhase, CatalogWriteRecord, CatalogWriteScope},
    document_write::{DocumentWritePhase, DocumentWriteScope},
    media_write::MediaWritePhase,
    variant_axes::AxisJournalPhase,
    variant_create::VariantCreatePhase,
    variant_mutation::VariantMutationPhase,
    write_journal::{JournalState, ProductWriteScope, WriteJournalError},
};

/// A detached read fences new commands only. It never authorizes replay of a sibling journal.
pub(crate) fn editor_pending(
    scope: &CatalogWriteScope,
    id: &str,
) -> Result<bool, WriteJournalError> {
    let product = ProductWriteScope {
        tenant_id: scope.tenant_id.clone(),
        actor_id: scope.actor_id.clone(),
        product_id: id.to_owned(),
        locale: scope.locale.clone(),
    };
    let document = DocumentWriteScope {
        tenant_id: scope.tenant_id.clone(),
        actor_id: scope.actor_id.clone(),
        product_id: Some(id.to_owned()),
        locale: scope.locale.clone(),
    };
    Ok(
        write_journal::read_detached::<DocumentWritePhase>(&document)?
            .is_some_and(|r| r.state.is_pending())
            || write_journal::read_detached::<MediaWritePhase>(&product)?
                .is_some_and(|r| r.state.is_pending())
            || write_journal::read_detached::<AxisJournalPhase>(&product)?
                .is_some_and(|r| !r.state.is_ready() && !r.state.is_terminal())
            || write_journal::read_detached::<VariantCreatePhase>(&product)?
                .is_some_and(|r| !r.state.is_ready() && !r.state.is_terminal())
            || write_journal::read_detached::<VariantMutationPhase>(&product)?
                .is_some_and(|r| r.state.is_pending()),
    )
}

pub(crate) fn blocks_product(scope: &DocumentWriteScope) -> Result<bool, WriteJournalError> {
    let Some(id) = scope.product_id.as_deref() else {
        return Ok(false);
    };
    let catalog = CatalogWriteScope {
        tenant_id: scope.tenant_id.clone(),
        actor_id: scope.actor_id.clone(),
        locale: scope.locale.clone(),
    };
    Ok(write_journal::read_detached::<CatalogWritePhase>(&catalog)?
        .is_some_and(|record| record.state.blocks_product(id)))
}

pub(crate) fn prepare(
    saved: &CatalogWriteRecord,
    operation: CatalogOperation,
    ids: Vec<String>,
    locale: String,
) -> Result<CatalogWriteRecord, WriteJournalError> {
    write_journal::verify_or_attach(saved)?;
    let ready = if saved.state.is_terminal() {
        saved.fresh(locale.clone())?
    } else {
        saved.clone()
    };
    let pending = ready.begin_catalog(operation, ids, locale)?;
    pending.encode()?;
    if ready != *saved {
        write_journal::store(saved, &ready)?;
    }
    write_journal::store(&ready, &pending)?;
    Ok(pending)
}

pub(crate) enum CatalogItemOutcome {
    Confirmed(CatalogWriteRecord),
    Rejected(CatalogWriteRecord, String),
    Unknown(String),
}

pub(crate) async fn send_next(
    token: Option<String>,
    tenant: Option<String>,
    pending: &CatalogWriteRecord,
) -> Result<CatalogItemOutcome, WriteJournalError> {
    write_journal::verify_or_attach(pending)?;
    let scope = &pending.scope;
    let (operation, item) = pending
        .state
        .next_pending()
        .ok_or(WriteJournalError::Changed)?;
    let key = item.key.to_string();
    let result = match operation.status() {
        Some(status) => product_lifecycle_graphql::change_product_status(
            token,
            tenant,
            scope.tenant_id.clone(),
            scope.actor_id.clone(),
            item.product_id.clone(),
            status,
            key,
        )
        .await
        .map(|detail| detail.id == item.product_id && detail.status == status),
        None => {
            product_lifecycle_graphql::delete_product(
                token,
                tenant,
                scope.tenant_id.clone(),
                scope.actor_id.clone(),
                item.product_id.clone(),
                key,
            )
            .await
        }
    };
    match result {
        Ok(true) => Ok(CatalogItemOutcome::Confirmed(
            pending.settle_catalog_item(item.key, true)?,
        )),
        Ok(false) => Ok(CatalogItemOutcome::Unknown(
            "Product operation was not confirmed.".into(),
        )),
        Err(error)
            if error.extensions.as_ref().is_some_and(|extensions| {
                extensions.outcome.as_deref() == Some("rejected")
                    && extensions.retryable == Some(false)
            }) =>
        {
            Ok(CatalogItemOutcome::Rejected(
                pending.settle_catalog_item(item.key, false)?,
                error.error.to_string(),
            ))
        }
        Err(error) => Ok(CatalogItemOutcome::Unknown(error.error.to_string())),
    }
}
