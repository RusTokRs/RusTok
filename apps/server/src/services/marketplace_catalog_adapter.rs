use std::{
    collections::{BTreeMap, HashSet},
    sync::Arc,
};

use async_trait::async_trait;
use rustok_api::{
    MarketplaceModule, MarketplaceModuleVersion, MarketplaceRegistryFreshness,
    MarketplaceRegistryStatus, ModuleSettingField, RegistryAutomatedCheckLifecycle,
    RegistryFollowUpGateLifecycle, RegistryGovernanceActionLifecycle,
    RegistryGovernanceEventLifecycle, RegistryGovernanceEventPayloadLifecycle,
    RegistryModerationPolicyLifecycle, RegistryModuleLifecycle, RegistryOwnerLifecycle,
    RegistryOwnerTransitionLifecycle, RegistryPublishRequestLifecycle, RegistryReleaseLifecycle,
    RegistryValidationStageLifecycle,
};
use rustok_core::ModuleRegistry;
use rustok_modules::{
    MODULE_MARKETPLACE_MAX_LIMIT, ModuleMarketplaceCatalog, ModuleMarketplaceEntry,
    ModuleMarketplaceError, ModuleMarketplaceQuery,
    ModuleMarketplaceVersion as OwnerMarketplaceModuleVersion, normalize_module_marketplace_slug,
};
use sea_orm::DatabaseConnection;
use semver::{Version, VersionReq};

use crate::modules::{CatalogManifestModule, ManifestManager};
use crate::services::marketplace_catalog::{
    CatalogTextSearch, MarketplaceCatalogQuery, MarketplaceCatalogService,
    MarketplaceProviderHealthStatus, MarketplaceRegistryLocale, marketplace_catalog_from_context,
};
use crate::services::platform_composition::PlatformCompositionService;
use crate::services::registry_principal::RegistryPrincipalRef;
use crate::services::server_runtime_context::ServerRuntimeContext;

#[derive(Clone)]
pub struct ServerMarketplaceCatalog {
    db: DatabaseConnection,
    catalog: Arc<MarketplaceCatalogService>,
    registry: ModuleRegistry,
}

impl ServerMarketplaceCatalog {
    pub fn new(runtime: ServerRuntimeContext, registry: ModuleRegistry) -> Self {
        // Bootstrap publishes this adapter into the same runtime registry.
        // Keep its selected provider chain and DB, not the owning context.
        Self {
            db: runtime.db_clone(),
            catalog: marketplace_catalog_from_context(&runtime),
            registry,
        }
    }

    async fn projected_entries(
        &self,
        query: &ModuleMarketplaceQuery,
    ) -> Result<Vec<ModuleMarketplaceEntry>, ModuleMarketplaceError> {
        let manifest = PlatformCompositionService::active_manifest(&self.db)
            .await
            .map_err(|_| ModuleMarketplaceError::Unavailable)?;
        let provider_query = MarketplaceCatalogQuery {
            search: query.search.clone(),
            category: query.category.clone(),
            tag: query.tag.clone(),
            registry_locale: MarketplaceRegistryLocale::new(
                query.preferred_locale.as_deref(),
                query.fallback_locale.as_deref(),
            ),
        };
        project_entries(
            &self.db,
            &self.catalog,
            &manifest,
            &self.registry,
            &provider_query,
            query.preferred_locale.as_deref(),
            query.fallback_locale.as_deref(),
        )
        .await
    }
}

async fn project_entries(
    db: &DatabaseConnection,
    catalog: &MarketplaceCatalogService,
    manifest: &crate::modules::ModulesManifest,
    registry: &ModuleRegistry,
    query: &MarketplaceCatalogQuery,
    preferred_locale: Option<&str>,
    fallback_locale: Option<&str>,
) -> Result<Vec<ModuleMarketplaceEntry>, ModuleMarketplaceError> {
    let installed = ManifestManager::installed_modules(manifest);
    let candidates = catalog
        .list_candidates(manifest, registry, query)
        .await
        .map_err(|_| ModuleMarketplaceError::Unavailable)?;
    let search = CatalogTextSearch::new(query.search.as_deref());
    let mut local_slugs = HashSet::new();
    let mut entries = Vec::with_capacity(candidates.len());
    for candidate in candidates {
        if search.is_active() && candidate.local_manifest {
            local_slugs.insert(candidate.module.slug.clone());
        }
        entries.push(map_catalog_entry(candidate.module, registry, &installed)?);
    }
    let mut projected = rustok_modules::ModuleControlPlane::new(db.clone())
        .publication()
        .apply_marketplace_projection(entries, preferred_locale, fallback_locale)
        .await
        .map_err(|_| ModuleMarketplaceError::Unavailable)?;
    // The local term must match the text this caller will see. Remote providers
    // retain their own search semantics and already received the original term.
    projected.retain(|entry| {
        !local_slugs.contains(&entry.slug)
            || search.matches(&entry.slug, Some(&entry.name), Some(&entry.description))
    });
    Ok(projected)
}

