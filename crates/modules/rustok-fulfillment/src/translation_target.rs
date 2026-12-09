use std::{
    collections::BTreeSet,
    sync::{Arc, LazyLock},
};

use async_trait::async_trait;
use rustok_api::{Action, PortContext, PortError, Resource, TenantLocale};
use rustok_core::{ModuleRuntimeExtensions, PermissionScope, SecurityContext};
use rustok_outbox_storage::idempotency::{self, Admission};
use rustok_translation_targets::{
    FieldKey, ListTranslationResourcesRequest, OpaqueCursor, OpaqueRevision, OwnerSlug,
    ReadTranslationResourceRequest, ResourceId, ResourceKind, TranslationApplicationReceipt,
    TranslationDataClassification, TranslationFieldDescriptor, TranslationFieldSnapshot,
    TranslationPatchIssue, TranslationPatchIssueSeverity, TranslationPatchRequest,
    TranslationPatchValidation, TranslationResourceIdentity, TranslationResourceLifecycle,
    TranslationResourcePage, TranslationResourceSnapshot, TranslationResourceSummary,
    TranslationStrategy, TranslationTargetCapability, TranslationTargetChange,
    TranslationTargetChangePage, TranslationTargetChangesRequest, TranslationTargetProgressFacts,
    TranslationTargetProgressRequest, TranslationTargetProvider,
    TranslationTargetProviderDescriptor, TranslationTargetRegistryError, TranslationValueProfile,
    provider_support::{
        contract_validation_error, field_hash, merged_patch_values, read_request_from_patch,
        required_target_value, validate_patch_against_snapshot, validation_to_port_error,
    },
    register_translation_target_provider, validate_translation_apply_context,
    validate_translation_read_context,
};
use sea_orm::DatabaseConnection;
use uuid::Uuid;

use crate::{
    ShippingOptionTranslationChangeLifecycle, ShippingOptionTranslationExactLocaleApply,
    ShippingOptionTranslationExactLocaleApplyReceipt, ShippingOptionTranslationExactLocaleError,
    ShippingOptionTranslationExactLocaleRecord, ShippingOptionTranslationExactLocaleSnapshot,
    ShippingOptionTranslationService,
};

const TRANSLATION_OWNER_SLUG: &str = "fulfillment";
const TRANSLATION_RESOURCE_KIND: &str = "shipping_option_copy";
const OPERATION_APPLY_PATCH: &str = "translation_target_apply_shipping_option_copy_patch";
const CHANGE_CURSOR_VERSION: &str = "fulfillment-2";
const PROGRESS_STABILITY_ATTEMPTS: usize = 3;

fn owner_slug_or_invariant() -> Result<OwnerSlug, PortError> {
    OwnerSlug::new(TRANSLATION_OWNER_SLUG).map_err(|error| {
        PortError::invariant_violation("translation.owner_contract_invalid", error.to_string())
    })
}

fn resource_kind_or_invariant() -> Result<ResourceKind, PortError> {
    ResourceKind::new(TRANSLATION_RESOURCE_KIND).map_err(|error| {
        PortError::invariant_violation("translation.owner_contract_invalid", error.to_string())
    })
}

fn resource_id_or_invariant(value: String) -> Result<ResourceId, PortError> {
    ResourceId::new(value).map_err(|error| {
        PortError::invariant_violation("translation.resource_id_invalid", error.to_string())
    })
}

fn field_key_or_invariant(key: &'static str) -> Result<FieldKey, PortError> {
    FieldKey::new(key).map_err(|error| {
        PortError::invariant_violation("translation.field_key_invalid", error.to_string())
    })
}

