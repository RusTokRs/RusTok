use std::collections::BTreeSet;

use chrono::Utc;
use sea_orm::{
    ActiveModelTrait,
    ActiveValue::Set,
    ColumnTrait, ConnectionTrait, DatabaseBackend, DatabaseTransaction, EntityTrait, QueryFilter,
    QueryOrder, QuerySelect,
    sea_query::{Expr, ExprTrait, Func},
};
use tracing::instrument;
use uuid::Uuid;

use crate::PageStatus;
use rustok_api::{Action, PLATFORM_FALLBACK_LOCALE, Resource};
use rustok_core::{PermissionScope, SecurityContext};
use rustok_events::DomainEvent;

use crate::dto::{PageResponse, PatchPageMetadataInput};
use crate::entities::{page, page_body, page_body_draft, page_template, page_translation};
use crate::error::{PagesError, PagesResult};
use crate::services::page_template::lock_and_check_selected_layout;
use crate::services::rbac::{enforce_owned_scope, enforce_scope};
use crate::translation_evidence::{TranslationChangeEvidence, record_translation_change_in_tx};

use super::helpers::{
    build_page_metadata, enforce_expected_version, next_page_version, normalize_channel_slugs,
    normalize_locale, normalize_slug, storage_to_status, validate_page_translations,
};
use super::route::record_published_slug_redirects_in_tx;
use super::{PAGE_KIND, PageService, WorkingBody};

pub(crate) struct PageLayoutAssignmentOptions {
    pub(crate) page_id: Uuid,
    pub(crate) version: i32,
    pub(crate) current_layout: String,
    pub(crate) locales: Vec<String>,
    pub(crate) layout_keys: Vec<String>,
}

fn require_metadata_edit(
    security: &SecurityContext,
    page: &page::Model,
) -> PagesResult<PageStatus> {
    enforce_owned_scope(security, Resource::Pages, Action::Update, page.author_id)?;
    let status = storage_to_status(&page.status)?;
    if status == PageStatus::Published {
        enforce_scope(security, Resource::Pages, Action::Publish)?;
    }
    Ok(status)
}

impl PageService {
    pub(crate) async fn layout_assignment_options(
        &self,
        tenant_id: Uuid,
        security: &SecurityContext,
        page_id: Uuid,
    ) -> PagesResult<PageLayoutAssignmentOptions> {
        let snapshot = super::begin_page_read_snapshot(&self.db).await?;
        let options =
            Self::layout_assignment_options_in(&snapshot, tenant_id, security, page_id).await?;
        snapshot.commit().await?;
        Ok(options)
    }

    async fn layout_assignment_options_in(
        snapshot: &DatabaseTransaction,
        tenant_id: Uuid,
        security: &SecurityContext,
        page_id: Uuid,
    ) -> PagesResult<PageLayoutAssignmentOptions> {
        let page = page::Entity::find_by_id(page_id)
            .filter(page::Column::TenantId.eq(tenant_id))
            .one(snapshot)
            .await?
            .ok_or_else(|| PagesError::page_not_found(page_id))?;
        require_metadata_edit(security, &page)?;
        let locales = page_translation::Entity::find()
            .select_only()
            .column(page_translation::Column::Locale)
            .filter(page_translation::Column::TenantId.eq(tenant_id))
            .filter(page_translation::Column::PageId.eq(page_id))
            .order_by_asc(page_translation::Column::Locale)
            .into_tuple::<String>()
            .all(snapshot)
            .await?;
        let mut layout_keys = vec!["default".to_string()];
        if !locales.is_empty()
            && matches!(
                snapshot.get_database_backend(),
                DatabaseBackend::Postgres | DatabaseBackend::Sqlite
            )
            && security.get_scope(Resource::Pages, Action::Manage) == PermissionScope::All
        {
            // The catalog primary key is (tenant, locale, key). Within these
            // locales a key appears once per locale or is not assignable.
            let locale_count = i64::try_from(locales.len())
                .map_err(|_| PagesError::validation("Too many page translations"))?;
            layout_keys.extend(
                page_template::Entity::find()
                    .select_only()
                    .column(page_template::Column::TemplateKey)
                    .filter(page_template::Column::TenantId.eq(tenant_id))
                    .filter(page_template::Column::Locale.is_in(locales.iter().cloned()))
                    .filter(page_template::Column::TemplateKey.ne("default"))
                    .group_by(page_template::Column::TemplateKey)
                    .having(Func::count(Expr::col(page_template::Column::Locale)).eq(locale_count))
                    .order_by_asc(page_template::Column::TemplateKey)
                    .into_tuple::<String>()
                    .all(snapshot)
                    .await?,
            );
        }
        Ok(PageLayoutAssignmentOptions {
            page_id,
            version: page.version,
            current_layout: page.template,
            locales,
            layout_keys,
        })
    }

