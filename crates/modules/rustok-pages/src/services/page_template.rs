//! Pages-owned layout catalog. This is authoring state, not a public artifact.
//! `default` is a virtual empty layout. Non-default layouts compose at preview
//! and reviewed publish; legacy free-form page labels still require auditing.

use rustok_page_builder_ports::static_landing::PageBuilderStaticLandingPort;
use std::collections::BTreeSet;

use chrono::Utc;
use rustok_api::{Action, Resource, TenantLocale};
use rustok_core::{
    PermissionScope, SecurityContext,
    error::{ErrorKind, RichError},
};
use sea_orm::{
    ActiveModelTrait,
    ActiveValue::Set,
    ColumnTrait, ConnectionTrait, DatabaseBackend, DatabaseConnection, DatabaseTransaction,
    EntityTrait, QueryFilter, QueryOrder, QuerySelect, QueryTrait, Select, Statement,
    TransactionTrait,
    sea_query::{Expr, ExprTrait, Order, Query},
};
use serde::{Deserialize, Serialize};
use tracing::instrument;
use uuid::Uuid;

use crate::entities::{page, page_published_landing_artifact, page_template, page_translation};
use crate::error::{PagesError, PagesResult};

use super::page::{
    begin_page_read_snapshot,
    layout_freshness::{PublishedCompositionState, load_layout_freshness},
};

pub const MAX_TEMPLATE_SECTIONS: usize = 16;

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct PageTemplateRecord {
    pub key: String,
    pub locale: String,
    pub header_symbol_ids: Vec<String>,
    pub footer_symbol_ids: Vec<String>,
    pub revision: Uuid,
}

impl TryFrom<page_template::Model> for PageTemplateRecord {
    type Error = PagesError;

    fn try_from(row: page_template::Model) -> PagesResult<Self> {
        Ok(Self {
            key: row.template_key,
            locale: row.locale,
            header_symbol_ids: serde_json::from_value(row.header_symbol_ids).map_err(|error| {
                PagesError::validation(format!("corrupt template header: {error}"))
            })?,
            footer_symbol_ids: serde_json::from_value(row.footer_symbol_ids).map_err(|error| {
                PagesError::validation(format!("corrupt template footer: {error}"))
            })?,
            revision: row.revision,
        })
    }
}

pub(crate) struct PageTemplateUsagePage {
    pub(crate) locale: String,
    pub(crate) items: Vec<PublishedLayoutUsage>,
    pub(crate) next_after: Option<Uuid>,
}

pub(crate) struct PublishedLayoutUsage {
    pub(crate) id: Uuid,
    pub(crate) title: String,
    pub(crate) composition_state: PublishedCompositionState,
}

#[derive(Debug, sea_orm::FromQueryResult)]
pub(crate) struct PageTemplateDeletionBlocker {
    pub(crate) id: Uuid,
    pub(crate) status: String,
    pub(crate) locale: Option<String>,
    pub(crate) title: Option<String>,
}

pub(crate) struct PageTemplateDeletionReport {
    pub(crate) preferred_locale: String,
    pub(crate) items: Vec<PageTemplateDeletionBlocker>,
    pub(crate) next_after: Option<Uuid>,
}

fn pages_assigned_layout(tenant_id: Uuid, key: &str) -> Select<page::Entity> {
    page::Entity::find()
        .filter(page::Column::TenantId.eq(tenant_id))
        .filter(page::Column::Template.eq(key))
}

const LAYOUT_USAGE_PAGE_SIZE: usize = 25;

#[derive(Clone)]
pub struct PageTemplateService {
    db: DatabaseConnection,
    builder_computations: super::builder_computations::BuilderComputations,
}

impl PageTemplateService {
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

    /// List exact-locale templates for a tenant. No fallback or implicit `default` row.
    pub async fn list(
        &self,
        tenant_id: Uuid,
        security: &SecurityContext,
        locale: &str,
    ) -> PagesResult<Vec<PageTemplateRecord>> {
        require_all(security, Action::Manage)?;
        let locale = normalize_locale(locale)?;
        page_template::Entity::find()
            .filter(page_template::Column::TenantId.eq(tenant_id))
            .filter(page_template::Column::Locale.eq(locale))
            .order_by_asc(page_template::Column::TemplateKey)
            .all(&self.db)
            .await?
            .into_iter()
            .map(TryInto::try_into)
            .collect()
    }