static DESCRIPTOR: LazyLock<TranslationTargetProviderDescriptor> = LazyLock::new(|| {
    TranslationTargetProviderDescriptor {
            owner_slug: OwnerSlug::new(TRANSLATION_OWNER_SLUG)
                .expect("static Fulfillment owner slug must satisfy the target contract: descriptor invariant validated at startup"),
            resource_kind: ResourceKind::new(TRANSLATION_RESOURCE_KIND).expect(
                "static Shipping Option Copy resource kind must satisfy the target contract: descriptor invariant validated at startup",
            ),
            display_name: "Shipping Options".to_string(),
            capabilities: BTreeSet::from([
                TranslationTargetCapability::ListResources,
                TranslationTargetCapability::ReadExactResource,
                TranslationTargetCapability::AggregateProgress,
                TranslationTargetCapability::ValidatePatch,
                TranslationTargetCapability::ApplyPatch,
                TranslationTargetCapability::ChangeCursor,
            ]),
            read_permission_floor: BTreeSet::from(["fulfillments:read".to_string()]),
            apply_permission_floor: BTreeSet::from(["fulfillments:update".to_string()]),
        }
});

#[derive(Clone)]
pub struct ShippingOptionTranslationTargetProvider {
    service: Arc<ShippingOptionTranslationService>,
}

impl ShippingOptionTranslationTargetProvider {
    pub fn new(service: Arc<ShippingOptionTranslationService>) -> Self {
        Self { service }
    }

    fn descriptor_value() -> TranslationTargetProviderDescriptor {
        DESCRIPTOR.clone()
    }

    async fn load_snapshot(
        &self,
        tenant_id: Uuid,
        request: &ReadTranslationResourceRequest,
    ) -> Result<TranslationResourceSnapshot, PortError> {
        let shipping_option_id = parse_identity(&request.identity)?;
        let snapshot = self
            .service
            .read_exact_locale(
                tenant_id,
                shipping_option_id,
                request.source_locale.as_str(),
                request.target_locale.as_str(),
            )
            .await
            .map_err(fulfillment_translation_error_to_port_error)?;
        snapshot_from_owner(snapshot, request)
    }

    async fn fail_receipt(&self, lease: idempotency::Lease, error: &PortError) {
        if let Err(receipt_error) = idempotency::fail(self.service.database(), lease, error).await {
            tracing::error!(
                operation_id = %lease.operation_id,
                error = %receipt_error.message,
                "Failed to persist Fulfillment translation-target failure receipt"
            );
        }
    }
}

pub fn register_shipping_option_translation_target_provider(
    extensions: &mut ModuleRuntimeExtensions,
    db: DatabaseConnection,
) -> Result<(), TranslationTargetRegistryError> {
    register_translation_target_provider(
        extensions,
        ShippingOptionTranslationTargetProvider::new(Arc::new(
            ShippingOptionTranslationService::new(db),
        )),
    )
}

#[async_trait]
impl TranslationTargetProvider for ShippingOptionTranslationTargetProvider {
    fn descriptor(&self) -> TranslationTargetProviderDescriptor {
        Self::descriptor_value()
    }

    async fn list_resources(
        &self,
        context: PortContext,
        request: ListTranslationResourcesRequest,
    ) -> Result<TranslationResourcePage, PortError> {
        validate_translation_read_context(&context)?;
        authorize(&context, Action::Read)?;
        request
            .validate()
            .map_err(|error| contract_validation_error(error.to_string()))?;
        let tenant_id = parse_tenant_id(&context)?;
        let after = request
            .cursor
            .as_ref()
            .map(|cursor| {
                Uuid::parse_str(cursor.as_str()).map_err(|_| {
                    PortError::validation(
                        "fulfillment.translation_cursor_invalid",
                        "Fulfillment translation cursor must be a Shipping Option UUID",
                    )
                })
            })
            .transpose()?;
        let (snapshots, next_after) = self
            .service
            .list_exact_resources(
                tenant_id,
                request.source_locale.as_str(),
                request.target_locale.as_str(),
                after,
                request.limit,
            )
            .await
            .map_err(fulfillment_translation_error_to_port_error)?;
        let resources = snapshots
            .into_iter()
            .map(summary_from_owner)
            .collect::<Result<Vec<_>, _>>()?;
        let next_cursor = next_after
            .map(|shipping_option_id| {
                OpaqueCursor::new(shipping_option_id.to_string()).map_err(|error| {
                    PortError::invariant_violation(
                        "fulfillment.translation_cursor_invalid",
                        error.to_string(),
                    )
                })
            })
            .transpose()?;
        Ok(TranslationResourcePage {
            resources,
            next_cursor,
        })
    }

