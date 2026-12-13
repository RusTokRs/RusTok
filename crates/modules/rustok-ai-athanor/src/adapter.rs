use std::path::{Path, PathBuf};

use async_trait::async_trait;
use athanor_app::{
    AthanorStore, RuntimeComposition, entity_text, load_config, search_snapshot_with_composition,
};
use athanor_core::{
    AtomicSnapshotPublication, CanonicalSnapshot, CanonicalSnapshotStore, KnowledgeStore,
    SnapshotBatch,
};
use athanor_domain::{
    Entity, EntityId, EntityKind, RepoId, SnapshotBase, SnapshotId, SourceLocation, StableKey,
};
use rustok_ai::{
    RagAtom, RagCandidate, RagChunk, RagError, RagExpandRequest, RagIngestRequest, RagIngestResult,
    RagIngestionPort, RagResult, RagRetrievalPort, RagSearchRequest, RagSourceRef,
};
use serde_json::json;
use tokio::sync::OnceCell;
use uuid::Uuid;

/// Stable source identifier used by the Rustok/Athanor adapter.
pub const ATHANOR_SOURCE_ID: &str = "athanor";

/// Configuration for one embedded Athanor project.
#[derive(Debug, Clone)]
pub struct AthanorRagConfig {
    pub root: PathBuf,
    pub tenant_id: Uuid,
    pub max_atoms: usize,
}

impl AthanorRagConfig {
    pub fn new(
        root: impl Into<PathBuf>,
        tenant_id: Uuid,
        max_atoms: usize,
    ) -> Result<Self, RagError> {
        if tenant_id.is_nil() {
            return Err(RagError::Provider(
                "A non-nil tenant UUID is required".into(),
            ));
        }
        if max_atoms == 0 {
            return Err(RagError::InvalidLimit { max: 0 });
        }
        Ok(Self {
            root: root.into(),
            tenant_id,
            max_atoms,
        })
    }
}

/// Athanor-backed Basic RAG provider.
///
/// Create one adapter per retrieval. The first read pins the snapshot for search
/// and expansion. A later publication is visible to a fresh adapter only.
pub struct AthanorRagAdapter {
    composition: RuntimeComposition,
    config: AthanorRagConfig,
    snapshot: OnceCell<CanonicalSnapshot>,
}

impl AthanorRagAdapter {
    pub fn new(composition: RuntimeComposition, config: AthanorRagConfig) -> Self {
        Self {
            composition,
            config,
            snapshot: OnceCell::new(),
        }
    }

    pub fn production(config: AthanorRagConfig) -> Self {
        Self::new(athanor_runtime_defaults::production(), config)
    }

    fn ensure_source_allowed(&self, source_ids: &[String]) -> RagResult<()> {
        if source_ids.iter().all(|id| id == ATHANOR_SOURCE_ID) {
            Ok(())
        } else {
            Err(RagError::Provider(
                "requested RAG source is not available in this Athanor adapter".to_string(),
            ))
        }
    }

    fn ensure_tenant_allowed(&self, tenant_id: Uuid) -> RagResult<()> {
        if !tenant_id.is_nil() && tenant_id == self.config.tenant_id {
            Ok(())
        } else {
            Err(RagError::Provider(
                "tenant is not allowed to access this Athanor project".to_string(),
            ))
        }
    }

    async fn store(&self) -> RagResult<AthanorStore> {
        let root = canonical_root(&self.config.root).await?;
        let config = load_config(&root).map_err(provider_error)?;
        check_storage_path(&root, &config.storage.path).await?;
        self.composition
            .init_store(&root, &config)
            .await
            .map_err(provider_error)
    }

    async fn snapshot(&self) -> RagResult<&CanonicalSnapshot> {
        self.snapshot
            .get_or_try_init(|| async {
                let snapshot = self
                    .store()
                    .await?
                    .load_latest_snapshot()
                    .await
                    .map_err(provider_error)?
                    .ok_or_else(|| {
                        RagError::Provider("Athanor has no indexed canonical snapshot".into())
                    })?;
                validate_snapshot(&snapshot, self.config.tenant_id)?;
                Ok(snapshot)
            })
            .await
    }
}

