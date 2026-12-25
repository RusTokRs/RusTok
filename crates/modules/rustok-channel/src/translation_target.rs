//! Translation workflow adapter for Channel-owned operator names.
use std::collections::BTreeSet;

use rustok_api::{
    Action, PortActor, PortContext, PortError, PortErrorKind, Resource, RuntimeLocale, TenantLocale,
};
use rustok_core::{ModuleRuntimeExtensions, PermissionScope, SecurityContext};
use rustok_outbox_storage::idempotency::{self, Admission, Lease, OwnerOperationScope};
use rustok_translation_targets::{
    ListTranslationResourcesRequest, OpaqueCursor, OpaqueRevision, OwnerSlug,
    ReadTranslationResourceRequest, ResourceId, ResourceKind, TranslationApplicationReceipt,
    TranslationPatchRequest, TranslationPatchValidation, TranslationResourceIdentity,
    TranslationResourceLifecycle, TranslationResourcePage, TranslationResourceSnapshot,
    TranslationResourceSummary, TranslationTargetCapability, TranslationTargetChange,
    TranslationTargetChangePage, TranslationTargetChangesRequest, TranslationTargetProgressFacts,
    TranslationTargetProgressRequest, TranslationTargetProvider,
    TranslationTargetProviderDescriptor, TranslationTargetRegistryError,
    provider_support::{
        contract_validation_error, merged_patch_values, opaque_positive_revision,
        read_request_from_patch, required_target_value, validate_trimmed_text_patch,
        validation_to_port_error,
    },
    register_translation_target_provider, validate_translation_apply_context,
    validate_translation_read_context,
};
use sea_orm::{ActiveModelTrait, ConnectionTrait, DbErr, Set};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::{
    ChannelError, ChannelService,
    entities::channel_resolution_policy_set as policy,
    services::channel_service::{
        CHANNEL_NAME_MAX_CHARS, normalize_channel_name, normalize_policy_set_name,
        set_channel_name, set_policy_name,
    },
    translation_journal::{NameKind, statement},
};

mod read;

const OWNER: &str = "channel";
const KIND: &str = "control_plane_copy";
const OPERATION: &str = "translation_target_apply_channel_name";

#[derive(Clone)]
struct ChannelTranslationTargetProvider(ChannelService);

#[derive(Serialize, Deserialize)]
struct StoredReceipt {
    actor: PortActor,
    receipt: TranslationApplicationReceipt,
}

#[derive(Clone, Copy)]
struct NameId(NameKind, Uuid);

impl NameId {
    fn parse(value: &str) -> Result<Self, PortError> {
        value
            .split_once(':')
            .and_then(|(kind, id)| {
                let kind = NameKind::from_code(kind.parse().ok()?)?;
                let id = Uuid::parse_str(id).ok().filter(|id| !id.is_nil())?;
                Some(Self(kind, id))
            })
            .filter(|id| id.key() == value)
            .ok_or_else(|| {
                PortError::validation(
                    "channel.translation_id_invalid",
                    "Invalid Channel copy identity",
                )
            })
    }

    fn key(self) -> String {
        format!("{}:{}", self.0 as i32, self.1)
    }

    fn identity(self) -> Result<TranslationResourceIdentity, PortError> {
        if self.1.is_nil() {
            return Err(PortError::validation(
                "channel.translation_id_invalid",
                "Invalid Channel copy identity",
            ));
        }
        Ok(TranslationResourceIdentity {
            owner_slug: OwnerSlug::new(OWNER).map_err(invalid_contract)?,
            resource_kind: ResourceKind::new(KIND).map_err(invalid_contract)?,
            resource_id: ResourceId::new(self.key()).map_err(invalid_contract)?,
            subresource_id: None,
        })
    }
}

pub(crate) fn name_translation_resource(
    kind: NameKind,
    id: Uuid,
) -> Result<TranslationResourceIdentity, PortError> {
    NameId(kind, id).identity()
}

/// Registers only the Channel names resource, never routing/configuration.
pub fn register_channel_translation_target_provider(
    extensions: &mut ModuleRuntimeExtensions,
    service: ChannelService,
) -> Result<(), TranslationTargetRegistryError> {
    register_translation_target_provider(extensions, ChannelTranslationTargetProvider(service))
}