#[async_trait]
impl ModuleMarketplaceCatalog for ServerMarketplaceCatalog {
    async fn list(
        &self,
        query: ModuleMarketplaceQuery,
    ) -> Result<Vec<MarketplaceModule>, ModuleMarketplaceError> {
        let modules = self.projected_entries(&query).await?;
        let source = normalized_filter(query.source.as_deref());
        let trust_level = normalized_filter(query.trust_level.as_deref());
        let limit = query.limit.clamp(1, MODULE_MARKETPLACE_MAX_LIMIT) as usize;
        let mut entries = Vec::new();
        for entry in modules {
            if entry.kind != "optional"
                || (query.only_compatible && !entry.compatible && !entry.installed)
                || (query.installed_only && !entry.installed)
                || source
                    .as_ref()
                    .is_some_and(|value| !entry.source.eq_ignore_ascii_case(value))
                || trust_level
                    .as_ref()
                    .is_some_and(|value| !entry.trust_level.eq_ignore_ascii_case(value))
            {
                continue;
            }
            entries.push(entry);
            if entries.len() == limit {
                break;
            }
        }
        entries.into_iter().map(map_marketplace_entry).collect()
    }

    async fn get(
        &self,
        slug: &str,
        viewer: Option<rustok_modules::ModuleMarketplaceViewer<'_>>,
        preferred_locale: Option<String>,
        fallback_locale: Option<String>,
    ) -> Result<Option<MarketplaceModule>, ModuleMarketplaceError> {
        let slug =
            normalize_module_marketplace_slug(slug).ok_or(ModuleMarketplaceError::InvalidQuery)?;
        let manifest = PlatformCompositionService::active_manifest(&self.db)
            .await
            .map_err(|_| ModuleMarketplaceError::Unavailable)?;
        let installed = ManifestManager::installed_modules(&manifest);
        let provider_query = MarketplaceCatalogQuery {
            registry_locale: MarketplaceRegistryLocale::new(
                preferred_locale.as_deref(),
                fallback_locale.as_deref(),
            ),
            ..Default::default()
        };
        let Some(module) = self
            .catalog
            .get_module(&manifest, &self.registry, &provider_query, &slug)
            .await
            .map_err(|_| ModuleMarketplaceError::Unavailable)?
        else {
            return Ok(None);
        };
        let entry = map_catalog_entry(module, &self.registry, &installed)?;
        if entry.kind != "optional" {
            return Ok(None);
        }
        let authority = match viewer.as_ref() {
            Some(viewer) => {
                crate::services::registry_principal::live_registry_read_authority(&self.db, viewer)
                    .await
            }
            None => None,
        };
        let actor =
            authority
                .as_ref()
                .map(|authority| rustok_modules::ModuleGovernanceActorContext {
                    principal: authority.principal().to_json_value(),
                    can_manage_modules: authority.can_manage_modules(),
                });
        let mut entry = rustok_modules::ModuleControlPlane::new(self.db.clone())
            .publication()
            .apply_marketplace_detail_projection(
                entry,
                preferred_locale.as_deref(),
                fallback_locale.as_deref(),
                actor.as_ref(),
            )
            .await
            .map_err(|_| ModuleMarketplaceError::Unavailable)?;
        // Scope invalidation/expiry while the owner read was in flight must
        // not disclose private state. Metadata remains independent.
        if entry.registry_lifecycle.is_some()
            && !viewer.as_ref().is_some_and(|viewer| {
                crate::services::rbac_request_scope::current_direct_user_identity()
                    == Some((viewer.tenant_id, viewer.user_id))
            })
        {
            entry.registry_lifecycle = None;
        }
        map_marketplace_entry(entry).map(Some)
    }

    fn registry_freshness(&self) -> Vec<MarketplaceRegistryFreshness> {
        self.catalog
            .remote_provider_health()
            .filter_map(map_registry_freshness)
            .collect()
    }
}

/// Maps one owner-private marketplace entry to the browser-safe contract once,
/// before GraphQL or native Admin obtains it.
fn map_marketplace_entry(
    entry: ModuleMarketplaceEntry,
) -> Result<MarketplaceModule, ModuleMarketplaceError> {
    let settings_schema = map_setting_fields(&entry.slug, entry.settings_schema)?;
    Ok(MarketplaceModule {
        slug: entry.slug,
        name: entry.name,
        latest_version: entry.latest_version,
        description: entry.description,
        source: entry.source,
        kind: entry.kind,
        category: entry.category,
        tags: entry.tags,
        icon_url: entry.icon_url,
        banner_url: entry.banner_url,
        screenshots: entry.screenshots,
        crate_name: entry.crate_name,
        dependencies: entry.dependencies,
        ownership: entry.ownership,
        trust_level: entry.trust_level,
        rustok_min_version: entry.rustok_min_version,
        rustok_max_version: entry.rustok_max_version,
        publisher: entry.publisher,
        checksum_sha256: entry.checksum_sha256,
        signature_present: entry.signature_present,
        versions: entry
            .versions
            .into_iter()
            .map(|version| MarketplaceModuleVersion {
                version: version.version,
                changelog: version.changelog,
                yanked: version.yanked,
                published_at: version.published_at,
                checksum_sha256: version.checksum_sha256,
                signature_present: version.signature_present,
            })
            .collect(),
        has_admin_ui: entry.has_admin_ui,
        has_storefront_ui: entry.has_storefront_ui,
        ui_classification: entry.ui_classification,
        registry_lifecycle: entry
            .registry_lifecycle
            .map(map_registry_lifecycle)
            .transpose()?,
        compatible: entry.compatible,
        recommended_admin_surfaces: entry.recommended_admin_surfaces,
        showcase_admin_surfaces: entry.showcase_admin_surfaces,
        settings_schema,
        installed: entry.installed,
        installed_version: entry.installed_version,
        update_available: entry.update_available,
    })
}