#[async_trait]
impl RagIngestionPort for AthanorRagAdapter {
    async fn publish(
        &self,
        request: RagIngestRequest,
        chunks: Vec<RagChunk>,
    ) -> RagResult<RagIngestResult> {
        self.ensure_tenant_allowed(request.tenant_id)?;
        validate_source(&request.document.source)?;
        if chunks.is_empty() {
            return Err(RagError::EmptyDocument);
        }
        if chunks.iter().any(|chunk| {
            chunk.source != request.document.source
                || chunk.text.trim().is_empty()
                || request
                    .document
                    .text
                    .get(chunk.start_byte..chunk.end_byte)
                    .map(str::trim)
                    != Some(chunk.text.as_str())
        }) {
            return Err(RagError::Provider(
                "Athanor chunks must match the requested document and byte range".into(),
            ));
        }

        let store = self.store().await?;
        let previous = store.load_latest_snapshot().await.map_err(provider_error)?;
        if let Some(snapshot) = &previous {
            validate_snapshot(snapshot, request.tenant_id)?;
        }
        let parent_snapshot = previous
            .as_ref()
            .and_then(|snapshot| snapshot.snapshot.clone());
        let snapshot = store
            .begin_snapshot(
                RepoId(format!("rustok-ai:{}", request.tenant_id)),
                SnapshotBase {
                    branch: None,
                    commit: None,
                    parent_snapshot,
                    working_tree: true,
                },
            )
            .await
            .map_err(provider_error)?;
        let batch = ingestion_batch(previous, &snapshot, &request, &chunks);

        if let Err(error) = store.publish_snapshot_batch(snapshot.clone(), batch).await {
            if let Err(abort_err) = store.abort_snapshot(snapshot).await {
                tracing::warn!(
                    tenant_id = %request.tenant_id,
                    error = %abort_err,
                    "failed to abort athanor snapshot after publish batch error"
                );
            }
            return Err(provider_error(error));
        }

        Ok(RagIngestResult {
            source: request.document.source,
            chunks,
        })
    }
}

#[async_trait]
impl RagRetrievalPort for AthanorRagAdapter {
    async fn search(&self, request: RagSearchRequest) -> RagResult<Vec<RagCandidate>> {
        self.ensure_tenant_allowed(request.tenant_id)?;
        self.ensure_source_allowed(&request.source_ids)?;
        if matches!(request.strategy, rustok_ai::RagRetrievalStrategy::Vector) {
            return Err(RagError::Provider(
                "Athanor vector retrieval is not available until its Phase 9 adapter is enabled"
                    .to_string(),
            ));
        }

        if request.query.trim().is_empty() {
            return Err(RagError::EmptyQuery);
        }
        if request.limit == 0 || request.limit > self.config.max_atoms {
            return Err(RagError::InvalidLimit {
                max: self.config.max_atoms,
            });
        }

        let snapshot = self.snapshot().await?;
        // Athanor builds a derived Tantivy index under the supplied root.
        // Never replace the operator's index or share a cache across projects.
        let mut scratch = tempfile::Builder::new();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            scratch.permissions(std::fs::Permissions::from_mode(0o700));
        }
        let scratch = scratch.tempdir().map_err(provider_error)?;
        let report = search_snapshot_with_composition(
            scratch.path(),
            snapshot,
            request.query,
            request.limit,
            &self.composition,
        )
        .await;
        scratch.close().map_err(provider_error)?;
        let report = report.map_err(provider_error)?;
        report
            .results
            .into_iter()
            .map(|item| {
                let entity = snapshot
                    .entities
                    .iter()
                    .find(|entity| entity.id == item.entity_id)
                    .ok_or_else(|| RagError::MissingAtom(item.entity_id.0.clone()))?;
                Ok(RagCandidate {
                    atom_id: item.entity_id.0,
                    source: entity_source(entity, &report.snapshot)?,
                    score: item.score,
                })
            })
            .collect()
    }

    async fn expand_structure(&self, request: RagExpandRequest) -> RagResult<Vec<RagAtom>> {
        self.ensure_tenant_allowed(request.tenant_id)?;
        if request.max_atoms == 0 || self.config.max_atoms == 0 {
            return Err(RagError::InvalidLimit {
                max: self.config.max_atoms,
            });
        }
        let snapshot = self.snapshot().await?;
        let revision = snapshot_revision(snapshot)?;
        let wanted = request
            .atom_ids
            .into_iter()
            .collect::<std::collections::HashSet<_>>();
        let mut atoms = Vec::new();

        for entity in snapshot
            .entities
            .iter()
            .filter(|entity| wanted.contains(&entity.id.0))
        {
            if atoms.len() >= request.max_atoms.min(self.config.max_atoms) {
                break;
            }
            atoms.push(entity_atom(entity, snapshot, revision)?);
        }

        Ok(atoms)
    }
}

