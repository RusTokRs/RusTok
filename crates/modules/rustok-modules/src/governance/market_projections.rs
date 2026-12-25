//! Published artifact contracts, Rhai workspaces, and marketplace metadata projections.

use sea_orm::{ConnectionTrait, Statement, Value};
use semver::Version;

use super::helpers::*;
use super::projections::*;
use super::*;

/// Catalog candidate slugs are chunked by the caller; use bound parameters
/// rather than scanning every unrelated release or building SQL from a slug.
pub(super) enum RegistryReleaseSelection<'a> {
    All,
    Exact(&'a str, &'a str),
    Slugs(&'a [&'a str]),
}

impl RegistryReleaseSelection<'_> {
    fn predicate(&self, backend: SupportedBackend) -> (String, Vec<Value>) {
        match self {
            Self::All => (String::new(), Vec::new()),
            Self::Exact(slug, version) => (
                format!(
                    " AND release.slug = {} AND release.version = {}",
                    backend.placeholder(1),
                    backend.placeholder(2)
                ),
                vec![(*slug).to_owned().into(), (*version).to_owned().into()],
            ),
            Self::Slugs([]) => (" AND 1 = 0".into(), Vec::new()),
            Self::Slugs(slugs) => (
                format!(
                    " AND release.slug IN ({})",
                    (1..=slugs.len())
                        .map(|position| backend.placeholder(position))
                        .collect::<Vec<_>>()
                        .join(", ")
                ),
                slugs.iter().map(|slug| (*slug).to_owned().into()).collect(),
            ),
        }
    }
}

/// Host-only selection. The registry ID is a catalog identity, not a
/// network host. Recover the actual immutable OCI location from the exact
/// platform-admission receipt selected by the published contract.
#[derive(Debug, Clone, serde::Serialize)]
pub(crate) struct PublishedArtifactAdmissionTarget {
    pub contract: ModulePublishedArtifactContract,
    pub reference: crate::OciArtifactReference,
}

impl SeaOrmModuleGovernanceService {
    pub async fn published_artifact_contracts(
        &self,
    ) -> Result<Vec<ModulePublishedArtifactContract>, ModuleGovernanceError> {
        Self::published_artifact_contracts_for(&self.db, None).await
    }

    /// Exact workspace reads must not materialize every unrelated release or
    /// trust an artifact row whose embedded descriptor names another release.
    pub(crate) async fn published_artifact_contracts_for<C: ConnectionTrait>(
        connection: &C,
        release: Option<(&str, &str)>,
    ) -> Result<Vec<ModulePublishedArtifactContract>, ModuleGovernanceError> {
        let selection = match release {
            Some((slug, version)) => RegistryReleaseSelection::Exact(slug, version),
            None => RegistryReleaseSelection::All,
        };
        Self::published_artifact_contracts_selected(connection, &selection).await
    }