fn map_registry_lifecycle(
    snapshot: rustok_modules::ModuleGovernanceLifecycleSnapshot,
) -> Result<RegistryModuleLifecycle, ModuleMarketplaceError> {
    Ok(RegistryModuleLifecycle {
        moderation_policy: RegistryModerationPolicyLifecycle {
            mode: snapshot.moderation_policy.mode,
            live_publish_supported: snapshot.moderation_policy.live_publish_supported,
            live_governance_supported: snapshot.moderation_policy.live_governance_supported,
            manual_review_required: snapshot.moderation_policy.manual_review_required,
            restriction_reason_code: snapshot.moderation_policy.restriction_reason_code,
            restriction_reason: snapshot.moderation_policy.restriction_reason,
        },
        owner_binding: snapshot
            .owner_binding
            .map(|owner| {
                Ok::<_, ModuleMarketplaceError>(RegistryOwnerLifecycle {
                    revision: owner.revision,
                    owner: principal_label(&owner.owner_principal)?,
                    bound_by: principal_label(&owner.bound_by_principal)?,
                    bound_at: owner.bound_at,
                    updated_at: owner.updated_at,
                })
            })
            .transpose()?,
        latest_request: snapshot
            .latest_request
            .map(|request| {
                Ok::<_, ModuleMarketplaceError>(RegistryPublishRequestLifecycle {
                    id: request.id,
                    revision: request.revision,
                    status: request.status,
                    requested_by: principal_label(&request.requested_by_principal)?,
                    publisher: optional_principal_label(request.publisher_principal.as_ref())?,
                    approved_by: optional_principal_label(request.approved_by_principal.as_ref())?,
                    rejected_by: optional_principal_label(request.rejected_by_principal.as_ref())?,
                    rejection_reason: request.rejection_reason,
                    changes_requested_by: optional_principal_label(
                        request.changes_requested_by_principal.as_ref(),
                    )?,
                    changes_requested_reason: request.changes_requested_reason,
                    changes_requested_reason_code: request.changes_requested_reason_code,
                    changes_requested_at: request.changes_requested_at,
                    held_by: optional_principal_label(request.held_by_principal.as_ref())?,
                    held_reason: request.held_reason,
                    held_reason_code: request.held_reason_code,
                    held_at: request.held_at,
                    held_from_status: request.held_from_status,
                    warnings: request.warnings,
                    errors: request.errors,
                    created_at: request.created_at,
                    updated_at: request.updated_at,
                    published_at: request.published_at,
                })
            })
            .transpose()?,
        latest_release: snapshot
            .latest_release
            .map(|release| {
                Ok::<_, ModuleMarketplaceError>(RegistryReleaseLifecycle {
                    revision: release.revision,
                    version: release.version,
                    status: release.status,
                    publisher: principal_label(&release.publisher_principal)?,
                    checksum_sha256: release.checksum_sha256,
                    published_at: release.published_at,
                    yanked_reason: release.yanked_reason,
                    yanked_by: optional_principal_label(release.yanked_by_principal.as_ref())?,
                    yanked_at: release.yanked_at,
                })
            })
            .transpose()?,
        recent_events: snapshot
            .recent_events
            .into_iter()
            .map(|event| {
                Ok::<_, ModuleMarketplaceError>(RegistryGovernanceEventLifecycle {
                    id: event.id,
                    event_type: event.event_type,
                    actor: principal_label(&event.actor_principal)?,
                    publisher: optional_principal_label(event.publisher_principal.as_ref())?,
                    payload: map_registry_event_payload(event.payload)?,
                    created_at: event.created_at,
                })
            })
            .collect::<Result<Vec<_>, ModuleMarketplaceError>>()?,
        follow_up_gates: snapshot
            .follow_up_gates
            .into_iter()
            .map(map_registry_follow_up_gate)
            .collect(),
        validation_stages: snapshot
            .validation_stages
            .into_iter()
            .map(map_registry_validation_stage)
            .collect(),
        governance_actions: snapshot
            .governance_actions
            .into_iter()
            .map(map_registry_governance_action)
            .collect(),
    })
}