    /// Render a proposed assignment with one exact saved working body (draft
    /// first) and the currently saved catalog. No edits or publication occur.
    pub(crate) async fn preview_layout_assignment(
        &self,
        tenant_id: Uuid,
        security: &SecurityContext,
        page_id: Uuid,
        key: &str,
        locale: &str,
        expected_version: i32,
    ) -> PagesResult<Option<String>> {
        enforce_scope(security, Resource::Pages, Action::Read)?;
        let locale = normalize_locale(locale)?;
        let snapshot = super::begin_page_read_snapshot(&self.db).await?;
        // This checks the page-specific source authority (owned update) as
        // well as assignment authority (publish on a live page, and manage
        // for custom layouts across every exact translation).
        let options =
            Self::layout_assignment_options_in(&snapshot, tenant_id, security, page_id).await?;
        enforce_expected_version(Some(expected_version), options.version)?;
        if !options.locales.contains(&locale)
            || !options.layout_keys.iter().any(|choice| choice == key)
            || key == options.current_layout
            || (key == "default" && options.current_layout.is_empty())
        {
            return Err(PagesError::validation(
                "Layout or locale is not an available assignment choice",
            ));
        }
        let draft = page_body_draft::Entity::find()
            .filter(page_body_draft::Column::TenantId.eq(tenant_id))
            .filter(page_body_draft::Column::PageId.eq(page_id))
            .filter(page_body_draft::Column::Locale.eq(&locale))
            .one(&snapshot)
            .await?;
        let body = if let Some(draft) = draft.as_ref() {
            Some(WorkingBody::from(draft))
        } else {
            page_body::Entity::find()
                .filter(page_body::Column::TenantId.eq(tenant_id))
                .filter(page_body::Column::PageId.eq(page_id))
                .filter(page_body::Column::Locale.eq(&locale))
                .one(&snapshot)
                .await?
                .as_ref()
                .map(WorkingBody::from)
        };
        let Some(body) = body.filter(|body| {
            body.format == rustok_page_builder_ports::document::PAGE_BUILDER_DOCUMENT_FORMAT
        }) else {
            snapshot.commit().await?;
            return Ok(None);
        };
        let project = crate::services::PageTemplateService::compose_assigned_preview_document(
            self.builder_computations.static_landing()?,
            &snapshot,
            tenant_id,
            key,
            &locale,
            &body.content,
        )
        .await?;
        snapshot.commit().await?;
        let html = self
            .builder_computations
            .renderer()?
            .render_document_html(
                project,
                fly::PageSelection::First,
                rustok_page_builder_ports::landing_artifact::static_publish_render_policy(),
            )
            .map_err(|error| {
                PagesError::validation(format!("Cannot render layout assignment preview: {error}"))
            })?;
        Ok(Some(html))
    }