fn snapshot_revision(snapshot: &CanonicalSnapshot) -> RagResult<&str> {
    snapshot
        .snapshot
        .as_ref()
        .map(|id| id.0.as_str())
        .filter(|id| !id.trim().is_empty())
        .ok_or_else(|| RagError::Provider("Missing Athanor snapshot identity".into()))
}

fn validate_source(source: &RagSourceRef) -> RagResult<()> {
    if source.source_id != ATHANOR_SOURCE_ID
        || source.external_id.trim().is_empty()
        || source.revision.trim().is_empty()
    {
        return Err(RagError::Provider("Invalid Athanor document source".into()));
    }
    Ok(())
}

fn entity_source(entity: &Entity, revision: &str) -> RagResult<RagSourceRef> {
    if let Some(rag) = entity.payload.get("rag") {
        let source = serde_json::from_value(rag["source"].clone())
            .map_err(|_| RagError::Provider("Invalid Athanor chunk source".into()))?;
        validate_source(&source)?;
        return Ok(source);
    }
    Ok(source_ref(
        &entity.id.0,
        revision,
        entity.source.as_ref().map(|source| source.path.clone()),
    ))
}

// A project is the unit of access. Reject mixed or incomplete ownership
// before even building a search index, including on a direct expansion.
fn validate_snapshot(snapshot: &CanonicalSnapshot, tenant_id: Uuid) -> RagResult<()> {
    let revision = snapshot_revision(snapshot)?;
    let tenant = tenant_id.to_string();
    for entity in &snapshot.entities {
        let chunk = entity.id.0.starts_with("rag:") || entity.payload.get("rag").is_some();
        if (chunk || entity.payload.get("tenant_id").is_some())
            && entity.payload.get("tenant_id").and_then(|id| id.as_str()) != Some(tenant.as_str())
        {
            return Err(RagError::Provider("Athanor project tenant mismatch".into()));
        }
        if chunk {
            let rag = &entity.payload["rag"];
            if !rag["text"]
                .as_str()
                .is_some_and(|text| !text.trim().is_empty())
                || !matches!((rag["start_byte"].as_u64(), rag["end_byte"].as_u64()), (Some(start), Some(end)) if start < end)
            {
                return Err(RagError::Provider("Invalid Athanor document chunk".into()));
            }
            entity_source(entity, revision)?;
        }
    }
    Ok(())
}

fn entity_atom(
    entity: &Entity,
    snapshot: &CanonicalSnapshot,
    revision: &str,
) -> RagResult<RagAtom> {
    let locator = entity.source.as_ref().map(|source| source.path.clone());
    let rag_payload = entity.payload.get("rag");
    let source = entity_source(entity, revision)?;
    let mut path = locator.into_iter().collect::<Vec<_>>();
    if let Some(range) = rag_payload
        .and_then(|payload| payload.get("start_byte").zip(payload.get("end_byte")))
        .and_then(|(start, end)| Some(format!("bytes:{}-{}", start.as_u64()?, end.as_u64()?)))
    {
        path.push(range);
    }
    let text = rag_payload
        .and_then(|payload| payload.get("text"))
        .and_then(|text| text.as_str())
        .map(str::to_string)
        .unwrap_or_else(|| entity_text(entity));
    let related_atom_ids = snapshot
        .relations
        .iter()
        .filter_map(|relation| {
            if relation.from == entity.id {
                Some(relation.to.0.clone())
            } else if relation.to == entity.id {
                Some(relation.from.0.clone())
            } else {
                None
            }
        })
        .collect();
    Ok(RagAtom {
        atom_id: entity.id.0.clone(),
        source,
        text,
        path,
        related_atom_ids,
        metadata: json!({
            "stable_key": entity.stable_key.0,
            "kind": &entity.kind,
        }),
    })
}