fn map_registry_event_payload(
    payload: rustok_modules::ModuleGovernanceEventPayload,
) -> Result<RegistryGovernanceEventPayloadLifecycle, ModuleMarketplaceError> {
    Ok(RegistryGovernanceEventPayloadLifecycle {
        reason: payload.reason,
        reason_code: payload.reason_code,
        detail: payload.detail,
        version: payload.version,
        stage_key: payload.stage_key,
        attempt_number: payload.attempt_number,
        owner_transition: payload
            .owner_transition
            .map(|transition| {
                Ok::<_, ModuleMarketplaceError>(RegistryOwnerTransitionLifecycle {
                    previous_owner: optional_principal_label(
                        transition.previous_owner_principal.as_ref(),
                    )?,
                    new_owner: optional_principal_label(transition.new_owner_principal.as_ref())?,
                    bound_by: optional_principal_label(transition.bound_by_principal.as_ref())?,
                })
            })
            .transpose()?,
        warnings: payload.warnings,
        errors: payload.errors,
        mode: payload.mode,
        automated_checks: payload
            .automated_checks
            .into_iter()
            .map(|check| RegistryAutomatedCheckLifecycle {
                key: check.key,
                status: check.status,
                detail: check.detail,
            })
            .collect(),
    })
}

pub(crate) fn map_registry_follow_up_gate(
    gate: rustok_modules::ModuleGovernanceGateSnapshot,
) -> RegistryFollowUpGateLifecycle {
    RegistryFollowUpGateLifecycle {
        key: gate.key,
        status: gate.status,
        detail: gate.detail,
        updated_at: gate.updated_at,
    }
}

pub(crate) fn map_registry_validation_stage(
    stage: rustok_modules::ModuleGovernanceValidationStageSnapshot,
) -> RegistryValidationStageLifecycle {
    RegistryValidationStageLifecycle {
        key: stage.key,
        status: stage.status,
        detail: stage.detail,
        attempt_number: stage.attempt_number,
        updated_at: stage.updated_at,
        started_at: stage.started_at,
        finished_at: stage.finished_at,
        execution_mode: stage.execution_mode,
        runnable: stage.runnable,
        requires_manual_confirmation: stage.requires_manual_confirmation,
        allowed_terminal_reason_codes: stage.allowed_terminal_reason_codes,
        suggested_pass_reason_code: stage.suggested_pass_reason_code,
        suggested_failure_reason_code: stage.suggested_failure_reason_code,
        suggested_blocked_reason_code: stage.suggested_blocked_reason_code,
    }
}

pub(crate) fn map_registry_governance_action(
    action: rustok_modules::ModuleGovernanceAction,
) -> RegistryGovernanceActionLifecycle {
    RegistryGovernanceActionLifecycle {
        key: action.key,
        reason_required: action.reason_required,
        reason_code_required: action.reason_code_required,
        reason_codes: action.reason_codes,
        destructive: action.destructive,
    }
}

#[cfg(test)]
#[test]
fn validation_stage_mapping_preserves_execution_policy() {
    let stage =
        map_registry_validation_stage(rustok_modules::ModuleGovernanceValidationStageSnapshot {
            key: "artifact_scan".to_string(),
            status: "queued".to_string(),
            detail: "Awaiting the remote runner".to_string(),
            attempt_number: 3,
            updated_at: "2026-09-09T10:00:00Z".to_string(),
            started_at: Some("2026-09-09T09:55:00Z".to_string()),
            finished_at: None,
            execution_mode: "remote".to_string(),
            runnable: true,
            requires_manual_confirmation: true,
            allowed_terminal_reason_codes: vec!["malware".to_string()],
            suggested_pass_reason_code: Some("verified".to_string()),
            suggested_failure_reason_code: Some("malware".to_string()),
            suggested_blocked_reason_code: Some("runner_unavailable".to_string()),
        });

    assert_eq!(stage.execution_mode, "remote");
    assert!(stage.runnable);
    assert!(stage.requires_manual_confirmation);
    assert_eq!(stage.allowed_terminal_reason_codes, ["malware"]);
    assert_eq!(
        stage.suggested_pass_reason_code.as_deref(),
        Some("verified")
    );
    assert_eq!(
        stage.suggested_failure_reason_code.as_deref(),
        Some("malware")
    );
    assert_eq!(
        stage.suggested_blocked_reason_code.as_deref(),
        Some("runner_unavailable")
    );
}

#[cfg(test)]
#[test]
fn principal_projection_rejects_legacy_string_payloads() {
    assert!(principal_label(&serde_json::json!("user:legacy")).is_err());
}

#[cfg(test)]
#[test]
fn governance_event_payload_mapping_preserves_automated_checks() {
    let payload = map_registry_event_payload(rustok_modules::ModuleGovernanceEventPayload {
        automated_checks: vec![rustok_modules::ModuleGovernanceAutomatedCheck {
            key: "artifact_contract".to_string(),
            status: "passed".to_string(),
            detail: Some("Artifact contract validation passed.".to_string()),
        }],
        ..Default::default()
    })
    .expect("principal-free payload should map");

    assert_eq!(payload.automated_checks.len(), 1);
    assert_eq!(payload.automated_checks[0].key, "artifact_contract");
    assert_eq!(payload.automated_checks[0].status, "passed");
    assert_eq!(
        payload.automated_checks[0].detail.as_deref(),
        Some("Artifact contract validation passed.")
    );
}

fn principal_label(value: &serde_json::Value) -> Result<String, ModuleMarketplaceError> {
    RegistryPrincipalRef::from_json_value(value)
        .map(|principal| principal.label().to_string())
        .map_err(|_| ModuleMarketplaceError::InvalidContract)
}