    /// Bounded report of live translations with this currently assigned key.
    /// Compares the released body against current layout and section definitions.
    pub(crate) async fn published_usage(
        &self,
        tenant_id: Uuid,
        security: &SecurityContext,
        key: &str,
        locale: &str,
        after: Option<Uuid>,
    ) -> PagesResult<PageTemplateUsagePage> {
        require_all(security, Action::Manage)?;
        let key = if key == "default" {
            key.to_owned()
        } else {
            normalize_key(key)?
        };
        let locale = normalize_locale(locale)?;
        let assigned = if key == "default" {
            page::Entity::find()
                .filter(page::Column::TenantId.eq(tenant_id))
                .filter(page::Column::Template.is_in(["default", ""]))
        } else {
            pages_assigned_layout(tenant_id, &key)
        };
        let pages = assigned
            .select_only()
            .column(page::Column::Id)
            .filter(page::Column::Status.eq(super::page::status_to_storage(
                &crate::PageStatus::Published,
            )))
            .into_query();
        let bindings = page_published_landing_artifact::Entity::find()
            .select_only()
            .column(page_published_landing_artifact::Column::PageId)
            .filter(page_published_landing_artifact::Column::TenantId.eq(tenant_id))
            .filter(page_published_landing_artifact::Column::Locale.eq(&locale))
            .into_query();
        let mut translations = page_translation::Entity::find()
            .select_only()
            .columns([
                page_translation::Column::PageId,
                page_translation::Column::Title,
            ])
            .filter(page_translation::Column::TenantId.eq(tenant_id))
            .filter(page_translation::Column::Locale.eq(&locale))
            .filter(page_translation::Column::PageId.in_subquery(pages))
            .filter(page_translation::Column::PageId.in_subquery(bindings));
        if let Some(after) = after {
            translations = translations.filter(page_translation::Column::PageId.gt(after));
        }
        let snapshot = begin_page_read_snapshot(&self.db).await?;
        let mut items = translations
            .order_by_asc(page_translation::Column::PageId)
            .limit(LAYOUT_USAGE_PAGE_SIZE as u64 + 1)
            .into_tuple::<(Uuid, String)>()
            .all(&snapshot)
            .await?;
        let has_next = items.len() > LAYOUT_USAGE_PAGE_SIZE;
        items.truncate(LAYOUT_USAGE_PAGE_SIZE);
        let next_after = if has_next {
            items.last().map(|(id, _)| *id)
        } else {
            None
        };
        let batch = if items.is_empty() {
            None
        } else {
            Some(
                load_layout_freshness(
                    &snapshot,
                    tenant_id,
                    &locale,
                    &key,
                    items.iter().map(|(id, _)| *id).collect(),
                )
                .await?,
            )
        };
        snapshot.commit().await?;
        let states = batch
            .map(|batch| batch.compare(self.builder_computations.static_landing_opt()))
            .unwrap_or_default();
        let items = items
            .into_iter()
            .map(|(id, title)| PublishedLayoutUsage {
                id,
                title,
                composition_state: states
                    .get(&id)
                    .copied()
                    .unwrap_or(PublishedCompositionState::Unverified),
            })
            .collect();
        Ok(PageTemplateUsagePage {
            locale,
            items,
            next_after,
        })
    }

