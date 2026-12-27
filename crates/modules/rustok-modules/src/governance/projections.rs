//! Governance service definition, marketplace projections, and lifecycle snapshots.

use sea_orm::{ConnectionTrait, DatabaseConnection, Statement};

use super::helpers::*;
use super::mapping::*;
use super::market_projections::*;
use super::validation_evidence::owner_evidence_pass_exists_sql;
use super::*;
use crate::ControlPlaneInfrastructure;
use crate::marketplace::{
    MODULE_MARKETPLACE_MAX_LIMIT, ModuleMarketplaceEntry, ModuleMarketplaceVersion,
};
use crate::marketplace_content::ModuleMarketplaceContentProjection;

#[derive(Clone)]
pub struct SeaOrmModuleGovernanceService {
    pub(crate) db: DatabaseConnection,
    pub(crate) infrastructure: ControlPlaneInfrastructure,
}

#[derive(Debug)]
pub(crate) struct RegistryMarketplaceReleaseProjection {
    pub(crate) id: String,
    pub(crate) slug: String,
    pub(crate) version: String,
    pub(crate) status: String,
    pub(crate) publisher_principal: serde_json::Value,
    pub(crate) checksum_sha256: Option<String>,
    pub(crate) default_locale: String,
    pub(crate) published_at: String,
}

#[derive(Debug)]
pub(crate) struct RegistryMarketplaceTranslationProjection {
    pub(crate) locale: String,
    pub(crate) name: String,
    pub(crate) description: String,
}

impl SeaOrmModuleGovernanceService {
    pub fn new(db: DatabaseConnection) -> Self {
        Self::with_infrastructure(db, ControlPlaneInfrastructure::default())
    }

    pub fn with_infrastructure(
        db: DatabaseConnection,
        infrastructure: ControlPlaneInfrastructure,
    ) -> Self {
        Self { db, infrastructure }
    }

    /// Projects durable registry releases onto host-supplied marketplace
    /// entries. The host provides only its static catalog facts; release
    /// versions, trusted artifact references, localized metadata, and
    /// publisher identity remain registry-owner reads.
    pub async fn apply_marketplace_projection(
        &self,
        entries: Vec<ModuleMarketplaceEntry>,
        preferred_locale: Option<&str>,
        fallback_locale: Option<&str>,
    ) -> Result<Vec<ModuleMarketplaceEntry>, ModuleGovernanceError> {
        let tx = crate::backend::begin_snapshot_transaction(&self.db)
            .await
            .map_err(store_error)?;
        let projected =
            Self::apply_marketplace_projection_on(&tx, entries, preferred_locale, fallback_locale)
                .await?;
        tx.commit().await.map_err(store_error)?;
        Ok(projected)
    }

    /// Detail combines the same registry catalog facts with the lifecycle
    /// projection under one committed snapshot. Host/provider IO stays outside.
    pub async fn apply_marketplace_detail_projection(
        &self,
        entry: ModuleMarketplaceEntry,
        preferred_locale: Option<&str>,
        fallback_locale: Option<&str>,
        actor: Option<&ModuleGovernanceActorContext>,
    ) -> Result<ModuleMarketplaceEntry, ModuleGovernanceError> {
        let tx = crate::backend::begin_snapshot_transaction(&self.db)
            .await
            .map_err(store_error)?;
        let mut entry = Self::apply_marketplace_projection_on(
            &tx,
            vec![entry],
            preferred_locale,
            fallback_locale,
        )
        .await?
        .pop()
        .ok_or_else(|| {
            ModuleGovernanceError::Store("missing marketplace detail projection".into())
        })?;
        entry.registry_lifecycle = match actor {
            Some(actor) => Self::lifecycle_snapshot_for_actor_on(&tx, &entry.slug, actor).await?,
            None => None,
        };
        tx.commit().await.map_err(store_error)?;
        Ok(entry)
    }

