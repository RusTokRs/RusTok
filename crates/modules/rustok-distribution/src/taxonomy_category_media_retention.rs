//! Prepared Taxonomy retention adapter. Construction requires the selected
//! Media read/write pair; no automatic registration or writer activation.
use std::{sync::Arc, time::Duration};

use async_trait::async_trait;
use rustok_api::{PortActor, PortContext, PortError};
use rustok_core::{
    Error, ModuleRuntimeExtensions,
    events::{DomainEvent, EventEnvelope, EventHandler, HandlerResult},
};
use rustok_events::{ContractEventEnvelope, ContractEventPayload};
use rustok_media_ports::{
    MediaAssetPorts, MediaAssetReference, MediaAssetReferenceInput, MediaAssetReferenceListRequest,
    MediaAssetReferenceLookupRequest, MediaPublicImageProvider, TAXONOMY_MEDIA_REFERENCE_OWNER,
    TAXONOMY_MEDIA_REFERENCE_READ, TAXONOMY_MEDIA_REFERENCE_RELEASE,
    TAXONOMY_MEDIA_REFERENCE_RETAIN, parse_tenant_id,
};
use rustok_taxonomy::{
    CategoryMediaHold, CategoryMediaHoldPage, RetiredCategoryMediaAssignment,
    TaxonomyCategoryMediaAuditPort, TaxonomyCategoryMediaCleanupPort, TaxonomyCategoryMediaId,
    TaxonomyCategoryMediaReleaseListener, TaxonomyCategoryMediaRetentionPort,
};
use uuid::Uuid;

const OWNER: &str = TAXONOMY_MEDIA_REFERENCE_OWNER;

pub struct TaxonomyCategoryMediaRetentionAdapter {
    media: MediaAssetPorts,
}

impl TaxonomyCategoryMediaRetentionAdapter {
    pub fn new(media: MediaAssetPorts) -> Self {
        Self { media }
    }
}

/// The trusted deployment owner attests that public delivery and retention
/// belong to one Media authority. Host selection must preserve all identities.
#[derive(Clone)]
pub struct TaxonomyCategoryMediaRuntime {
    public: MediaPublicImageProvider,
    assets: MediaAssetPorts,
    retention: Arc<dyn TaxonomyCategoryMediaRetentionPort>,
}

impl TaxonomyCategoryMediaRuntime {
    pub fn new(public: MediaPublicImageProvider, assets: MediaAssetPorts) -> Self {
        let retention = Arc::new(TaxonomyCategoryMediaRetentionAdapter::new(assets.clone()));
        Self {
            public,
            assets,
            retention,
        }
    }

    pub fn matches_public(&self, public: &MediaPublicImageProvider) -> bool {
        Arc::ptr_eq(&self.public.port(), &public.port())
    }

    pub fn matches_selected(
        &self,
        public: &MediaPublicImageProvider,
        assets: &MediaAssetPorts,
    ) -> bool {
        self.matches_public(public)
            && Arc::ptr_eq(&self.assets.read(), &assets.read())
            && Arc::ptr_eq(&self.assets.write(), &assets.write())
    }

    /// Publish one admitted immutable binding for both request and event consumers.
    /// This does not authorize a writer or populate the assignment slots.
    pub fn register_selected(
        &self,
        extensions: &mut ModuleRuntimeExtensions,
        public: &MediaPublicImageProvider,
        assets: &MediaAssetPorts,
    ) -> rustok_core::Result<()> {
        if !self.matches_selected(public, assets) {
            return Err(Error::Validation(
                "Category Media retention binding does not match selected Media authority".into(),
            ));
        }
        if extensions.contains::<Self>()
            || extensions.contains::<TaxonomyCategoryMediaReleaseListener>()
        {
            return Err(Error::Validation(
                "Category Media retention binding is already registered".into(),
            ));
        }
        extensions.insert(assets.clone());
        extensions.insert(self.clone());
        extensions.insert(TaxonomyCategoryMediaReleaseListener::new(
            self.release_handler(),
        ));
        Ok(())
    }

    pub fn same_binding(&self, other: &Self) -> bool {
        self.matches_selected(&other.public, &other.assets)
            && Arc::ptr_eq(&self.retention, &other.retention)
    }

    pub fn retention(&self) -> Arc<dyn TaxonomyCategoryMediaRetentionPort> {
        self.retention.clone()
    }

    /// Read-only audit from the same selected Media pair. No release authority.
    pub fn audit(&self) -> Arc<dyn TaxonomyCategoryMediaAuditPort> {
        Arc::new(TaxonomyCategoryMediaRetentionAdapter::new(
            self.assets.clone(),
        ))
    }