    /// One row per current page assignment, including drafts and archives.
    /// The requested locale only selects a display title and editor link; it
    /// does not filter eligibility to block deletion.
    pub(crate) async fn deletion_blockers(
        &self,
        tenant_id: Uuid,
        security: &SecurityContext,
        key: &str,
        preferred_locale: &str,
        after: Option<Uuid>,
    ) -> PagesResult<PageTemplateDeletionReport> {
        require_all(security, Action::Manage)?;
        let key = normalize_key(key)?;
        let preferred_locale = normalize_locale(preferred_locale)?;
        // Both scalar projections pick the same exact translation from the
        // same SQL statement; a missing translation never hides a blocker.
        let preferred_translation = |column| {
            Expr::from(
                Query::select()
                    .column((page_translation::Entity, column))
                    .from(page_translation::Entity)
                    .and_where(
                        Expr::col((page_translation::Entity, page_translation::Column::TenantId))
                            .equals((page::Entity, page::Column::TenantId)),
                    )
                    .and_where(
                        Expr::col((page_translation::Entity, page_translation::Column::PageId))
                            .equals((page::Entity, page::Column::Id)),
                    )
                    .order_by_expr(
                        Expr::col((page_translation::Entity, page_translation::Column::Locale))
                            .eq(preferred_locale.as_str()),
                        Order::Desc,
                    )
                    .order_by(
                        (page_translation::Entity, page_translation::Column::Locale),
                        Order::Asc,
                    )
                    .limit(1)
                    .to_owned(),
            )
        };
        let mut pages = pages_assigned_layout(tenant_id, &key);
        if let Some(after) = after {
            pages = pages.filter(page::Column::Id.gt(after));
        }
        let mut items = pages
            .select_only()
            .columns([page::Column::Id, page::Column::Status])
            .expr_as(
                preferred_translation(page_translation::Column::Locale),
                "locale",
            )
            .expr_as(
                preferred_translation(page_translation::Column::Title),
                "title",
            )
            .order_by_asc(page::Column::Id)
            .limit(LAYOUT_USAGE_PAGE_SIZE as u64 + 1)
            .into_model::<PageTemplateDeletionBlocker>()
            .all(&self.db)
            .await?;
        let has_next = items.len() > LAYOUT_USAGE_PAGE_SIZE;
        items.truncate(LAYOUT_USAGE_PAGE_SIZE);
        let next_after = if has_next {
            items.last().map(|row| row.id)
        } else {
            None
        };
        Ok(PageTemplateDeletionReport {
            preferred_locale,
            items,
            next_after,
        })
    }

    /// Retrieve a single template by key. The `default` key returns the virtual empty layout.
    pub async fn get(
        &self,
        tenant_id: Uuid,
        security: &SecurityContext,
        key: &str,
        locale: &str,
    ) -> PagesResult<Option<PageTemplateRecord>> {
        require_all(security, Action::Manage)?;
        let locale = normalize_locale(locale)?;
        if key == "default" {
            return Ok(Some(PageTemplateRecord {
                key: "default".to_string(),
                locale,
                header_symbol_ids: Vec::new(),
                footer_symbol_ids: Vec::new(),
                revision: Uuid::nil(),
            }));
        }
        let key = normalize_key(key)?;
        let row = page_template::Entity::find_by_id((tenant_id, locale, key))
            .one(&self.db)
            .await?;
        row.map(TryInto::try_into).transpose()
    }

    /// List usable layout keys for page creation, scoped to the exact tenant and locale.
    /// Non-default composition currently requires `pages:manage`, so creators without
    /// that permission get only the virtual default; full definitions remain manage-only.
    pub async fn list_keys(
        &self,
        tenant_id: Uuid,
        security: &SecurityContext,
        locale: &str,
    ) -> PagesResult<Vec<String>> {
        if security.is_public_read()
            || security.get_scope(Resource::Pages, Action::Create) == PermissionScope::None
        {
            return Err(PagesError::forbidden(
                "Layout key selection requires Pages creation permission",
            ));
        }
        let locale = normalize_locale(locale)?;
        if security.get_scope(Resource::Pages, Action::Manage) != PermissionScope::All
            || !supports_layout_assignment(self.db.get_database_backend())
        {
            return Ok(vec!["default".to_string()]);
        }
        let items = page_template::Entity::find()
            .select_only()
            .column(page_template::Column::TemplateKey)
            .filter(page_template::Column::TenantId.eq(tenant_id))
            .filter(page_template::Column::Locale.eq(locale))
            .order_by_asc(page_template::Column::TemplateKey)
            .into_tuple::<String>()
            .all(&self.db)
            .await?;
        let mut keys = vec!["default".to_string()];
        for key in items {
            if key != "default" && !keys.contains(&key) {
                keys.push(key);
            }
        }
        Ok(keys)
    }