#[async_trait::async_trait]
impl TranslationTargetProvider for ChannelTranslationTargetProvider {
    fn descriptor(&self) -> TranslationTargetProviderDescriptor {
        TranslationTargetProviderDescriptor {
            owner_slug: OwnerSlug::new(OWNER).expect("static Channel owner slug"),
            resource_kind: ResourceKind::new(KIND).expect("static Channel resource kind"),
            display_name: "Channel and resolution policy names".into(),
            capabilities: BTreeSet::from([
                TranslationTargetCapability::ListResources,
                TranslationTargetCapability::ReadExactResource,
                TranslationTargetCapability::ValidatePatch,
                TranslationTargetCapability::ApplyPatch,
                TranslationTargetCapability::AggregateProgress,
                TranslationTargetCapability::ChangeCursor,
            ]),
            read_permission_floor: BTreeSet::from(["settings:manage".into()]),
            apply_permission_floor: BTreeSet::from(["settings:manage".into()]),
        }
    }

    async fn list_resources(
        &self,
        context: PortContext,
        request: ListTranslationResourcesRequest,
    ) -> Result<TranslationResourcePage, PortError> {
        let tenant = read_tenant(&context)?;
        validated(request.validate())?;
        // The cursor, membership and exact names must describe one committed
        // observation, even when a name is edited or deleted during the page read.
        let txn = self
            .0
            .begin_resolution_snapshot()
            .await
            .map_err(owner_error)?;
        let (entries, next_cursor) = self
            .baseline(&txn, tenant, &request, Some(&request.source_locale))
            .await?;
        let mut resources = Vec::with_capacity(entries.len());
        for (id, _) in entries {
            let snapshot = self
                .snapshot(
                    &txn,
                    tenant,
                    id,
                    &request.source_locale,
                    &request.target_locale,
                )
                .await?;
            resources.push(snapshot.summary);
        }
        txn.commit().await.map_err(database)?;
        Ok(TranslationResourcePage {
            resources,
            next_cursor,
        })
    }

    async fn list_inventory_resources(
        &self,
        context: PortContext,
        request: ListTranslationResourcesRequest,
    ) -> Result<TranslationTargetChangePage, PortError> {
        let tenant = read_tenant(&context)?;
        validated(request.validate())?;
        let txn = self
            .0
            .begin_resolution_snapshot()
            .await
            .map_err(owner_error)?;
        let (entries, next_cursor) = self.baseline(&txn, tenant, &request, None).await?;
        let changes = entries
            .into_iter()
            .map(|(id, rev)| change(id, rev, false))
            .collect::<Result<_, _>>()?;
        txn.commit().await.map_err(database)?;
        Ok(TranslationTargetChangePage {
            changes,
            next_cursor,
        })
    }

    async fn read_resource(
        &self,
        context: PortContext,
        request: ReadTranslationResourceRequest,
    ) -> Result<TranslationResourceSnapshot, PortError> {
        let tenant = read_tenant(&context)?;
        let id = request_id(&request)?;
        self.snapshot(
            &self.0.db,
            tenant,
            id,
            &request.source_locale,
            &request.target_locale,
        )
        .await
    }

    async fn validate_patch(
        &self,
        context: PortContext,
        request: TranslationPatchRequest,
    ) -> Result<TranslationPatchValidation, PortError> {
        let tenant = read_tenant(&context)?;
        validated(request.validate())?;
        let read = read_request_from_patch(&request);
        let snapshot = self
            .snapshot(
                &self.0.db,
                tenant,
                request_id(&read)?,
                &read.source_locale,
                &read.target_locale,
            )
            .await?;
        Ok(validate_trimmed_text_patch(&request, &snapshot))
    }

    async fn apply_patch(
        &self,
        context: PortContext,
        request: TranslationPatchRequest,
    ) -> Result<TranslationApplicationReceipt, PortError> {
        validate_translation_apply_context(&context)?;
        let tenant = authorize(&context)?;
        validated(request.validate())?;
        let id = request_id(&read_request_from_patch(&request))?;
        let key = context.idempotency_key.as_deref().ok_or_else(|| {
            PortError::validation(
                "channel.translation_key_required",
                "Idempotency key is required",
            )
        })?;
        let lease = match idempotency::admit(
            &self.0.db,
            OwnerOperationScope::Tenant(tenant),
            OWNER,
            key,
            OPERATION,
            &request,
        )
        .await?
        {
            Admission::Run(lease) => lease,
            Admission::Replay(value) => {
                let stored: StoredReceipt =
                    serde_json::from_value(value).map_err(invalid_contract)?;
                if stored.actor != context.actor {
                    return Err(PortError::conflict(
                        "channel.translation_receipt_actor_conflict",
                        "The original translation command belongs to another actor",
                    ));
                }
                return Ok(stored.receipt);
            }
            Admission::ReplayError(error) => return Err(error),
        };
        self.apply(tenant, id, &context, &request, lease).await
    }

