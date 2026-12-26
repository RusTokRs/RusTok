//! Starter templates catalog (presets) for quick page creation.
use base64::{Engine as _, engine::general_purpose::STANDARD as BASE64};
use chrono::Utc;
use rustok_page_builder_ports::render::PageBuilderDocumentRenderingPort;
use rustok_page_builder_ports::static_landing::PageBuilderStaticLandingPort;
use sea_orm::{
    ActiveValue::Set,
    ColumnTrait, ConnectionTrait, DatabaseConnection, DbErr, EntityTrait, FromQueryResult,
    QueryFilter, QueryResult, QuerySelect, Select,
    sea_query::{Expr, OnConflict},
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};
use tracing::instrument;
use uuid::Uuid;

use rustok_api::{Action, Resource};
use rustok_core::{PermissionScope, SecurityContext};

use super::page::{
    begin_page_read_snapshot, content_has_symbol_instances, load_site_symbols_for_locale,
    normalize_locale, replace_symbol_block, resolve_content_symbols, strip_site_symbol_projection,
};
use super::page_template::{PageTemplateService, supports_layout_assignment};
use crate::entities::{page, page_body, page_body_draft, page_starter};
use crate::error::{PagesError, PagesResult};
use crate::services::rbac::can_read_page_source;

#[derive(Debug)]
pub enum StarterPreview {
    Html(String),
    MissingSections(Vec<String>),
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct PageStarterRecord<Body = serde_json::Value> {
    pub id: Uuid,
    pub key: String,
    pub category: String,
    pub name: String,
    pub description: Option<String>,
    pub thumbnail_url: Option<String>,
    pub default_template_key: String,
    pub content: Body,
    /// None for built-ins; tenant-owned rows carry a compare-and-swap token.
    pub revision: Option<Uuid>,
}

impl<Body> PageStarterRecord<Body> {
    pub(crate) fn map_content<Output>(
        self,
        map: impl FnOnce(Body) -> Output,
    ) -> PageStarterRecord<Output> {
        PageStarterRecord {
            id: self.id,
            key: self.key,
            category: self.category,
            name: self.name,
            description: self.description,
            thumbnail_url: self.thumbnail_url,
            default_template_key: self.default_template_key,
            revision: self.revision,
            content: map(self.content),
        }
    }
}

impl FromQueryResult for PageStarterRecord<()> {
    fn from_query_result(row: &QueryResult, prefix: &str) -> Result<Self, DbErr> {
        Ok(Self {
            id: row.try_get(prefix, "id")?,
            key: row.try_get(prefix, "starter_key")?,
            category: row.try_get(prefix, "category")?,
            name: row.try_get(prefix, "name")?,
            description: row.try_get(prefix, "description")?,
            thumbnail_url: row.try_get(prefix, "thumbnail_url")?,
            default_template_key: row.try_get(prefix, "default_template_key")?,
            revision: Some(row.try_get(prefix, "revision")?),
            content: (),
        })
    }
}

fn starter_rows(tenant_id: Uuid) -> Select<page_starter::Entity> {
    page_starter::Entity::find().filter(page_starter::Column::TenantId.eq(tenant_id))
}

fn starter_summary_rows(tenant_id: Uuid) -> Select<page_starter::Entity> {
    use page_starter::Column;
    starter_rows(tenant_id).select_only().columns([
        Column::Id,
        Column::StarterKey,
        Column::Category,
        Column::Name,
        Column::Description,
        Column::ThumbnailUrl,
        Column::DefaultTemplateKey,
        Column::Revision,
    ])
}

fn merge_catalog<Body>(
    builtins: impl IntoIterator<Item = PageStarterRecord<Body>>,
    tenant_rows: impl IntoIterator<Item = PageStarterRecord<Body>>,
    category: Option<&str>,
) -> Vec<PageStarterRecord<Body>> {
    // Merge before filtering: a tenant override in a different category
    // must hide the built-in instead of revealing it under the old category.
    let catalog: std::collections::BTreeMap<_, _> = builtins
        .into_iter()
        .chain(tenant_rows)
        .map(|starter| (starter.key.clone(), starter))
        .collect();
    let category = category.map(str::trim).filter(|value| !value.is_empty());
    catalog
        .into_values()
        .filter(|starter| category.is_none_or(|value| starter.category.eq_ignore_ascii_case(value)))
        .collect()
}

impl TryFrom<page_starter::Model> for PageStarterRecord {
    type Error = PagesError;