    pub(super) async fn published_artifact_contracts_selected<C: ConnectionTrait>(
        connection: &C,
        selection: &RegistryReleaseSelection<'_>,
    ) -> Result<Vec<ModulePublishedArtifactContract>, ModuleGovernanceError> {
        let backend =
            SupportedBackend::new(connection.get_database_backend()).map_err(store_error)?;
        let (predicate, values) = selection.predicate(backend);
        let rows = connection.query_all_raw(Statement::from_sql_and_values(
            backend.db_backend(),
            format!(
                "SELECT release.id AS release_id, release.request_id AS release_request_id, \
                 release.slug AS release_slug, release.version AS release_version, release.artifact_origin AS release_origin, \
                 artifact.request_id AS contract_request_id, CAST(artifact.artifact AS TEXT) AS artifact, \
                 CAST(artifact.descriptor AS TEXT) AS descriptor, CAST(artifact.lineage AS TEXT) AS lineage, \
                 admission.request_id AS admission_request_id, admission.registry_id, admission.repository, \
                 admission.manifest_digest, admission.payload_digest, admission.descriptor_digest, \
                 CAST(admission.descriptor AS TEXT) AS admitted_descriptor, admission.runtime_kind, \
                 admission.media_type AS payload_media_type, release.published_at \
                 FROM registry_module_releases AS release \
                 LEFT JOIN registry_module_release_artifacts AS artifact ON release.id = artifact.release_id \
                 LEFT JOIN registry_publish_platform_admissions AS admission ON admission.request_id = artifact.request_id AND ({published_admission}) \
                 WHERE release.status = 'active'{predicate} \
                 ORDER BY release.slug, release.version, release.id",
                published_admission = super::receipts::published_admission_matches_sql(backend, "artifact", "admission"),
            ), values,
        )).await.map_err(store_error)?;
        rows.into_iter()
            .map(|row| {
                let release_request: Option<String> =
                    row.try_get("", "release_request_id").map_err(store_error)?;
                let contract_request: Option<String> = row
                    .try_get("", "contract_request_id")
                    .map_err(store_error)?;
                let admission_request: Option<String> = row
                    .try_get("", "admission_request_id")
                    .map_err(store_error)?;
                if release_request.is_none()
                    || release_request != contract_request
                    || release_request != admission_request
                {
                    return Err(
                        ModuleGovernanceError::PublishRequestMissingCanonicalArtifactContract,
                    );
                }
                let artifact = serde_json::from_str::<crate::ModuleMarketplaceArtifactRelease>(
                    &row.try_get::<String>("", "artifact").map_err(store_error)?,
                )
                .map_err(store_error)?;
                let descriptor = serde_json::from_str::<crate::ModuleArtifactDescriptor>(
                    &row.try_get::<String>("", "descriptor")
                        .map_err(store_error)?,
                )
                .map_err(store_error)?;
                let lineage = serde_json::from_str::<crate::ArtifactSourceLineage>(
                    &row.try_get::<String>("", "lineage").map_err(store_error)?,
                )
                .map_err(store_error)?;
                artifact.validate().map_err(|_| {
                    ModuleGovernanceError::PublishRequestMissingCanonicalArtifactContract
                })?;
                let admitted_descriptor =
                    serde_json::from_str::<crate::ModuleArtifactDescriptor>(&required_column::<
                        String,
                    >(
                        &row,
                        "admitted_descriptor",
                    )?)
                    .map_err(store_error)?;
                let payload_media_type = required_column::<String>(&row, "payload_media_type")?;
                let runtime_matches = matches!(
                    (descriptor.payload_kind, artifact.runtime_kind),
                    (
                        crate::ArtifactPayloadKind::Rhai,
                        crate::ModuleMarketplaceRuntimeKind::Rhai
                    ) | (
                        crate::ArtifactPayloadKind::WasmComponent,
                        crate::ModuleMarketplaceRuntimeKind::WasmComponent
                    ) | (
                        crate::ArtifactPayloadKind::Sidecar,
                        crate::ModuleMarketplaceRuntimeKind::Sidecar
                    )
                );
                let origin = match artifact.origin {
                    crate::ModuleMarketplaceArtifactOrigin::PlatformBuilt => "platform_built",
                    crate::ModuleMarketplaceArtifactOrigin::ExternalPrebuilt => "external_prebuilt",
                    crate::ModuleMarketplaceArtifactOrigin::AlloyAuthored => "alloy_authored",
                };
                if descriptor.validate().is_err()
                    || descriptor != admitted_descriptor
                    || descriptor.slug != required_column::<String>(&row, "release_slug")?
                    || descriptor.version != required_column::<String>(&row, "release_version")?
                    || origin != required_column::<String>(&row, "release_origin")?
                    || !runtime_matches
                    || descriptor.payload_kind.as_str()
                        != required_column::<String>(&row, "runtime_kind")?
                    || !descriptor
                        .payload_kind
                        .supports_media_type(&payload_media_type)
                    || artifact.registry_id != required_column::<String>(&row, "registry_id")?
                    || artifact.repository != required_column::<String>(&row, "repository")?
                    || artifact.oci_manifest_digest
                        != required_column::<String>(&row, "manifest_digest")?
                    || artifact.payload_digest != required_column::<String>(&row, "payload_digest")?
                    || artifact.descriptor_digest
                        != required_column::<String>(&row, "descriptor_digest")?
                    || crate::canonical_artifact_descriptor_digest(&descriptor)
                        != artifact.descriptor_digest
                    || descriptor.artifact_digest != artifact.payload_digest
                    || lineage.origin != crate::ArtifactOrigin::Marketplace
                    || lineage.source_digest != artifact.source_digest
                    || lineage
                        .parent_release
                        .as_ref()
                        .is_some_and(|parent| parent.validate().is_err())
                {
                    return Err(
                        ModuleGovernanceError::PublishRequestMissingCanonicalArtifactContract,
                    );
                }
                Ok(ModulePublishedArtifactContract {
                    release_id: row
                        .try_get::<String>("", "release_id")
                        .map_err(store_error)?,
                    artifact,
                    descriptor,
                    lineage,
                    payload_media_type,
                    published_at: row
                        .try_get::<chrono::DateTime<chrono::Utc>>("", "published_at")
                        .map_err(store_error)?,
                })
            })
            .collect()
    }