    async fn apply_marketplace_projection_on<C: ConnectionTrait>(
        connection: &C,
        entries: Vec<ModuleMarketplaceEntry>,
        preferred_locale: Option<&str>,
        fallback_locale: Option<&str>,
    ) -> Result<Vec<ModuleMarketplaceEntry>, ModuleGovernanceError> {
        let mut entries = entries;
        for entry in &mut entries {
            entry.registry_lifecycle = None;
        }
        let slugs = entries
            .iter()
            .map(|entry| entry.slug.as_str())
            .collect::<std::collections::BTreeSet<_>>()
            .into_iter()
            .collect::<Vec<_>>();
        let mut releases = Vec::new();
        let mut artifact_contracts = std::collections::HashMap::new();
        // Bound parameter pages also keep a large host catalog within SQLite's
        // variable limit. Every page sees the same committed owner snapshot.
        for page in slugs.chunks(MODULE_MARKETPLACE_MAX_LIMIT as usize) {
            let selection = RegistryReleaseSelection::Slugs(page);
            let page_releases =
                Self::marketplace_release_projections(connection, &selection).await?;
            let has_active = page_releases
                .iter()
                .any(|release| release.status == "active");
            releases.extend(page_releases);
            if !has_active {
                continue;
            }
            for contract in
                Self::published_artifact_contracts_selected(connection, &selection).await?
            {
                if artifact_contracts
                    .insert(contract.release_id, contract.artifact)
                    .is_some()
                {
                    return Err(
                        ModuleGovernanceError::PublishRequestMissingCanonicalArtifactContract,
                    );
                }
            }
        }
        if releases.is_empty() {
            return Ok(entries);
        }
        if releases.iter().any(|release| {
            release.status == "active" && !artifact_contracts.contains_key(&release.id)
        }) {
            return Err(ModuleGovernanceError::PublishRequestMissingCanonicalArtifactContract);
        }

        let mut releases_by_slug =
            std::collections::HashMap::<String, Vec<RegistryMarketplaceReleaseProjection>>::new();
        for release in releases {
            releases_by_slug
                .entry(release.slug.clone())
                .or_default()
                .push(release);
        }

        let mut projected = entries;
        for entry in &mut projected {
            let Some(releases) = releases_by_slug.get(&entry.slug) else {
                continue;
            };

            let mut versions = releases
                .iter()
                .map(|release| ModuleMarketplaceVersion {
                    version: release.version.clone(),
                    changelog: None,
                    yanked: release.status == "yanked",
                    published_at: Some(release.published_at.clone()),
                    checksum_sha256: release.checksum_sha256.clone(),
                    signature_present: false,
                    artifact: artifact_contracts.get(&release.id).cloned(),
                })
                .collect::<Vec<_>>();
            versions.sort_by(|left, right| {
                left.yanked
                    .cmp(&right.yanked)
                    .then_with(|| right.published_at.cmp(&left.published_at))
                    .then_with(|| marketplace_version_desc(&left.version, &right.version))
                    .then_with(|| right.version.cmp(&left.version))
            });

            if let Some(active_release) = releases.iter().find(|release| release.status == "active")
            {
                let metadata = Self::marketplace_release_metadata(
                    connection,
                    &active_release.id,
                    preferred_locale,
                    fallback_locale.or(Some(active_release.default_locale.as_str())),
                )
                .await?;
                if let Ok(content) = ModuleMarketplaceContentProjection::try_new(
                    &metadata.name,
                    &metadata.description,
                ) {
                    entry.name = content.name;
                    entry.description = content.description;
                }
                entry.latest_version = active_release.version.clone();
                entry.publisher = Some(marketplace_principal_label(
                    &active_release.publisher_principal,
                )?);
                entry.checksum_sha256 = active_release.checksum_sha256.clone();
                entry.update_available = entry
                    .installed_version
                    .as_ref()
                    .is_some_and(|installed_version| installed_version != &entry.latest_version);
            }
            entry.versions = versions;
        }

        Ok(projected)
    }

    /// Loads the complete owner-derived registry lifecycle projection for one
    /// module slug. Transport adapters must map this DTO without querying
    /// registry tables or recreating governance and validation-stage policy.
    pub async fn lifecycle_snapshot(
        &self,
        slug: &str,
    ) -> Result<Option<ModuleGovernanceLifecycleSnapshot>, ModuleGovernanceError> {
        let tx = crate::backend::begin_snapshot_transaction(&self.db)
            .await
            .map_err(store_error)?;
        let snapshot = Self::lifecycle_snapshot_on(&tx, slug).await?;
        tx.commit().await.map_err(store_error)?;
        Ok(snapshot)
    }

    pub(super) async fn lifecycle_snapshot_on<C: ConnectionTrait>(
        connection: &C,
        slug: &str,
    ) -> Result<Option<ModuleGovernanceLifecycleSnapshot>, ModuleGovernanceError> {
        Self::lifecycle_snapshot_with_actor_on(connection, slug, None).await
    }