    /// Preview a selected layout against a supplied Fly document without saving
    /// or modifying a published artifact. Read the selected layout and its
    /// authoritative symbol catalog from the same exact-locale snapshot.
    pub async fn preview_document(
        &self,
        tenant_id: Uuid,
        security: &SecurityContext,
        key: &str,
        locale: &str,
        document: &str,
    ) -> PagesResult<serde_json::Value> {
        require_all(security, Action::Manage)?;
        let locale = normalize_locale(locale)?;
        let snapshot = begin_page_read_snapshot(&self.db).await?;
        let preview = Self::compose_preview_document(
            self.builder_computations.static_landing()?,
            &snapshot,
            tenant_id,
            key,
            &locale,
            document,
        )
        .await?;
        snapshot.commit().await?;
        Ok(preview)
    }

    /// Render a proposed catalog layout around a neutral sample body without
    /// selecting or changing any page. Management scope is required.
    pub(crate) async fn render_draft_layout_preview(
        &self,
        tenant_id: Uuid,
        security: &SecurityContext,
        locale: &str,
        header: &[String],
        footer: &[String],
    ) -> PagesResult<String> {
        require_all(security, Action::Manage)?;
        let locale = normalize_locale(locale)?;
        validate_slots(header, footer)?;
        let sample = serde_json::json!({
            "pages": [{
                "id": "layout-preview",
                "flyPageMeta": { "title": "Layout preview", "description": "Layout preview", "slug": "layout-preview" },
                "component": {
                    "id": "layout-preview-body",
                    "type": "wrapper",
                    "components": [{
                        "id": "layout-preview-content",
                        "type": "text",
                        "tagName": "main",
                        "content": "…",
                        "style": { "padding": "3rem", "text-align": "center", "border": "1px dashed currentColor" }
                    }]
                }
            }]
        });
        let project = Self::compose_preview_sections(
            self.builder_computations.static_landing()?,
            &self.db,
            tenant_id,
            &locale,
            &sample.to_string(),
            header,
            footer,
        )
        .await?;
        self.builder_computations
            .renderer()?
            .render_document_html(
                project,
                fly::PageSelection::First,
                rustok_page_builder_ports::landing_artifact::static_publish_render_policy(),
            )
            .map_err(|error| {
                PagesError::validation(format!("Cannot render layout preview: {error}"))
            })
    }

    /// Re-compose a scoped editor preview even if its input is already
    /// decorated (for example a saved preview). Never keep old layout nodes.
    pub(super) async fn compose_assigned_preview_document(
        engine: &dyn PageBuilderStaticLandingPort,
        snapshot: &DatabaseTransaction,
        tenant_id: Uuid,
        key: &str,
        locale: &str,
        document: &str,
    ) -> PagesResult<serde_json::Value> {
        Self::validate_preview_size(document)?;
        let document = crate::services::page::strip_layout_nodes(document)?;
        Self::compose_preview_document(engine, snapshot, tenant_id, key, locale, &document).await
    }

    fn validate_preview_size(document: &str) -> PagesResult<()> {
        if document.len() > 2 * 1024 * 1024 {
            return Err(PagesError::validation(
                "Template preview document exceeds 2 MiB",
            ));
        }
        Ok(())
    }

    // The caller establishes the authorized read snapshot. Layout membership
    // and section bodies cannot be read from separate committed catalogs.
    pub(super) async fn compose_preview_document(
        engine: &dyn PageBuilderStaticLandingPort,
        snapshot: &DatabaseTransaction,
        tenant_id: Uuid,
        key: &str,
        locale: &str,
        document: &str,
    ) -> PagesResult<serde_json::Value> {
        Self::validate_preview_size(document)?;
        let (header, footer) = if key == "default" {
            (Vec::new(), Vec::new())
        } else {
            let key = normalize_key(key)?;
            let row = page_template::Entity::find_by_id((tenant_id, locale.to_owned(), key))
                .one(snapshot)
                .await?
                .ok_or_else(|| {
                    PagesError::validation("Page template is not defined for this locale")
                })?;
            let record = PageTemplateRecord::try_from(row)?;
            (record.header_symbol_ids, record.footer_symbol_ids)
        };
        Self::compose_preview_sections(
            engine, snapshot, tenant_id, locale, document, &header, &footer,
        )
        .await
    }

