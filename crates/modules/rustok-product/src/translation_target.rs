use std::{
    collections::BTreeSet,
    sync::{Arc, LazyLock},
};

use async_trait::async_trait;
use rustok_api::{Action, PortContext, PortError, Resource, TenantLocale};
use rustok_core::{PermissionScope, SecurityContext};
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
    TranslationTargetProviderDescriptor, TranslationValueProfile,
    provider_support::{
        contract_validation_error, field_hash, merged_patch_values,
        normalize_optional_target_value, read_request_from_patch, validate_patch_against_snapshot,
        validation_to_port_error,
    },
    validate_translation_apply_context, validate_translation_read_context,
};
use uuid::Uuid;
use validator::Validate;

use crate::{
    CatalogService, CommerceError, ProductTranslationExactLocaleApply,
    ProductTranslationExactLocaleApplyReceipt, ProductTranslationExactLocaleError,
    ProductTranslationExactLocaleRecord, ProductTranslationExactLocaleSnapshot,
    ProductTranslationExactResourceSummary,
    dto::ProductTranslationInput,
    entities::product::ProductStatus,
    services::{
        catalog::ProductTranslationChangeLifecycle, fail_product_operation_receipt,
        with_product_operation_receipt,
    },
};

const TRANSLATION_OWNER_SLUG: &str = "product";
const TRANSLATION_RESOURCE_KIND: &str = "product";
const OPERATION_APPLY_PATCH: &str = "translation_target_apply_patch";
const REQUIRED_TRANSLATION_FIELD_COUNT: u64 = 2;
const OPTIONAL_TRANSLATION_FIELD_COUNT: u64 = 3;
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
            // INVARIANT: TRANSLATION_OWNER_SLUG is a valid compile-time slug constant.
            owner_slug: OwnerSlug::new(TRANSLATION_OWNER_SLUG)
                .expect("static Product owner slug must satisfy the target contract: descriptor invariant validated at startup"),
            // INVARIANT: TRANSLATION_RESOURCE_KIND is a valid compile-time resource kind constant.
            resource_kind: ResourceKind::new(TRANSLATION_RESOURCE_KIND)
                .expect("static Product resource kind must satisfy the target contract: descriptor invariant validated at startup"),
            display_name: "Product catalog".to_string(),
            capabilities: BTreeSet::from([
                TranslationTargetCapability::ListResources,
                TranslationTargetCapability::ReadExactResource,
                TranslationTargetCapability::AggregateProgress,
                TranslationTargetCapability::ValidatePatch,
                TranslationTargetCapability::ApplyPatch,
                TranslationTargetCapability::ChangeCursor,
            ]),
            read_permission_floor: BTreeSet::from(["products:read".to_string()]),
            apply_permission_floor: BTreeSet::from(["products:update".to_string()]),
        }
});

#[derive(Clone)]
/// Product-owned adapter for exact catalog localization.
///
/// Translation sees only the neutral target contract. Exact reads, CAS writes,
/// Product row locking, sibling-locale preservation, outbox publication, and
/// durable owner-operation receipts remain inside `CatalogService`.
pub struct ProductTranslationTargetProvider {
    service: Arc<CatalogService>,
}

impl ProductTranslationTargetProvider {
    pub fn new(service: Arc<CatalogService>) -> Self {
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
        let product_id = parse_identity(&request.identity)?;
        let snapshot = self
            .service
            .read_product_translation_exact_locale(
                tenant_id,
                product_id,
                request.source_locale.as_str(),
                request.target_locale.as_str(),
            )
            .await
            .map_err(product_translation_error_to_port_error)?;
        snapshot_from_owner(snapshot, request)
    }