fn optional_principal_label(
    value: Option<&serde_json::Value>,
) -> Result<Option<String>, ModuleMarketplaceError> {
    value.map(principal_label).transpose()
}

fn map_setting_fields(
    module_slug: &str,
    schema: BTreeMap<String, rustok_settings::ModuleSettingSpec>,
) -> Result<Vec<ModuleSettingField>, ModuleMarketplaceError> {
    schema
        .into_iter()
        .map(|(key, spec)| {
            let object_keys = if spec.properties.is_empty() {
                spec.object_keys.clone()
            } else {
                spec.properties.keys().cloned().collect()
            };
            let item_type = spec
                .items
                .as_deref()
                .map(|item| item.value_type.trim().to_string())
                .filter(|value| !value.is_empty())
                .or(spec.item_type.clone());
            let mut shape = serde_json::Map::new();
            if !spec.properties.is_empty() {
                shape.insert(
                    "properties".to_string(),
                    serde_json::to_value(&spec.properties)
                        .map_err(|_| ModuleMarketplaceError::InvalidContract)?,
                );
            }
            if let Some(items) = spec.items.as_deref() {
                shape.insert(
                    "items".to_string(),
                    serde_json::to_value(items)
                        .map_err(|_| ModuleMarketplaceError::InvalidContract)?,
                );
            }
            let required_modules =
                crate::services::static_module_settings_admin::required_modules_for_setting(
                    module_slug,
                    &key,
                )
                .iter()
                .map(|slug| (*slug).to_owned())
                .collect();
            Ok(ModuleSettingField {
                key,
                required_modules,
                value_type: spec.value_type,
                required: spec.required,
                default_value: spec.default,
                description: spec.description,
                min: spec.min,
                max: spec.max,
                options: spec.options,
                object_keys,
                item_type,
                shape: (!shape.is_empty()).then_some(serde_json::Value::Object(shape)),
            })
        })
        .collect()
}

fn map_registry_freshness(
    snapshot: crate::services::marketplace_catalog::MarketplaceProviderHealthSnapshot,
) -> Option<MarketplaceRegistryFreshness> {
    let status = match snapshot.status {
        MarketplaceProviderHealthStatus::Ready => MarketplaceRegistryStatus::Ready,
        MarketplaceProviderHealthStatus::Degraded => MarketplaceRegistryStatus::Degraded,
        MarketplaceProviderHealthStatus::Unknown => MarketplaceRegistryStatus::Unknown,
        MarketplaceProviderHealthStatus::Disabled => return None,
    };
    Some(MarketplaceRegistryFreshness {
        registry_id: snapshot.provider,
        status,
        last_success_unix_ms: snapshot.last_success_unix_ms,
        consecutive_failures: snapshot.consecutive_failures,
    })
}

fn map_catalog_entry(
    entry: CatalogManifestModule,
    registry: &ModuleRegistry,
    installed_modules: &[crate::modules::InstalledManifestModule],
) -> Result<ModuleMarketplaceEntry, ModuleMarketplaceError> {
    let catalog_version_fallback = entry
        .versions
        .first()
        .map(|version| version.version.clone());
    let compatible = is_compatible(&entry);
    let signature_present = entry.signature.is_some();
    let runtime_module = registry.get(&entry.slug);
    let installed_module = installed_modules
        .iter()
        .find(|module| module.slug == entry.slug);
    let latest_version = runtime_module
        .map(|module| module.version().to_string())
        .or_else(|| entry.version.clone())
        .or(catalog_version_fallback)
        .unwrap_or_else(|| "workspace".to_string());
    let installed_version = installed_module.and_then(|module| module.version.clone());
    let dependencies = runtime_module
        .map(|module| {
            module
                .dependencies()
                .iter()
                .map(|dependency| dependency.to_string())
                .collect::<Vec<_>>()
        })
        .unwrap_or_else(|| entry.depends_on.clone());
    let versions = if entry.versions.is_empty() {
        vec![OwnerMarketplaceModuleVersion {
            version: latest_version.clone(),
            changelog: None,
            yanked: false,
            published_at: None,
            checksum_sha256: entry.checksum_sha256.clone(),
            signature_present,
            artifact: None,
        }]
    } else {
        entry
            .versions
            .iter()
            .map(|version| OwnerMarketplaceModuleVersion {
                version: version.version.clone(),
                changelog: version.changelog.clone(),
                yanked: version.yanked,
                published_at: version.published_at.clone(),
                checksum_sha256: version.checksum_sha256.clone(),
                signature_present: version.signature.is_some(),
                artifact: version.artifact.clone(),
            })
            .collect()
    };
    let settings_schema = entry
        .settings_schema
        .into_iter()
        .map(|(key, spec)| (key, spec.into()))
        .collect();

    Ok(ModuleMarketplaceEntry {
        slug: entry.slug.clone(),
        name: entry
            .name
            .or_else(|| runtime_module.map(|module| module.name().to_string()))
            .unwrap_or_else(|| humanize_slug(&entry.slug)),
        latest_version: latest_version.clone(),
        description: entry
            .description
            .or_else(|| runtime_module.map(|module| module.description().to_string()))
            .unwrap_or_else(|| {
                format!(
                    "{} module from {} source",
                    humanize_slug(&entry.slug),
                    entry.source
                )
            }),
        source: entry.source,
        kind: if entry.required || registry.is_core(&entry.slug) {
            "core".to_string()
        } else {
            "optional".to_string()
        },
        category: entry
            .category
            .unwrap_or_else(|| fallback_category(&entry.slug).to_string()),
        tags: entry.tags,
        icon_url: entry.icon_url,
        banner_url: entry.banner_url,
        screenshots: entry.screenshots,
        crate_name: entry.crate_name,
        dependencies,
        ownership: entry.ownership,
        trust_level: entry.trust_level,
        rustok_min_version: entry.rustok_min_version,
        rustok_max_version: entry.rustok_max_version,
        publisher: entry.publisher,
        checksum_sha256: entry.checksum_sha256,
        signature_present,
        versions,
        has_admin_ui: entry.has_admin_ui,
        has_storefront_ui: entry.has_storefront_ui,
        ui_classification: entry.ui_classification,
        registry_lifecycle: None,
        compatible,
        recommended_admin_surfaces: entry.recommended_admin_surfaces,
        showcase_admin_surfaces: entry.showcase_admin_surfaces,
        settings_schema,
        installed: installed_module.is_some(),
        installed_version: installed_version.clone(),
        update_available: installed_version
            .as_ref()
            .is_some_and(|version| version != &latest_version),
    })
}

