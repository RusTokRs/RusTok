/*
 * Copyright (c) 2026 RusTokRs.
 * Licensed under the Business Source License 1.1 with RusTok Additional Use Grant.
 * See the LICENSE file in the project root for full license terms.
 */

//! Durable Media transport: publish the immutable caller request before owner IO.
//! After IO the mounted controller must fence the response before persisting a decision.
use super::{product_lifecycle_graphql, write_journal};
use crate::core::media_write::{MediaRequest, MediaWriteRecord};
use crate::core::write_journal::{JournalState, WriteJournalError, valid_uuid};
use crate::model::{ProductImageDraft, UpdateProductImageDraft};

pub(crate) fn prepare(
    saved: &MediaWriteRecord,
    request: MediaRequest,
    locale: String,
) -> Result<MediaWriteRecord, WriteJournalError> {
    write_journal::verify(saved)?;
    let ready = if saved.state.is_terminal() {
        let next = saved.fresh(locale.clone())?;
        write_journal::store(saved, &next)?;
        next
    } else {
        saved.clone()
    };
    let pending = ready.begin_media(request, locale)?;
    write_journal::store(&ready, &pending)?;
    Ok(pending)
}

pub(crate) enum MediaWriteOutcome {
    Confirmed(MediaWriteRecord),
    Rejected(MediaWriteRecord, String),
    Unknown(String),
}

pub(crate) async fn send(
    token: Option<String>,
    tenant: Option<String>,
    pending: &MediaWriteRecord,
) -> Result<MediaWriteOutcome, WriteJournalError> {
    write_journal::verify(pending)?;
    let scope = &pending.scope;
    let request = pending.state.pending().ok_or(WriteJournalError::Changed)?;
    let key = pending.intent.to_string();
    let result = match request {
        MediaRequest::Add {
            media_id,
            position,
            alt_text,
        } => product_lifecycle_graphql::add_product_image(
            token,
            tenant,
            scope.tenant_id.clone(),
            scope.actor_id.clone(),
            scope.product_id.clone(),
            key,
            ProductImageDraft {
                media_id: media_id.clone(),
                position: *position,
                alt_text: alt_text.clone(),
                locale: Some(scope.locale.clone()),
            },
        )
        .await
        .map(|image| valid_uuid(&image.id) && &image.media_id == media_id),
        MediaRequest::UpdateAlt { image_id, alt_text } => {
            product_lifecycle_graphql::update_product_image(
                token,
                tenant,
                scope.tenant_id.clone(),
                scope.actor_id.clone(),
                scope.product_id.clone(),
                image_id.clone(),
                key,
                UpdateProductImageDraft {
                    position: None,
                    alt_text: Some(alt_text.clone()),
                    locale: Some(scope.locale.clone()),
                },
            )
            .await
            .map(|image| &image.id == image_id)
        }
        MediaRequest::Delete { image_id } => {
            product_lifecycle_graphql::delete_product_image(
                token,
                tenant,
                scope.tenant_id.clone(),
                scope.actor_id.clone(),
                scope.product_id.clone(),
                image_id.clone(),
                key,
            )
            .await
        }
        MediaRequest::Reorder { image_ids } => {
            product_lifecycle_graphql::reorder_product_images(
                token,
                tenant,
                scope.tenant_id.clone(),
                scope.actor_id.clone(),
                scope.product_id.clone(),
                image_ids.clone(),
                key,
            )
            .await
        }
    };
    match result {
        Ok(true) => {
            let settled = pending.settle_media(true)?;
            Ok(MediaWriteOutcome::Confirmed(settled))
        }
        Ok(false) => Ok(MediaWriteOutcome::Unknown(
            "Image operation was not confirmed.".into(),
        )),
        Err(error) => {
            let rejected = error.extensions.as_ref().is_some_and(|extensions| {
                extensions.outcome.as_deref() == Some("rejected")
                    && extensions.retryable == Some(false)
            });
            if rejected {
                let settled = pending.settle_media(false)?;
                Ok(MediaWriteOutcome::Rejected(
                    settled,
                    error.error.to_string(),
                ))
            } else {
                Ok(MediaWriteOutcome::Unknown(error.error.to_string()))
            }
        }
    }
}
