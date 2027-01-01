//! Native receipt-bound homepage writes. Same owner transaction as profile CAS.
use std::{sync::Arc, time::Duration};

use async_trait::async_trait;
use rustok_api::{PortContext, PortError, PortErrorKind};
use rustok_channel_ports::{
    ChannelHomepageAdminWritePort, ChannelHomepageCommand, ChannelHomepageCommandAdmission,
    ChannelHomepageCommandResult, ChannelHomepageWebWorkspaceReadRequest,
    ChannelHomepageWorkspaceReadRequest, validate_homepage_admin_write_context,
};
use rustok_outbox_storage::idempotency::{
    self, Admission, OwnerOperationScope, ReceiptObservation,
};
use sea_orm::{DatabaseConnection, DatabaseTransaction};
use uuid::Uuid;

use crate::{
    ChannelService, SalesChannelIndexEventWriter, homepage_assignments::HomepageEdit,
    homepage_web_routing::HomepageWebEdit, ports::project_channel_error,
};

const OWNER: &str = "channel";

pub fn in_process_homepage_admin_write_port(
    db: DatabaseConnection,
    writer: Option<SalesChannelIndexEventWriter>,
) -> Arc<dyn ChannelHomepageAdminWritePort> {
    Arc::new(ChannelService::for_mutation(db, writer))
}

fn operation(command: &ChannelHomepageCommand) -> &'static str {
    match command {
        ChannelHomepageCommand::Assign { .. } => "homepage.assignment.v1",
        ChannelHomepageCommand::WebRouting { .. } => "homepage.web_routing.v1",
    }
}

fn fingerprint(context: &PortContext, command: &ChannelHomepageCommand) -> serde_json::Value {
    serde_json::json!({ "actor": &context.actor, "command": command })
}

fn decode(
    value: serde_json::Value,
    tenant: Uuid,
    command: &ChannelHomepageCommand,
) -> Result<ChannelHomepageCommandResult, PortError> {
    let result: ChannelHomepageCommandResult = serde_json::from_value(value).map_err(|_| {
        PortError::invariant_violation(
            "channel.homepage_receipt_invalid",
            "Channel homepage command receipt is inconsistent",
        )
    })?;
    result.validate(tenant, command)?;
    Ok(result)
}

fn map_db(error: sea_orm::DbErr) -> PortError {
    project_channel_error(error.into())
}
fn deadline(context: &PortContext) -> Duration {
    Duration::from_millis(context.deadline_ms.unwrap_or_default())
}
fn key(context: &PortContext) -> Result<&str, PortError> {
    context.idempotency_key.as_deref().ok_or_else(|| {
        PortError::validation(
            "channel.homepage_key_required",
            "Homepage command identity is required",
        )
    })
}
fn timed_out() -> PortError {
    PortError::timeout(
        "channel.homepage_command_timeout",
        "Homepage command outcome may be unknown; retry the same command identity",
    )
}

impl ChannelService {
    async fn observe_homepage_receipt(
        &self,
        context: &PortContext,
        tenant: Uuid,
        command: &ChannelHomepageCommand,
    ) -> Result<Option<ChannelHomepageCommandResult>, PortError> {
        match idempotency::observe_receipt(
            &self.db,
            OwnerOperationScope::Tenant(tenant),
            OWNER,
            key(context)?,
            operation(command),
            &fingerprint(context, command),
        )
        .await?
        {
            ReceiptObservation::Completed(value) => decode(value, tenant, command).map(Some),
            ReceiptObservation::Failed(error) => Err(error),
            ReceiptObservation::Missing
            | ReceiptObservation::Released
            | ReceiptObservation::Processing => Ok(None),
        }
    }