    async fn compose_preview_sections(
        engine: &dyn PageBuilderStaticLandingPort,
        conn: &impl ConnectionTrait,
        tenant_id: Uuid,
        locale: &str,
        document: &str,
        header: &[String],
        footer: &[String],
    ) -> PagesResult<serde_json::Value> {
        let symbols =
            crate::services::page::load_site_symbols_for_locale(conn, tenant_id, locale).await?;
        let composed =
            crate::services::page::compose_layout_document(document, header, footer, &symbols)?;
        let project: serde_json::Value = serde_json::from_str(&composed).map_err(|error| {
            PagesError::validation(format!("Cannot decode layout preview: {error}"))
        })?;
        let sanitized = engine
            .sanitize_static_landing_project(&project)
            .map_err(|error| PagesError::validation(format!("Unsafe layout preview: {error}")))?;
        engine
            .verify_sanitized_static_landing_project(&sanitized)
            .map_err(|error| PagesError::validation(format!("Invalid layout preview: {error}")))?;
        Ok(sanitized.project_data().clone())
    }

    /// Create with `expected_revision = None`; update with the exact observed revision.
    /// References are checked under the same catalog writer lock as symbol edits.
    pub async fn save(
        &self,
        tenant_id: Uuid,
        security: &SecurityContext,
        key: &str,
        locale: &str,
        header: Vec<String>,
        footer: Vec<String>,
        expected_revision: Option<Uuid>,
    ) -> PagesResult<PageTemplateRecord> {
        require_all(security, Action::Manage)?;
        let key = normalize_key(key)?;
        let locale = normalize_locale(locale)?;
        let ids = validate_slots(&header, &footer)?;
        let tx = self.db.begin().await?;
        // Symbol deletion and template insertion cannot race on Postgres.
        crate::services::page::lock_site_symbol_catalog_in_tx(&tx, tenant_id, &locale).await?;
        let stored_symbols =
            crate::services::page::load_site_symbols_for_locale(&tx, tenant_id, &locale).await?;
        let present = stored_symbols
            .iter()
            .map(|content| {
                fly::SymbolDescriptor::from_value(content)
                    .map(|descriptor| descriptor.id)
                    .ok_or_else(|| PagesError::validation("Stored site symbol is malformed"))
            })
            .collect::<PagesResult<BTreeSet<_>>>()?;
        if !ids.is_subset(&present) {
            tx.rollback().await?;
            return Err(PagesError::validation(
                "Template references a missing site symbol in this tenant/locale",
            ));
        }
        let existing = page_template::Entity::find_by_id((tenant_id, locale.clone(), key.clone()))
            .one(&tx)
            .await?;
        let now = Utc::now();
        let header_value = serde_json::json!(header.clone());
        let footer_value = serde_json::json!(footer.clone());
        let revision = Uuid::new_v4();
        match existing {
            Some(row) => {
                if expected_revision != Some(row.revision) {
                    tx.rollback().await?;
                    return Err(layout_revision_conflict(
                        "Template revision changed; reload before saving",
                    ));
                }
                let updated = page_template::Entity::update_many()
                    .col_expr(
                        page_template::Column::HeaderSymbolIds,
                        Expr::value(header_value.clone()),
                    )
                    .col_expr(
                        page_template::Column::FooterSymbolIds,
                        Expr::value(footer_value.clone()),
                    )
                    .col_expr(page_template::Column::Revision, Expr::value(revision))
                    .col_expr(page_template::Column::UpdatedAt, Expr::value(now))
                    .filter(page_template::Column::TenantId.eq(tenant_id))
                    .filter(page_template::Column::Locale.eq(&locale))
                    .filter(page_template::Column::TemplateKey.eq(&key))
                    .filter(page_template::Column::Revision.eq(row.revision))
                    .exec(&tx)
                    .await?;
                if updated.rows_affected != 1 {
                    tx.rollback().await?;
                    return Err(layout_revision_conflict("Template changed during save"));
                }
            }
            None => {
                if expected_revision.is_some() {
                    tx.rollback().await?;
                    return Err(layout_revision_conflict(
                        "Template does not exist at the expected revision",
                    ));
                }
                page_template::ActiveModel {
                    tenant_id: Set(tenant_id),
                    locale: Set(locale.clone()),
                    template_key: Set(key.clone()),
                    header_symbol_ids: Set(header_value),
                    footer_symbol_ids: Set(footer_value),
                    revision: Set(revision),
                    created_at: Set(now.into()),
                    updated_at: Set(now.into()),
                }
                .insert(&tx)
                .await?;
            }
        }
        tx.commit().await?;
        Ok(PageTemplateRecord {
            key,
            locale,
            header_symbol_ids: header,
            footer_symbol_ids: footer,
            revision,
        })
    }