    pub(super) async fn lifecycle_snapshot_for_actor_on<C: ConnectionTrait>(
        connection: &C,
        slug: &str,
        actor: &ModuleGovernanceActorContext,
    ) -> Result<Option<ModuleGovernanceLifecycleSnapshot>, ModuleGovernanceError> {
        if !governance_principal_user_id(&actor.principal)
            .and_then(|id| uuid::Uuid::parse_str(id).ok())
            .is_some_and(|id| !id.is_nil())
        {
            return Ok(None);
        }
        Self::lifecycle_snapshot_with_actor_on(connection, slug, Some(actor)).await
    }

    // None is reserved for the trusted owner diagnostic above; the browser
    // detail entry point never calls this with an absent actor.
    async fn lifecycle_snapshot_with_actor_on<C: ConnectionTrait>(
        connection: &C,
        slug: &str,
        actor: Option<&ModuleGovernanceActorContext>,
    ) -> Result<Option<ModuleGovernanceLifecycleSnapshot>, ModuleGovernanceError> {
        let slug = slug.trim();
        if slug.is_empty() {
            return Err(ModuleGovernanceError::InvalidLifecycleQuery);
        }

        let backend =
            SupportedBackend::new(connection.get_database_backend()).map_err(store_error)?;
        let mark = |position| backend.placeholder(position);
        let owner_row = connection
            .query_one_raw(Statement::from_sql_and_values(
                backend.db_backend(),
                format!(
                    "SELECT revision, CAST(owner_principal AS TEXT) AS owner_principal, \
                            CAST(bound_by_principal AS TEXT) AS bound_by_principal, \
                            bound_at, updated_at \
                     FROM registry_module_owners WHERE slug = {} LIMIT 1",
                    mark(1)
                ),
                vec![slug.into()],
            ))
            .await
            .map_err(store_error)?;
        let owner_binding = owner_row
            .as_ref()
            .map(map_governance_owner_snapshot)
            .transpose()?;
        let full_slug_access = actor.is_none_or(|actor| {
            actor.can_manage_modules
                || principal_matches_governance_actor(
                    owner_binding.as_ref().map(|owner| &owner.owner_principal),
                    &actor.principal,
                )
        });
        let request_row = connection
            .query_one_raw(Statement::from_sql_and_values(
                backend.db_backend(),
                format!(
                    "SELECT id, revision, slug, version, status, artifact_origin, \
                            CAST(requested_by_principal AS TEXT) AS requested_by_principal, \
                            CAST(publisher_principal AS TEXT) AS publisher_principal, \
                            CAST(approved_by_principal AS TEXT) AS approved_by_principal, \
                            CAST(rejected_by_principal AS TEXT) AS rejected_by_principal, \
                            rejection_reason, \
                            CAST(changes_requested_by_principal AS TEXT) AS changes_requested_by_principal, \
                            changes_requested_reason, changes_requested_reason_code, \
                            changes_requested_at, \
                            CAST(held_by_principal AS TEXT) AS held_by_principal, \
                            held_reason, held_reason_code, held_at, held_from_status, \
                            CAST(validation_warnings AS TEXT) AS validation_warnings, \
                            CAST(validation_errors AS TEXT) AS validation_errors, \
                            validated_at, approved_at, created_at, updated_at, published_at \
                     FROM registry_publish_requests WHERE slug = {} \
                     ORDER BY created_at DESC, id DESC LIMIT 1",
                    mark(1)
                ),
                vec![slug.into()],
            ))
            .await
            .map_err(store_error)?;
        let latest_request = match request_row.as_ref() {
            Some(row) if full_slug_access => Some(map_governance_request_row(row)?),
            Some(row) if owner_binding.is_none() => {
                let requested = required_json_text(row, "requested_by_principal")?;
                let publisher = optional_json_text(row, "publisher_principal")?;
                if actor.is_some_and(|actor| {
                    governance_actor_can_manage_request_principals(
                        &requested,
                        publisher.as_ref(),
                        None,
                        &actor.principal,
                        actor.can_manage_modules,
                    )
                }) {
                    Some(map_governance_request_row(row)?)
                } else {
                    None
                }
            }
            _ => None,
        };
        let release_row = connection
            .query_one_raw(Statement::from_sql_and_values(
                backend.db_backend(),
                format!(
                    "SELECT release.version, release.status, witness.revision, \
                            CAST(publisher_principal AS TEXT) AS publisher_principal, \
                            checksum_sha256, published_at, yanked_reason, \
                            CAST(yanked_by_principal AS TEXT) AS yanked_by_principal, yanked_at \
                     FROM registry_module_releases AS release LEFT JOIN registry_release_authority_revisions AS witness ON witness.slug = release.slug AND witness.version = release.version WHERE release.slug = {} \
                     ORDER BY release.published_at DESC, release.id DESC LIMIT 1",
                    mark(1)
                ),
                vec![slug.into()],
            ))
            .await
            .map_err(store_error)?;
        let latest_release = match release_row.as_ref() {
            Some(row) if full_slug_access => Some(map_governance_release_snapshot(row)?),
            Some(row) => {
                let publisher = required_json_text(row, "publisher_principal")?;
                if actor.is_some_and(|actor| {
                    governance_actor_can_manage_release(
                        &publisher,
                        owner_binding.as_ref().map(|owner| &owner.owner_principal),
                        &actor.principal,
                        actor.can_manage_modules,
                    )
                }) {
                    Some(map_governance_release_snapshot(row)?)
                } else {
                    None
                }
            }
            None => None,
        };
        // A request-only principal must not see audit history belonging to
        // another request. A former publisher has release authority only.
        let event_scope = if full_slug_access {
            Some((String::new(), vec![slug.into()]))
        } else {
            latest_request.as_ref().map(|request| {
                (
                    format!(" AND request_id = {}", mark(2)),
                    vec![slug.into(), request.snapshot.id.clone().into()],
                )
            })
        };
        let event_rows = if let Some((request_predicate, event_values)) = event_scope {
            connection
                .query_all_raw(Statement::from_sql_and_values(
                    backend.db_backend(),
                    format!(
                        "SELECT id, event_type, \
                            CAST(actor_principal AS TEXT) AS actor_principal, \
                            CAST(publisher_principal AS TEXT) AS publisher_principal, \
                            CAST(details AS TEXT) AS details, created_at \
                     FROM registry_governance_events WHERE slug = {}{request_predicate} \
                     ORDER BY created_at DESC, id DESC LIMIT 10",
                        mark(1)
                    ),
                    event_values,
                ))
                .await
                .map_err(store_error)?
        } else {
            Vec::new()
        };
        let recent_event_rows = event_rows
            .iter()
            .map(map_governance_event_row)
            .collect::<Result<Vec<_>, _>>()?;

        let stage_rows = if let Some(request) = latest_request.as_ref() {
            connection
                .query_all_raw(Statement::from_sql_and_values(
                    backend.db_backend(),
                    format!(
                        "SELECT s.stage_key, s.status, s.detail, s.attempt_number, s.updated_at, \
                                s.started_at, s.finished_at, {proof} AS owner_pass_proven \
                         FROM registry_validation_stages s WHERE s.request_id = {} \
                         ORDER BY s.attempt_number DESC, s.created_at DESC, s.id DESC",
                        mark(1),
                        proof = owner_evidence_pass_exists_sql(backend)
                    ),
                    vec![request.snapshot.id.clone().into()],
                ))
                .await
                .map_err(store_error)?
        } else {
            Vec::new()
        };

        if (!full_slug_access || owner_binding.is_none())
            && latest_request.is_none()
            && latest_release.is_none()
            && recent_event_rows.is_empty()
            && stage_rows.is_empty()
        {
            return Ok(None);
        }

        let validation_stages =
            derive_governance_validation_stages(latest_request.as_ref(), &stage_rows)?;
        let follow_up_gates = derive_governance_follow_up_gates(&validation_stages);
        let governance_actions = if let Some(actor) = actor {
            let mut actions = Vec::new();
            if let Some(request) = latest_request.as_ref().map(|request| &request.snapshot) {
                let authorization = ModuleGovernanceRequestAuthorizationSnapshot {
                    can_manage: governance_actor_can_manage_request(
                        request,
                        owner_binding.as_ref(),
                        Some(actor),
                    ),
                    can_review: governance_actor_can_review_request(
                        owner_binding.as_ref(),
                        Some(actor),
                    ),
                };
                let approval_override_required = request.status == "approved"
                    && validation_stages
                        .iter()
                        .any(|stage| !stage.status.eq_ignore_ascii_case("passed"));
                let rejected_retry_allowed = request.status == "rejected"
                    && rejected_request_retry_allowed(connection, backend, &request.id).await?;
                let effective_publisher = owner_binding
                    .as_ref()
                    .map(|owner| &owner.owner_principal)
                    .or(request.publisher_principal.as_ref())
                    .or(Some(&request.requested_by_principal));
                let can_approve = governance_actor_can_approve_publication(
                    &request.requested_by_principal,
                    request.publisher_principal.as_ref(),
                    effective_publisher,
                    &actor.principal,
                    actor.can_manage_modules,
                );
                let mut request_actions = derive_governance_request_actions(
                    request,
                    &authorization,
                    approval_override_required,
                    rejected_retry_allowed,
                    can_approve,
                );
                let external_action = external_validation_next_action(
                    connection,
                    backend,
                    request,
                    rejected_retry_allowed,
                )
                .await?;
                adjust_external_validation_actions(
                    &mut request_actions,
                    request,
                    authorization.can_manage,
                    external_action.as_ref(),
                );
                actions.extend(request_actions);
            }
            if full_slug_access && owner_binding.is_some() {
                actions.push(governance_action(
                    "owner_transfer",
                    true,
                    true,
                    REGISTRY_OWNER_TRANSFER_REASON_CODES,
                    true,
                ));
            }
            if let Some(release) = latest_release.as_ref() {
                match release.status.as_str() {
                    "active" => actions.push(governance_action(
                        "yank",
                        true,
                        true,
                        REGISTRY_YANK_REASON_CODES,
                        true,
                    )),
                    "yanked" => actions.push(governance_action(
                        "unyank",
                        true,
                        true,
                        REGISTRY_UNYANK_REASON_CODES,
                        true,
                    )),
                    _ => {}
                }
            }
            actions
        } else {
            let mut actions = derive_governance_actions(
                latest_request.as_ref().map(|request| &request.snapshot),
                latest_release.as_ref(),
                owner_binding.as_ref(),
                &validation_stages,
            );
            if let Some(request) = latest_request.as_ref().map(|request| &request.snapshot) {
                let external_action =
                    external_validation_next_action(connection, backend, request, false).await?;
                adjust_external_validation_actions(
                    &mut actions,
                    request,
                    true,
                    external_action.as_ref(),
                );
            }
            actions
        };

        Ok(Some(ModuleGovernanceLifecycleSnapshot {
            moderation_policy: ModuleGovernanceModerationPolicy {
                mode: "registry".to_string(),
                live_publish_supported: true,
                live_governance_supported: true,
                manual_review_required: true,
                restriction_reason_code: None,
                restriction_reason: String::new(),
            },
            owner_binding: if full_slug_access {
                owner_binding
            } else {
                None
            },
            latest_request: latest_request.map(|request| request.snapshot),
            latest_release,
            recent_events: recent_event_rows,
            follow_up_gates,
            validation_stages,
            governance_actions,
        }))
    }