    pub(crate) async fn published_artifact_admission_target_for<C: ConnectionTrait>(
        connection: &C,
        slug: &str,
        version: &str,
    ) -> Result<PublishedArtifactAdmissionTarget, ModuleGovernanceError> {
        let backend =
            SupportedBackend::new(connection.get_database_backend()).map_err(store_error)?;
        if backend == SupportedBackend::Postgres {
            let visibility = connection.query_one_raw(Statement::from_string(
                backend.db_backend(),
                "SELECT NOT row_security_active('registry_module_releases'::regclass) AND NOT row_security_active('registry_module_release_artifacts'::regclass) AND NOT row_security_active('registry_publish_platform_admissions'::regclass) AS complete_visibility",
            )).await.map_err(store_error)?.ok_or_else(|| store_error("published admission visibility unavailable"))?;
            if !backend
                .bool_from_row(&visibility, "complete_visibility")
                .map_err(store_error)?
            {
                return Err(store_error(
                    "published admission requires complete registry visibility",
                ));
            }
        }
        let contracts =
            Self::published_artifact_contracts_for(connection, Some((slug, version))).await?;
        let [contract] = contracts.as_slice() else {
            return Err(ModuleGovernanceError::PublishRequestMissingCanonicalArtifactContract);
        };
        let locations = connection.query_all_raw(Statement::from_sql_and_values(
            backend.db_backend(),
            format!("SELECT admission.registry, admission.registry_id, admission.repository, admission.manifest_digest
                FROM registry_module_releases release
                JOIN registry_module_release_artifacts artifact ON artifact.release_id = release.id AND artifact.request_id = release.request_id
                JOIN registry_publish_platform_admissions admission ON admission.request_id = artifact.request_id AND ({published_admission})
                WHERE release.id = {} AND release.status = 'active' LIMIT 2",
                backend.placeholder(1),
                published_admission = super::receipts::published_admission_matches_sql(backend, "artifact", "admission")),
            vec![contract.release_id.clone().into()],
        )).await.map_err(store_error)?;
        let [location] = locations.as_slice() else {
            return Err(ModuleGovernanceError::PublishRequestMissingCanonicalArtifactContract);
        };
        let reference = crate::OciArtifactReference {
            registry: required_column(location, "registry")?,
            repository: required_column(location, "repository")?,
            digest: required_column(location, "manifest_digest")?,
        };
        if reference.validate().is_err()
            || required_column::<String>(location, "registry_id")? != contract.artifact.registry_id
            || reference.repository != contract.artifact.repository
            || reference.digest != contract.artifact.oci_manifest_digest
        {
            return Err(ModuleGovernanceError::PublishRequestMissingCanonicalArtifactContract);
        }
        Ok(PublishedArtifactAdmissionTarget {
            contract: contract.clone(),
            reference,
        })
    }