    #[instrument(skip(self, input, security))]
    pub async fn patch_metadata(
        &self,
        tenant_id: Uuid,
        security: SecurityContext,
        page_id: Uuid,
        input: PatchPageMetadataInput,
    ) -> PagesResult<PageResponse> {
        if input.translations.is_none() && input.template.is_none() && input.channel_slugs.is_none()
        {
            return Err(PagesError::validation(
                "Page metadata patch must include translations, template or channel slugs",
            ));
        }
        if let Some(translations) = input.translations.as_deref() {
            validate_page_translations(translations)?;
        }

        let observed = self.find_page(tenant_id, page_id).await?;
        require_metadata_edit(&security, &observed)?;
        enforce_expected_version(Some(input.expected_version), observed.version)?;

        let channel_slugs = input
            .channel_slugs
            .as_ref()
            .map(|items| normalize_channel_slugs(items));
        let response_locale = input
            .translations
            .as_ref()
            .and_then(|items| items.first().map(|item| item.locale.clone()))
            .unwrap_or_else(|| PLATFORM_FALLBACK_LOCALE.to_string());

        let txn = self.begin_page_write_transaction().await?;
        let locked = self.find_page_for_update(&txn, tenant_id, page_id).await?;
        enforce_expected_version(Some(input.expected_version), locked.version)?;
        let locked_status = require_metadata_edit(&security, &locked)?;
        let template = input.template.unwrap_or_else(|| locked.template.clone());
        let changes_layout = template != locked.template;
        if !template.is_empty()
            && template != "default"
            && (changes_layout || input.translations.is_some())
        {
            if changes_layout
                && security.get_scope(Resource::Pages, Action::Manage) != PermissionScope::All
            {
                return Err(PagesError::forbidden(
                    "Non-default layout assignment requires Pages management permission",
                ));
            }
            let existing_locales: BTreeSet<String> = page_translation::Entity::find()
                .select_only()
                .column(page_translation::Column::Locale)
                .filter(page_translation::Column::TenantId.eq(tenant_id))
                .filter(page_translation::Column::PageId.eq(page_id))
                .into_tuple::<String>()
                .all(&txn)
                .await?
                .into_iter()
                .collect();
            let requested_locales: BTreeSet<String> = input
                .translations
                .as_deref()
                .unwrap_or(&[])
                .iter()
                .map(|translation| normalize_locale(&translation.locale))
                .collect::<PagesResult<_>>()?;
            let locales: BTreeSet<_> = if changes_layout {
                existing_locales.union(&requested_locales).collect()
            } else {
                // A title/slug edit need not repair legacy assignments, but no
                // new translation may extend an unresolved layout.
                requested_locales.difference(&existing_locales).collect()
            };
            if changes_layout && locales.is_empty() {
                return Err(PagesError::validation(
                    "Cannot assign a layout to a page without translations",
                ));
            }
            // Sorted locale locks prevent inversions between concurrent assignments.
            for locale in locales {
                lock_and_check_selected_layout(&txn, tenant_id, locale, &template).await?;
            }
        }
        let metadata = build_page_metadata(&template, Some(&locked.metadata));

        for translation in input.translations.as_deref().unwrap_or(&[]) {
            let slug = normalize_slug(
                translation
                    .slug
                    .as_deref()
                    .unwrap_or(translation.title.as_str()),
            )?;
            self.ensure_slug_unique_in_tx(
                &txn,
                tenant_id,
                &translation.locale,
                &slug,
                Some(page_id),
            )
            .await?;
        }
        if let Some(translations) = input.translations.as_deref() {
            record_published_slug_redirects_in_tx(
                &txn,
                tenant_id,
                page_id,
                &locked.status,
                translations,
            )
            .await?;
        }

        let now = Utc::now();
        let next_version = next_page_version(page_id, locked.version)?;
        let lifecycle = match locked_status {
            PageStatus::Archived => "archived",
            PageStatus::Draft | PageStatus::Published => "active",
        };
        let mut active: page::ActiveModel = locked.into();
        active.template = Set(template);
        active.metadata = Set(metadata);
        active.updated_at = Set(now.into());
        active.version = Set(next_version);
        let updated_page = active.update(&txn).await?;

        if let Some(translations) = input.translations.as_deref() {
            self.replace_translations_in_tx(&txn, tenant_id, page_id, translations)
                .await?;
        }
        if let Some(channel_slugs) = channel_slugs.as_deref() {
            self.replace_channel_visibility_in_tx(&txn, tenant_id, page_id, channel_slugs)
                .await?;
        }

        record_translation_change_in_tx(
            &txn,
            TranslationChangeEvidence {
                tenant_id,
                page_id,
                resource_revision: i64::from(updated_page.version),
                operation: "upsert",
                lifecycle,
            },
        )
        .await?;

        if locked_status == PageStatus::Published {
            self.event_bus
                .publish_in_tx(
                    &txn,
                    tenant_id,
                    security.user_id,
                    DomainEvent::NodeUpdated {
                        node_id: page_id,
                        kind: PAGE_KIND.to_string(),
                    },
                )
                .await?;
        }
        let response = self
            .get_page_response_for_authorized_mutation_in_tx(
                &txn,
                tenant_id,
                &security,
                page_id,
                &response_locale,
            )
            .await?;
        txn.commit().await?;
        Ok(response)
    }
}