    async fn read_resource(
        &self,
        context: PortContext,
        request: ReadTranslationResourceRequest,
    ) -> Result<TranslationResourceSnapshot, PortError> {
        validate_translation_read_context(&context)?;
        authorize(&context, Action::Read)?;
        if request.source_locale == request.target_locale {
            return Err(PortError::validation(
                "translation.equal_source_target_locale",
                "source and target locale must differ",
            ));
        }
        let tenant_id = parse_tenant_id(&context)?;
        self.load_snapshot(tenant_id, &request).await
    }

    async fn validate_patch(
        &self,
        context: PortContext,
        request: TranslationPatchRequest,
    ) -> Result<TranslationPatchValidation, PortError> {
        validate_translation_read_context(&context)?;
        authorize(&context, Action::Update)?;
        request
            .validate()
            .map_err(|error| contract_validation_error(error.to_string()))?;
        let tenant_id = parse_tenant_id(&context)?;
        let snapshot = self
            .load_snapshot(tenant_id, &read_request_from_patch(&request))
            .await?;
        let validation = validate_patch_against_snapshot(&request, &snapshot);
        if validation.accepted {
            return Ok(owner_patch_value_validation(&request, &snapshot));
        }
        Ok(validation)
    }

    async fn apply_patch(
        &self,
        context: PortContext,
        request: TranslationPatchRequest,
    ) -> Result<TranslationApplicationReceipt, PortError> {
        validate_translation_apply_context(&context)?;
        authorize(&context, Action::Update)?;
        request
            .validate()
            .map_err(|error| contract_validation_error(error.to_string()))?;
        let tenant_id = parse_tenant_id(&context)?;
        let shipping_option_id = parse_identity(&request.identity)?;
        let idempotency_key = context.idempotency_key.as_deref().unwrap_or_default();
        let lease = match idempotency::admit(
            self.service.database(),
            idempotency::OwnerOperationScope::Tenant(tenant_id),
            TRANSLATION_OWNER_SLUG,
            idempotency_key,
            OPERATION_APPLY_PATCH,
            &request,
        )
        .await?
        {
            Admission::Run(lease) => lease,
            Admission::Replay(value) => {
                let owner_receipt = decode_owner_receipt(value)?;
                return application_receipt(&owner_receipt, &request);
            }
            Admission::ReplayError(error) => return Err(error),
        };

        let result = async {
            let snapshot = self
                .load_snapshot(tenant_id, &read_request_from_patch(&request))
                .await?;
            let validation = validate_patch_against_snapshot(&request, &snapshot);
            if !validation.accepted {
                return Err(validation_to_port_error(&validation));
            }
            let target_name = merged_target(&request, &snapshot)?;
            let applied = self
                .service
                .apply_exact_locale_with_operation(
                    tenant_id,
                    shipping_option_id,
                    ShippingOptionTranslationExactLocaleApply {
                        source_locale: request.source_locale.as_str().to_string(),
                        target_locale: request.target_locale.as_str().to_string(),
                        name: target_name,
                        expected_resource_revision: request
                            .expected_resource_revision
                            .as_str()
                            .to_string(),
                        expected_source_revision: request
                            .expected_source_revision
                            .as_str()
                            .to_string(),
                        expected_target_revision: request
                            .expected_target_revision
                            .as_ref()
                            .map(|revision| revision.as_str().to_string()),
                    },
                    lease,
                )
                .await
                .map_err(fulfillment_translation_error_to_port_error)?;
            if applied.operation_id != Some(lease.operation_id) {
                return Err(PortError::invariant_violation(
                    "fulfillment.translation_receipt_identity_invalid",
                    "Fulfillment owner receipt is not bound to the active translation operation",
                ));
            }
            application_receipt(&applied, &request)
        }
        .await;

        if let Err(error) = &result {
            self.fail_receipt(lease, error).await;
        }
        result
    }

