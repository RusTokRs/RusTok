//! Test-only isolated already-published catalog read-side fixtures.
//!
//! The real publication owner must create these facts in production. The
//! mounted admission rehearsal starts after publication and deliberately
//! shadows only the four catalog read relations in one disposable PostgreSQL
//! session. Installation, CAS journals, trust decisions, RBAC and outbox use
//! the actual migrated durable tables, never these fixture relations.
use sea_orm::{ConnectionTrait, DatabaseConnection, DbBackend, DbErr, Statement};
use sha2::{Digest, Sha256};

use crate::{
    ArtifactOrigin, ArtifactSourceLineage, ModuleArtifactDescriptor,
    ModuleMarketplaceArtifactOrigin, ModuleMarketplaceArtifactRelease,
    ModuleMarketplaceEvidenceKind, ModuleMarketplaceEvidenceReference,
    ModuleMarketplaceRuntimeKind, OciArtifactReference, canonical_artifact_descriptor_digest,
};

/// Immutable test input for an already-published projection. The unsigned or
/// otherwise invalid negative fixtures intentionally claim a published release:
/// initial admission must verify its actual evidence independently.
pub struct PublishedAdmissionFixture {
    pub reference: OciArtifactReference,
    pub descriptor: ModuleArtifactDescriptor,
    pub media_type: String,
}

fn digest(value: &str) -> String {
    format!("sha256:{}", hex::encode(Sha256::digest(value.as_bytes())))
}