    /// Materializes one exact published Rhai workspace for continued Alloy
    /// development. The active release projection is the sole metadata
    /// authority and the admitted artifact CAS is the sole byte authority;
    /// neither catalog DTOs nor mutable OCI tags can substitute for either.
    pub async fn published_rhai_workspace(
        &self,
        release: &crate::ArtifactReleaseRef,
        blobs: &(dyn crate::ArtifactBlobStore + Send + Sync),
    ) -> Result<ModulePublishedRhaiWorkspace, ModuleGovernanceError> {
        release
            .validate()
            .map_err(|_| ModuleGovernanceError::ReleaseNotFound)?;
        let contract = Self::published_artifact_contracts_for(
            &self.db,
            Some((&release.slug, &release.version)),
        )
        .await?
        .into_iter()
        .find(|contract| {
            contract.descriptor.release_ref() == *release
                && contract.artifact.payload_digest == release.digest
        })
        .ok_or(ModuleGovernanceError::ReleaseNotFound)?;
        if contract.descriptor.payload_kind != crate::ArtifactPayloadKind::Rhai
            || contract.artifact.runtime_kind != crate::ModuleMarketplaceRuntimeKind::Rhai
            || contract.artifact.source_digest != release.digest
            || contract.payload_media_type != rustok_sandbox::RHAI_WORKSPACE_MEDIA_TYPE
        {
            return Err(ModuleGovernanceError::PublishRequestMissingCanonicalArtifactContract);
        }

        let bytes = blobs
            .get_verified(&release.digest)
            .await
            .map_err(|error| ModuleGovernanceError::Store(error.to_string()))?;
        if bytes.len() > crate::MODULE_PUBLISH_ALLOY_WORKSPACE_MAX_BYTES {
            return Err(ModuleGovernanceError::PublishRequestMissingCanonicalArtifactContract);
        }
        let workspace = serde_json::from_slice::<rustok_sandbox::RhaiWorkspace>(&bytes)
            .map_err(|_| ModuleGovernanceError::PublishRequestMissingCanonicalArtifactContract)?;
        let canonical_bytes = workspace
            .canonical_bytes()
            .map_err(|_| ModuleGovernanceError::PublishRequestMissingCanonicalArtifactContract)?;
        if canonical_bytes != bytes {
            return Err(ModuleGovernanceError::PublishRequestMissingCanonicalArtifactContract);
        }
        let source_digest = workspace
            .digest()
            .map_err(|_| ModuleGovernanceError::PublishRequestMissingCanonicalArtifactContract)?;
        if source_digest != release.digest || source_digest != contract.artifact.source_digest {
            return Err(ModuleGovernanceError::PublishRequestMissingCanonicalArtifactContract);
        }

        Ok(ModulePublishedRhaiWorkspace {
            release: crate::ArtifactRelease {
                descriptor: contract.descriptor,
                lineage: contract.lineage,
                published_at: contract.published_at,
            },
            workspace,
        })
    }

    pub(super) async fn marketplace_release_projections<C: ConnectionTrait>(
        connection: &C,
        selection: &RegistryReleaseSelection<'_>,
    ) -> Result<Vec<RegistryMarketplaceReleaseProjection>, ModuleGovernanceError> {
        let backend =
            SupportedBackend::new(connection.get_database_backend()).map_err(store_error)?;
        let (predicate, values) = selection.predicate(backend);
        let rows = connection
            .query_all_raw(Statement::from_sql_and_values(
                backend.db_backend(),
                format!(
                    "SELECT release.id, release.slug, release.version, release.status, \
                        CAST(release.publisher_principal AS TEXT) AS publisher_principal, \
                        release.checksum_sha256, release.default_locale, release.published_at \
                 FROM registry_module_releases release WHERE 1 = 1{predicate} \
                 ORDER BY release.published_at DESC, release.id DESC"
                ),
                values,
            ))
            .await
            .map_err(store_error)?;
        rows.into_iter()
            .map(|row| {
                let raw_principal = required_column::<String>(&row, "publisher_principal")?;
                let publisher_principal = serde_json::from_str(&raw_principal).map_err(|_| {
                    ModuleGovernanceError::Store(
                        "registry release publisher principal is not valid JSON".to_string(),
                    )
                })?;
                Ok(RegistryMarketplaceReleaseProjection {
                    id: required_column(&row, "id")?,
                    slug: required_column(&row, "slug")?,
                    version: required_column(&row, "version")?,
                    status: required_column(&row, "status")?,
                    publisher_principal,
                    checksum_sha256: optional_column(&row, "checksum_sha256")?,
                    default_locale: required_column(&row, "default_locale")?,
                    published_at: required_timestamp(&row, "published_at")?,
                })
            })
            .collect()
    }