    async fn read_progress(
        &self,
        context: PortContext,
        request: TranslationTargetProgressRequest,
    ) -> Result<TranslationTargetProgressFacts, PortError> {
        let tenant = read_tenant(&context)?;
        validated(request.validate())?;
        let db = &self.0.db;
        // Coverage and the matching high water come from a single DB snapshot.
        let row = db.query_one_raw(statement(db,
            "WITH exact_names AS (
                SELECT 1 AS kind, channel_id AS id, locale FROM channel_translations WHERE tenant_id = $1 AND locale IN ($2, $3)
                UNION ALL
                SELECT 2 AS kind, policy_set_id AS id, locale FROM channel_resolution_policy_set_translations WHERE tenant_id = $1 AND locale IN ($2, $3)
             )
             SELECT (SELECT COUNT(*) FROM exact_names WHERE locale = $2) AS total,
                    (SELECT COUNT(*) FROM exact_names s JOIN exact_names t ON s.kind = t.kind AND s.id = t.id
                     WHERE s.locale = $2 AND t.locale = $3) AS complete,
                    (SELECT position FROM channel_translation_clock WHERE tenant_id = $1) AS highwater",
            [tenant.into(), request.source_locale.as_str().into(), request.target_locale.as_str().into()],
        )).await.map_err(database)?.ok_or_else(missing_sql_row)?;
        let total: i64 = row.try_get("", "total").map_err(database)?;
        let complete: i64 = row.try_get("", "complete").map_err(database)?;
        let highwater: Option<i64> = row.try_get("", "highwater").map_err(database)?;
        let resources = u64::try_from(total).map_err(invalid_contract)?;
        let complete_resources = u64::try_from(complete).map_err(invalid_contract)?;
        let facts = TranslationTargetProgressFacts {
            required_units: resources,
            exact_required_units: complete_resources,
            optional_units: 0,
            exact_optional_units: 0,
            resources,
            complete_resources,
            owner_change_cursor: highwater.map(|pos| change_cursor(pos, pos)).transpose()?,
        };
        facts.validate().map_err(invalid_contract)?;
        Ok(facts)
    }

    async fn read_changes(
        &self,
        context: PortContext,
        request: TranslationTargetChangesRequest,
    ) -> Result<TranslationTargetChangePage, PortError> {
        let tenant = read_tenant(&context)?;
        validated(request.validate())?;
        // Clock and journal must describe the same committed observation.
        // In particular, a concurrent tenant deletion must not turn a missing
        // page into a successful checkpoint at a now-unrelated high water.
        let txn = self
            .0
            .begin_resolution_snapshot()
            .await
            .map_err(owner_error)?;
        let db = &txn;
        let highwater: i64 = db
            .query_one_raw(statement(
                db,
                "SELECT position FROM channel_translation_clock WHERE tenant_id = $1",
                [tenant.into()],
            ))
            .await
            .map_err(database)?
            .map(|row| row.try_get("", "position"))
            .transpose()
            .map_err(database)?
            .unwrap_or(0);
        let (through, after) = request
            .after
            .as_ref()
            .map(parse_change_cursor)
            .transpose()?
            .unwrap_or((0, 0));
        if !(0..i64::MAX).contains(&highwater) {
            return Err(missing_sql_row());
        }
        if through > highwater {
            return Err(invalid_cursor());
        }
        let through = if through == after { highwater } else { through };
        if through == 0 {
            txn.commit().await.map_err(database)?;
            return Ok(TranslationTargetChangePage {
                changes: vec![],
                next_cursor: None,
            });
        }
        let rows = db
            .query_all_raw(statement(
                db,
                "SELECT position, kind, resource_id, deleted FROM channel_translation_changes
             WHERE tenant_id = $1 AND position > $2 AND position <= $3
             ORDER BY position LIMIT $4",
                [
                    tenant.into(),
                    after.into(),
                    through.into(),
                    i64::from(request.limit).into(),
                ],
            ))
            .await
            .map_err(database)?;
        let expected = (through - after).min(i64::from(request.limit)) as usize;
        if rows.len() != expected {
            return Err(missing_sql_row());
        }
        let mut changes = Vec::with_capacity(rows.len());
        let mut last = after;
        for row in rows {
            let position: i64 = row.try_get("", "position").map_err(database)?;
            // The transactional clock allocates every position exactly once.
            // Never advance a checkpoint past a missing or corrupt journal row.
            if last.checked_add(1) != Some(position) {
                return Err(missing_sql_row());
            }
            let kind = row_kind(row.try_get("", "kind").map_err(database)?)?;
            let id = NameId(kind, row.try_get("", "resource_id").map_err(database)?);
            let deleted = row.try_get("", "deleted").map_err(database)?;
            changes.push(change(id, position + 1, deleted)?);
            last = position;
        }
        txn.commit().await.map_err(database)?;
        Ok(TranslationTargetChangePage {
            changes,
            next_cursor: Some(change_cursor(through, last)?),
        })
    }
}