    async fn read_progress(
        &self,
        context: PortContext,
        request: TranslationTargetProgressRequest,
    ) -> Result<TranslationTargetProgressFacts, PortError> {
        validate_translation_read_context(&context)?;
        authorize(&context, Action::Read)?;
        request
            .validate()
            .map_err(|error| contract_validation_error(error.to_string()))?;
        let tenant_id = parse_tenant_id(&context)?;

        for _ in 0..PROGRESS_STABILITY_ATTEMPTS {
            let before = self
                .service
                .shipping_option_translation_change_highwater(tenant_id)
                .await
                .map_err(fulfillment_translation_error_to_port_error)?;
            let owner = self
                .service
                .read_exact_progress(
                    tenant_id,
                    request.source_locale.as_str(),
                    request.target_locale.as_str(),
                )
                .await
                .map_err(fulfillment_translation_error_to_port_error)?;
            let after = self
                .service
                .shipping_option_translation_change_highwater(tenant_id)
                .await
                .map_err(fulfillment_translation_error_to_port_error)?;
            if before != after {
                continue;
            }

            let facts = TranslationTargetProgressFacts {
                required_units: owner.resources,
                exact_required_units: owner.exact_required_units,
                optional_units: 0,
                exact_optional_units: 0,
                resources: owner.resources,
                complete_resources: owner.complete_resources,
                owner_change_cursor: after
                    .map(|change_seq| change_cursor(change_seq, change_seq))
                    .transpose()?,
            };
            facts.validate().map_err(|error| {
                PortError::invariant_violation(
                    "fulfillment.translation_progress_invalid",
                    error.to_string(),
                )
            })?;
            return Ok(facts);
        }

        Err(PortError::unavailable(
            "fulfillment.translation_progress_unstable",
            "Fulfillment translation progress changed while it was being aggregated",
        ))
    }

    async fn read_changes(
        &self,
        context: PortContext,
        request: TranslationTargetChangesRequest,
    ) -> Result<TranslationTargetChangePage, PortError> {
        validate_translation_read_context(&context)?;
        authorize(&context, Action::Read)?;
        request
            .validate()
            .map_err(|error| contract_validation_error(error.to_string()))?;
        let tenant_id = parse_tenant_id(&context)?;
        let parsed = request
            .after
            .as_ref()
            .map(parse_change_cursor)
            .transpose()?;
        let (through, after) = match parsed {
            Some((through, after)) if through == after => {
                let current = self
                    .service
                    .shipping_option_translation_change_highwater(tenant_id)
                    .await
                    .map_err(fulfillment_translation_error_to_port_error)?
                    .unwrap_or(after)
                    .max(after);
                (current, after)
            }
            Some(cursor) => cursor,
            None => (
                self.service
                    .shipping_option_translation_change_highwater(tenant_id)
                    .await
                    .map_err(fulfillment_translation_error_to_port_error)?
                    .unwrap_or(0),
                0,
            ),
        };
        if through == 0 {
            return Ok(TranslationTargetChangePage {
                changes: Vec::new(),
                next_cursor: None,
            });
        }

        let owner_changes = self
            .service
            .read_shipping_option_translation_changes(tenant_id, after, through, request.limit)
            .await
            .map_err(fulfillment_translation_error_to_port_error)?;
        let last_seq = owner_changes.last().map(|change| change.change_seq);
        let next_cursor = Some(match last_seq {
            Some(last_seq) if last_seq < through => change_cursor(through, last_seq)?,
            _ => change_cursor(through, through)?,
        });
        let changes = owner_changes
            .into_iter()
            .map(|change| {
                Ok(TranslationTargetChange {
                    identity: shipping_option_identity(change.shipping_option_id)?,
                    resource_revision: opaque_revision(
                        change.resource_revision,
                        "resource_revision",
                    )?,
                    lifecycle: translation_change_lifecycle(change.lifecycle),
                })
            })
            .collect::<Result<Vec<_>, PortError>>()?;

        Ok(TranslationTargetChangePage {
            changes,
            next_cursor,
        })
    }
}