fn normalized_filter(value: Option<&str>) -> Option<String> {
    value
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_ascii_lowercase)
}

fn is_compatible(entry: &CatalogManifestModule) -> bool {
    let Ok(platform_version) = Version::parse(env!("CARGO_PKG_VERSION")) else {
        return false;
    };
    let min_ok = entry
        .rustok_min_version
        .as_deref()
        .and_then(|raw| VersionReq::parse(&normalize_version_req(raw, false)).ok())
        .is_none_or(|req| req.matches(&platform_version));
    let max_ok = entry
        .rustok_max_version
        .as_deref()
        .and_then(|raw| VersionReq::parse(&normalize_version_req(raw, true)).ok())
        .is_none_or(|req| req.matches(&platform_version));
    min_ok && max_ok
}

fn normalize_version_req(value: &str, is_max: bool) -> String {
    let wildcard = value.trim().replace(".x", ".*").replace(".X", ".*");
    let has_operator = wildcard.contains('<')
        || wildcard.contains('>')
        || wildcard.contains('=')
        || wildcard.contains('~')
        || wildcard.contains('^')
        || wildcard.contains('*')
        || wildcard.contains(',');
    if has_operator {
        wildcard
    } else if is_max {
        format!("<= {wildcard}")
    } else {
        format!(">= {wildcard}")
    }
}

fn humanize_slug(slug: &str) -> String {
    slug.split('-')
        .map(|part| {
            let mut chars = part.chars();
            chars
                .next()
                .map(|first| first.to_uppercase().collect::<String>() + chars.as_str())
                .unwrap_or_default()
        })
        .collect::<Vec<_>>()
        .join(" ")
}

fn fallback_category(slug: &str) -> &'static str {
    match slug {
        "content" | "blog" | "forum" | "pages" => "content",
        "commerce" | "pricing" | "product" | "inventory" => "commerce",
        "tenant" | "rbac" | "index" | "outbox" => "platform",
        _ => "extensions",
    }
}

#[cfg(test)]
pub(crate) use tests::{assert_release_localized_marketplace_search, localized_release_fixture};

#[cfg(test)]
mod tests {
    use super::*;
    use crate::services::marketplace_catalog::MarketplaceProviderHealthSnapshot;

    use crate::modules::ModulesManifest;
    use crate::services::marketplace_catalog::{MarketplaceCatalogProvider, catalog_test_module};
    use sea_orm::{ConnectionTrait, Database, DbBackend, Statement};
    use serde_json::json;

    #[test]
    fn settings_baseline_projects_package_shapes_and_dependencies() {
        for (slug, raw) in [
            (
                "blog",
                include_str!("../../../../crates/modules/rustok-blog/rustok-module.toml"),
            ),
            (
                "forum",
                include_str!("../../../../crates/modules/rustok-forum/rustok-module.toml"),
            ),
            (
                "seo",
                include_str!("../../../../crates/modules/rustok-seo/rustok-module.toml"),
            ),
        ] {
            let package: crate::modules::manifest::ModulePackageManifest =
                toml::from_str(raw).unwrap();
            let schema = package.settings;
            let fields = map_setting_fields(slug, schema.clone().into_iter().collect()).unwrap();
            assert_eq!(fields.len(), schema.len());
            for field in fields {
                let spec = &schema[&field.key];
                assert_eq!(field.default_value, spec.default);
                assert_eq!(field.options, spec.options);
                assert_eq!(field.min, spec.min);
                assert_eq!(field.max, spec.max);
                if !spec.properties.is_empty() {
                    assert_eq!(field.shape.unwrap()["properties"], json!(spec.properties));
                }
                if slug == "blog" && field.key == "storefront_home_page_id" {
                    assert_eq!(field.required_modules, ["pages", "blog"]);
                }
            }
        }
    }

    struct CatalogSearchProvider {
        local: bool,
    }