    /// Do not remove a template while *any* page still carries its key.
    #[instrument(skip(self, security))]
    pub async fn delete(
        &self,
        tenant_id: Uuid,
        security: &SecurityContext,
        key: &str,
        locale: &str,
        expected_revision: Uuid,
    ) -> PagesResult<()> {
        require_all(security, Action::Manage)?;
        let key = normalize_key(key)?;
        let locale = normalize_locale(locale)?;
        let tx = self.db.begin().await?;
        // READ COMMITTED makes the usage check after a waited advisory lock observe
        // the winner's commit even if the connection default is REPEATABLE READ.
        if tx.get_database_backend() == DatabaseBackend::Postgres {
            prepare_layout_catalog_transaction(&tx).await?;
        }
        crate::services::page::lock_site_symbol_catalog_in_tx(&tx, tenant_id, &locale).await?;
        if tx.get_database_backend() == DatabaseBackend::Sqlite {
            lock_sqlite_template_writer(&tx, tenant_id, &locale, &key).await?;
        }
        let used = pages_assigned_layout(tenant_id, &key)
            .select_only()
            .column(page::Column::Id)
            .into_tuple::<Uuid>()
            .one(&tx)
            .await?
            .is_some();
        if used {
            tx.rollback().await?;
            return Err(PagesError::from(Box::new(
                RichError::new(ErrorKind::Conflict, "Cannot delete a layout used by a page")
                    .with_error_code("PAGE_LAYOUT_IN_USE"),
            )));
        }
        let deleted = page_template::Entity::delete_many()
            .filter(page_template::Column::TenantId.eq(tenant_id))
            .filter(page_template::Column::Locale.eq(&locale))
            .filter(page_template::Column::TemplateKey.eq(&key))
            .filter(page_template::Column::Revision.eq(expected_revision))
            .exec(&tx)
            .await?;
        if deleted.rows_affected != 1 {
            tx.rollback().await?;
            return Err(layout_revision_conflict(
                "Layout changed or no longer exists",
            ));
        }
        tx.commit().await?;
        Ok(())
    }
}

/// Select an isolation level before the transaction first reads or writes state.
pub(crate) async fn prepare_layout_catalog_transaction(
    tx: &DatabaseTransaction,
) -> PagesResult<()> {
    match tx.get_database_backend() {
        DatabaseBackend::Postgres => {
            tx.execute_raw(Statement::from_string(
                DatabaseBackend::Postgres,
                "SET TRANSACTION ISOLATION LEVEL READ COMMITTED".to_string(),
            ))
            .await?;
        }
        DatabaseBackend::Sqlite => {}
        // The existing catalog lock is PostgreSQL-specific. Do not claim safety on
        // MySQL until its isolation and catalog writer protocol are implemented.
        _ => {
            return Err(PagesError::validation(
                "Checked non-default layouts are not supported on this database",
            ));
        }
    }
    Ok(())
}