fn parse_tenant_id(context: &PortContext) -> Result<Uuid, PortError> {
    Uuid::parse_str(&context.tenant_id).map_err(|_| {
        PortError::validation(
            "fulfillment.invalid_tenant_id",
            "Fulfillment translation target context must carry a UUID tenant_id",
        )
    })
}

fn authorize(context: &PortContext, action: Action) -> Result<SecurityContext, PortError> {
    let security = SecurityContext::try_from_port_context(context)?;
    if security.get_scope(Resource::Fulfillments, action) == PermissionScope::None {
        return Err(PortError::forbidden(
            "fulfillment.translation_permission_denied",
            format!("fulfillments:{action} permission is required"),
        ));
    }
    Ok(security)
}

fn parse_identity(identity: &TranslationResourceIdentity) -> Result<Uuid, PortError> {
    if identity.owner_slug.as_str() != TRANSLATION_OWNER_SLUG
        || identity.resource_kind.as_str() != TRANSLATION_RESOURCE_KIND
        || identity.subresource_id.is_some()
    {
        return Err(PortError::validation(
            "fulfillment.translation_identity_invalid",
            "Fulfillment translation identity must address fulfillment/shipping_option_copy without a subresource",
        ));
    }
    let shipping_option_id = Uuid::parse_str(identity.resource_id.as_str()).map_err(|_| {
        PortError::validation(
            "fulfillment.translation_resource_id_invalid",
            "Fulfillment translation resource id must be a UUID",
        )
    })?;
    if shipping_option_id.is_nil() {
        return Err(PortError::validation(
            "fulfillment.translation_resource_id_invalid",
            "Fulfillment translation resource id must not be the nil UUID",
        ));
    }
    Ok(shipping_option_id)
}

fn shipping_option_identity(
    shipping_option_id: Uuid,
) -> Result<TranslationResourceIdentity, PortError> {
    Ok(TranslationResourceIdentity {
        owner_slug: owner_slug_or_invariant()?,
        resource_kind: resource_kind_or_invariant()?,
        resource_id: resource_id_or_invariant(shipping_option_id.to_string())?,
        subresource_id: None,
    })
}

fn summary_from_owner(
    snapshot: ShippingOptionTranslationExactLocaleSnapshot,
) -> Result<TranslationResourceSummary, PortError> {
    Ok(TranslationResourceSummary {
        identity: shipping_option_identity(snapshot.shipping_option_id)?,
        display_label: snapshot.source.name,
        lifecycle: translation_lifecycle(snapshot.active),
        resource_revision: opaque_revision(snapshot.resource_revision, "resource_revision")?,
        exact_locales: exact_locales(snapshot.exact_locales)?,
    })
}

fn snapshot_from_owner(
    snapshot: ShippingOptionTranslationExactLocaleSnapshot,
    request: &ReadTranslationResourceRequest,
) -> Result<TranslationResourceSnapshot, PortError> {
    let summary = TranslationResourceSummary {
        identity: shipping_option_identity(snapshot.shipping_option_id)?,
        display_label: snapshot.source.name.clone(),
        lifecycle: translation_lifecycle(snapshot.active),
        resource_revision: opaque_revision(snapshot.resource_revision, "resource_revision")?,
        exact_locales: exact_locales(snapshot.exact_locales)?,
    };
    let resource = TranslationResourceSnapshot {
        summary,
        source_locale: request.source_locale.clone(),
        target_locale: request.target_locale.clone(),
        rendered_fallback_locale: None,
        source_revision: opaque_revision(snapshot.source_revision, "source_revision")?,
        target_revision: snapshot
            .target_revision
            .map(|revision| opaque_revision(revision, "target_revision"))
            .transpose()?,
        fields: translation_fields(&snapshot.source, snapshot.target.as_ref())?,
    };
    resource.validate().map_err(|error| {
        PortError::invariant_violation(
            "fulfillment.translation_snapshot_invalid",
            error.to_string(),
        )
    })?;
    Ok(resource)
}