/// Requires a disposable migrated PostgreSQL database and a single-session
/// pool. Temporary relations intentionally disappear on another connection.
pub async fn seed_published_projection(
    db: &DatabaseConnection,
    registry_id: &str,
    fixtures: &[PublishedAdmissionFixture],
) -> Result<(), DbErr> {
    if db.get_database_backend() != DbBackend::Postgres || fixtures.is_empty() {
        return Err(DbErr::Custom(
            "mounted publication fixture requires PostgreSQL and releases".into(),
        ));
    }
    db.execute_unprepared(
        "CREATE TEMP TABLE registry_module_releases (id TEXT PRIMARY KEY, request_id TEXT, slug TEXT, version TEXT, artifact_origin TEXT, checksum_sha256 TEXT, status TEXT, published_at TIMESTAMPTZ);
         CREATE TEMP TABLE registry_module_release_artifacts (release_id TEXT PRIMARY KEY, request_id TEXT, artifact JSONB, descriptor JSONB, lineage JSONB);
         CREATE TEMP TABLE registry_publish_platform_admissions (request_id TEXT, registry_id TEXT, registry TEXT, repository TEXT, manifest_digest TEXT, payload_digest TEXT, descriptor_digest TEXT, descriptor JSONB, runtime_kind TEXT, media_type TEXT, admission_digest TEXT);
         CREATE TEMP TABLE registry_release_authority_revisions (slug TEXT, version TEXT, revision BIGINT, PRIMARY KEY(slug,version))"
    ).await?;
    for item in fixtures {
        let reference = &item.reference;
        let descriptor = &item.descriptor;
        reference
            .validate()
            .map_err(|error| DbErr::Custom(error.to_string()))?;
        descriptor
            .validate()
            .map_err(|error| DbErr::Custom(error.to_string()))?;
        if !descriptor
            .payload_kind
            .supports_media_type(&item.media_type)
        {
            return Err(DbErr::Custom("fixture media type mismatch".into()));
        }
        let release_id = format!("fixture-release-{}", descriptor.version);
        let request_id = format!("fixture-request-{}", descriptor.version);
        let source_digest = digest(&format!("fixture source {}", reference.canonical()));
        let evidence = [
            ModuleMarketplaceEvidenceKind::AuthorSignature,
            ModuleMarketplaceEvidenceKind::BuildServiceAttestation,
            ModuleMarketplaceEvidenceKind::Sbom,
            ModuleMarketplaceEvidenceKind::Provenance,
            ModuleMarketplaceEvidenceKind::PlatformAdmission,
            ModuleMarketplaceEvidenceKind::MarketplaceApproval,
        ]
        .into_iter()
        .enumerate()
        .map(|(index, kind)| ModuleMarketplaceEvidenceReference {
            kind,
            reference: format!(
                "evidence://already-published-fixture/{}/{index}",
                descriptor.version
            ),
            digest: digest(&format!(
                "fixture publication projection {} {index}",
                reference.canonical()
            )),
        })
        .collect::<Vec<_>>();
        let admission_digest = evidence
            .iter()
            .find(|e| e.kind == ModuleMarketplaceEvidenceKind::PlatformAdmission)
            .ok_or_else(|| DbErr::Custom("fixture lacks platform evidence".into()))?
            .digest
            .trim_start_matches("sha256:")
            .to_owned();
        let runtime_kind = match descriptor.payload_kind {
            crate::ArtifactPayloadKind::WasmComponent => {
                ModuleMarketplaceRuntimeKind::WasmComponent
            }
            crate::ArtifactPayloadKind::Rhai => ModuleMarketplaceRuntimeKind::Rhai,
            crate::ArtifactPayloadKind::Sidecar => ModuleMarketplaceRuntimeKind::Sidecar,
            crate::ArtifactPayloadKind::StaticPromoted => {
                return Err(DbErr::Custom("not a runtime fixture".into()));
            }
        };
        let artifact = ModuleMarketplaceArtifactRelease {
            registry_id: registry_id.into(),
            repository: reference.repository.clone(),
            origin: ModuleMarketplaceArtifactOrigin::PlatformBuilt,
            runtime_kind,
            oci_manifest_digest: reference.digest.clone(),
            payload_digest: descriptor.artifact_digest.clone(),
            descriptor_digest: canonical_artifact_descriptor_digest(descriptor),
            source_reference: "source://already-published-fixture".into(),
            source_digest: source_digest.clone(),
            evidence,
        };
        artifact
            .validate()
            .map_err(|error| DbErr::Custom(error.to_string()))?;
        let lineage = ArtifactSourceLineage {
            origin: ArtifactOrigin::Marketplace,
            source_digest: source_digest.clone(),
            parent_release: None,
        };
        let json = |value: serde_json::Value| value.to_string();
        let descriptor_json =
            json(serde_json::to_value(descriptor).map_err(|e| DbErr::Custom(e.to_string()))?);
        let artifact_json =
            json(serde_json::to_value(&artifact).map_err(|e| DbErr::Custom(e.to_string()))?);
        let lineage_json =
            json(serde_json::to_value(&lineage).map_err(|e| DbErr::Custom(e.to_string()))?);
        db.execute_raw(Statement::from_sql_and_values(DbBackend::Postgres,
            "INSERT INTO registry_module_releases VALUES ($1,$2,$3,$4,'platform_built',$5,'active',CURRENT_TIMESTAMP)",
            vec![release_id.clone().into(),request_id.clone().into(),descriptor.slug.clone().into(),descriptor.version.clone().into(),source_digest.trim_start_matches("sha256:").to_owned().into()],
        )).await?;
        db.execute_raw(Statement::from_sql_and_values(DbBackend::Postgres,
            "INSERT INTO registry_module_release_artifacts VALUES ($1,$2,CAST($3 AS JSONB),CAST($4 AS JSONB),CAST($5 AS JSONB))",
            vec![release_id.into(),request_id.clone().into(),artifact_json.into(),descriptor_json.clone().into(),lineage_json.into()],
        )).await?;
        db.execute_raw(Statement::from_sql_and_values(DbBackend::Postgres,
            "INSERT INTO registry_publish_platform_admissions VALUES ($1,$2,$3,$4,$5,$6,$7,CAST($8 AS JSONB),$9,$10,$11)",
            vec![request_id.into(),registry_id.to_owned().into(),reference.registry.clone().into(),reference.repository.clone().into(),reference.digest.clone().into(),descriptor.artifact_digest.clone().into(),artifact.descriptor_digest.into(),descriptor_json.into(),descriptor.payload_kind.as_str().to_owned().into(),item.media_type.clone().into(),admission_digest.into()],
        )).await?;
        db.execute_raw(Statement::from_sql_and_values(
            DbBackend::Postgres,
            "INSERT INTO registry_release_authority_revisions VALUES ($1,$2,1)",
            vec![
                descriptor.slug.clone().into(),
                descriptor.version.clone().into(),
            ],
        ))
        .await?;
    }
    Ok(())
}