    pub(crate) async fn marketplace_release_metadata<C: ConnectionTrait>(
        connection: &C,
        release_id: &str,
        preferred_locale: Option<&str>,
        fallback_locale: Option<&str>,
    ) -> Result<RegistryMarketplaceTranslationProjection, ModuleGovernanceError> {
        let backend =
            SupportedBackend::new(connection.get_database_backend()).map_err(store_error)?;
        let mark = |position| backend.placeholder(position);
        let rows = connection
            .query_all_raw(Statement::from_sql_and_values(
                backend.db_backend(),
                format!(
                    "SELECT locale, name, description \
                     FROM registry_module_release_translations \
                     WHERE release_id = {} ORDER BY locale ASC",
                    mark(1)
                ),
                vec![release_id.to_string().into()],
            ))
            .await
            .map_err(store_error)?;
        let translations = rows
            .into_iter()
            .map(|row| {
                Ok(RegistryMarketplaceTranslationProjection {
                    locale: required_column(&row, "locale")?,
                    name: required_column(&row, "name")?,
                    description: required_column(&row, "description")?,
                })
            })
            .collect::<Result<Vec<_>, ModuleGovernanceError>>()?;
        marketplace_translation_for_locales(&translations, preferred_locale, fallback_locale)
            .ok_or_else(|| {
                ModuleGovernanceError::Store(
                    "active registry release is missing metadata translations".to_string(),
                )
            })
    }
}

pub(crate) fn marketplace_translation_for_locales(
    translations: &[RegistryMarketplaceTranslationProjection],
    preferred_locale: Option<&str>,
    fallback_locale: Option<&str>,
) -> Option<RegistryMarketplaceTranslationProjection> {
    let candidates = rustok_api::build_locale_candidates(
        [
            preferred_locale,
            fallback_locale,
            Some(rustok_api::PLATFORM_FALLBACK_LOCALE),
        ],
        true,
    );
    for candidate in candidates {
        if let Some(translation) = translations
            .iter()
            .find(|translation| rustok_api::locale_tags_match(&translation.locale, &candidate))
        {
            return Some(RegistryMarketplaceTranslationProjection {
                locale: translation.locale.clone(),
                name: translation.name.clone(),
                description: translation.description.clone(),
            });
        }
    }
    translations
        .first()
        .map(|translation| RegistryMarketplaceTranslationProjection {
            locale: translation.locale.clone(),
            name: translation.name.clone(),
            description: translation.description.clone(),
        })
}

pub(crate) fn marketplace_principal_label(
    principal: &serde_json::Value,
) -> Result<String, ModuleGovernanceError> {
    principal
        .get("display_label")
        .or_else(|| principal.get("subject"))
        .and_then(serde_json::Value::as_str)
        .or_else(|| principal.as_str())
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(ToString::to_string)
        .ok_or_else(|| {
            ModuleGovernanceError::Store(
                "registry release publisher principal has no stable display label".to_string(),
            )
        })
}

pub(crate) fn marketplace_version_desc(left: &str, right: &str) -> std::cmp::Ordering {
    match (Version::parse(left), Version::parse(right)) {
        (Ok(left), Ok(right)) => right.cmp(&left),
        (Ok(_), Err(_)) => std::cmp::Ordering::Less,
        (Err(_), Ok(_)) => std::cmp::Ordering::Greater,
        (Err(_), Err(_)) => std::cmp::Ordering::Equal,
    }
}