fn translation_lifecycle(active: bool) -> TranslationResourceLifecycle {
    if active {
        TranslationResourceLifecycle::Active
    } else {
        TranslationResourceLifecycle::Archived
    }
}

fn translation_change_lifecycle(
    lifecycle: ShippingOptionTranslationChangeLifecycle,
) -> TranslationResourceLifecycle {
    match lifecycle {
        ShippingOptionTranslationChangeLifecycle::Active => TranslationResourceLifecycle::Active,
        ShippingOptionTranslationChangeLifecycle::Archived => {
            TranslationResourceLifecycle::Archived
        }
    }
}

fn exact_locales(locales: Vec<String>) -> Result<Vec<TenantLocale>, PortError> {
    locales
        .into_iter()
        .map(|locale| {
            TenantLocale::new(locale).map_err(|error| {
                PortError::invariant_violation(
                    "fulfillment.translation_locale_invalid",
                    error.to_string(),
                )
            })
        })
        .collect()
}

fn translation_fields(
    source: &ShippingOptionTranslationExactLocaleRecord,
    target: Option<&ShippingOptionTranslationExactLocaleRecord>,
) -> Result<Vec<TranslationFieldSnapshot>, PortError> {
    Ok(vec![TranslationFieldSnapshot {
        descriptor: TranslationFieldDescriptor {
            key: field_key_or_invariant("name")?,
            profile: TranslationValueProfile::PlainText,
            strategy: TranslationStrategy::Translate,
            classification: TranslationDataClassification::Public,
            required: true,
            ai_export_allowed: true,
            max_characters: Some(120),
            preserves_whitespace: false,
        },
        source_value: source.name.clone(),
        exact_target_value: target.map(|value| value.name.clone()),
        source_hash: field_hash(&source.name),
        protected_tokens: Vec::new(),
    }])
}

fn owner_patch_value_validation(
    request: &TranslationPatchRequest,
    snapshot: &TranslationResourceSnapshot,
) -> TranslationPatchValidation {
    match merged_target(request, snapshot) {
        Ok(target) if target.chars().count() <= 120 => TranslationPatchValidation {
            accepted: true,
            issues: Vec::new(),
        },
        Ok(_) => TranslationPatchValidation {
            accepted: false,
            issues: vec![TranslationPatchIssue {
                field: Some(
                    // INVARIANT: Static Fulfillment field key 'name' satisfies target contract.
                    FieldKey::new("name")
                        .expect("static Fulfillment field key must satisfy the target contract: invariant validated at startup"),
                ),
                severity: TranslationPatchIssueSeverity::Error,
                code: "target_value_too_long".to_string(),
                message: "name must be at most 120 characters".to_string(),
            }],
        },
        Err(error) => TranslationPatchValidation {
            accepted: false,
            issues: vec![TranslationPatchIssue {
                field: Some(
                    // INVARIANT: Static Fulfillment field key 'name' satisfies target contract.
                    FieldKey::new("name")
                        .expect("static Fulfillment field key must satisfy the target contract: invariant validated at startup"),
                ),
                severity: TranslationPatchIssueSeverity::Error,
                code: "required_target_value_missing".to_string(),
                message: error.message,
            }],
        },
    }
}

fn merged_target(
    request: &TranslationPatchRequest,
    snapshot: &TranslationResourceSnapshot,
) -> Result<String, PortError> {
    let mut values = merged_patch_values(request, snapshot);
    required_target_value(values.remove("name").flatten(), "name")
}

fn decode_owner_receipt(
    value: serde_json::Value,
) -> Result<ShippingOptionTranslationExactLocaleApplyReceipt, PortError> {
    serde_json::from_value(value).map_err(|error| {
        PortError::invariant_violation("outbox.operation_receipt_corrupt", error.to_string())
    })
}