    /// Loads the exact durable owner binding for one module slug. Host
    /// adapters use this narrow query for authorization and transport mapping
    /// instead of reading `registry_module_owners` themselves.
    pub async fn owner_binding_snapshot(
        &self,
        slug: &str,
    ) -> Result<Option<ModuleGovernanceOwnerSnapshot>, ModuleGovernanceError> {
        let slug = slug.trim();
        if slug.is_empty() {
            return Err(ModuleGovernanceError::InvalidOwnerBindingQuery);
        }
        let backend = SupportedBackend::new(self.db.get_database_backend()).map_err(store_error)?;
        let row = self
            .db
            .query_one_raw(Statement::from_sql_and_values(
                backend.db_backend(),
                format!(
                    "SELECT revision, CAST(owner_principal AS TEXT) AS owner_principal, \
                            CAST(bound_by_principal AS TEXT) AS bound_by_principal, \
                            bound_at, updated_at \
                     FROM registry_module_owners WHERE slug = {} LIMIT 1",
                    backend.placeholder(1)
                ),
                vec![slug.into()],
            ))
            .await
            .map_err(store_error)?;
        row.as_ref().map(map_governance_owner_snapshot).transpose()
    }

    /// Resolve authorization and delivery identity in one DB statement.
    /// The host must repeat this read after bounded storage IO and before
    /// disclosing bytes. A preflight status snapshot is not delivery authority.
    pub async fn publish_artifact_download_snapshot(
        &self,
        request_id: &str,
        actor: &ModuleGovernanceActorContext,
    ) -> Result<Option<ModuleGovernancePublishArtifactDownloadSnapshot>, ModuleGovernanceError>
    {
        if request_id.is_empty()
            || request_id.trim() != request_id
            || request_id.len() > MAX_PUBLICATION_REQUEST_ID_BYTES
        {
            return Err(ModuleGovernanceError::InvalidPublishArtifactDownloadQuery);
        }
        // Only a host-authenticated direct user may request this projection.
        // Local validation workers use their owner-issued work item instead.
        if !governance_principal_user_id(&actor.principal)
            .and_then(|id| uuid::Uuid::parse_str(id).ok())
            .is_some_and(|id| !id.is_nil())
        {
            return Err(ModuleGovernanceError::PublishRequestArtifactDownloadUnauthorized);
        }
        let backend = SupportedBackend::new(self.db.get_database_backend()).map_err(store_error)?;
        let row = self
            .db
            .query_one_raw(Statement::from_sql_and_values(
                backend.db_backend(),
                format!(
                    "SELECT r.artifact_storage_key, r.artifact_content_type, r.artifact_checksum_sha256, r.artifact_size, \
                     CAST(r.requested_by_principal AS TEXT) AS requested_by_principal, \
                     CAST(r.publisher_principal AS TEXT) AS publisher_principal, \
                     o.slug AS owner_slug, CAST(o.owner_principal AS TEXT) AS owner_principal, \
                     {attachment} AS attachment_revision \
                     FROM registry_publish_requests r LEFT JOIN registry_module_owners o ON o.slug = r.slug \
                     WHERE r.id = {} LIMIT 1",
                    backend.placeholder(1), attachment = super::receipts::current_attachment_revision_sql("r")
                ),
                vec![request_id.into()],
            ))
            .await
            .map_err(store_error)?;
        let Some(row) = row else {
            return Ok(None);
        };
        let requested = required_json_text(&row, "requested_by_principal")?;
        let publisher = optional_json_text(&row, "publisher_principal")?;
        let owner = optional_json_text(&row, "owner_principal")?;
        if optional_column::<String>(&row, "owner_slug")?.is_some() && owner.is_none() {
            return Err(ModuleGovernanceError::PublishRequestArtifactDownloadUnauthorized);
        }
        if !governance_actor_can_manage_request_principals(
            &requested,
            publisher.as_ref(),
            owner.as_ref(),
            &actor.principal,
            actor.can_manage_modules,
        ) {
            return Err(ModuleGovernanceError::PublishRequestArtifactDownloadUnauthorized);
        }
        let Some(attachment_revision) = optional_column::<i64>(&row, "attachment_revision")? else {
            return Ok(None);
        };
        let Some(storage_key) = optional_column::<String>(&row, "artifact_storage_key")? else {
            return Ok(None);
        };
        let Some(checksum_sha256) = optional_column::<String>(&row, "artifact_checksum_sha256")?
        else {
            return Ok(None);
        };
        let Some(size_bytes) = optional_column::<i64>(&row, "artifact_size")?
            .and_then(|size| u64::try_from(size).ok())
            .filter(|size| *size > 0 && *size <= crate::MODULE_PUBLISH_ARTIFACT_MAX_BYTES as u64)
        else {
            return Ok(None);
        };
        // A database locator cannot authorize an arbitrary object in the
        // shared storage runtime. Require the exact digest-derived key.
        if registry_publish_artifact_storage_key(&checksum_sha256)
            .ok()
            .as_deref()
            != Some(storage_key.as_str())
        {
            return Ok(None);
        }
        let Some(content_type) =
            optional_column::<String>(&row, "artifact_content_type")?.filter(|value| {
                !value.trim().is_empty() && value.len() <= MAX_PLATFORM_ADMISSION_MEDIA_TYPE_BYTES
            })
        else {
            return Ok(None);
        };
        Ok(Some(ModuleGovernancePublishArtifactDownloadSnapshot {
            attachment_revision,
            storage_key,
            content_type,
            checksum_sha256,
            size_bytes,
        }))
    }

