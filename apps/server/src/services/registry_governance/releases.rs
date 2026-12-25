use super::*;
use crate::modules::{CatalogManifestModule, CatalogModuleVersion};
use crate::services::registry_principal::RegistryPrincipalRef;
use rustok_modules::{
    ModuleCommandContext, ModuleGovernanceActorContext,
    ModuleGovernancePublishArtifactDownloadSnapshot, ModuleGovernancePublishRequestStatusSnapshot,
    ModuleOwnerTransferCommand, ModuleReleaseUnyankCommand, ModuleReleaseUnyankResult,
    ModuleReleaseYankCommand, ModuleReleaseYankResult,
};
use std::collections::HashMap;

impl RegistryGovernanceService {
    /// Maps canonical owner marketplace facts onto the host's public registry
    /// transport shape. This adapter performs no registry reads or policy
    /// derivation; the module owner owns the durable release projection.
    pub async fn apply_catalog_projection(
        &self,
        modules: Vec<CatalogManifestModule>,
        preferred_locale: Option<&str>,
        fallback_locale: Option<&str>,
    ) -> anyhow::Result<Vec<CatalogManifestModule>> {
        let entries = modules
            .iter()
            .map(catalog_entry_for_owner_projection)
            .collect();
        let projected = self
            .release_service()
            .apply_marketplace_projection(entries, preferred_locale, fallback_locale)
            .await
            .map_err(anyhow::Error::new)?;
        let projected_by_slug = projected
            .into_iter()
            .map(|entry| (entry.slug.clone(), entry))
            .collect::<HashMap<_, _>>();

        let mut modules = modules;
        for module in &mut modules {
            let Some(entry) = projected_by_slug.get(&module.slug) else {
                continue;
            };
            if !entry.latest_version.is_empty() {
                module.version = Some(entry.latest_version.clone());
                module.name = Some(entry.name.clone());
                module.description = Some(entry.description.clone());
                module.publisher = entry.publisher.clone();
                module.checksum_sha256 = entry.checksum_sha256.clone();
            }
            module.versions = entry
                .versions
                .iter()
                .map(|version| CatalogModuleVersion {
                    version: version.version.clone(),
                    changelog: version.changelog.clone(),
                    yanked: version.yanked,
                    published_at: version.published_at.clone(),
                    checksum_sha256: version.checksum_sha256.clone(),
                    signature: None,
                    artifact: version.artifact.clone(),
                })
                .collect();
        }
        Ok(modules)
    }

    pub async fn yank_release(
        &self,
        slug: &str,
        version: &str,
        expected_revision: i64,
        reason_input: (&str, &str),
        authority: &RegistryAuthority,
        context: ModuleCommandContext,
    ) -> anyhow::Result<ModuleReleaseYankResult> {
        let normalized_reason = normalize_required_reason(reason_input.0, "Registry yank")?;
        let normalized_reason_code =
            normalize_reason_code(reason_input.1, REGISTRY_YANK_REASON_CODES, "Registry yank")?;

        self.release_service()
            .yank_release(ModuleReleaseYankCommand {
                slug: slug.to_string(),
                expected_revision,
                version: version.to_string(),
                reason: normalized_reason,
                reason_code: normalized_reason_code,
                context,
                actor_principal: authority.principal().to_json_value(),
                actor_can_manage_modules: authority.can_manage_modules(),
            })
            .await
            .map_err(anyhow::Error::new)
    }

    pub async fn unyank_release(
        &self,
        slug: &str,
        version: &str,
        expected_revision: i64,
        reason_input: (&str, &str),
        authority: &RegistryAuthority,
        context: ModuleCommandContext,
    ) -> anyhow::Result<ModuleReleaseUnyankResult> {
        let normalized_reason = normalize_required_reason(reason_input.0, "Registry un-yank")?;
        let normalized_reason_code = normalize_reason_code(
            reason_input.1,
            REGISTRY_UNYANK_REASON_CODES,
            "Registry un-yank",
        )?;

        self.release_service()
            .unyank_release(ModuleReleaseUnyankCommand {
                slug: slug.to_string(),
                expected_revision,
                version: version.to_string(),
                reason: normalized_reason,
                reason_code: normalized_reason_code,
                context,
                actor_principal: authority.principal().to_json_value(),
                actor_can_manage_modules: authority.can_manage_modules(),
            })
            .await
            .map_err(anyhow::Error::new)
    }