async fn lock_sqlite_template_writer(
    tx: &DatabaseTransaction,
    tenant_id: Uuid,
    locale: &str,
    key: &str,
) -> PagesResult<()> {
    // Acquire SQLite's write reservation before the existence/usage read. An
    // incompatible snapshot returns SQLITE_BUSY rather than committing stale data.
    page_template::Entity::update_many()
        .col_expr(
            page_template::Column::Revision,
            Expr::col(page_template::Column::Revision),
        )
        .filter(page_template::Column::TenantId.eq(tenant_id))
        .filter(page_template::Column::Locale.eq(locale))
        .filter(page_template::Column::TemplateKey.eq(key))
        .exec(tx)
        .await?;
    Ok(())
}

pub(super) fn supports_layout_assignment(backend: DatabaseBackend) -> bool {
    matches!(backend, DatabaseBackend::Postgres | DatabaseBackend::Sqlite)
}

pub(crate) async fn lock_and_check_selected_layout(
    tx: &DatabaseTransaction,
    tenant_id: Uuid,
    locale: &str,
    key: &str,
) -> PagesResult<()> {
    let key = normalize_key(key)?;
    let locale = normalize_locale(locale)?;
    let query = page_template::Entity::find_by_id((tenant_id, locale.clone(), key.clone()));
    let exists = match tx.get_database_backend() {
        DatabaseBackend::Postgres => {
            crate::services::page::lock_site_symbol_catalog_in_tx(tx, tenant_id, &locale).await?;
            // With a stricter caller-supplied snapshot this locking read rejects a
            // concurrently removed row rather than admitting a stale assignment.
            query.lock_shared().one(tx).await?.is_some()
        }
        DatabaseBackend::Sqlite => {
            lock_sqlite_template_writer(tx, tenant_id, &locale, &key).await?;
            query.one(tx).await?.is_some()
        }
        _ => {
            return Err(PagesError::validation(
                "Checked non-default layouts are not supported on this database",
            ));
        }
    };
    if !exists {
        return Err(PagesError::validation(format!(
            "Layout `{key}` is not available for locale `{locale}`"
        )));
    }
    Ok(())
}

fn require_all(security: &SecurityContext, action: Action) -> PagesResult<()> {
    if security.get_scope(Resource::Pages, action) != PermissionScope::All {
        return Err(PagesError::forbidden(
            "Site template catalog requires tenant-wide Pages permission",
        ));
    }
    Ok(())
}

fn normalize_locale(value: &str) -> PagesResult<String> {
    TenantLocale::new(value)
        .map(TenantLocale::into_inner)
        .map_err(|_| PagesError::validation("Invalid template locale"))
}

fn layout_revision_conflict(message: &'static str) -> PagesError {
    PagesError::from(Box::new(
        RichError::new(ErrorKind::Conflict, message)
            .with_error_code("PAGE_LAYOUT_REVISION_CONFLICT"),
    ))
}

fn normalize_key(value: &str) -> PagesResult<String> {
    if value != value.trim() || value == "default" || value.len() > 128 {
        return Err(PagesError::validation(
            "Invalid template key (default is reserved)",
        ));
    }
    fly::validate_identifier(value)
        .map_err(|reason| PagesError::validation(format!("Invalid template key: {reason}")))?;
    Ok(value.to_string())
}