    /// Loads the complete owner-derived status projection for one exact
    /// publish request. Unlike [`Self::lifecycle_snapshot`], this method never
    /// substitutes the latest request for the module slug.
    pub async fn publish_request_status_snapshot(
        &self,
        request_id: &str,
        actor: Option<&ModuleGovernanceActorContext>,
    ) -> Result<Option<ModuleGovernancePublishRequestStatusSnapshot>, ModuleGovernanceError> {
        let tx = crate::backend::begin_snapshot_transaction(&self.db)
            .await
            .map_err(store_error)?;
        let snapshot = Self::publish_request_status_snapshot_on(&tx, request_id, actor).await?;
        tx.commit().await.map_err(store_error)?;
        Ok(snapshot)
    }

    pub(super) async fn publish_request_status_snapshot_on<C: ConnectionTrait>(
        connection: &C,
        request_id: &str,
        actor: Option<&ModuleGovernanceActorContext>,
    ) -> Result<Option<ModuleGovernancePublishRequestStatusSnapshot>, ModuleGovernanceError> {
        if request_id.is_empty()
            || request_id.trim() != request_id
            || request_id.len() > MAX_PUBLICATION_REQUEST_ID_BYTES
        {
            return Err(ModuleGovernanceError::InvalidPublishRequestStatusQuery);
        }

        let backend =
            SupportedBackend::new(connection.get_database_backend()).map_err(store_error)?;
        let mark = |position| backend.placeholder(position);
        let request_row = connection
            .query_one_raw(Statement::from_sql_and_values(
                backend.db_backend(),
                format!(
                    "SELECT slug, id, revision, version, status, artifact_origin, \
                            CAST(requested_by_principal AS TEXT) AS requested_by_principal, \
                            CAST(publisher_principal AS TEXT) AS publisher_principal, \
                            CAST(approved_by_principal AS TEXT) AS approved_by_principal, \
                            CAST(rejected_by_principal AS TEXT) AS rejected_by_principal, \
                            rejection_reason, \
                            CAST(changes_requested_by_principal AS TEXT) AS changes_requested_by_principal, \
                            changes_requested_reason, changes_requested_reason_code, \
                            changes_requested_at, \
                            CAST(held_by_principal AS TEXT) AS held_by_principal, \
                            held_reason, held_reason_code, held_at, held_from_status, \
                            CAST(validation_warnings AS TEXT) AS validation_warnings, \
                            CAST(validation_errors AS TEXT) AS validation_errors, \
                            validated_at, approved_at, created_at, updated_at, published_at, {attachment} AS attachment_revision \
                     FROM registry_publish_requests r WHERE r.id = {} LIMIT 1",
                    mark(1), attachment = super::receipts::current_attachment_revision_sql("r")
                ),
                vec![request_id.into()],
            ))
            .await
            .map_err(store_error)?;
        let Some(request_row) = request_row else {
            return Ok(None);
        };
        let slug: String = required_column(&request_row, "slug")?;
        let request = map_governance_request_row(&request_row)?;

        let owner_row = connection
            .query_one_raw(Statement::from_sql_and_values(
                backend.db_backend(),
                format!(
                    "SELECT revision, CAST(owner_principal AS TEXT) AS owner_principal, \
                            CAST(bound_by_principal AS TEXT) AS bound_by_principal, \
                            bound_at, updated_at \
                     FROM registry_module_owners WHERE slug = {} LIMIT 1",
                    mark(1)
                ),
                vec![slug.into()],
            ))
            .await
            .map_err(store_error)?;
        let owner_binding = owner_row
            .as_ref()
            .map(map_governance_owner_snapshot)
            .transpose()?;
        let stage_rows = connection
            .query_all_raw(Statement::from_sql_and_values(
                backend.db_backend(),
                format!(
                    "SELECT s.stage_key, s.status, s.detail, s.attempt_number, s.updated_at, \
                            s.started_at, s.finished_at, {proof} AS owner_pass_proven \
                     FROM registry_validation_stages s WHERE s.request_id = {} \
                     ORDER BY s.attempt_number DESC, s.created_at DESC, s.id DESC",
                    mark(1),
                    proof = owner_evidence_pass_exists_sql(backend)
                ),
                vec![request.snapshot.id.clone().into()],
            ))
            .await
            .map_err(store_error)?;
        let validation_stages = derive_governance_validation_stages(Some(&request), &stage_rows)?;
        let follow_up_gates = derive_governance_follow_up_gates(&validation_stages);
        let approval_override_required = request.snapshot.status == "approved"
            && validation_stages
                .iter()
                .any(|stage| !stage.status.eq_ignore_ascii_case("passed"));
        let pending_stage_labels = governance_pending_stage_labels(&validation_stages);
        let approval_override_warning = approval_override_required.then(|| {
            format!(
                "Approval override is required because these follow-up validation stages are not passed yet: {}. Live approve must include both reason and reason_code ({}).",
                pending_stage_labels.join(", "),
                REGISTRY_APPROVE_OVERRIDE_REASON_CODES.join(", ")
            )
        });
        let authorization = ModuleGovernanceRequestAuthorizationSnapshot {
            can_manage: governance_actor_can_manage_request(
                &request.snapshot,
                owner_binding.as_ref(),
                actor,
            ),
            can_review: governance_actor_can_review_request(owner_binding.as_ref(), actor),
        };
        let effective_publisher_principal = owner_binding
            .as_ref()
            .map(|owner| owner.owner_principal.clone())
            .or_else(|| request.snapshot.publisher_principal.clone())
            .or_else(|| Some(request.snapshot.requested_by_principal.clone()));
        let rejected_retry_allowed = request.snapshot.status == "rejected"
            && rejected_request_retry_allowed(connection, backend, &request.snapshot.id).await?;
        let mut next_action = publish_request_next_action(
            &request.snapshot,
            approval_override_required,
            rejected_retry_allowed,
        )?;
        if let Some(action) = external_validation_next_action(
            connection,
            backend,
            &request.snapshot,
            rejected_retry_allowed,
        )
        .await?
        {
            next_action = Some(action);
        }
        let can_approve = actor.is_some_and(|actor| {
            governance_actor_can_approve_publication(
                &request.snapshot.requested_by_principal,
                request.snapshot.publisher_principal.as_ref(),
                effective_publisher_principal.as_ref(),
                &actor.principal,
                actor.can_manage_modules,
            )
        });
        let approval_publisher_id = if can_approve && request.snapshot.status == "approved" {
            effective_publisher_principal
                .as_ref()
                .and_then(governance_principal_user_id)
                .map(str::to_ascii_lowercase)
        } else {
            None
        };
        let mut governance_actions = derive_governance_request_actions(
            &request.snapshot,
            &authorization,
            approval_override_required,
            rejected_retry_allowed,
            can_approve,
        );
        adjust_external_validation_actions(
            &mut governance_actions,
            &request.snapshot,
            authorization.can_manage,
            next_action.as_ref(),
        );
        let accepted = request.snapshot.status != "rejected";

        Ok(Some(ModuleGovernancePublishRequestStatusSnapshot {
            request: request.snapshot,
            attachment_revision: optional_column(&request_row, "attachment_revision")?,
            authorization,
            effective_publisher_principal,
            approval_publisher_id,
            rejected_retry_allowed,
            follow_up_gates,
            validation_stages: validation_stages.clone(),
            approval_override_required,
            approval_override_reason_codes: REGISTRY_APPROVE_OVERRIDE_REASON_CODES
                .iter()
                .map(|value| (*value).to_string())
                .collect(),
            approval_override_warning,
            governance_actions,
            accepted,
            next_action,
        }))
    }
}