fn application_receipt(
    owner_receipt: &ShippingOptionTranslationExactLocaleApplyReceipt,
    request: &TranslationPatchRequest,
) -> Result<TranslationApplicationReceipt, PortError> {
    let operation_id = owner_receipt.operation_id.ok_or_else(|| {
        PortError::invariant_violation(
            "fulfillment.translation_receipt_identity_invalid",
            "Fulfillment owner receipt does not carry a translation operation id",
        )
    })?;
    Ok(TranslationApplicationReceipt {
        provider_receipt_id: operation_id.to_string(),
        resource_revision: opaque_revision(
            owner_receipt.resource_revision.clone(),
            "resource_revision",
        )?,
        target_revision: opaque_revision(owner_receipt.target_revision.clone(), "target_revision")?,
        applied_field_keys: request
            .fields
            .iter()
            .map(|field| field.key.clone())
            .collect(),
    })
}

fn change_cursor(through: u64, after: u64) -> Result<OpaqueCursor, PortError> {
    OpaqueCursor::new(format!("{CHANGE_CURSOR_VERSION}:{through}:{after}")).map_err(|error| {
        PortError::invariant_violation(
            "fulfillment.translation_change_cursor_invalid",
            error.to_string(),
        )
    })
}

fn parse_change_cursor(cursor: &OpaqueCursor) -> Result<(u64, u64), PortError> {
    let mut parts = cursor.as_str().split(':');
    let version = parts.next();
    let through = parts.next().and_then(|value| value.parse::<u64>().ok());
    let after = parts.next().and_then(|value| value.parse::<u64>().ok());
    let legacy = version == Some("v1");
    if (!legacy && version != Some(CHANGE_CURSOR_VERSION))
        || parts.next().is_some()
        || through.is_none()
        || after.is_none()
    {
        return Err(PortError::validation(
            "fulfillment.translation_change_cursor_invalid",
            "Fulfillment translation change cursor is invalid",
        ));
    }
    let through = through.unwrap_or_default();
    let after = after.unwrap_or_default();
    if through == 0 || after == 0 || after > through {
        return Err(PortError::validation(
            "fulfillment.translation_change_cursor_invalid",
            "Fulfillment translation change cursor bounds are invalid",
        ));
    }
    // A legacy PostgreSQL cursor may have skipped a late commit. Replay it.
    Ok(if legacy { (0, 0) } else { (through, after) })
}

fn opaque_revision(value: String, field: &'static str) -> Result<OpaqueRevision, PortError> {
    OpaqueRevision::new(value).map_err(|error| {
        PortError::invariant_violation(
            "fulfillment.translation_revision_invalid",
            format!("Fulfillment {field} is invalid: {error}"),
        )
    })
}