    pub(crate) async fn transfer_registry_slug_owner(
        &self,
        slug: &str,
        tenant_id: Uuid,
        new_owner: &RegistryPrincipalRef,
        expected_revision: i64,
        reason_input: (&str, &str),
        authority: &RegistryAuthority,
        context: ModuleCommandContext,
    ) -> anyhow::Result<()> {
        if crate::services::rbac_request_scope::current_direct_user_identity()
            != Some((tenant_id, context.actor_id))
        {
            return Err(forbidden_error(
                "Registry owner transfer requires the live direct user in the target tenant",
            ));
        }
        if !new_owner.is_user() {
            return Err(malformed_error(format!(
                "Registry owner transfer for slug '{}' requires a valid new owner user principal",
                slug
            )));
        }
        let normalized_reason =
            normalize_required_reason(reason_input.0, "Registry owner transfer")?;
        let normalized_reason_code = normalize_reason_code(
            reason_input.1,
            REGISTRY_OWNER_TRANSFER_REASON_CODES,
            "Registry owner transfer",
        )?;

        let command = ModuleOwnerTransferCommand {
            slug: slug.to_string(),
            expected_revision,
            new_owner_principal: new_owner.to_json_value(),
            context,
            actor_principal: authority.principal().to_json_value(),
            actor_can_manage_modules: authority.can_manage_modules(),
            reason: normalized_reason,
            reason_code: normalized_reason_code,
        };
        let owner = self.release_service();
        let replay = owner
            .owner_transfer_preflight_replay(&command)
            .await
            .map_err(anyhow::Error::new)?;
        if !replay {
            self.require_active_owner_transfer_target(tenant_id, new_owner)
                .await?;
        }
        if crate::services::rbac_request_scope::current_direct_user_identity()
            != Some((tenant_id, command.context.actor_id))
        {
            return Err(forbidden_error(
                "Registry owner transfer requires live direct user authority",
            ));
        }
        // A second owner check under the canonical lock settles both
        // first execution and exact replay. Preflight never authorizes a write.
        owner
            .transfer_owner(command)
            .await
            .map_err(anyhow::Error::new)
    }

    pub(crate) async fn preview_registry_slug_owner_transfer(
        &self,
        slug: &str,
        tenant_id: Uuid,
        new_owner: &RegistryPrincipalRef,
        expected_revision: Option<i64>,
        authority: &RegistryAuthority,
    ) -> anyhow::Result<()> {
        let actor_id = authority.principal().user_id().ok_or_else(|| {
            forbidden_error("Registry owner transfer preview requires a direct user")
        })?;
        if crate::services::rbac_request_scope::current_direct_user_identity()
            != Some((tenant_id, actor_id))
        {
            return Err(forbidden_error(
                "Registry owner transfer preview requires the live direct user in the target tenant",
            ));
        }
        let actor = ModuleGovernanceActorContext {
            principal: authority.principal().to_json_value(),
            can_manage_modules: authority.can_manage_modules(),
        };
        self.release_service()
            .preview_owner_transfer(slug, &actor, &new_owner.to_json_value(), expected_revision)
            .await
            .map_err(anyhow::Error::new)?;
        self.require_active_owner_transfer_target(tenant_id, new_owner)
            .await
    }

    async fn require_active_owner_transfer_target(
        &self,
        tenant_id: Uuid,
        new_owner: &RegistryPrincipalRef,
    ) -> anyhow::Result<()> {
        use crate::models::users;
        use sea_orm::{ColumnTrait, EntityTrait, QueryFilter};
        let user_id = new_owner.user_id().ok_or_else(|| {
            malformed_error("Registry owner transfer requires a direct user target")
        })?;
        // Do not distinguish inactive, cross-tenant and nonexistent targets.
        let target = users::Entity::find_by_id(user_id)
            .filter(users::Column::TenantId.eq(tenant_id))
            .one(&self.db)
            .await
            .map_err(|error| {
                anyhow::Error::new(RegistryGovernanceError::Internal(anyhow::Error::new(error)))
            })?;
        if !target.is_some_and(|target| target.is_active()) {
            return Err(malformed_error(
                "Registry owner transfer target is not an active user in the authenticated tenant",
            ));
        }
        Ok(())
    }

    /// Loads one exact owner-derived publish status projection without querying
    /// registry persistence, deriving lifecycle policy, or copying it into a
    /// server-local snapshot.
    #[tracing::instrument(skip(self, authority), fields(request_id = %request_id), err)]
    pub(crate) async fn publish_request_status_snapshot_for_authority(
        &self,
        request_id: &str,
        authority: &RegistryAuthority,
    ) -> anyhow::Result<Option<ModuleGovernancePublishRequestStatusSnapshot>> {
        let actor = ModuleGovernanceActorContext {
            principal: authority.principal().to_json_value(),
            can_manage_modules: authority.can_manage_modules(),
        };
        self.release_service()
            .publish_request_status_snapshot(request_id, Some(&actor))
            .await
            .map_err(anyhow::Error::new)
    }