    fn try_from(mut row: page_starter::Model) -> PagesResult<Self> {
        // Older rows can contain a snapshot. Ignore it on read without changing
        // the row or its revision; the catalog owns only the linked blueprint.
        strip_embedded_symbol_catalog(&mut row.content);
        Ok(Self {
            id: row.id,
            key: row.starter_key,
            category: row.category,
            name: row.name,
            description: row.description,
            thumbnail_url: row.thumbnail_url,
            default_template_key: row.default_template_key,
            content: row.content,
            revision: Some(row.revision),
        })
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct SavePageStarterInput {
    pub key: String,
    pub category: String,
    pub name: String,
    pub description: Option<String>,
    pub thumbnail_url: Option<String>,
    pub default_template_key: Option<String>,
    pub content: serde_json::Value,
    /// None creates a tenant row; updates require its last observed token.
    pub expected_revision: Option<Uuid>,
}

/// Create a new tenant starter from the exact selected catalog source.
#[derive(Clone, Debug)]
pub struct CopyPageStarterInput {
    pub source_key: String,
    pub expected_source_revision: Option<Uuid>,
    pub key: String,
    pub name: String,
}

/// Update metadata without replacing the starter document.
#[derive(Clone, Debug)]
pub struct UpdatePageStarterMetadataInput {
    pub key: String,
    pub category: String,
    pub name: String,
    pub description: Option<String>,
    /// None preserves the stored cover; Some(None) clears it.
    pub thumbnail_url: Option<Option<String>>,
    pub default_template_key: String,
    pub expected_revision: Uuid,
}

/// Create-only snapshot of one persisted page working copy, never the browser's unsaved draft.
#[derive(Clone, Debug)]
pub struct SavePageStarterFromPageInput {
    pub page_id: Uuid,
    pub locale: String,
    pub key: String,
    pub category: String,
    pub name: String,
    pub description: Option<String>,
}

/// Recover an exported Fly draft as a new catalog entry without a source row.
pub struct RecoverPageStarterInput {
    pub key: String,
    pub name: String,
    pub category: String,
    pub locale: String,
    pub content_json: String,
}

/// Replace only the document of an observed tenant starter with a saved page body.
#[derive(Clone, Debug)]
pub struct ReplacePageStarterFromPageInput {
    pub page_id: Uuid,
    pub locale: String,
    pub key: String,
    pub expected_revision: Uuid,
}

struct CapturedPageWorkingCopy {
    locale: String,
    state: &'static str,
    revision: String,
    content: serde_json::Value,
    layout_key: String,
}

#[derive(Clone, Debug)]
pub struct SavedPageStarterSnapshot {
    pub starter: PageStarterRecord,
    pub source_locale: String,
    pub source_state: String,
    pub source_revision: String,
}

/// The authoring body and write token observed together on one tenant row.
#[derive(Clone, Debug)]
pub struct PageStarterEditorSnapshot {
    pub revision: Uuid,
    pub content_json: String,
}

/// A read-only recovery preview identified by its position in the input blueprint.
#[derive(Clone, Debug)]
pub struct StarterRecoveryPreview {
    pub html: String,
    pub page_index: u32,
    pub page_count: u32,
}

#[derive(Clone)]
pub struct PageStarterService {
    db: DatabaseConnection,
    builder_computations: super::builder_computations::BuilderComputations,
}

impl PageStarterService {
    pub fn new(db: DatabaseConnection) -> Self {
        Self {
            db,
            builder_computations: Default::default(),
        }
    }

    /// Preview computations are selected by the host; storage operations need neither.
    pub fn with_builder_computations_host(
        mut self,
        host: Option<&rustok_api::HostRuntimeContext>,
    ) -> Self {
        self.builder_computations =
            super::builder_computations::BuilderComputations::from_host(host);
        self
    }

    /// Lists built-ins and tenant starters, with tenant records overriding built-ins by key.
    /// Category filtering is applied after overrides, matching `get` for every key.
    pub async fn list(
        &self,
        tenant_id: Uuid,
        security: &SecurityContext,
        category: Option<&str>,
    ) -> PagesResult<Vec<PageStarterRecord>> {
        require_scope(security, Action::Read)?;
        let custom_rows: Vec<PageStarterRecord> = starter_rows(tenant_id)
            .all(&self.db)
            .await?
            .into_iter()
            .map(TryInto::try_into)
            .collect::<PagesResult<Vec<_>>>()?;

        Ok(merge_catalog(builtin_starters()?, custom_rows, category))
    }

    /// Lists the same catalog without reading tenant document bodies.
    pub async fn list_summaries(
        &self,
        tenant_id: Uuid,
        security: &SecurityContext,
        category: Option<&str>,
    ) -> PagesResult<Vec<PageStarterRecord<()>>> {
        require_scope(security, Action::Read)?;
        let rows = starter_summary_rows(tenant_id)
            .into_model::<PageStarterRecord<()>>()
            .all(&self.db)
            .await?;
        let builtins = builtin_starters()?
            .into_iter()
            .map(|row| row.map_content(|_| ()));
        Ok(merge_catalog(builtins, rows, category))
    }

    /// Gets a single starter by key.
    pub async fn get(
        &self,
        tenant_id: Uuid,
        security: &SecurityContext,
        key: &str,
    ) -> PagesResult<Option<PageStarterRecord>> {
        Self::get_on(&self.db, tenant_id, security, key).await
    }

    async fn get_on(
        conn: &impl ConnectionTrait,
        tenant_id: Uuid,
        security: &SecurityContext,
        key: &str,
    ) -> PagesResult<Option<PageStarterRecord>> {
        require_scope(security, Action::Read)?;
        let key = key.trim();
        let custom = page_starter::Entity::find()
            .filter(page_starter::Column::TenantId.eq(tenant_id))
            .filter(page_starter::Column::StarterKey.eq(key))
            .one(conn)
            .await?
            .map(TryInto::try_into)
            .transpose()?;

        if custom.is_some() {
            return Ok(custom);
        }

        Ok(builtin_starters()?.into_iter().find(|s| s.key == key))
    }

    /// Capture the exact-locale persisted working copy. No unsaved browser state is read.
    /// Source reads and the starter insert are not a single revision-locked transaction;
    /// the returned token identifies the body that was actually captured.
    pub async fn save_from_page(
        &self,
        tenant_id: Uuid,
        security: &SecurityContext,
        input: SavePageStarterFromPageInput,
    ) -> PagesResult<SavedPageStarterSnapshot> {
        require_scope(security, Action::Manage)?;
        require_unused_builtin_key(&input.key)?;
        let captured = self
            .capture_page_working_copy(tenant_id, security, input.page_id, &input.locale)
            .await?;
        let starter = self
            .save(
                tenant_id,
                security,
                SavePageStarterInput {
                    key: input.key,
                    category: input.category,
                    name: input.name,
                    description: input.description,
                    thumbnail_url: None,
                    default_template_key: Some(captured.layout_key),
                    content: captured.content,
                    expected_revision: None,
                },
            )
            .await?;
        Ok(SavedPageStarterSnapshot {
            starter,
            source_locale: captured.locale,
            source_state: captured.state.to_string(),
            source_revision: captured.revision,
        })
    }

    /// The observed tenant revision fences replacement against edits, deletion and recreation.
    /// The page is only read and no shared symbol or existing page is changed.
    pub async fn replace_from_page(
        &self,
        tenant_id: Uuid,
        security: &SecurityContext,
        input: ReplacePageStarterFromPageInput,
    ) -> PagesResult<SavedPageStarterSnapshot> {
        require_scope(security, Action::Manage)?;
        let key = input.key.trim();
        fly::validate_identifier(key)
            .map_err(|err| PagesError::validation(format!("Invalid starter key: {err}")))?;
        let row = page_starter::Entity::find()
            .filter(page_starter::Column::TenantId.eq(tenant_id))
            .filter(page_starter::Column::StarterKey.eq(key))
            .filter(page_starter::Column::Revision.eq(input.expected_revision))
            .one(&self.db)
            .await?
            .ok_or_else(starter_conflict)?;
        let mut starter = PageStarterRecord::try_from(row)?;
        let captured = self
            .capture_page_working_copy(tenant_id, security, input.page_id, &input.locale)
            .await?;
        validate_starter_content(&captured.content)?;
        let revision = self
            .update_document_at_revision(tenant_id, key, input.expected_revision, &captured.content)
            .await?;

        starter.content = captured.content;
        starter.revision = Some(revision);
        Ok(SavedPageStarterSnapshot {
            starter,
            source_locale: captured.locale,
            source_state: captured.state.to_string(),
            source_revision: captured.revision,
        })
    }

    /// Open the exact observed tenant starter, or the current one for an explicit
    /// comparison. Neither selection falls back to a built-in or acquires a write lease.
    pub async fn open_editor(
        &self,
        tenant_id: Uuid,
        security: &SecurityContext,
        key: &str,
        expected_revision: Option<Uuid>,
        locale: &str,
    ) -> PagesResult<PageStarterEditorSnapshot> {
        require_scope(security, Action::Manage)?;
        let locale = normalize_locale(locale)?;
        let starter = Self::get_on(&self.db, tenant_id, security, key)
            .await?
            .ok_or_else(starter_conflict)?;
        let revision = starter.revision.ok_or_else(starter_conflict)?;
        if expected_revision.is_some_and(|expected| expected != revision) {
            return Err(starter_conflict());
        }
        let mut document = decode_thin_starter_blueprint(&starter.content)?;
        document.set_document_kind(fly::DocumentKind::StarterPreset);
        if fly::document_has_symbol_instances(&document) {
            let symbols = load_site_symbols_for_locale(&self.db, tenant_id, &locale).await?;
            fly::set_symbol_descriptors(&mut document, symbols);
        }
        // Missing dependencies are shown as preview errors, so the editor can
        // still open the layer tree and repair references.
        let content_json = serde_json::to_string(&encode_starter_editor_document(&document)?)
            .map_err(|error| {
                PagesError::validation(format!("Cannot serialize starter: {error}"))
            })?;
        Ok(PageStarterEditorSnapshot {
            revision,
            content_json,
        })
    }

    /// Save only the edited blueprint. Catalog metadata and site symbols have
    /// separate commands; their contents are never written from this editor.
    pub async fn save_editor_document(
        &self,
        tenant_id: Uuid,
        security: &SecurityContext,
        key: &str,
        expected_revision: Uuid,
        locale: &str,
        mut content: serde_json::Value,
    ) -> PagesResult<Uuid> {
        require_scope(security, Action::Manage)?;
        let locale = normalize_locale(locale)?;
        let key = key.trim();
        fly::validate_identifier(key)
            .map_err(|err| PagesError::validation(format!("Invalid starter key: {err}")))?;
        self.validate_editor_blueprint(tenant_id, &locale, &mut content)
            .await?;
        validate_starter_content(&content)?;
        self.update_document_at_revision(tenant_id, key, expected_revision, &content)
            .await
    }

    /// Imports a portable starter body at a newly chosen key. No existing row,
    /// built-in template, shared section, or installed page is changed.
    pub async fn recover_editor_draft(
        &self,
        tenant_id: Uuid,
        security: &SecurityContext,
        input: RecoverPageStarterInput,
    ) -> PagesResult<PageStarterRecord> {
        require_scope(security, Action::Manage)?;
        let locale = normalize_locale(&input.locale)?;
        require_unused_builtin_key(&input.key)?;
        let mut content = parse_recovery_content(&input.content_json)?;
        self.validate_editor_blueprint(tenant_id, &locale, &mut content)
            .await?;
        self.save(
            tenant_id,
            security,
            SavePageStarterInput {
                key: input.key,
                name: input.name,
                category: input.category,
                description: None,
                thumbnail_url: None,
                default_template_key: None,
                content,
                expected_revision: None,
            },
        )
        .await
    }

    /// Render an exact zero-based page in a recovery body without creating a row.
    pub async fn preview_recovery_draft(
        &self,
        tenant_id: Uuid,
        security: &SecurityContext,
        locale: &str,
        content_json: &str,
        page_index: u32,
    ) -> PagesResult<StarterRecoveryPreview> {
        require_scope(security, Action::Manage)?;
        let locale = normalize_locale(locale)?;
        let mut content = parse_recovery_content(content_json)?;
        let document = self
            .validate_editor_blueprint(tenant_id, &locale, &mut content)
            .await?;
        let page_count = u32::try_from(document.project().pages.len())
            .map_err(|_| PagesError::validation("Starter preview contains too many pages"))?;
        if page_index >= page_count {
            return Err(PagesError::validation(
                "Starter preview page index is out of range",
            ));
        }
        let index = usize::try_from(page_index)
            .map_err(|_| PagesError::validation("Starter preview page index is out of range"))?;
        // Cloning enforces the same identity checks as creating a new starter and
        // turns the blueprint into the page shape consumed by the static renderer.
        let page_document = clone_starter_document(&document)?;
        let mut resolved = fly::resolve_symbol_instances(&page_document)
            .map_err(|error| PagesError::validation(format!("Invalid starter symbols: {error}")))?;
        strip_site_symbol_projection(&mut resolved.project_mut().extensions);
        let project = encode_starter_editor_document(&resolved)?;
        let html = render_starter_preview(
            self.builder_computations.renderer()?,
            sanitize_starter_preview_body(self.builder_computations.static_landing()?, &project)?,
            fly::PageSelection::Index(index),
        )?;
        Ok(StarterRecoveryPreview {
            html,
            page_index,
            page_count,
        })
    }

    async fn validate_editor_blueprint(
        &self,
        tenant_id: Uuid,
        locale: &str,
        content: &mut serde_json::Value,
    ) -> PagesResult<fly::ProjectDocument> {
        strip_embedded_symbol_catalog(content);
        let mut document = decode_thin_starter_blueprint(content)?;
        if document.document_kind() != fly::DocumentKind::StarterPreset {
            return Err(PagesError::validation("Expected a Fly starter blueprint"));
        }
        if fly::document_has_symbol_instances(&document) {
            let symbols = load_site_symbols_for_locale(&self.db, tenant_id, locale).await?;
            fly::set_symbol_descriptors(&mut document, symbols);
            fly::resolve_symbol_instances(&document).map_err(|error| {
                PagesError::validation(format!("Invalid starter symbols: {error}"))
            })?;
        }
        let report = fly::validate_project(
            &document,
            &fly::RegistrySet::with_builtins(),
            fly::ValidationLimits::default(),
        );
        if let Some(error) = report.errors().next() {
            return Err(PagesError::validation(error.message.clone()));
        }
        Ok(document)
    }

    async fn update_document_at_revision(
        &self,
        tenant_id: Uuid,
        key: &str,
        expected_revision: Uuid,
        content: &serde_json::Value,
    ) -> PagesResult<Uuid> {
        let revision = Uuid::new_v4();
        let write = page_starter::Entity::update_many()
            .col_expr(page_starter::Column::Content, Expr::value(content.clone()))
            .col_expr(page_starter::Column::Revision, Expr::value(revision))
            .col_expr(page_starter::Column::UpdatedAt, Expr::value(Utc::now()))
            .filter(page_starter::Column::TenantId.eq(tenant_id))
            .filter(page_starter::Column::StarterKey.eq(key))
            .filter(page_starter::Column::Revision.eq(expected_revision))
            .exec(&self.db)
            .await?;
        if write.rows_affected != 1 {
            return Err(starter_conflict());
        }

        Ok(revision)
    }

    async fn capture_page_working_copy(
        &self,
        tenant_id: Uuid,
        security: &SecurityContext,
        page_id: Uuid,
        locale: &str,
    ) -> PagesResult<CapturedPageWorkingCopy> {
        let locale = normalize_locale(locale)?;
        let snapshot = begin_page_read_snapshot(&self.db).await?;
        let page = page::Entity::find_by_id(page_id)
            .filter(page::Column::TenantId.eq(tenant_id))
            .one(&snapshot)
            .await?
            .ok_or_else(|| PagesError::validation("Source page not found"))?;
        if !can_read_page_source(security, page.author_id) {
            return Err(PagesError::forbidden("Permission denied"));
        }
        let draft = page_body_draft::Entity::find()
            .filter(page_body_draft::Column::TenantId.eq(tenant_id))
            .filter(page_body_draft::Column::PageId.eq(page.id))
            .filter(page_body_draft::Column::Locale.eq(&locale))
            .one(&snapshot)
            .await?;
        let (content, format, revision, state) = if let Some(body) = draft {
            (
                body.content,
                body.format,
                body.updated_at.to_string(),
                "draft",
            )
        } else {
            let body = page_body::Entity::find()
                .filter(page_body::Column::TenantId.eq(tenant_id))
                .filter(page_body::Column::PageId.eq(page.id))
                .filter(page_body::Column::Locale.eq(&locale))
                .one(&snapshot)
                .await?
                .ok_or_else(|| PagesError::validation("No saved page document for this locale"))?;
            (
                body.content,
                body.format,
                body.updated_at.to_string(),
                "current",
            )
        };
        snapshot.commit().await?;
        if format != rustok_page_builder_ports::document::PAGE_BUILDER_DOCUMENT_FORMAT {
            return Err(PagesError::validation(
                "Source is not a Page Builder document",
            ));
        }
        let mut content: serde_json::Value = serde_json::from_str(&content)
            .map_err(|error| PagesError::validation(format!("Invalid source document: {error}")))?;
        strip_embedded_symbol_catalog(&mut content);
        Ok(CapturedPageWorkingCopy {
            content,
            locale,
            state,
            revision,
            layout_key: page.template,
        })
    }

    /// Insert a distinct tenant-owned snapshot; never replace any catalog key.
    /// The source precondition is checked against the exact row being copied,
    /// not re-read after picking its document and metadata.
    pub async fn copy(
        &self,
        tenant_id: Uuid,
        security: &SecurityContext,
        input: CopyPageStarterInput,
    ) -> PagesResult<PageStarterRecord> {
        require_scope(security, Action::Manage)?;
        require_unused_builtin_key(&input.key)?;
        let source = Self::get_selected_on(
            &self.db,
            tenant_id,
            security,
            &input.source_key,
            input.expected_source_revision,
        )
        .await?;
        self.save(
            tenant_id,
            security,
            SavePageStarterInput {
                key: input.key,
                name: input.name,
                category: source.category,
                description: source.description,
                thumbnail_url: source.thumbnail_url,
                default_template_key: Some(source.default_template_key),
                content: source.content,
                expected_revision: None,
            },
        )
        .await
        .map_err(|error| {
            if matches!(error, PagesError::StarterRevisionConflict) {
                PagesError::validation("A starter already uses the destination key")
            } else {
                error
            }
        })
    }

    /// Saves a starter preset into the tenant's library (creates or updates).
    pub async fn save(
        &self,
        tenant_id: Uuid,
        security: &SecurityContext,
        mut input: SavePageStarterInput,
    ) -> PagesResult<PageStarterRecord> {
        require_scope(security, Action::Manage)?;
        let key = input.key.trim();
        fly::validate_identifier(key)
            .map_err(|err| PagesError::validation(format!("Invalid starter key: {err}")))?;

        let category = input.category.trim();
        let name = input.name.trim();
        let default_template_key = input
            .default_template_key
            .as_deref()
            .unwrap_or("default")
            .trim();
        validate_metadata(category, name, default_template_key)?;

        strip_embedded_symbol_catalog(&mut input.content);
        validate_starter_content(&input.content)?;

        let now = Utc::now();
        let revision = Uuid::new_v4();
        let id = if let Some(expected) = input.expected_revision {
            let existing = page_starter::Entity::find()
                .filter(page_starter::Column::TenantId.eq(tenant_id))
                .filter(page_starter::Column::StarterKey.eq(key))
                .filter(page_starter::Column::Revision.eq(expected))
                .one(&self.db)
                .await?
                .ok_or_else(starter_conflict)?;
            let result = page_starter::Entity::update_many()
                .col_expr(
                    page_starter::Column::Category,
                    Expr::value(category.to_string()),
                )
                .col_expr(page_starter::Column::Name, Expr::value(name.to_string()))
                .col_expr(
                    page_starter::Column::Description,
                    Expr::value(input.description.clone()),
                )
                .col_expr(
                    page_starter::Column::ThumbnailUrl,
                    Expr::value(input.thumbnail_url.clone()),
                )
                .col_expr(
                    page_starter::Column::DefaultTemplateKey,
                    Expr::value(default_template_key.to_string()),
                )
                .col_expr(
                    page_starter::Column::Content,
                    Expr::value(input.content.clone()),
                )
                .col_expr(page_starter::Column::Revision, Expr::value(revision))
                .col_expr(page_starter::Column::UpdatedAt, Expr::value(now))
                .filter(page_starter::Column::TenantId.eq(tenant_id))
                .filter(page_starter::Column::StarterKey.eq(key))
                .filter(page_starter::Column::Revision.eq(expected))
                .exec(&self.db)
                .await?;
            if result.rows_affected != 1 {
                return Err(starter_conflict());
            }
            existing.id
        } else {
            let id = Uuid::new_v4();
            let inserted = page_starter::Entity::insert(page_starter::ActiveModel {
                id: Set(id),
                tenant_id: Set(tenant_id),
                starter_key: Set(key.to_string()),
                category: Set(category.to_string()),
                name: Set(name.to_string()),
                description: Set(input.description.clone()),
                thumbnail_url: Set(input.thumbnail_url.clone()),
                default_template_key: Set(default_template_key.to_string()),
                content: Set(input.content.clone()),
                revision: Set(revision),
                created_at: Set(now.into()),
                updated_at: Set(now.into()),
            })
            .on_conflict(
                OnConflict::columns([
                    page_starter::Column::TenantId,
                    page_starter::Column::StarterKey,
                ])
                .do_nothing()
                .to_owned(),
            )
            .exec_without_returning(&self.db)
            .await?;
            if inserted != 1 {
                return Err(starter_conflict());
            }
            id
        };

        Ok(PageStarterRecord {
            id,
            key: key.to_string(),
            category: category.to_string(),
            name: name.to_string(),
            description: input.description,
            thumbnail_url: input.thumbnail_url,
            default_template_key: default_template_key.to_string(),
            content: input.content,
            revision: Some(revision),
        })
    }

    /// Atomically update only metadata of an existing tenant row at its observed revision.
    /// Built-ins have no tenant row and cannot be implicitly overridden by this operation.
    #[instrument(skip(self, security))]
    pub async fn update_metadata(
        &self,
        tenant_id: Uuid,
        security: &SecurityContext,
        input: UpdatePageStarterMetadataInput,
    ) -> PagesResult<Uuid> {
        require_scope(security, Action::Manage)?;
        let key = input.key.trim();
        fly::validate_identifier(key)
            .map_err(|err| PagesError::validation(format!("Invalid starter key: {err}")))?;
        let category = input.category.trim();
        let name = input.name.trim();
        let layout = input.default_template_key.trim();
        validate_metadata(category, name, layout)?;
        let revision = Uuid::new_v4();
        let mut update = page_starter::Entity::update_many()
            .col_expr(
                page_starter::Column::Category,
                Expr::value(category.to_string()),
            )
            .col_expr(page_starter::Column::Name, Expr::value(name.to_string()))
            .col_expr(
                page_starter::Column::Description,
                Expr::value(input.description),
            )
            .col_expr(
                page_starter::Column::DefaultTemplateKey,
                Expr::value(layout.to_string()),
            )
            .col_expr(page_starter::Column::Revision, Expr::value(revision))
            .col_expr(page_starter::Column::UpdatedAt, Expr::value(Utc::now()))
            .filter(page_starter::Column::TenantId.eq(tenant_id))
            .filter(page_starter::Column::StarterKey.eq(key))
            .filter(page_starter::Column::Revision.eq(input.expected_revision));
        if let Some(thumbnail) = input.thumbnail_url {
            let url = validate_starter_thumbnail(thumbnail.as_deref())?;
            update = update.col_expr(page_starter::Column::ThumbnailUrl, Expr::value(url));
        }
        let result = update.exec(&self.db).await?;
        if result.rows_affected != 1 {
            return Err(starter_conflict());
        }
        Ok(revision)
    }

    /// Delete a tenant-owned row only at the observed revision. Deleting an
    /// override reveals the built-in with that key; built-ins have no row.
    #[instrument(skip(self, security))]
    pub async fn delete(
        &self,
        tenant_id: Uuid,
        security: &SecurityContext,
        key: &str,
        expected_revision: Uuid,
    ) -> PagesResult<()> {
        require_scope(security, Action::Manage)?;
        let key = key.trim();
        fly::validate_identifier(key)
            .map_err(|err| PagesError::validation(format!("Invalid starter key: {err}")))?;
        let result = page_starter::Entity::delete_many()
            .filter(page_starter::Column::TenantId.eq(tenant_id))
            .filter(page_starter::Column::StarterKey.eq(key))
            .filter(page_starter::Column::Revision.eq(expected_revision))
            .exec(&self.db)
            .await?;
        if result.rows_affected != 1 {
            return Err(starter_conflict());
        }
        Ok(())
    }

    /// Instantiates the exact catalog revision the caller selected. A null token
    /// means the caller selected a built-in, not an arbitrary tenant override.
    pub async fn instantiate_selected(
        &self,
        tenant_id: Uuid,
        security: &SecurityContext,
        key: &str,
        expected_revision: Option<Uuid>,
        locale: &str,
    ) -> PagesResult<String> {
        let locale = normalize_locale(locale)?;
        let starter =
            Self::get_selected_on(&self.db, tenant_id, security, key, expected_revision).await?;
        let document = Self::instantiate_starter(&starter)?;
        Self::bind_starter_symbols(&self.db, tenant_id, security, &locale, document).await
    }

    async fn bind_starter_symbols(
        conn: &impl ConnectionTrait,
        tenant_id: Uuid,
        security: &SecurityContext,
        locale: &str,
        document: String,
    ) -> PagesResult<String> {
        if !content_has_symbol_instances(&document)? {
            // The clone already contains only the starter body.
            return Ok(document);
        }
        // The response contains the full site catalog, whose authoring API requires manage.
        // Do not disclose it through the starter read endpoint to read-only principals.
        require_scope(security, Action::Manage)?;
        let symbols = load_site_symbols_for_locale(conn, tenant_id, locale).await?;
        let document = replace_symbol_block(&document, symbols)?;
        // Validate references without replacing linked instances in the authoring document.
        resolve_content_symbols(&document)?;
        Ok(document)
    }

    /// Render the observed starter with an explicitly chosen exact-locale layout.
    /// The starter suggestion is metadata only; omission and virtual default
    /// both show the body alone. No page or catalog entry is written.
    pub async fn preview_selected(
        &self,
        tenant_id: Uuid,
        security: &SecurityContext,
        key: &str,
        expected_revision: Option<Uuid>,
        locale: &str,
        layout_key: Option<&str>,
    ) -> PagesResult<StarterPreview> {
        let locale = normalize_locale(locale)?;
        let custom_layout = layout_key.filter(|key| *key != "default");
        if custom_layout.is_some() {
            require_scope(security, Action::Manage)?;
            if !supports_layout_assignment(self.db.get_database_backend()) {
                return Err(PagesError::validation(
                    "Non-default layouts are not supported on this database",
                ));
            }
        }
        let snapshot = begin_page_read_snapshot(&self.db).await?;
        let starter =
            Self::get_selected_on(&snapshot, tenant_id, security, key, expected_revision).await?;
        let blueprint = decode_thin_starter_blueprint(&starter.content)?;
        let page_document = clone_starter_document(&blueprint)?;
        let mut document = encode_instantiated_page(&page_document)?;
        if fly::document_has_symbol_instances(&page_document) {
            // Match the existing preview permission boundary before consulting the catalog.
            require_scope(security, Action::Manage)?;
            let symbols = load_site_symbols_for_locale(&snapshot, tenant_id, &locale).await?;
            let missing = missing_starter_section_keys(&page_document, &symbols)?;
            if !missing.is_empty() {
                snapshot.commit().await?;
                return Ok(StarterPreview::MissingSections(missing));
            }
            if custom_layout.is_none() {
                document = replace_symbol_block(&document, symbols)?;
            }
        }
        let project = if let Some(layout) = custom_layout {
            PageTemplateService::compose_assigned_preview_document(
                self.builder_computations.static_landing()?,
                &snapshot,
                tenant_id,
                layout,
                &locale,
                &document,
            )
            .await?
        } else {
            let resolved = resolve_content_symbols(&document)?;
            let project = serde_json::from_str(&resolved).map_err(|error| {
                PagesError::validation(format!("Invalid starter preview: {error}"))
            })?;
            sanitize_starter_preview_body(self.builder_computations.static_landing()?, &project)?
        };
        snapshot.commit().await?;
        render_starter_preview(
            self.builder_computations.renderer()?,
            project,
            fly::PageSelection::First,
        )
        .map(StarterPreview::Html)
    }

    async fn get_selected_on(
        conn: &impl ConnectionTrait,
        tenant_id: Uuid,
        security: &SecurityContext,
        key: &str,
        expected_revision: Option<Uuid>,
    ) -> PagesResult<PageStarterRecord> {
        let starter = Self::get_on(conn, tenant_id, security, key)
            .await?
            .ok_or_else(|| {
                if expected_revision.is_some() {
                    starter_conflict()
                } else {
                    PagesError::validation("Starter preset not found")
                }
            })?;
        if starter.revision != expected_revision {
            return Err(starter_conflict());
        }
        Ok(starter)
    }

    /// Clone a thin blueprint with new identities, but without a site symbol catalog.
    /// Use `instantiate_selected` before creating a page to bind the target locale's catalog.
    pub fn instantiate_starter(starter: &PageStarterRecord) -> PagesResult<String> {
        let document = decode_thin_starter_blueprint(&starter.content)?;
        let page_doc = clone_starter_document(&document)?;
        encode_instantiated_page(&page_doc)
    }
}

fn encode_instantiated_page(document: &fly::ProjectDocument) -> PagesResult<String> {
    let value = fly::GrapesJsCodec::encode_value(document).map_err(|error| {
        PagesError::validation(format!("Cannot encode instantiated page: {error}"))
    })?;
    serde_json::to_string(&value).map_err(|error| {
        PagesError::validation(format!("Cannot serialize instantiated page: {error}"))
    })
}

fn missing_starter_section_keys(
    document: &fly::ProjectDocument,
    definitions: &[serde_json::Value],
) -> PagesResult<Vec<String>> {
    let mut catalog = BTreeMap::new();
    for definition in definitions {
        let descriptor = fly::SymbolDescriptor::from_value(definition)
            .ok_or_else(|| PagesError::validation("Stored site symbol is malformed"))?;
        catalog.insert(descriptor.id, descriptor.components);
    }

    // Only visit dependencies reachable from a page in the starter. Unrelated
    // site symbols cannot contribute missing keys, and cycles cannot loop here.
    let mut pending = document
        .project()
        .pages
        .iter()
        .filter_map(|page| page.component.as_ref())
        .flat_map(|root| fly::symbol_references(std::slice::from_ref(root)))
        .collect::<Vec<_>>();
    let mut visited = BTreeSet::new();
    let mut missing = BTreeSet::new();
    while let Some(key) = pending.pop() {
        fly::validate_identifier(&key).map_err(|error| {
            PagesError::validation(format!("Invalid section reference: {error}"))
        })?;
        if !visited.insert(key.clone()) {
            continue;
        }
        if let Some(components) = catalog.get(&key) {
            pending.extend(fly::symbol_references(components));
        } else {
            missing.insert(key);
        }
    }
    Ok(missing.into_iter().collect())
}

fn parse_recovery_content(content: &str) -> PagesResult<serde_json::Value> {
    const MAX_RECOVERY_JSON_BYTES: usize = 1024 * 1024;
    if content.len() > MAX_RECOVERY_JSON_BYTES {
        return Err(PagesError::validation("Starter draft JSON exceeds 1 MiB"));
    }
    serde_json::from_str(content)
        .map_err(|error| PagesError::validation(format!("Invalid starter draft JSON: {error}")))
}

fn sanitize_starter_preview_body(
    engine: &dyn PageBuilderStaticLandingPort,
    project: &serde_json::Value,
) -> PagesResult<serde_json::Value> {
    engine
        .sanitize_static_landing_project(project)
        .map(|sanitized| sanitized.project_data().clone())
        .map_err(|error| PagesError::validation(format!("Unsafe starter preview: {error}")))
}

fn render_starter_preview(
    renderer: &dyn PageBuilderDocumentRenderingPort,
    project: serde_json::Value,
    page: fly::PageSelection,
) -> PagesResult<String> {
    let html = renderer
        .render_document_html(
            project,
            page,
            rustok_page_builder_ports::landing_artifact::static_publish_render_policy(),
        )
        .map_err(|error| {
            PagesError::validation(format!("Cannot render starter preview: {error}"))
        })?;
    isolate_starter_preview(html)
}

// Keep Fly's canonical opening and body markers so the embedding host can
// stamp its own stylesheet nonce. The policy cannot grant any network use.
fn isolate_starter_preview(mut html: String) -> PagesResult<String> {
    let stylesheet = fly::document_html_stylesheet(&html)
        .ok_or_else(|| PagesError::validation("Starter preview has no renderer envelope"))?;
    let hash = BASE64.encode(Sha256::digest(stylesheet.as_bytes()));
    // Put CSP ahead of authored head metadata and any resource hints.
    const VIEWPORT_END: &str = "initial-scale=1\">";
    let at = html
        .find(VIEWPORT_END)
        .map(|at| at + VIEWPORT_END.len())
        .ok_or_else(|| PagesError::validation("Starter preview has no viewport marker"))?;
    html.insert_str(
        at,
        &format!(
            "<meta http-equiv=\"Content-Security-Policy\" content=\"default-src 'none'; style-src 'sha256-{hash}'; img-src data:; form-action 'none'; base-uri 'none'\"><meta name=\"referrer\" content=\"no-referrer\">"
        ),
    );
    // The iframe can scroll; its content cannot follow links or be focused.
    html.truncate(html.len() - "</body></html>".len());
    html.push_str("</div></body></html>");
    Ok(html.replacen("</head><body>", "</head><body><div inert>", 1))
}

fn require_unused_builtin_key(key: &str) -> PagesResult<()> {
    if builtin_starters()?
        .iter()
        .any(|starter| starter.key == key.trim())
    {
        return Err(PagesError::validation(
            "Choose a key that does not belong to a built-in starter",
        ));
    }
    Ok(())
}

fn strip_embedded_symbol_catalog(content: &mut serde_json::Value) {
    if let Some(project) = content.as_object_mut() {
        strip_site_symbol_projection(project);
    }
}

fn decode_thin_starter_blueprint(content: &serde_json::Value) -> PagesResult<fly::ProjectDocument> {
    let mut document = decode_starter_blueprint(content)?;
    strip_site_symbol_projection(&mut document.project_mut().extensions);
    Ok(document)
}

fn encode_starter_editor_document(
    document: &fly::ProjectDocument,
) -> PagesResult<serde_json::Value> {
    fly::GrapesJsCodec::encode_value(document)
        .map_err(|error| PagesError::validation(format!("Cannot encode starter: {error}")))
}

fn decode_starter_blueprint(content: &serde_json::Value) -> PagesResult<fly::ProjectDocument> {
    let document = fly::GrapesJsCodec::decode_ref(content).map_err(|error| {
        PagesError::validation(format!("Invalid starter content document: {error}"))
    })?;
    // The general Fly accessor defaults unknown or missing kinds to Page.
    // In the catalog, accept the default only when the marker was not supplied.
    if let Some(kind) = document
        .project()
        .extensions
        .get(fly::FLY_DOCUMENT_KIND_FIELD)
        && ![fly::DocumentKind::Page, fly::DocumentKind::StarterPreset]
            .iter()
            .any(|allowed| kind.as_str() == Some(allowed.as_str()))
    {
        return Err(PagesError::validation(
            "Starter is not a Fly page blueprint",
        ));
    }
    Ok(document)
}

fn clone_starter_document(document: &fly::ProjectDocument) -> PagesResult<fly::ProjectDocument> {
    // Locale-independent structure is checked before cloning; exact-locale shared
    // references are validated by the owning operation when it has a locale.
    let report = fly::validate_source_structure(document, fly::ValidationLimits::default());
    if let Some(error) = report.errors().next() {
        return Err(PagesError::validation(error.message.clone()));
    }
    // Cloning also checks whether HTML and form identities can be remapped safely.
    document
        .clone_as_page(&mut fly::UniqueIdGenerator::new("page"))
        .map_err(|error| PagesError::validation(format!("Cannot instantiate starter: {error}")))
}

fn validate_starter_content(content: &serde_json::Value) -> PagesResult<()> {
    let document = decode_thin_starter_blueprint(content)?;
    clone_starter_document(&document).map(|_| ())
}

fn validate_metadata(category: &str, name: &str, layout: &str) -> PagesResult<()> {
    if category.is_empty() || category.len() > 64 {
        return Err(PagesError::validation(
            "Category must be between 1 and 64 characters",
        ));
    }
    if name.is_empty() || name.len() > 255 {
        return Err(PagesError::validation(
            "Name must be between 1 and 255 characters",
        ));
    }
    fly::validate_identifier(layout)
        .map_err(|err| PagesError::validation(format!("Invalid default template key: {err}")))?;
    Ok(())
}

/// A stored cover is a user-opened link, never fetched by Pages. Keep this
/// read filter at the boundary as older rows may hold arbitrary values.
pub(crate) fn starter_thumbnail_link(value: &str) -> Option<&str> {
    let candidate = fly::normalized_url_candidate(value)?;
    if candidate.len() > 1024 || !fly::absolute_url_has_authority(candidate, "https://") {
        return None;
    }
    use rustok_core::security::{SsrfProtection, ValidationResult};
    matches!(
        SsrfProtection::new().validate_url(candidate),
        ValidationResult::Valid
    )
    .then_some(candidate)
}

pub(crate) fn validate_starter_thumbnail(value: Option<&str>) -> PagesResult<Option<String>> {
    value.map(|value| {
        starter_thumbnail_link(value).map(str::to_owned).ok_or_else(|| {
            PagesError::validation("Starter cover requires a public HTTPS URL without credentials (maximum 1024 bytes)")
        })
    }).transpose()
}

fn starter_conflict() -> PagesError {
    PagesError::StarterRevisionConflict
}

fn require_scope(security: &SecurityContext, action: Action) -> PagesResult<()> {
    if security.is_public_read()
        || security.get_scope(Resource::Pages, action) != PermissionScope::All
    {
        return Err(PagesError::forbidden(
            "Starter catalog requires tenant-wide Pages permission",
        ));
    }
    Ok(())
}

fn builtin_starters() -> PagesResult<Vec<PageStarterRecord>> {
    let mut starters = vec![
        PageStarterRecord {
            id: Uuid::nil(),
            revision: None,
            key: "landing-product".to_string(),
            category: "landing".to_string(),
            name: "SaaS & Product Launch".to_string(),
            description: Some(
                "High-converting landing page with Hero, Feature Grid, Testimonials and CTA."
                    .to_string(),
            ),
            thumbnail_url: Some("/static/presets/landing-product.svg".to_string()),
            default_template_key: "default".to_string(),
            content: serde_json::json!({
                "flyDocumentKind": "starter_preset",
                "pages": [{
                    "id": "home",
                    "flyPageMeta": {
                        "title": "Welcome to Our Platform",
                        "description": "Next-generation digital experience.",
                        "slug": "welcome"
                    },
                    "component": {
                        "id": "root",
                        "type": "wrapper",
                        "components": [
                            {
                                "id": "hero-section",
                                "type": "section",
                                "flyLandingSection": "hero",
                                "style": { "padding": "80px 24px", "text-align": "center", "background": "#0f172a", "color": "#ffffff" },
                                "components": [
                                    { "id": "hero-h1", "type": "heading", "tagName": "h1", "flyLandingProperty": "headline", "content": "Build Faster with RusToK", "style": { "font-size": "48px", "margin": "0 0 16px" } },
                                    { "id": "hero-p", "type": "text", "flyLandingProperty": "body", "content": "Unified enterprise e-commerce and modular visual site builder.", "style": { "font-size": "20px", "margin": "0 0 32px", "color": "#94a3b8" } },
                                    { "id": "hero-cta", "type": "button", "tagName": "a", "flyLandingProperty": "primary_action", "content": "Get Started Free", "style": { "background": "#2563eb", "color": "#ffffff", "padding": "14px 28px", "border-radius": "8px", "font-weight": "700", "text-decoration": "none" } }
                                ]
                            },
                            {
                                "id": "features-section",
                                "type": "section",
                                "flyLandingSection": "feature_grid",
                                "style": { "padding": "72px 24px", "background": "#f8fafc" },
                                "components": [
                                    { "id": "feat-h2", "type": "heading", "tagName": "h2", "flyLandingProperty": "headline", "content": "Engineered for Performance", "style": { "font-size": "36px", "text-align": "center", "margin": "0 0 48px" } },
                                    {
                                        "id": "feat-grid",
                                        "type": "grid",
                                        "style": { "display": "grid", "grid-template-columns": "repeat(3, 1fr)", "gap": "24px", "max-width": "1120px", "margin": "0 auto" },
                                        "components": [
                                            { "id": "card-1", "type": "column", "style": { "padding": "24px", "background": "#ffffff", "border-radius": "12px", "border": "1px solid #e2e8f0" }, "components": [{ "id": "c1-h3", "type": "heading", "tagName": "h3", "content": "High-Speed SSR" }, { "id": "c1-p", "type": "text", "content": "Zero JavaScript overhead with pre-compiled landing artifacts." }] },
                                            { "id": "card-2", "type": "column", "style": { "padding": "24px", "background": "#ffffff", "border-radius": "12px", "border": "1px solid #e2e8f0" }, "components": [{ "id": "c2-h3", "type": "heading", "tagName": "h3", "content": "Transactional Outbox" }, { "id": "c2-p", "type": "text", "content": "Guaranteed delivery and immediate Next.js ISR cache invalidation." }] },
                                            { "id": "card-3", "type": "column", "style": { "padding": "24px", "background": "#ffffff", "border-radius": "12px", "border": "1px solid #e2e8f0" }, "components": [{ "id": "c3-h3", "type": "heading", "tagName": "h3", "content": "Sovereign Multi-Tenancy" }, { "id": "c3-p", "type": "text", "content": "Database-enforced isolation per tenant and exact locale." }] }
                                        ]
                                    }
                                ]
                            },
                            {
                                "id": "cta-section",
                                "type": "section",
                                "flyLandingSection": "call_to_action",
                                "style": { "padding": "72px 24px", "text-align": "center", "background": "#1e293b", "color": "#ffffff" },
                                "components": [
                                    { "id": "cta-h2", "type": "heading", "tagName": "h2", "flyLandingProperty": "headline", "content": "Ready to Launch Your Experience?", "style": { "font-size": "36px", "margin": "0 0 16px" } },
                                    { "id": "cta-p", "type": "text", "flyLandingProperty": "body", "content": "Deploy your localized pages with verified cryptographic provenance.", "style": { "font-size": "18px", "margin": "0 0 32px", "color": "#cbd5e1" } }
                                ]
                            }
                        ]
                    }
                }]
            }),
        },
        PageStarterRecord {
            id: Uuid::nil(),
            revision: None,
            key: "about-company".to_string(),
            category: "about".to_string(),
            name: "About Company & Team".to_string(),
            description: Some(
                "Tell your story, introduce your leadership team and share company values."
                    .to_string(),
            ),
            thumbnail_url: Some("/static/presets/about-company.svg".to_string()),
            default_template_key: "default".to_string(),
            content: serde_json::json!({
                "flyDocumentKind": "starter_preset",
                "pages": [{
                    "id": "about",
                    "flyPageMeta": {
                        "title": "About Our Company",
                        "description": "Our history, team and mission.",
                        "slug": "about-us"
                    },
                    "component": {
                        "id": "root",
                        "type": "wrapper",
                        "components": [
                            {
                                "id": "about-hero",
                                "type": "section",
                                "style": { "padding": "64px 24px", "max-width": "800px", "margin": "0 auto" },
                                "components": [
                                    { "id": "about-h1", "type": "heading", "tagName": "h1", "content": "Our Mission & Values", "style": { "font-size": "44px", "margin": "0 0 20px" } },
                                    { "id": "about-p", "type": "text", "content": "We build open-source enterprise infrastructure for high-scale commerce and content publishing.", "style": { "font-size": "20px", "line-height": "1.6", "color": "#475569" } }
                                ]
                            }
                        ]
                    }
                }]
            }),
        },
        PageStarterRecord {
            id: Uuid::nil(),
            revision: None,
            key: "contact-simple".to_string(),
            category: "contact".to_string(),
            name: "Contact & Support".to_string(),
            description: Some(
                "Clean contact form with embedded messaging and contact information.".to_string(),
            ),
            thumbnail_url: Some("/static/presets/contact-simple.svg".to_string()),
            default_template_key: "default".to_string(),
            content: serde_json::json!({
                "flyDocumentKind": "starter_preset",
                "pages": [{
                    "id": "contact",
                    "flyPageMeta": {
                        "title": "Contact Us",
                        "description": "Get in touch with our team.",
                        "slug": "contact"
                    },
                    "component": {
                        "id": "root",
                        "type": "wrapper",
                        "components": [
                            {
                                "id": "contact-section",
                                "type": "section",
                                "flyLandingSection": "contact_form",
                                "style": { "padding": "64px 24px", "max-width": "720px", "margin": "0 auto" },
                                "components": [
                                    { "id": "contact-h1", "type": "heading", "tagName": "h1", "flyLandingProperty": "headline", "content": "Get in Touch", "style": { "font-size": "40px", "margin": "0 0 16px" } },
                                    { "id": "contact-p", "type": "text", "flyLandingProperty": "body", "content": "Have a question or looking for enterprise support? Send us a message.", "style": { "font-size": "18px", "color": "#64748b", "margin": "0 0 32px" } }
                                ]
                            }
                        ]
                    }
                }]
            }),
        },
    ];
    starters.extend(super::starter_presets::catalog()?);
    Ok(starters)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn catalog_summary_select_does_not_read_tenant_documents() {
        use sea_orm::{DbBackend, QueryTrait};

        let statement = starter_summary_rows(Uuid::new_v4()).build(DbBackend::Postgres);
        assert!(statement.sql.contains("\"page_starters\".\"starter_key\""));
        assert!(statement.sql.contains("\"page_starters\".\"revision\""));
        assert!(statement.sql.contains("\"page_starters\".\"tenant_id\""));
        assert!(!statement.sql.contains("\"content\""));
    }

    #[test]
    fn builtin_starters_are_valid_and_non_empty() {
        let starters = builtin_starters().expect("built-ins must decode");
        assert!(!starters.is_empty());
        for starter in &starters {
            assert!(!starter.key.is_empty());
            assert!(!starter.name.is_empty());
            assert!(!starter.category.is_empty());
            let instantiated = PageStarterService::instantiate_starter(starter)
                .expect("built-in starter must instantiate");
            assert!(
                instantiated.contains("\"type\":\"page\"")
                    || instantiated.contains("\"flyDocumentKind\":\"page\"")
            );
        }
    }
}