fn ingestion_batch(
    previous: Option<CanonicalSnapshot>,
    snapshot: &SnapshotId,
    request: &RagIngestRequest,
    chunks: &[RagChunk],
) -> SnapshotBatch {
    let mut batch = previous
        .map(|previous| SnapshotBatch {
            entities: previous.entities,
            facts: previous
                .facts
                .into_iter()
                .map(|mut fact| {
                    fact.snapshot = snapshot.clone();
                    fact
                })
                .collect(),
            relations: previous
                .relations
                .into_iter()
                .map(|mut relation| {
                    relation.snapshot = snapshot.clone();
                    relation
                })
                .collect(),
            diagnostics: previous
                .diagnostics
                .into_iter()
                .map(|mut diagnostic| {
                    diagnostic.snapshot = snapshot.clone();
                    diagnostic
                })
                .collect(),
        })
        .unwrap_or_default();

    batch
        .entities
        .retain(|entity| !belongs_to_document(entity, request));
    batch
        .entities
        .extend(chunks.iter().map(|chunk| chunk_entity(request, chunk)));
    batch
}

fn belongs_to_document(entity: &Entity, request: &RagIngestRequest) -> bool {
    let Some(rag) = entity.payload.get("rag") else {
        return false;
    };
    let Some(source) = rag.get("source") else {
        return false;
    };
    let tenant_matches = entity
        .payload
        .get("tenant_id")
        .and_then(|tenant| tenant.as_str())
        .is_some_and(|tenant| tenant == request.tenant_id.to_string());
    let source_matches = source
        .get("source_id")
        .and_then(|source_id| source_id.as_str())
        .is_some_and(|source_id| source_id == request.document.source.source_id)
        && source
            .get("external_id")
            .and_then(|external_id| external_id.as_str())
            .is_some_and(|external_id| external_id == request.document.source.external_id);
    tenant_matches && source_matches
}

fn chunk_entity(request: &RagIngestRequest, chunk: &RagChunk) -> Entity {
    let locator = chunk.source.locator.clone().unwrap_or_else(|| {
        format!(
            "rag://{}/{}",
            chunk.source.source_id, chunk.source.external_id
        )
    });
    let title = request
        .document
        .title
        .clone()
        .or_else(|| Some(format!("RAG chunk {}", chunk.ordinal)));
    Entity {
        id: EntityId(format!("rag:{}", chunk.chunk_id)),
        stable_key: StableKey(format!("rag:{}", chunk.chunk_id)),
        kind: EntityKind::DocumentationSection,
        name: chunk.chunk_id.clone(),
        title,
        source: Some(SourceLocation {
            path: locator,
            line_start: None,
            line_end: None,
        }),
        language: None,
        aliases: vec![chunk.source.external_id.clone()],
        ownership: Vec::new(),
        payload: json!({
            "summary": chunk.text,
            "tenant_id": request.tenant_id.to_string(),
            "rag": chunk,
        }),
    }
}

fn source_ref(external_id: &str, revision: &str, locator: Option<String>) -> RagSourceRef {
    RagSourceRef {
        source_id: ATHANOR_SOURCE_ID.to_string(),
        revision: revision.to_string(),
        external_id: external_id.to_string(),
        locator,
    }
}

// The selected project can have a custom store, including a new directory
// on first ingestion. Follow existing symlinks before accepting that path.
async fn check_storage_path(root: &Path, path: &str) -> RagResult<()> {
    let outside =
        || RagError::Provider("Athanor storage must be inside the selected project".into());
    let mut current = root.to_owned();
    for component in Path::new(path)
        .strip_prefix(root)
        .unwrap_or(Path::new(path))
        .components()
    {
        match component {
            std::path::Component::CurDir => continue,
            std::path::Component::Normal(name) => current.push(name),
            _ => return Err(outside()),
        }
        match tokio::fs::symlink_metadata(&current).await {
            Ok(info) if info.is_symlink() => {
                current = canonical_root(&current).await?;
                if !current.starts_with(root) {
                    return Err(outside());
                }
            }
            Ok(_) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(provider_error(error)),
        }
    }
    Ok(())
}