fn fulfillment_translation_error_to_port_error(
    error: ShippingOptionTranslationExactLocaleError,
) -> PortError {
    match error {
        ShippingOptionTranslationExactLocaleError::SourceLocaleNotFound { .. } => {
            PortError::not_found(
                "fulfillment.translation_source_not_found",
                "Exact source Shipping Option locale was not found",
            )
        }
        ShippingOptionTranslationExactLocaleError::TargetLocaleMissingAfterApply { .. } => {
            PortError::invariant_violation(
                "fulfillment.translation_owner_invariant",
                "Shipping Option exact target locale is missing after owner apply",
            )
        }
        ShippingOptionTranslationExactLocaleError::RevisionConflict { .. } => PortError::conflict(
            "fulfillment.translation_revision_conflict",
            "Fulfillment translation state conflicts with the request",
        ),
        ShippingOptionTranslationExactLocaleError::ShippingOptionNotFound(_) => {
            PortError::not_found(
                "fulfillment.translation_resource_not_found",
                "Shipping Option translation resource was not found",
            )
        }
        ShippingOptionTranslationExactLocaleError::Validation(_) => PortError::validation(
            "fulfillment.translation_owner_validation",
            "Fulfillment rejected the translation request",
        ),
        ShippingOptionTranslationExactLocaleError::OperationReceipt(error) => error,
        ShippingOptionTranslationExactLocaleError::Database(_) => PortError::unavailable(
            "fulfillment.translation_owner_unavailable",
            "Fulfillment translation storage is temporarily unavailable",
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustok_translation_targets::TranslationFieldPatch;

    fn test_identity() -> TranslationResourceIdentity {
        shipping_option_identity(Uuid::new_v4()).expect("test identity must be valid")
    }

    fn test_snapshot() -> TranslationResourceSnapshot {
        let shipping_option_id = Uuid::new_v4();
        let source_locale =
            TenantLocale::new("en").expect("test source locale must satisfy the contract");
        let target_locale =
            TenantLocale::new("fr").expect("test target locale must satisfy the contract");
        let identity = TranslationResourceIdentity {
            owner_slug: OwnerSlug::new(TRANSLATION_OWNER_SLUG).unwrap(),
            resource_kind: ResourceKind::new(TRANSLATION_RESOURCE_KIND).unwrap(),
            resource_id: ResourceId::new(shipping_option_id.to_string()).unwrap(),
            subresource_id: None,
        };
        let field = TranslationFieldSnapshot {
            descriptor: TranslationFieldDescriptor {
                key: FieldKey::new("name").unwrap(),
                profile: TranslationValueProfile::PlainText,
                strategy: TranslationStrategy::Translate,
                classification: TranslationDataClassification::Public,
                required: true,
                ai_export_allowed: true,
                max_characters: Some(120),
                preserves_whitespace: false,
            },
            source_value: "Source".to_string(),
            exact_target_value: Some("Target".to_string()),
            source_hash: field_hash("Source"),
            protected_tokens: Vec::new(),
        };
        TranslationResourceSnapshot {
            summary: TranslationResourceSummary {
                identity,
                display_label: "Shipping".to_string(),
                lifecycle: TranslationResourceLifecycle::Active,
                resource_revision: OpaqueRevision::new("resource").unwrap(),
                exact_locales: vec![source_locale.clone(), target_locale.clone()],
            },
            source_locale,
            target_locale,
            rendered_fallback_locale: None,
            source_revision: OpaqueRevision::new("source").unwrap(),
            target_revision: Some(OpaqueRevision::new("target").unwrap()),
            fields: vec![field],
        }
    }

    fn test_request(value: &str) -> TranslationPatchRequest {
        TranslationPatchRequest {
            identity: test_identity(),
            source_locale: TenantLocale::new("en").unwrap(),
            target_locale: TenantLocale::new("fr").unwrap(),
            expected_resource_revision: OpaqueRevision::new("resource").unwrap(),
            expected_source_revision: OpaqueRevision::new("source").unwrap(),
            expected_target_revision: Some(OpaqueRevision::new("target").unwrap()),
            fields: vec![TranslationFieldPatch {
                key: FieldKey::new("name").unwrap(),
                value: value.to_string(),
                expected_source_hash: field_hash("Source"),
            }],
            proposal_id: "proposal".to_string(),
            approval_receipt_id: "approval".to_string(),
        }
    }

    #[test]
    fn owner_patch_validation_matches_apply_name_limit() {
        let snapshot = test_snapshot();
        let request = test_request(&"x".repeat(121));
        let validation = owner_patch_value_validation(&request, &snapshot);
        assert!(!validation.accepted);
        assert_eq!(validation.issues[0].code, "target_value_too_long");
    }

    #[test]
    fn owner_patch_validation_rejects_empty_required_name() {
        let snapshot = test_snapshot();
        let request = test_request("   ");
        let validation = owner_patch_value_validation(&request, &snapshot);
        assert!(!validation.accepted);
        assert_eq!(validation.issues[0].code, "required_target_value_missing");
    }

    #[test]
    fn translation_identity_rejects_nil_shipping_option() {
        let identity = TranslationResourceIdentity {
            owner_slug: OwnerSlug::new(TRANSLATION_OWNER_SLUG).unwrap(),
            resource_kind: ResourceKind::new(TRANSLATION_RESOURCE_KIND).unwrap(),
            resource_id: ResourceId::new(Uuid::nil().to_string()).unwrap(),
            subresource_id: None,
        };
        let error = parse_identity(&identity).expect_err("nil resource id must fail closed");
        assert_eq!(error.code, "fulfillment.translation_resource_id_invalid");
    }
}