    /// Resolves only the owner-managed artifact delivery facts required by the
    /// storage host. It intentionally does not expose a SeaORM request model.
    #[tracing::instrument(skip(self), fields(request_id = %request_id), err)]
    pub async fn publish_artifact_download_snapshot(
        &self,
        request_id: &str,
        authority: &RegistryAuthority,
    ) -> anyhow::Result<Option<ModuleGovernancePublishArtifactDownloadSnapshot>> {
        let actor = ModuleGovernanceActorContext {
            principal: authority.principal().to_json_value(),
            can_manage_modules: authority.can_manage_modules(),
        };
        self.release_service()
            .publish_artifact_download_snapshot(request_id, &actor)
            .await
            .map_err(anyhow::Error::new)
    }

    pub(crate) async fn authorized_publish_request_status_snapshot(
        &self,
        request_id: &str,
        authority: &RegistryAuthority,
        required_permission: RegistryPublishRequestPermission,
        action: &str,
    ) -> anyhow::Result<ModuleGovernancePublishRequestStatusSnapshot> {
        let snapshot = self
            .publish_request_status_snapshot_for_authority(request_id, authority)
            .await?
            .ok_or_else(|| {
                not_found_error(format!(
                    "Registry publish request '{request_id}' was not found"
                ))
            })?;
        let permitted = match required_permission {
            RegistryPublishRequestPermission::Manage => snapshot.authorization.can_manage,
            RegistryPublishRequestPermission::Review => snapshot.authorization.can_review,
        };
        if permitted {
            return Ok(snapshot);
        }

        let requirement = match required_permission {
            RegistryPublishRequestPermission::Manage => {
                "management actions require either MODULES_MANAGE, the current persisted owner binding, or (before owner binding exists) the original requester identity"
            }
            RegistryPublishRequestPermission::Review => {
                "review actions require either MODULES_MANAGE or the current persisted owner binding"
            }
        };
        Err(forbidden_error(format!(
            "Principal '{}' is not allowed to {} registry publish request '{}' for slug '{}'; {requirement}",
            authority_actor(authority),
            action,
            snapshot.request.id,
            snapshot.request.slug
        )))
    }
}

fn catalog_entry_for_owner_projection(
    module: &CatalogManifestModule,
) -> rustok_modules::ModuleMarketplaceEntry {
    rustok_modules::ModuleMarketplaceEntry {
        slug: module.slug.clone(),
        name: module.name.clone().unwrap_or_default(),
        latest_version: module.version.clone().unwrap_or_default(),
        description: module.description.clone().unwrap_or_default(),
        source: module.source.clone(),
        kind: if module.required { "core" } else { "optional" }.to_string(),
        category: module.category.clone().unwrap_or_default(),
        tags: module.tags.clone(),
        icon_url: module.icon_url.clone(),
        banner_url: module.banner_url.clone(),
        screenshots: module.screenshots.clone(),
        crate_name: module.crate_name.clone(),
        dependencies: module.depends_on.clone(),
        ownership: module.ownership.clone(),
        trust_level: module.trust_level.clone(),
        rustok_min_version: module.rustok_min_version.clone(),
        rustok_max_version: module.rustok_max_version.clone(),
        publisher: module.publisher.clone(),
        checksum_sha256: module.checksum_sha256.clone(),
        signature_present: module.signature.is_some(),
        versions: module
            .versions
            .iter()
            .map(|version| rustok_modules::ModuleMarketplaceVersion {
                version: version.version.clone(),
                changelog: version.changelog.clone(),
                yanked: version.yanked,
                published_at: version.published_at.clone(),
                checksum_sha256: version.checksum_sha256.clone(),
                signature_present: version.signature.is_some(),
                artifact: version.artifact.clone(),
            })
            .collect(),
        has_admin_ui: module.has_admin_ui,
        has_storefront_ui: module.has_storefront_ui,
        ui_classification: module.ui_classification.clone(),
        registry_lifecycle: None,
        compatible: true,
        recommended_admin_surfaces: module.recommended_admin_surfaces.clone(),
        showcase_admin_surfaces: module.showcase_admin_surfaces.clone(),
        settings_schema: module
            .settings_schema
            .iter()
            .map(|(key, spec)| (key.clone(), spec.clone().into()))
            .collect(),
        installed: false,
        installed_version: None,
        update_available: false,
    }
}