    /// Explicit maintenance-only construction. The deployment owner must
    /// have admitted the permanent Media generation fence on this exact
    /// selected authority (including any remote provider). Never infer this
    /// from ordinary reference port availability. Not registered by default.
    pub fn cleanup_after_generation_fence_admission(
        &self,
    ) -> Arc<dyn TaxonomyCategoryMediaCleanupPort> {
        Arc::new(CategoryMediaCleanupAdapter {
            media: self.assets.clone(),
        })
    }

    /// The host must register this only for the same admitted authority and
    /// a deployment authorized for committed Taxonomy removal delivery.
    pub fn release_handler(&self) -> Arc<dyn EventHandler> {
        Arc::new(CategoryMediaReleaseHandler {
            media: self.assets.clone(),
        })
    }
}

fn expected_reference(
    context: &PortContext,
    media_id: Uuid,
    assignment_id: Uuid,
) -> Result<MediaAssetReference, PortError> {
    let tenant_id = parse_tenant_id(context)?;
    if media_id.is_nil() || assignment_id.is_nil() {
        return Err(PortError::validation(
            "taxonomy.category_media_identity_invalid",
            "Category Media and assignment identities must be non-nil",
        ));
    }
    Ok(MediaAssetReference {
        tenant_id,
        media_id,
        owner_module: OWNER.to_owned(),
        reference_id: assignment_id,
    })
}

fn confirm_reference(
    expected: &MediaAssetReference,
    actual: &[MediaAssetReference],
) -> Result<(), PortError> {
    match actual {
        [reference] if reference == expected => Ok(()),
        [] => Err(PortError::unavailable(
            "taxonomy.category_media_hold_unconfirmed",
            "Category Media retention could not be confirmed",
        )),
        _ => Err(PortError::invariant_violation(
            "taxonomy.category_media_hold_mismatch",
            "Category Media reference scope does not match",
        )),
    }
}

#[async_trait]
impl TaxonomyCategoryMediaRetentionPort for TaxonomyCategoryMediaRetentionAdapter {
    async fn retain_confirmed(
        &self,
        context: PortContext,
        media_id: TaxonomyCategoryMediaId,
        assignment_id: Uuid,
    ) -> Result<(), PortError> {
        let expected = expected_reference(&context, media_id.into_uuid(), assignment_id)?;
        // Assignment identity is owner-generated and never reused. An admitted
        // resumable attempt must retain the same ID, tenant, actor and asset.
        // Trusted in-process bridge grants retain and read; gRPC replaces
        // these with independently authenticated authority.
        let context = context.with_claim(TAXONOMY_MEDIA_REFERENCE_READ);
        let mut command_context = context.clone().with_claim(TAXONOMY_MEDIA_REFERENCE_RETAIN);
        command_context.idempotency_key = Some(format!("taxonomy-category-retain:{assignment_id}"));
        let retained = self
            .media
            .write()
            .retain_asset_reference(
                command_context,
                expected.media_id,
                MediaAssetReferenceInput {
                    owner_module: OWNER.to_owned(),
                    reference_id: assignment_id,
                },
            )
            .await?;
        confirm_reference(&expected, &[retained])?;

        // The write may replay a historical receipt. Require exact current
        // evidence from the same selected Media owner before admitting a slot.
        let current = self
            .media
            .read()
            .lookup_asset_references(
                context,
                MediaAssetReferenceLookupRequest {
                    owner_module: OWNER.to_owned(),
                    reference_ids: vec![assignment_id],
                },
            )
            .await?;
        confirm_reference(&expected, &current.references)
        // Never release on an error: the owner may have committed the hold.
    }
}

fn project_audit_hold(
    tenant: Uuid,
    reference: MediaAssetReference,
) -> Result<CategoryMediaHold, PortError> {
    if reference.owner_module != OWNER
        || reference.tenant_id != tenant
        || reference.reference_id.is_nil()
        || reference.media_id.is_nil()
    {
        return Err(PortError::invariant_violation(
            "taxonomy.category_media_audit_scope",
            "Category Media hold is outside the requested scope",
        ));
    }
    Ok(CategoryMediaHold {
        tenant_id: tenant,
        assignment_id: reference.reference_id,
        media_id: reference.media_id,
    })
}

#[async_trait]
impl TaxonomyCategoryMediaAuditPort for TaxonomyCategoryMediaRetentionAdapter {
    async fn lookup(
        &self,
        context: PortContext,
        ids: Vec<Uuid>,
    ) -> Result<Vec<CategoryMediaHold>, PortError> {
        let tenant = parse_tenant_id(&context)?;
        let result = self
            .media
            .read()
            .lookup_asset_references(
                context.with_claim(TAXONOMY_MEDIA_REFERENCE_READ),
                MediaAssetReferenceLookupRequest {
                    owner_module: OWNER.to_owned(),
                    reference_ids: ids,
                },
            )
            .await?;
        result
            .references
            .into_iter()
            .map(|reference| project_audit_hold(tenant, reference))
            .collect()
    }