    async fn mutate_homepage_on(
        &self,
        txn: &DatabaseTransaction,
        tenant: Uuid,
        command: &ChannelHomepageCommand,
        admission: ChannelHomepageCommandAdmission,
    ) -> Result<ChannelHomepageCommandResult, PortError> {
        match (command, admission) {
            (
                ChannelHomepageCommand::Assign {
                    channel_id,
                    target_id,
                    expected_revision,
                    locale,
                    section,
                    page_id,
                },
                ChannelHomepageCommandAdmission::Assign {
                    locale_policy_revision,
                    locales,
                    sections,
                },
            ) => {
                let scope = ChannelHomepageWorkspaceReadRequest {
                    channel_id: *channel_id,
                    target_id: *target_id,
                    locales,
                    sections,
                };
                let profile = self
                    .set_homepage_assignment_in_tx(
                        txn,
                        tenant,
                        *channel_id,
                        HomepageEdit {
                            target_id: *target_id,
                            expected_revision: *expected_revision,
                            locale: locale.clone(),
                            section: section.clone(),
                            page_id: *page_id,
                        },
                        Some((locale_policy_revision, &scope.locales)),
                    )
                    .await
                    .map_err(project_channel_error)?;
                let snapshot = profile.project_homepage_workspace(tenant, &scope);
                Ok(ChannelHomepageCommandResult::Assign { scope, snapshot })
            }
            (
                ChannelHomepageCommand::WebRouting {
                    channel_id,
                    target_id,
                    expected_revision,
                    locale,
                    segment,
                    blog_segment,
                    forum_segment,
                    hide_locale_prefix,
                },
                ChannelHomepageCommandAdmission::WebRouting {
                    locale_policy_revision,
                    locales,
                    can_edit_shop_urls,
                    ..
                },
            ) => {
                let scope = ChannelHomepageWebWorkspaceReadRequest {
                    channel_id: *channel_id,
                    target_id: *target_id,
                    locales,
                };
                let profile = self
                    .set_homepage_web_routing_in_tx(
                        txn,
                        tenant,
                        *channel_id,
                        HomepageWebEdit {
                            target_id: *target_id,
                            expected_revision: *expected_revision,
                            locale: locale.clone(),
                            segment: if can_edit_shop_urls {
                                segment.clone()
                            } else {
                                None
                            },
                            blog_segment: blog_segment.clone(),
                            forum_segment: forum_segment.clone(),
                            hide_locale_prefix: *hide_locale_prefix,
                        },
                        Some((locale_policy_revision, &scope.locales)),
                    )
                    .await
                    .map_err(project_channel_error)?;
                let snapshot = profile.project_homepage_web_workspace(tenant, &scope);
                Ok(ChannelHomepageCommandResult::WebRouting {
                    scope,
                    snapshot,
                    shop_edit_admitted: can_edit_shop_urls,
                })
            }
            _ => Err(PortError::validation(
                "channel.homepage_command_invalid",
                "Homepage command admission is inconsistent",
            )),
        }
    }
}

#[async_trait]
impl ChannelHomepageAdminWritePort for ChannelService {
    async fn observe_homepage_command(
        &self,
        context: PortContext,
        command: ChannelHomepageCommand,
    ) -> Result<Option<ChannelHomepageCommandResult>, PortError> {
        let tenant = validate_homepage_admin_write_context(&context)?;
        command.validate()?;
        tokio::time::timeout(
            deadline(&context),
            self.observe_homepage_receipt(&context, tenant, &command),
        )
        .await
        .map_err(|_| timed_out())?
    }

    async fn execute_homepage_command(
        &self,
        context: PortContext,
        command: ChannelHomepageCommand,
        admission: ChannelHomepageCommandAdmission,
    ) -> Result<ChannelHomepageCommandResult, PortError> {
        let tenant = validate_homepage_admin_write_context(&context)?;
        command.validate()?;
        tokio::time::timeout(deadline(&context), async {
            if let Some(result) = self
                .observe_homepage_receipt(&context, tenant, &command)
                .await?
            {
                return Ok(result);
            }
            admission.validate(&command)?;
            let lease = match idempotency::admit(
                &self.db,
                OwnerOperationScope::Tenant(tenant),
                OWNER,
                key(&context)?,
                operation(&command),
                &fingerprint(&context, &command),
            )
            .await?
            {
                Admission::Run(lease) => lease,
                Admission::Replay(value) => return decode(value, tenant, &command),
                Admission::ReplayError(error) => return Err(error),
            };
            let txn = self
                .begin_write_tx(tenant)
                .await
                .map_err(project_channel_error)?;
            let result = async {
                idempotency::lock_current(&txn, lease).await?;
                let result = self
                    .mutate_homepage_on(&txn, tenant, &command, admission)
                    .await?;
                result.validate(tenant, &command)?;
                idempotency::complete(&txn, lease, &result).await?;
                Ok::<_, PortError>(result)
            }
            .await;
            match result {
                Ok(result) => {
                    txn.commit().await.map_err(map_db)?;
                    Ok(result)
                }
                Err(error) => {
                    txn.rollback().await.map_err(map_db)?;
                    if error.retryable {
                        idempotency::release_retryable(&self.db, lease, &error).await?;
                    } else if matches!(
                        error.kind,
                        PortErrorKind::Validation
                            | PortErrorKind::NotFound
                            | PortErrorKind::Conflict
                    ) {
                        idempotency::fail(&self.db, lease, &error).await?;
                    }
                    Err(error)
                }
            }
        })
        .await
        .map_err(|_| timed_out())?
    }
}