/// Resolve recovery guidance once for both the request status and module
/// lifecycle projections. The mutation repeats its check under the owner lock.
async fn external_validation_next_action<C: ConnectionTrait>(
    connection: &C,
    backend: SupportedBackend,
    request: &ModuleGovernanceRequestSnapshot,
    rejected_retry_allowed: bool,
) -> Result<Option<ModuleGovernancePublishRequestNextAction>, ModuleGovernanceError> {
    use ModuleGovernancePublishRequestNextAction as Action;
    if request.artifact_origin != "external_prebuilt"
        || !(matches!(request.status.as_str(), "submitted" | "validating")
            || rejected_retry_allowed)
    {
        return Ok(None);
    }
    let live = super::validation_results::validation_job_lease_live_sql(backend, "");
    let active = request.status == "validating"
        && connection.query_one_raw(Statement::from_sql_and_values(
            backend.db_backend(),
            format!("SELECT 1 FROM registry_validation_jobs WHERE request_id={} AND (status='queued' OR (status='running' AND ({live}))) LIMIT 1", backend.placeholder(1)),
            vec![request.id.clone().into()],
        )).await.map_err(store_error)?.is_some();
    if active {
        return Ok(Some(Action::PollStatus));
    }
    match super::staging_external::load_current_external_publication_source(connection, &request.id)
        .await
    {
        Ok(source)
            if !super::admissions::platform_admission_exists_for_stage(
                connection,
                backend,
                &source.request_id,
                source.stage_revision,
            )
            .await? =>
        {
            Ok(Some(if request.status == "rejected" {
                Action::RetryRejected
            } else {
                Action::TriggerValidation
            }))
        }
        Ok(_) | Err(ModuleGovernanceError::ExternalPublicationEvidenceSourceUnavailable) => {
            Ok(Some(Action::StageExternalPrebuilt))
        }
        Err(error) => Err(error),
    }
}

fn adjust_external_validation_actions(
    actions: &mut Vec<ModuleGovernanceAction>,
    request: &ModuleGovernanceRequestSnapshot,
    can_manage: bool,
    next_action: Option<&ModuleGovernancePublishRequestNextAction>,
) {
    if request.artifact_origin != "external_prebuilt" {
        return;
    }
    match next_action {
        Some(ModuleGovernancePublishRequestNextAction::StageExternalPrebuilt) => {
            actions.retain(|action| action.key != "validate");
        }
        Some(ModuleGovernancePublishRequestNextAction::TriggerValidation)
            if request.status == "validating" && can_manage =>
        {
            actions.push(governance_action("validate", false, false, &[], false));
        }
        _ => {}
    }
}