impl ChannelTranslationTargetProvider {
    async fn apply(
        &self,
        tenant: Uuid,
        id: NameId,
        context: &PortContext,
        request: &TranslationPatchRequest,
        lease: Lease,
    ) -> Result<TranslationApplicationReceipt, PortError> {
        let txn = self.0.begin_write_tx(tenant).await.map_err(owner_error)?;
        let result = async {
            // Preserve tenant-parent admission, then fence the exact live receipt
            // before acquiring the aggregate and translation-clock locks.
            idempotency::lock_current(&txn, lease).await?;
            // Use the same owner locks as the ordinary Channel and policy commands.
            let (channel, policy) = match id.0 {
                NameKind::Channel => (
                    Some(
                        ChannelService::load_channel_for_write(&txn, tenant, id.1)
                            .await
                            .map_err(owner_error)?,
                    ),
                    None,
                ),
                NameKind::Policy => (
                    None,
                    Some(
                        ChannelService::load_policy_for_write(&txn, tenant, id.1)
                            .await
                            .map_err(owner_error)?,
                    ),
                ),
            };
            let snapshot = self
                .snapshot(
                    &txn,
                    tenant,
                    id,
                    &request.source_locale,
                    &request.target_locale,
                )
                .await?;
            let validation = validate_trimmed_text_patch(request, &snapshot);
            if !validation.accepted {
                return Err(validation_to_port_error(&validation));
            }
            let mut fields = merged_patch_values(request, &snapshot);
            let name = required_target_value(fields.remove("name").flatten(), "name")?;
            let name = match id.0 {
                NameKind::Channel => normalize_channel_name(&name),
                NameKind::Policy => normalize_policy_set_name(&name),
            }
            .map_err(owner_error)?;
            let mut after = snapshot;
            if after
                .fields
                .first()
                .and_then(|field| field.exact_target_value.as_deref())
                != Some(name.as_str())
            {
                let locale =
                    RuntimeLocale::new(request.target_locale.as_str()).map_err(invalid_contract)?;
                let now = chrono::Utc::now().into();
                if let Some(channel) = channel {
                    let mut active: crate::entities::channel::ActiveModel = channel.into();
                    active.updated_at = Set(now);
                    active.update(&txn).await.map_err(database)?;
                    set_channel_name(&txn, tenant, id.1, &locale, name)
                        .await
                        .map_err(owner_error)?;
                    self.0
                        .publish_index_refresh(&txn, tenant, id.1, false)
                        .await
                        .map_err(owner_error)?;
                } else if let Some(policy) = policy {
                    let mut active: policy::ActiveModel = policy.into();
                    active.updated_at = Set(now);
                    active.update(&txn).await.map_err(database)?;
                    set_policy_name(&txn, tenant, id.1, &locale, name)
                        .await
                        .map_err(owner_error)?;
                }
                after = self
                    .snapshot(
                        &txn,
                        tenant,
                        id,
                        &request.source_locale,
                        &request.target_locale,
                    )
                    .await?;
            }
            let receipt = TranslationApplicationReceipt {
                provider_receipt_id: lease.operation_id.to_string(),
                resource_revision: after.summary.resource_revision,
                target_revision: after.target_revision.ok_or_else(missing_sql_row)?,
                applied_field_keys: request
                    .fields
                    .iter()
                    .map(|field| field.key.clone())
                    .collect(),
            };
            let actor = context.actor.clone();
            idempotency::complete(
                &txn,
                lease,
                &StoredReceipt {
                    actor,
                    receipt: receipt.clone(),
                },
            )
            .await?;
            Ok::<_, PortError>(receipt)
        }
        .await;
        match result {
            Ok(receipt) => {
                // A lost commit response is not proof of rollback. Keep the
                // original receipt fence and let an exact retry reconcile it.
                txn.commit().await.map_err(database)?;
                Ok(receipt)
            }
            Err(error) => {
                // Only a known rollback permits immediate retry or a terminal
                // failure receipt. A rollback failure retains the fence.
                txn.rollback().await.map_err(database)?;
                if error.retryable {
                    idempotency::release_retryable(&self.0.db, lease, &error).await?;
                } else if matches!(
                    error.kind,
                    PortErrorKind::Validation | PortErrorKind::NotFound | PortErrorKind::Conflict
                ) {
                    idempotency::fail(&self.0.db, lease, &error).await?;
                }
                Err(error)
            }
        }
    }
}