    #[async_trait]
    impl MarketplaceCatalogProvider for CatalogSearchProvider {
        fn provider_key(&self) -> &str {
            if self.local {
                "local-manifest"
            } else {
                "example-registry"
            }
        }

        fn is_local_manifest(&self) -> bool {
            self.local
        }

        async fn list_modules(
            &self,
            _manifest: &ModulesManifest,
            _registry: &ModuleRegistry,
            query: &MarketplaceCatalogQuery,
        ) -> anyhow::Result<Vec<CatalogManifestModule>> {
            if self.local {
                assert!(query.search.is_none());
                let mut module = catalog_test_module("editor_tools", "path", "editor-tools");
                module.name = Some("Manifest only name".into());
                return Ok(vec![module]);
            }

            // Model a registry with its own search aliases and a same-slug entry.
            // Neither should override local authority or cause a second local match.
            if query.search.as_deref() == Some("  жУРНАЛ  ") {
                Ok(vec![
                    catalog_test_module("editor_tools", "registry", "remote-editor-tools"),
                    catalog_test_module("remote_alias", "registry", "remote-alias"),
                ])
            } else {
                Ok(Vec::new())
            }
        }
    }

    pub(crate) async fn localized_release_fixture(slug: &str) -> DatabaseConnection {
        let db = Database::connect("sqlite::memory:").await.unwrap();
        for sql in [
            "CREATE TABLE registry_module_releases (id TEXT PRIMARY KEY, request_id TEXT, artifact_origin TEXT, slug TEXT, version TEXT, status TEXT, publisher_principal TEXT, checksum_sha256 TEXT, default_locale TEXT, published_at TEXT)",
            "CREATE TABLE registry_module_release_artifacts (release_id TEXT PRIMARY KEY, request_id TEXT, artifact TEXT, descriptor TEXT, lineage TEXT)",
            "CREATE TABLE registry_publish_platform_admissions (request_id TEXT PRIMARY KEY, media_type TEXT, registry_id TEXT, repository TEXT, manifest_digest TEXT, payload_digest TEXT, descriptor_digest TEXT, descriptor TEXT, runtime_kind TEXT, admission_digest TEXT)",
            "CREATE TABLE registry_module_release_translations (release_id TEXT, locale TEXT, name TEXT, description TEXT, PRIMARY KEY (release_id, locale))",
            "INSERT INTO registry_module_release_translations VALUES ('release-1', 'ru', 'Журнал редактора', 'Управление публикациями и черновиками'), ('release-1', 'en', 'Editorial console', 'Published fallback description')",
        ] {
            db.execute_raw(Statement::from_string(DbBackend::Sqlite, sql))
                .await
                .unwrap();
        }
        db.execute_raw(Statement::from_sql_and_values(
            DbBackend::Sqlite,
            "INSERT INTO registry_module_releases VALUES ('release-1', 'request-1', 'alloy_authored', ?, '1.0.0', 'active', '{\"subject\":\"publisher\"}', NULL, 'en', '2026-01-01 00:00:00')",
            vec![slug.to_owned().into()],
        ))
        .await
        .unwrap();
        let digest = format!("sha256:{}", "a".repeat(64));
        let descriptor: rustok_modules::ModuleArtifactDescriptor = serde_json::from_value(json!({
            "schema_version": rustok_modules::MODULE_ARTIFACT_DESCRIPTOR_SCHEMA_VERSION,
            "slug": slug,
            "version": "1.0.0",
            "payload_kind": "rhai",
            "module_kind": "optional",
            "runtime_abi": "rustok:module/runtime@1",
            "platform_compatibility": "^0.1",
            "artifact_digest": digest,
            "entrypoint": "main",
        }))
        .unwrap();
        let evidence = ["author_signature", "sbom", "provenance", "platform_admission", "marketplace_approval"]
            .map(|kind| json!({"kind": kind, "reference": format!("evidence://{slug}/{kind}"), "digest": digest}));
        let artifact = json!({
            "registry_id": "local",
            "repository": format!("modules/{slug}"),
            "origin": "alloy_authored",
            "runtime_kind": "rhai",
            "oci_manifest_digest": format!("sha256:{}", "b".repeat(64)),
            "descriptor_digest": rustok_modules::canonical_artifact_descriptor_digest(&descriptor),
            "payload_digest": digest,
            "source_reference": "alloy://tenant/script/1",
            "source_digest": digest,
            "evidence": evidence,
        });
        let lineage =
            json!({"origin": "marketplace", "source_digest": digest, "parent_release": null});
        // The owner requires the published release, immutable descriptor and
        // platform admission to agree. Model valid owner evidence rather than
        // bypassing publication validation to exercise localization.
        descriptor.validate().unwrap();
        let artifact_fact = |key: &str| artifact[key].as_str().unwrap().to_owned();
        let descriptor_json = serde_json::to_string(&descriptor).unwrap();
        db.execute_raw(Statement::from_sql_and_values(
            DbBackend::Sqlite,
            "INSERT INTO registry_publish_platform_admissions
             (request_id, media_type, registry_id, repository, manifest_digest,
              payload_digest, descriptor_digest, descriptor, runtime_kind, admission_digest)
             VALUES ('request-1', ?, ?, ?, ?, ?, ?, ?, 'rhai', ?)",
            vec![
                rustok_modules::MODULE_ARTIFACT_RHAI_SOURCE_MEDIA_TYPE.into(),
                artifact_fact("registry_id").into(),
                artifact_fact("repository").into(),
                artifact_fact("oci_manifest_digest").into(),
                artifact_fact("payload_digest").into(),
                artifact_fact("descriptor_digest").into(),
                descriptor_json.clone().into(),
                digest.trim_start_matches("sha256:").to_string().into(),
            ],
        ))
        .await
        .unwrap();
        db.execute_raw(Statement::from_sql_and_values(
            DbBackend::Sqlite,
            "INSERT INTO registry_module_release_artifacts VALUES ('release-1', 'request-1', ?, ?, ?)",
            vec![artifact.to_string().into(), descriptor_json.into(), lineage.to_string().into()],
        )).await.unwrap();
        db
    }