    async fn list(
        &self,
        context: PortContext,
        after: Option<Uuid>,
        limit: u16,
    ) -> Result<CategoryMediaHoldPage, PortError> {
        let tenant = parse_tenant_id(&context)?;
        let page = self
            .media
            .read()
            .list_asset_references(
                context.with_claim(TAXONOMY_MEDIA_REFERENCE_READ),
                MediaAssetReferenceListRequest {
                    owner_module: OWNER.to_owned(),
                    after_reference_id: after,
                    limit: u64::from(limit),
                },
            )
            .await?;
        Ok(CategoryMediaHoldPage {
            holds: page
                .references
                .into_iter()
                .map(|reference| project_audit_hold(tenant, reference))
                .collect::<Result<_, _>>()?,
            next_after: page.next_reference_id,
            has_more: page.has_more,
        })
    }
}

struct CategoryMediaCleanupAdapter {
    media: MediaAssetPorts,
}

#[async_trait]
impl TaxonomyCategoryMediaCleanupPort for CategoryMediaCleanupAdapter {
    async fn release_retired_confirmed(
        &self,
        proof: &RetiredCategoryMediaAssignment,
    ) -> Result<(), PortError> {
        let assignment = proof.assignment_id();
        let asset = proof.media_id();
        // Distinct from all pre-fence detachment receipts. The service actor
        // and key remain stable across operator retries and unknown outcomes.
        let context = release_context(proof.tenant_id(), assignment, asset).with_idempotency_key(
            format!("taxonomy-category-retired-cleanup:{assignment}:{asset}"),
        );
        let expected = expected_reference(&context, asset, assignment)?;
        self.media
            .write()
            .release_asset_reference(
                context.clone(),
                asset,
                MediaAssetReferenceInput {
                    owner_module: OWNER.to_owned(),
                    reference_id: assignment,
                },
            )
            .await?;
        let current = self
            .media
            .read()
            .lookup_asset_references(
                context,
                MediaAssetReferenceLookupRequest {
                    owner_module: OWNER.to_owned(),
                    reference_ids: vec![assignment],
                },
            )
            .await?;
        confirm_release(&expected, &current.references)
    }
}

/// Named, acknowledged Events listener. It cannot be constructed from a
/// browser command or an independently selected Media read/write pair.
struct CategoryMediaReleaseHandler {
    media: MediaAssetPorts,
}

const RELEASE_HANDLER: &str = "taxonomy_category_media_release";

fn release_context(tenant_id: Uuid, assignment_id: Uuid, media_id: Uuid) -> PortContext {
    PortContext::new(
        tenant_id.to_string(),
        PortActor::service(RELEASE_HANDLER),
        "en",
        assignment_id.to_string(),
    )
    .with_deadline(Duration::from_secs(2))
    .with_claim(TAXONOMY_MEDIA_REFERENCE_READ)
    .with_claim(TAXONOMY_MEDIA_REFERENCE_RELEASE)
    .with_idempotency_key(format!(
        "taxonomy-category-release:{assignment_id}:{media_id}"
    ))
}

fn confirm_release(
    expected: &MediaAssetReference,
    actual: &[MediaAssetReference],
) -> Result<(), PortError> {
    match actual {
        [] => Ok(()),
        [reference] if reference == expected => Err(PortError::unavailable(
            "taxonomy.category_media_release_unconfirmed",
            "Category Media release could not be confirmed",
        )),
        _ => Err(PortError::invariant_violation(
            "taxonomy.category_media_hold_mismatch",
            "Category Media reference scope does not match",
        )),
    }
}

fn delivery_error(error: PortError) -> Error {
    // Keep provider details out of transport diagnostics.
    Error::External(format!("Category Media release failed: {}", error.code))
}