fn read_tenant(context: &PortContext) -> Result<Uuid, PortError> {
    validate_translation_read_context(context)?;
    authorize(context)
}

fn authorize(context: &PortContext) -> Result<Uuid, PortError> {
    let security = SecurityContext::try_from_port_context(context)?;
    if security.get_scope(Resource::Settings, Action::Manage) != PermissionScope::All {
        return Err(PortError::forbidden(
            "channel.translation_permission_denied",
            "settings:manage with tenant-wide scope is required",
        ));
    }
    Uuid::parse_str(&context.tenant_id)
        .ok()
        .filter(|id| !id.is_nil())
        .ok_or_else(|| {
            PortError::validation(
                "channel.translation_tenant_invalid",
                "Channel translation requires a tenant UUID",
            )
        })
}

fn request_id(request: &ReadTranslationResourceRequest) -> Result<NameId, PortError> {
    if request.source_locale == request.target_locale {
        return Err(contract_validation_error(
            "Source and target locales must differ".into(),
        ));
    }
    if request.identity.owner_slug.as_str() != OWNER
        || request.identity.resource_kind.as_str() != KIND
        || request.identity.subresource_id.is_some()
    {
        return Err(PortError::validation(
            "channel.translation_identity_invalid",
            "Expected a Channel copy resource",
        ));
    }
    NameId::parse(request.identity.resource_id.as_str())
}

fn row_kind(code: i32) -> Result<NameKind, PortError> {
    NameKind::from_code(code).ok_or_else(missing_sql_row)
}

fn revision(value: i64) -> Result<OpaqueRevision, PortError> {
    opaque_positive_revision(value, "name revision")
}

fn change(id: NameId, position: i64, deleted: bool) -> Result<TranslationTargetChange, PortError> {
    Ok(TranslationTargetChange {
        identity: id.identity()?,
        resource_revision: revision(position)?,
        lifecycle: if deleted {
            TranslationResourceLifecycle::Deleted
        } else {
            TranslationResourceLifecycle::Active
        },
    })
}

fn change_cursor(through: i64, after: i64) -> Result<OpaqueCursor, PortError> {
    OpaqueCursor::new(format!("v1:{through}:{after}")).map_err(invalid_contract)
}

fn parse_change_cursor(cursor: &OpaqueCursor) -> Result<(i64, i64), PortError> {
    let (a, b) = cursor
        .as_str()
        .strip_prefix("v1:")
        .and_then(|s| s.split_once(':'))
        .ok_or_else(invalid_cursor)?;
    let through = a.parse::<i64>().map_err(|_| invalid_cursor())?;
    let after = b.parse::<i64>().map_err(|_| invalid_cursor())?;
    if through <= 0 || after < 0 || after > through {
        return Err(invalid_cursor());
    }
    Ok((through, after))
}

fn invalid_cursor() -> PortError {
    PortError::validation(
        "channel.translation_cursor_invalid",
        "Invalid Channel change cursor",
    )
}

fn no_source() -> PortError {
    PortError::not_found(
        "channel.translation_source_missing",
        "Channel copy has no name in the exact source locale",
    )
}

fn missing_sql_row() -> PortError {
    PortError::invariant_violation(
        "channel.translation_storage_invalid",
        "Channel translation storage returned an inconsistent result",
    )
}

fn validated<T>(
    result: Result<T, rustok_translation_targets::TranslationTargetContractError>,
) -> Result<T, PortError> {
    result.map_err(|error| contract_validation_error(error.to_string()))
}

fn invalid_contract(error: impl std::fmt::Display) -> PortError {
    PortError::invariant_violation("channel.translation_contract_invalid", error.to_string())
}

fn database(error: DbErr) -> PortError {
    tracing::warn!(%error, "Channel translation database operation failed");
    PortError::unavailable(
        "channel.translation_storage_unavailable",
        "Channel translation storage is unavailable",
    )
}

fn owner_error(error: ChannelError) -> PortError {
    match error {
        ChannelError::Database(error) => database(error),
        ChannelError::NotFound(_) => no_source(),
        ChannelError::Validation(message) => {
            PortError::validation("channel.translation_name_invalid", message)
        }
        other => invalid_contract(other),
    }
}
