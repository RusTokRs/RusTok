//! Prepared Taxonomy retention adapter. Construction requires the selected
//! Media read/write pair; no automatic registration or writer activation.
use std::sync::Arc;

use async_trait::async_trait;
use rustok_api::{PortContext, PortError};
use rustok_media_ports::{
    MediaAssetPorts, MediaAssetReference, MediaAssetReferenceInput,
    MediaAssetReferenceLookupRequest, MediaPublicImageProvider, parse_tenant_id,
};
use rustok_taxonomy::{TaxonomyCategoryMediaId, TaxonomyCategoryMediaRetentionPort};
use uuid::Uuid;

const OWNER: &str = "taxonomy";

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
        Self { public, assets, retention }
    }

    pub fn matches_selected(&self, public: &MediaPublicImageProvider, assets: &MediaAssetPorts) -> bool {
        Arc::ptr_eq(&self.public.port(), &public.port())
            && Arc::ptr_eq(&self.assets.read(), &assets.read())
            && Arc::ptr_eq(&self.assets.write(), &assets.write())
    }

    pub fn retention(&self) -> Arc<dyn TaxonomyCategoryMediaRetentionPort> {
        self.retention.clone()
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
        let mut command_context = context.clone();
        command_context.idempotency_key = Some(format!("taxonomy-category-retain:{assignment_id}"));
        let retained = self.media.write().retain_asset_reference(
            command_context,
            expected.media_id,
            MediaAssetReferenceInput {
                owner_module: OWNER.to_owned(),
                reference_id: assignment_id,
            },
        ).await?;
        confirm_reference(&expected, &[retained])?;

        // The write may replay a historical receipt. Require exact current
        // evidence from the same selected Media owner before admitting a slot.
        let current = self.media.read().lookup_asset_references(
            context,
            MediaAssetReferenceLookupRequest {
                owner_module: OWNER.to_owned(),
                reference_ids: vec![assignment_id],
            },
        ).await?;
        confirm_reference(&expected, &current.references)
        // Never release on an error: the owner may have committed the hold.
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustok_api::PortActor;

    fn context(tenant: Uuid) -> PortContext {
        PortContext::new(
            tenant.to_string(),
            PortActor::service("taxonomy.category-retention-test"),
            "en",
            "category-retention-test",
        )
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
        let expected = expected_reference(&context(Uuid::new_v4()), Uuid::new_v4(), Uuid::new_v4()).unwrap();
        assert!(confirm_reference(&expected, std::slice::from_ref(&expected)).is_ok());
        assert!(confirm_reference(&expected, &[]).is_err());
        assert!(confirm_reference(&expected, &[expected.clone(), expected.clone()]).is_err());
        for wrong in [
            MediaAssetReference { tenant_id: Uuid::new_v4(), ..expected.clone() },
            MediaAssetReference { media_id: Uuid::new_v4(), ..expected.clone() },
            MediaAssetReference { reference_id: Uuid::new_v4(), ..expected.clone() },
            MediaAssetReference { owner_module: "product".into(), ..expected.clone() },
        ] {
            assert!(confirm_reference(&expected, &[wrong]).is_err());
        }
    }
}