#[async_trait]
impl EventHandler for CategoryMediaReleaseHandler {
    fn name(&self) -> &'static str {
        RELEASE_HANDLER
    }

    fn handles(&self, _event: &DomainEvent) -> bool {
        false
    }

    async fn handle(&self, _envelope: &EventEnvelope) -> HandlerResult {
        Err(Error::Validation(
            "Category Media release requires a sealed detachment fact".into(),
        ))
    }

    fn handles_contract(&self, payload: &ContractEventPayload) -> bool {
        matches!(
            payload,
            ContractEventPayload::TaxonomyCategoryMediaDetached(_)
        )
    }

    async fn handle_contract(&self, envelope: &ContractEventEnvelope) -> HandlerResult {
        let payload = envelope.payload().map_err(|_| {
            Error::Validation("Category Media detachment contract is invalid".into())
        })?;
        let ContractEventPayload::TaxonomyCategoryMediaDetached(fact) = payload else {
            return Err(Error::Validation(
                "Category Media detachment contract is required".into(),
            ));
        };
        let context = release_context(envelope.tenant_id(), fact.assignment_id, fact.media_id);
        let expected = expected_reference(&context, fact.media_id, fact.assignment_id)
            .map_err(delivery_error)?;

        // The committed fact is the authority to release this generation only.
        // Media's exact tuple mutation detects a conflicting reference identity.
        self.media
            .write()
            .release_asset_reference(
                context.clone(),
                expected.media_id,
                MediaAssetReferenceInput {
                    owner_module: OWNER.to_owned(),
                    reference_id: expected.reference_id,
                },
            )
            .await
            .map_err(delivery_error)?;

        // A write receipt can be historical. Only current absence from the
        // same authority permits successful delivery/ACK. No error is swallowed.
        let current = self
            .media
            .read()
            .lookup_asset_references(
                context,
                MediaAssetReferenceLookupRequest {
                    owner_module: OWNER.to_owned(),
                    reference_ids: vec![expected.reference_id],
                },
            )
            .await
            .map_err(delivery_error)?;
        confirm_release(&expected, &current.references).map_err(delivery_error)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn context(tenant: Uuid) -> PortContext {
        PortContext::new(
            tenant.to_string(),
            PortActor::service("taxonomy.category-retention-test"),
            "en",
            "category-retention-test",
        )
    }

    #[test]
    fn release_confirmation_rejects_live_mismatched_and_duplicate_references() {
        let expected =
            expected_reference(&context(Uuid::new_v4()), Uuid::new_v4(), Uuid::new_v4()).unwrap();
        assert!(confirm_release(&expected, &[]).is_ok());
        assert!(confirm_release(&expected, std::slice::from_ref(&expected)).is_err());
        assert!(confirm_release(&expected, &[expected.clone(), expected.clone()]).is_err());
        assert!(
            confirm_release(
                &expected,
                &[MediaAssetReference {
                    media_id: Uuid::new_v4(),
                    ..expected.clone()
                }]
            )
            .is_err()
        );
        assert!(
            confirm_release(
                &expected,
                &[MediaAssetReference {
                    tenant_id: Uuid::new_v4(),
                    ..expected.clone()
                }]
            )
            .is_err()
        );
    }

    #[test]
    fn release_replay_identity_is_generation_and_asset_specific() {
        let tenant = Uuid::new_v4();
        let assignment = Uuid::new_v4();
        let asset = Uuid::new_v4();
        let first = release_context(tenant, assignment, asset);
        let replay = release_context(tenant, assignment, asset);
        assert_eq!(first.idempotency_key, replay.idempotency_key);
        assert_ne!(
            first.idempotency_key,
            release_context(tenant, Uuid::new_v4(), asset).idempotency_key
        );
        assert_ne!(
            first.idempotency_key,
            release_context(tenant, assignment, Uuid::new_v4()).idempotency_key
        );
    }

    #[test]
    fn rejects_nil_identity_before_media_access() {
        let ctx = context(Uuid::new_v4());
        assert!(expected_reference(&ctx, Uuid::nil(), Uuid::new_v4()).is_err());
        assert!(expected_reference(&ctx, Uuid::new_v4(), Uuid::nil()).is_err());
        assert!(expected_reference(&context(Uuid::nil()), Uuid::new_v4(), Uuid::new_v4()).is_err());
    }

    #[test]
    fn confirmation_requires_one_exact_live_reference() {
        let expected =
            expected_reference(&context(Uuid::new_v4()), Uuid::new_v4(), Uuid::new_v4()).unwrap();
        assert!(confirm_reference(&expected, std::slice::from_ref(&expected)).is_ok());
        assert!(confirm_reference(&expected, &[]).is_err());
        assert!(confirm_reference(&expected, &[expected.clone(), expected.clone()]).is_err());
        for wrong in [
            MediaAssetReference {
                tenant_id: Uuid::new_v4(),
                ..expected.clone()
            },
            MediaAssetReference {
                media_id: Uuid::new_v4(),
                ..expected.clone()
            },
            MediaAssetReference {
                reference_id: Uuid::new_v4(),
                ..expected.clone()
            },
            MediaAssetReference {
                owner_module: "product".into(),
                ..expected.clone()
            },
        ] {
            assert!(confirm_reference(&expected, &[wrong]).is_err());
        }
    }
}