async fn canonical_root(root: &Path) -> RagResult<PathBuf> {
    tokio::fs::canonicalize(root).await.map_err(provider_error)
}

fn provider_error(error: impl std::fmt::Display) -> RagError {
    RagError::Provider(error.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

    use rustok_ai::{
        RagChunkingPolicy, RagDocument, RagIngestionCoordinator, RagRetrievalStrategy,
        chunk_document,
    };

    #[tokio::test]
    async fn publishes_and_retrieves_chunks_through_athanor_snapshot() {
        let dir = tempfile::tempdir().expect("test root should be created");
        let root = dir.path().to_path_buf();
        std::fs::write(
            root.join("athanor.toml"),
            "[storage]\npath = 'project-data'\n",
        )
        .expect("write configured storage path");
        let tenant_id = Uuid::new_v4();
        let adapter = Arc::new(AthanorRagAdapter::production(
            AthanorRagConfig::new(&root, tenant_id, 8).expect("config should be valid"),
        ));
        let coordinator = RagIngestionCoordinator::new(adapter.clone());
        let request = RagIngestRequest {
            tenant_id,
            document: RagDocument {
                source: RagSourceRef {
                    source_id: ATHANOR_SOURCE_ID.to_string(),
                    revision: "rev-1".to_string(),
                    external_id: "manual-doc".to_string(),
                    locator: Some("docs/manual.md".to_string()),
                },
                title: Some("Manual".to_string()),
                text: "Athanor stores durable knowledge for retrieval. This chunk is searchable."
                    .to_string(),
                metadata: json!({"kind": "manual"}),
            },
            chunking: RagChunkingPolicy {
                max_chars: 32,
                overlap_chars: 4,
            },
        };
        let expected_chunks =
            chunk_document(&request.document, request.chunking).expect("chunking works");
        let mut invalid_chunks = expected_chunks.clone();
        invalid_chunks[0].end_byte = usize::MAX;
        assert!(
            adapter
                .publish(request.clone(), invalid_chunks)
                .await
                .is_err()
        );
        let mut other_tenant = request.clone();
        other_tenant.tenant_id = Uuid::new_v4();
        assert!(coordinator.ingest(other_tenant).await.is_err());
        assert!(!root.join("project-data").exists());
        let result = coordinator
            .ingest(request.clone())
            .await
            .expect("Athanor publication works");

        assert_eq!(result.source, request.document.source);
        assert!(root.join("project-data").is_dir());
        assert_eq!(result.chunks, expected_chunks);
        let candidates = adapter
            .search(RagSearchRequest {
                tenant_id,
                query: "durable knowledge".to_string(),
                strategy: RagRetrievalStrategy::Hybrid,
                limit: 4,
                source_ids: vec![ATHANOR_SOURCE_ID.to_string()],
            })
            .await
            .expect("Tantivy search works");
        assert!(!candidates.is_empty());

        assert!(
            candidates
                .iter()
                .all(|candidate| candidate.source == request.document.source)
        );

        // A new publication between search and expansion must never replace
        // the evidence for an in-flight request.
        let mut replacement = request.clone();
        replacement.document.source.revision = "rev-2".to_string();
        replacement.document.text = "Replacement knowledge is published atomically.".to_string();
        let replacement_chunks = chunk_document(&replacement.document, replacement.chunking)
            .expect("replacement chunks");
        coordinator
            .ingest(replacement)
            .await
            .expect("replacement publication works");

        let atoms = adapter
            .expand_structure(RagExpandRequest {
                tenant_id,
                atom_ids: candidates
                    .iter()
                    .map(|candidate| candidate.atom_id.clone())
                    .collect(),
                max_atoms: candidates.len(),
            })
            .await
            .expect("chunk expansion works");
        assert!(!atoms.is_empty());
        assert!(
            atoms
                .iter()
                .all(|atom| atom.source == request.document.source)
        );
        assert!(
            atoms
                .iter()
                .all(|atom| atom.path.iter().any(|path| path.starts_with("bytes:")))
        );
        assert!(atoms.iter().any(|atom| atom.text.contains("knowledge")));

        let refreshed = AthanorRagAdapter::production(adapter.config.clone());
        let snapshot = refreshed
            .snapshot()
            .await
            .expect("snapshot remains readable");
        let rag_entities = snapshot
            .entities
            .iter()
            .filter(|entity| entity.payload.get("rag").is_some())
            .collect::<Vec<_>>();
        assert_eq!(rag_entities.len(), replacement_chunks.len());
        assert!(rag_entities.iter().all(|entity| {
            entity
                .payload
                .pointer("/rag/source/revision")
                .and_then(|revision| revision.as_str())
                == Some("rev-2")
        }));

        let mut invalid = snapshot.clone();
        invalid.entities[0].payload["rag"]["source"]["source_id"] = json!("foreign");
        assert!(validate_snapshot(&invalid, tenant_id).is_err());
        invalid.entities[0].payload["rag"]["source"] = json!(null);
        assert!(validate_snapshot(&invalid, tenant_id).is_err());
        invalid.entities[0].payload["rag"] = json!(null);
        assert!(validate_snapshot(&invalid, tenant_id).is_err());
        let mut unowned = snapshot.clone();
        unowned.entities[0].payload["tenant_id"] = json!(null);
        assert!(validate_snapshot(&unowned, tenant_id).is_err());

        let foreign_tenant = Uuid::new_v4();
        let foreign = Arc::new(AthanorRagAdapter::production(
            AthanorRagConfig::new(&root, foreign_tenant, 8).expect("foreign configuration"),
        ));
        assert!(
            foreign
                .expand_structure(RagExpandRequest {
                    tenant_id: foreign_tenant,
                    atom_ids: vec![snapshot.entities[0].id.0.clone()],
                    max_atoms: 1,
                })
                .await
                .is_err()
        );
        let mut wrong_owner = request;
        wrong_owner.tenant_id = foreign_tenant;
        assert!(
            RagIngestionCoordinator::new(foreign)
                .ingest(wrong_owner)
                .await
                .is_err()
        );

        dir.close().expect("remove project fixture");
    }

    #[tokio::test]
    async fn denies_invalid_requests_before_opening_the_project() -> anyhow::Result<()> {
        let project = tempfile::tempdir()?;
        let tenant_id = Uuid::new_v4();
        let adapter =
            AthanorRagAdapter::production(AthanorRagConfig::new(project.path(), tenant_id, 8)?);
        let mut request = RagSearchRequest {
            tenant_id,
            query: "test".into(),
            strategy: RagRetrievalStrategy::Structure,
            limit: 8,
            source_ids: Vec::new(),
        };
        let denied = async |request, reason: &str| {
            let error = adapter.search(request).await.expect_err("invalid request");
            assert!(error.to_string().contains(reason), "{error}");
        };
        request.tenant_id = Uuid::new_v4();
        denied(request.clone(), "tenant").await;
        let expansion = RagExpandRequest {
            tenant_id: request.tenant_id,
            atom_ids: vec!["test".into()],
            max_atoms: 1,
        };
        let error = adapter
            .expand_structure(expansion)
            .await
            .expect_err("wrong tenant");
        assert!(error.to_string().contains("tenant"));

        request.tenant_id = tenant_id;
        request.source_ids.push("other".into());
        denied(request.clone(), "source").await;
        request.source_ids.push(ATHANOR_SOURCE_ID.into());
        denied(request.clone(), "source").await;
        request.source_ids.clear();
        request.strategy = RagRetrievalStrategy::Vector;
        denied(request.clone(), "vector").await;
        request.strategy = RagRetrievalStrategy::Structure;
        for limit in [0, 9] {
            request.limit = limit;
            denied(request.clone(), "limit").await;
        }
        request.limit = 8;
        request.query.clear();
        denied(request, "empty").await;
        assert!(!adapter.snapshot.initialized());
        Ok(())
    }
}