fn validate_slots(header: &[String], footer: &[String]) -> PagesResult<BTreeSet<String>> {
    if header.len() > MAX_TEMPLATE_SECTIONS || footer.len() > MAX_TEMPLATE_SECTIONS {
        return Err(PagesError::validation("Template exceeds the section limit"));
    }
    let mut ids = BTreeSet::new();
    for id in header.iter().chain(footer) {
        fly::validate_identifier(id).map_err(PagesError::validation)?;
        if !ids.insert(id.clone()) {
            return Err(PagesError::validation(
                "Duplicate symbol in template layout",
            ));
        }
    }
    Ok(ids)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn layout_preview_keeps_the_old_membership_and_sections_across_a_catalog_change()
    -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
        use crate::services::site_symbol::{SaveSiteSymbolInput, SiteSymbolService};
        use sea_orm::{ConnectOptions, Database};
        use sea_orm_migration::SchemaManager;
        use serde_json::json;

        let path = std::env::temp_dir().join(format!("layout_preview_{}.sqlite", Uuid::new_v4()));
        let mut options = ConnectOptions::new(format!("sqlite:file:{}?mode=rwc", path.display()));
        options
            .max_connections(1)
            .min_connections(1)
            .sqlx_logging(false);
        let reader = Database::connect(options.clone()).await?;
        reader
            .execute_unprepared("PRAGMA journal_mode = WAL")
            .await?;
        let writer = Database::connect(options).await?;
        let migrations = SchemaManager::new(&writer);
        for migration in crate::migrations::migrations() {
            migration.up(&migrations).await?;
        }

        let tenant = Uuid::new_v4();
        let actor = SecurityContext::system();
        let symbols = SiteSymbolService::new(writer.clone());
        let layouts = PageTemplateService::new(writer.clone());
        let save_symbol = |key: &str, text: &str| SaveSiteSymbolInput {
            symbol_id: key.into(),
            locale: "en".into(),
            name: None,
            expected_revision: None,
            content: json!({"id": key, "components": [
                {"id": "copy", "type": "text", "content": text}
            ]}),
        };
        let old_symbol = symbols
            .save(tenant, &actor, save_symbol("old-header", "Original header"))
            .await?;
        let old_layout = layouts
            .save(
                tenant,
                &actor,
                "site",
                "en",
                vec!["old-header".into()],
                vec![],
                None,
            )
            .await?;
        let source = json!({"pages": [{"id": "p", "component": {
            "id": "root", "type": "wrapper", "components": [
                {"id": "body", "type": "text", "content": "Page body"}
            ]
        }}]})
        .to_string();
        let snapshot = begin_page_read_snapshot(&reader).await?;
        // Pin the read view before the independent writer can change the catalog.
        let visible =
            page_template::Entity::find_by_id((tenant, "en".to_owned(), "site".to_owned()))
                .one(&snapshot)
                .await?
                .expect("old layout in the snapshot");
        assert_eq!(visible.revision, old_layout.revision);

        symbols
            .save(tenant, &actor, save_symbol("new-header", "New header"))
            .await?;
        layouts
            .save(
                tenant,
                &actor,
                "site",
                "en",
                vec!["new-header".into()],
                vec![],
                Some(old_layout.revision),
            )
            .await?;
        symbols
            .delete(tenant, &actor, "old-header", "en", &old_symbol.revision)
            .await?;

        let host = rustok_core::ModuleRegistry::new()
            .register(rustok_page_builder::PageBuilderModule::new())
            .build_runtime_extensions()?
            .apply_to_host_runtime(rustok_api::HostRuntimeContext::new(reader.clone()));
        let computations =
            super::super::builder_computations::BuilderComputations::from_host(Some(&host));
        let before = PageTemplateService::compose_preview_document(
            computations.static_landing()?,
            &snapshot,
            tenant,
            "site",
            "en",
            &source,
        )
        .await?
        .to_string();
        snapshot.commit().await?;
        assert!(before.contains("Original header"));
        assert!(!before.contains("New header"));

        let after = PageTemplateService::new(reader)
            .with_builder_computations_host(Some(&host))
            .preview_document(tenant, &actor, "site", "en", &source)
            .await?
            .to_string();
        assert!(after.contains("New header"));
        assert!(!after.contains("Original header"));
        drop(host);
        drop(layouts);
        drop(symbols);
        drop(writer);
        std::fs::remove_file(path)?;
        Ok(())
    }

    #[test]
    fn keys_and_sections_fail_closed() {
        assert!(normalize_key("default").is_err());
        assert!(normalize_key(" bad ").is_err());
        assert!(normalize_key("marketing").is_ok());
        assert!(validate_slots(&["header".into()], &["header".into()]).is_err());
        assert!(validate_slots(&["header".into()], &["footer".into()]).is_ok());
        assert!(validate_slots(&["evil/id".into()], &[]).is_err());
    }
}