    /// Finalize a deterministic owner failure before returning it to the caller.
    ///
    /// If the receipt was reclaimed or its finalization cannot reach storage, returning the
    /// original terminal error would claim an outcome that is no longer durable. Propagate the
    /// receipt error instead; it is retryable and lets a later admission replay or reclaim the
    /// actual outcome.
    async fn fail_receipt(
        &self,
        lease: idempotency::Lease,
        error: &PortError,
    ) -> Result<(), PortError> {
        fail_product_operation_receipt(self.service.database(), lease, error)
            .await
            .inspect_err(|receipt_error| {
                tracing::error!(
                    operation_id = %lease.operation_id,
                    internal_code = %receipt_error.code,
                    retryable = receipt_error.retryable,
                    "Failed to persist Product translation-target failure receipt"
                );
            })
    }
}

#[async_trait]
impl TranslationTargetProvider for ProductTranslationTargetProvider {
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
                        "product.translation_cursor_invalid",
                        "Product translation cursor must be a Product UUID",
                    )
                })
            })
            .transpose()?;
        let page = self
            .service
            .list_product_translation_exact_resources(
                tenant_id,
                request.source_locale.as_str(),
                after,
                request.limit,
            )
            .await
            .map_err(product_translation_error_to_port_error)?;
        let resources = page
            .resources
            .into_iter()
            .map(summary_from_owner)
            .collect::<Result<Vec<_>, _>>()?;
        let next_cursor = page
            .next_after
            .map(|product_id| {
                OpaqueCursor::new(product_id.to_string()).map_err(|error| {
                    PortError::invariant_violation(
                        "product.translation_cursor_invalid",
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
                .product_translation_change_highwater(tenant_id)
                .await
                .map_err(product_error_to_port_error)?;
            let owner = self
                .service
                .read_product_translation_exact_progress(
                    tenant_id,
                    request.source_locale.as_str(),
                    request.target_locale.as_str(),
                )
                .await
                .map_err(product_translation_error_to_port_error)?;
            let after = self
                .service
                .product_translation_change_highwater(tenant_id)
                .await
                .map_err(product_error_to_port_error)?;
            if before != after {
                continue;
            }

            let required_units = owner
                .resources
                .checked_mul(REQUIRED_TRANSLATION_FIELD_COUNT)
                .ok_or_else(|| {
                    PortError::invariant_violation(
                        "product.translation_progress_overflow",
                        "Product required translation progress count overflow",
                    )
                })?;
            let optional_units = owner
                .resources
                .checked_mul(OPTIONAL_TRANSLATION_FIELD_COUNT)
                .ok_or_else(|| {
                    PortError::invariant_violation(
                        "product.translation_progress_overflow",
                        "Product optional translation progress count overflow",
                    )
                })?;
            let facts = TranslationTargetProgressFacts {
                required_units,
                exact_required_units: owner.exact_required_units,
                optional_units,
                exact_optional_units: owner.exact_optional_units,
                resources: owner.resources,
                complete_resources: owner.complete_resources,
                owner_change_cursor: after
                    .map(|change_seq| change_cursor(change_seq, change_seq))
                    .transpose()?,
            };
            facts.validate().map_err(|error| {
                PortError::invariant_violation(
                    "product.translation_progress_invalid",
                    error.to_string(),
                )
            })?;
            return Ok(facts);
        }

        Err(PortError::unavailable(
            "product.translation_progress_unstable",
            "Product translation progress changed while it was being aggregated",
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
                    .product_translation_change_highwater(tenant_id)
                    .await
                    .map_err(product_error_to_port_error)?
                    .unwrap_or(after)
                    .max(after);
                (current, after)
            }
            Some(cursor) => cursor,
            None => (
                self.service
                    .product_translation_change_highwater(tenant_id)
                    .await
                    .map_err(product_error_to_port_error)?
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
            .read_product_translation_changes(tenant_id, after, through, request.limit)
            .await
            .map_err(product_error_to_port_error)?;
        let last_seq = owner_changes.last().map(|change| change.change_seq);
        let next_cursor = Some(match last_seq {
            Some(last_seq) if last_seq < through => change_cursor(through, last_seq)?,
            _ => change_cursor(through, through)?,
        });
        let changes = owner_changes
            .into_iter()
            .map(|change| {
                Ok(TranslationTargetChange {
                    identity: product_identity(change.product_id)?,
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
        let target = match prepare_product_patch(&request, &snapshot) {
            Ok(target) => target,
            Err(validation) => return Ok(validation),
        };
        let product_id = parse_identity(&request.identity)?;
        if self
            .service
            .product_translation_handle_is_taken(tenant_id, product_id, &target)
            .await
            .map_err(product_translation_error_to_port_error)?
        {
            return Ok(TranslationPatchValidation {
                accepted: false,
                issues: vec![TranslationPatchIssue {
                    field: Some(field_key_or_invariant("handle")?),
                    severity: TranslationPatchIssueSeverity::Error,
                    code: "target_handle_conflict".to_string(),
                    message: "another Product already uses this handle in the target locale"
                        .to_string(),
                }],
            });
        }
        Ok(TranslationPatchValidation {
            accepted: true,
            issues: Vec::new(),
        })
    }

    async fn apply_patch(
        &self,
        context: PortContext,
        request: TranslationPatchRequest,
    ) -> Result<TranslationApplicationReceipt, PortError> {
        validate_translation_apply_context(&context)?;
        let security = authorize(&context, Action::Update)?;
        request
            .validate()
            .map_err(|error| contract_validation_error(error.to_string()))?;
        let tenant_id = parse_tenant_id(&context)?;
        let product_id = parse_identity(&request.identity)?;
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
            let target = prepare_product_patch(&request, &snapshot)
                .map_err(|validation| validation_to_port_error(&validation))?;
            let applied = with_product_operation_receipt(
                lease,
                self.service.apply_product_translation_exact_locale(
                    tenant_id,
                    security.user_id,
                    product_id,
                    ProductTranslationExactLocaleApply {
                        source_locale: request.source_locale.as_str().to_string(),
                        target,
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
                ),
            )
            .await
            .map_err(product_translation_error_to_port_error)?;
            if applied.operation_id != Some(lease.operation_id) {
                return Err(PortError::invariant_violation(
                    "product.translation_receipt_identity_invalid",
                    "Product owner receipt is not bound to the active translation operation",
                ));
            }
            application_receipt(&applied, &request)
        }
        .await;

        if let Err(error) = &result {
            self.fail_receipt(lease, error).await?;
        }
        result
    }
}

fn parse_tenant_id(context: &PortContext) -> Result<Uuid, PortError> {
    Uuid::parse_str(&context.tenant_id).map_err(|_| {
        PortError::validation(
            "product.invalid_tenant_id",
            "Product translation target context must carry a UUID tenant_id",
        )
    })
}

fn authorize(context: &PortContext, action: Action) -> Result<SecurityContext, PortError> {
    let security = SecurityContext::try_from_port_context(context)?;
    if security.get_scope(Resource::Products, action) == PermissionScope::None {
        return Err(PortError::forbidden(
            "product.translation_permission_denied",
            format!("products:{action} permission is required"),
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
            "product.translation_identity_invalid",
            "Product translation identity must address product/product without a subresource",
        ));
    }
    Uuid::parse_str(identity.resource_id.as_str()).map_err(|_| {
        PortError::validation(
            "product.translation_resource_id_invalid",
            "Product translation resource id must be a UUID",
        )
    })
}

fn product_identity(product_id: Uuid) -> Result<TranslationResourceIdentity, PortError> {
    Ok(TranslationResourceIdentity {
        owner_slug: owner_slug_or_invariant()?,
        resource_kind: resource_kind_or_invariant()?,
        resource_id: resource_id_or_invariant(product_id.to_string())?,
        subresource_id: None,
    })
}

fn summary_from_owner(
    summary: ProductTranslationExactResourceSummary,
) -> Result<TranslationResourceSummary, PortError> {
    let exact_locales = exact_locales(summary.exact_locales)?;
    Ok(TranslationResourceSummary {
        identity: product_identity(summary.product_id)?,
        display_label: summary.source.title,
        lifecycle: product_lifecycle(&summary.product_status),
        resource_revision: opaque_revision(summary.resource_revision, "resource_revision")?,
        exact_locales,
    })
}

fn snapshot_from_owner(
    snapshot: ProductTranslationExactLocaleSnapshot,
    request: &ReadTranslationResourceRequest,
) -> Result<TranslationResourceSnapshot, PortError> {
    let summary = TranslationResourceSummary {
        identity: product_identity(snapshot.product_id)?,
        display_label: snapshot.source.title.clone(),
        lifecycle: product_lifecycle(&snapshot.product_status),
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
        PortError::invariant_violation("product.translation_snapshot_invalid", error.to_string())
    })?;
    Ok(resource)
}

fn exact_locales(locales: Vec<String>) -> Result<Vec<TenantLocale>, PortError> {
    locales
        .into_iter()
        .map(|locale| {
            TenantLocale::new(locale).map_err(|error| {
                PortError::invariant_violation(
                    "product.translation_locale_invalid",
                    error.to_string(),
                )
            })
        })
        .collect()
}

fn product_lifecycle(status: &ProductStatus) -> TranslationResourceLifecycle {
    match status {
        ProductStatus::Draft | ProductStatus::Active => TranslationResourceLifecycle::Active,
        ProductStatus::Archived => TranslationResourceLifecycle::Archived,
    }
}

fn translation_change_lifecycle(
    lifecycle: ProductTranslationChangeLifecycle,
) -> TranslationResourceLifecycle {
    match lifecycle {
        ProductTranslationChangeLifecycle::Active => TranslationResourceLifecycle::Active,
        ProductTranslationChangeLifecycle::Archived => TranslationResourceLifecycle::Archived,
        ProductTranslationChangeLifecycle::Deleted => TranslationResourceLifecycle::Deleted,
    }
}

const PRODUCT_COMMIT_CURSOR_PREFIX: &str = "product-2:";

fn change_cursor(through: u64, after: u64) -> Result<OpaqueCursor, PortError> {
    crate::translation_change_cursor::encode_versioned(
        PRODUCT_COMMIT_CURSOR_PREFIX,
        through,
        after,
        "product.translation_change_cursor_invalid",
        "Product translation change cursor bounds are invalid",
    )
}

fn parse_change_cursor(cursor: &OpaqueCursor) -> Result<(u64, u64), PortError> {
    crate::translation_change_cursor::decode_versioned(
        PRODUCT_COMMIT_CURSOR_PREFIX,
        "",
        cursor,
        "product.translation_change_cursor_invalid",
        "Product translation change cursor is invalid",
        "Product translation change cursor bounds are invalid",
    )
}

fn translation_fields(
    source: &ProductTranslationExactLocaleRecord,
    target: Option<&ProductTranslationExactLocaleRecord>,
) -> Result<Vec<TranslationFieldSnapshot>, PortError> {
    [
        (
            "title",
            source.title.as_str(),
            target.map(|value| value.title.as_str()),
            TranslationValueProfile::PlainText,
            TranslationStrategy::Translate,
            true,
            true,
            Some(255),
        ),
        (
            "handle",
            source.handle.as_str(),
            target.map(|value| value.handle.as_str()),
            TranslationValueProfile::Slug,
            TranslationStrategy::TransliterateWithReview,
            true,
            false,
            Some(255),
        ),
        (
            "description",
            source.description.as_deref().unwrap_or_default(),
            target.and_then(|value| value.description.as_deref()),
            TranslationValueProfile::PlainText,
            TranslationStrategy::Translate,
            false,
            true,
            None,
        ),
        (
            "meta_title",
            source.meta_title.as_deref().unwrap_or_default(),
            target.and_then(|value| value.meta_title.as_deref()),
            TranslationValueProfile::SeoText,
            TranslationStrategy::Translate,
            false,
            true,
            Some(255),
        ),
        (
            "meta_description",
            source.meta_description.as_deref().unwrap_or_default(),
            target.and_then(|value| value.meta_description.as_deref()),
            TranslationValueProfile::SeoText,
            TranslationStrategy::Translate,
            false,
            true,
            Some(500),
        ),
    ]
    .into_iter()
    .map(
        |(key, source_value, target_value, profile, strategy, required, ai_export_allowed, max)| {
            Ok(TranslationFieldSnapshot {
                descriptor: TranslationFieldDescriptor {
                    key: field_key_or_invariant(key)?,
                    profile,
                    strategy,
                    classification: TranslationDataClassification::Public,
                    required,
                    ai_export_allowed,
                    max_characters: max,
                    preserves_whitespace: false,
                },
                source_value: source_value.to_string(),
                exact_target_value: target_value.map(str::to_string),
                source_hash: field_hash(source_value),
                protected_tokens: Vec::new(),
            })
        },
    )
    .collect()
}

fn prepare_product_patch(
    request: &TranslationPatchRequest,
    snapshot: &TranslationResourceSnapshot,
) -> Result<ProductTranslationInput, TranslationPatchValidation> {
    let mut validation = validate_patch_against_snapshot(request, snapshot);
    if !validation.accepted {
        return Err(validation);
    }

    let mut values = merged_patch_values(request, snapshot);
    for field in &snapshot.fields {
        let key = &field.descriptor.key;
        let value = values.get(key.as_str()).and_then(|value| value.as_deref());
        if field.descriptor.required && value.is_none_or(|value| value.trim().is_empty()) {
            validation.issues.push(TranslationPatchIssue {
                field: Some(key.clone()),
                severity: TranslationPatchIssueSeverity::Error,
                code: "required_target_value_missing".to_string(),
                message: "the exact target locale requires a non-empty value".to_string(),
            });
        }
    }
    if !validation.issues.is_empty() {
        validation.accepted = false;
        return Err(validation);
    }

    let target = ProductTranslationInput {
        locale: request.target_locale.as_str().to_string(),
        title: values.remove("title").flatten().unwrap_or_default(),
        handle: values.remove("handle").flatten(),
        description: values
            .remove("description")
            .flatten()
            .and_then(normalize_optional_target_value),
        meta_title: values
            .remove("meta_title")
            .flatten()
            .and_then(normalize_optional_target_value),
        meta_description: values
            .remove("meta_description")
            .flatten()
            .and_then(normalize_optional_target_value),
    };
    // This is the same owner DTO that the exact-locale writer validates.
    // Product description is scalar text; no HTML/structured richtext conversion occurs.
    if let Err(errors) = target.validate() {
        let fields = errors.errors();
        let mut issues = Vec::new();
        for field in &snapshot.fields {
            if fields.contains_key(field.descriptor.key.as_str()) {
                issues.push(TranslationPatchIssue {
                    field: Some(field.descriptor.key.clone()),
                    severity: TranslationPatchIssueSeverity::Error,
                    code: "target_field_invalid".to_string(),
                    message: "target value does not meet Product text rules".to_string(),
                });
            }
        }
        if issues.len() != fields.len() || issues.is_empty() {
            issues.push(TranslationPatchIssue {
                field: None,
                severity: TranslationPatchIssueSeverity::Error,
                code: "target_input_invalid".to_string(),
                message: "the exact target locale does not meet Product input rules".to_string(),
            });
        }
        return Err(TranslationPatchValidation {
            accepted: false,
            issues,
        });
    }
    Ok(target)
}

fn decode_owner_receipt(
    value: serde_json::Value,
) -> Result<ProductTranslationExactLocaleApplyReceipt, PortError> {
    serde_json::from_value(value).map_err(|error| {
        PortError::invariant_violation("outbox.operation_receipt_corrupt", error.to_string())
    })
}

fn application_receipt(
    owner_receipt: &ProductTranslationExactLocaleApplyReceipt,
    request: &TranslationPatchRequest,
) -> Result<TranslationApplicationReceipt, PortError> {
    let operation_id = owner_receipt.operation_id.ok_or_else(|| {
        PortError::invariant_violation(
            "product.translation_receipt_identity_missing",
            "Product translation owner receipt is missing its operation identity",
        )
    })?;
    Ok(TranslationApplicationReceipt {
        provider_receipt_id: format!("product:{operation_id}"),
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

fn opaque_revision(value: String, field: &'static str) -> Result<OpaqueRevision, PortError> {
    OpaqueRevision::new(value).map_err(|error| {
        PortError::invariant_violation(
            "product.translation_revision_invalid",
            format!("Product {field} is invalid: {error}"),
        )
    })
}

fn product_translation_error_to_port_error(error: ProductTranslationExactLocaleError) -> PortError {
    match error {
        ProductTranslationExactLocaleError::SourceLocaleNotFound { .. } => PortError::not_found(
            "product.translation_source_not_found",
            "Exact source Product locale was not found",
        ),
        ProductTranslationExactLocaleError::TargetLocaleMissingAfterApply { .. } => {
            PortError::invariant_violation(
                "product.translation_owner_invariant",
                "Product exact target locale is missing after owner apply",
            )
        }
        ProductTranslationExactLocaleError::RevisionConflict { .. } => PortError::conflict(
            "product.translation_revision_conflict",
            "Product translation state conflicts with the requested mutation",
        ),
        ProductTranslationExactLocaleError::Commerce(error) => product_error_to_port_error(error),
    }
}

fn product_error_to_port_error(error: CommerceError) -> PortError {
    match error {
        CommerceError::Database(_) => PortError::unavailable(
            "product.translation_owner_unavailable",
            "Product translation storage is temporarily unavailable",
        ),
        CommerceError::ProductNotFound(_)
        | CommerceError::VariantNotFound(_)
        | CommerceError::ImageNotFound(_) => PortError::not_found(
            "product.translation_resource_not_found",
            "Product translation resource was not found",
        ),
        CommerceError::DuplicateHandle { .. } | CommerceError::DuplicateSku(_) => {
            PortError::conflict(
                "product.translation_owner_conflict",
                "Product state conflicts with the requested translation mutation",
            )
        }
        CommerceError::Validation(_) | CommerceError::NoVariants => PortError::validation(
            "product.translation_owner_validation",
            "Product rejected the translation mutation",
        ),
        CommerceError::CannotDeletePublished | CommerceError::CannotDeleteOnlyVariant => {
            PortError::conflict(
                "product.translation_owner_conflict",
                "Product state conflicts with the requested translation mutation",
            )
        }
        CommerceError::InventoryDeletionBlocked(blocker) => {
            crate::error::inventory_deletion_port_error(&blocker)
        }
        CommerceError::InventoryQuantityBlocked(blocker) => {
            crate::error::inventory_quantity_port_error(&blocker)
        }
        CommerceError::Core(error) => crate::error::core_port_error(&error),
        CommerceError::Conflict(_) | CommerceError::VariantAxisPolicyConflict(_) => {
            PortError::conflict(
                "product.conflict",
                "product request conflicts with the current state",
            )
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn record(locale: &str, title: &str) -> ProductTranslationExactLocaleRecord {
        ProductTranslationExactLocaleRecord {
            locale: locale.to_string(),
            title: title.to_string(),
            handle: format!("{}-handle", locale),
            description: Some(format!("{title} description")),
            meta_title: Some(format!("{title} meta")),
            meta_description: None,
        }
    }

    #[test]
    fn descriptor_claims_only_implemented_product_capabilities() {
        let descriptor = ProductTranslationTargetProvider::descriptor_value();
        assert_eq!(descriptor.owner_slug.as_str(), "product");
        assert_eq!(descriptor.resource_kind.as_str(), "product");
        assert_eq!(
            descriptor.capabilities,
            BTreeSet::from([
                TranslationTargetCapability::ListResources,
                TranslationTargetCapability::ReadExactResource,
                TranslationTargetCapability::AggregateProgress,
                TranslationTargetCapability::ValidatePatch,
                TranslationTargetCapability::ApplyPatch,
                TranslationTargetCapability::ChangeCursor,
            ])
        );
        assert_eq!(
            descriptor.read_permission_floor,
            BTreeSet::from(["products:read".to_string()])
        );
        assert_eq!(
            descriptor.apply_permission_floor,
            BTreeSet::from(["products:update".to_string()])
        );
    }

    #[test]
    fn product_fields_expose_reviewed_handle_and_bounded_seo_metadata() {
        let source = record("en", "Product");
        let fields = translation_fields(&source, None).expect("translation fields");
        assert_eq!(fields.len(), 5);
        assert_eq!(
            fields
                .iter()
                .filter(|field| field.descriptor.required)
                .count() as u64,
            REQUIRED_TRANSLATION_FIELD_COUNT
        );
        assert_eq!(
            fields
                .iter()
                .filter(|field| !field.descriptor.required)
                .count() as u64,
            OPTIONAL_TRANSLATION_FIELD_COUNT
        );
        let handle = fields
            .iter()
            .find(|field| field.descriptor.key.as_str() == "handle")
            .expect("handle field");
        assert_eq!(handle.descriptor.profile, TranslationValueProfile::Slug);
        assert_eq!(
            handle.descriptor.strategy,
            TranslationStrategy::TransliterateWithReview
        );
        assert!(handle.descriptor.required);
        assert!(!handle.descriptor.ai_export_allowed);
        let meta_description = fields
            .iter()
            .find(|field| field.descriptor.key.as_str() == "meta_description")
            .expect("meta description field");
        assert_eq!(meta_description.descriptor.max_characters, Some(500));
    }

    #[test]
    fn change_cursor_round_trips_bounded_and_tail_positions() {
        let bounded = change_cursor(9, 4).expect("bounded cursor");
        assert_eq!(
            parse_change_cursor(&bounded).expect("bounded parse"),
            (9, 4)
        );
        let tail = change_cursor(9, 9).expect("tail cursor");
        assert_eq!(parse_change_cursor(&tail).expect("tail parse"), (9, 9));
    }

    #[test]
    fn legacy_change_cursor_restarts_instead_of_skipping_history() {
        let legacy = OpaqueCursor::new("120:100").expect("legacy cursor");
        assert_eq!(parse_change_cursor(&legacy).expect("legacy cursor"), (0, 0));
    }

    #[test]
    fn change_cursor_rejects_invalid_bounds() {
        let zero = OpaqueCursor::new("0:0").expect("opaque cursor");
        assert!(parse_change_cursor(&zero).is_err());
        let reversed = OpaqueCursor::new("3:4").expect("opaque cursor");
        assert!(parse_change_cursor(&reversed).is_err());
        let wrong_version = OpaqueCursor::new("v1:4:4").expect("opaque cursor");
        assert!(parse_change_cursor(&wrong_version).is_err());
    }

    #[test]
    fn change_lifecycle_maps_owner_delete_evidence() {
        assert_eq!(
            translation_change_lifecycle(ProductTranslationChangeLifecycle::Deleted),
            TranslationResourceLifecycle::Deleted
        );
        assert_eq!(
            translation_change_lifecycle(ProductTranslationChangeLifecycle::Archived),
            TranslationResourceLifecycle::Archived
        );
    }
}