    pub(crate) async fn assert_release_localized_marketplace_search() {
        let db = localized_release_fixture("editor_tools").await;
        let catalog = MarketplaceCatalogService::new(vec![
            Arc::new(CatalogSearchProvider { local: false }),
            Arc::new(CatalogSearchProvider { local: true }),
        ]);
        let manifest = ModulesManifest::default();
        let registry = ModuleRegistry::new();

        for (locale, term, expected_name, includes_remote) in [
            ("ru-RU", "  жУРНАЛ  ", Some("Журнал редактора"), true),
            ("ru", "ЧЕРНОВИКАМИ", Some("Журнал редактора"), false),
            (
                "fr",
                "fallback description",
                Some("Editorial console"),
                false,
            ),
            ("ru", "EDITOR_TOOLS", Some("Журнал редактора"), false),
            ("ru", "Manifest only name", None, false),
        ] {
            let entries = project_entries(
                &db,
                &catalog,
                &manifest,
                &registry,
                &MarketplaceCatalogQuery {
                    search: Some(term.into()),
                    ..Default::default()
                },
                Some(locale),
                Some("en"),
            )
            .await
            .unwrap();
            let local = entries.iter().find(|entry| entry.slug == "editor_tools");
            assert_eq!(
                local.map(|entry| entry.name.as_str()),
                expected_name,
                "{term}"
            );
            if let Some(local) = local {
                assert_eq!(local.crate_name, "editor-tools");
            }
            assert_eq!(
                entries.iter().any(|entry| entry.slug == "remote_alias"),
                includes_remote
            );
        }

        db.execute_unprepared(
            "UPDATE registry_publish_platform_admissions SET repository = 'wrong/repository'",
        )
        .await
        .unwrap();
        assert!(matches!(
            project_entries(
                &db,
                &catalog,
                &manifest,
                &registry,
                &MarketplaceCatalogQuery::default(),
                Some("ru"),
                Some("en"),
            )
            .await,
            Err(ModuleMarketplaceError::Unavailable)
        ));
    }

    fn snapshot(
        provider: &str,
        status: MarketplaceProviderHealthStatus,
    ) -> MarketplaceProviderHealthSnapshot {
        MarketplaceProviderHealthSnapshot {
            provider: provider.to_string(),
            status,
            last_success_unix_ms: Some(1_725_000_000_000),
            consecutive_failures: 3,
        }
    }

    #[test]
    fn published_marketplace_adapter_reuses_catalog_without_owning_runtime_registry() {
        let runtime = ServerRuntimeContext::new(
            DatabaseConnection::default(),
            crate::common::settings::RustokSettings::default(),
        );
        let marker = Arc::new(());
        let weak = Arc::downgrade(&marker);
        runtime.shared_insert(marker);

        let catalog = marketplace_catalog_from_context(&runtime);
        let adapter = ServerMarketplaceCatalog::new(runtime.clone(), ModuleRegistry::new());
        assert!(Arc::ptr_eq(&adapter.catalog, &catalog));
        runtime.shared_insert(rustok_modules::SharedModuleMarketplaceCatalog(Arc::new(
            adapter,
        )));

        drop(runtime);
        assert!(weak.upgrade().is_none());
    }

    #[test]
    fn registry_projection_uses_configured_identity_and_excludes_disabled_sources() {
        let projected = map_registry_freshness(snapshot(
            "local-manifest",
            MarketplaceProviderHealthStatus::Ready,
        ))
        .expect("a remote registry ID is not a provider type");
        assert_eq!(projected.registry_id, "local-manifest");
        assert!(
            map_registry_freshness(snapshot(
                "disabled",
                MarketplaceProviderHealthStatus::Disabled
            ))
            .is_none()
        );
    }

    #[test]
    fn registry_projection_preserves_bounded_operator_evidence() {
        let projected = map_registry_freshness(snapshot(
            "community.eu",
            MarketplaceProviderHealthStatus::Degraded,
        ))
        .expect("configured registry");

        assert_eq!(projected.registry_id, "community.eu");
        assert_eq!(projected.status, MarketplaceRegistryStatus::Degraded);
        assert_eq!(projected.last_success_unix_ms, Some(1_725_000_000_000));
        assert_eq!(projected.consecutive_failures, 3);
    }
}
