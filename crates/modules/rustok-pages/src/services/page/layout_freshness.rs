//! Compare the live binding's proven source to the same body composed with today's catalog.
//! No working draft, renderer, or publication side effects are involved.

use std::collections::BTreeMap;

use rustok_page_builder_ports::document::PAGE_BUILDER_DOCUMENT_FORMAT;
use rustok_page_builder_ports::publish_sanitization::{
    PAGE_BUILDER_STATIC_SANITIZATION_FORMAT, PageBuilderSanitizedStaticLandingProject,
};
use rustok_page_builder_ports::static_landing::PageBuilderStaticLandingPort;
use rustok_page_builder_ports::static_publish_policy::PageBuilderStaticPublishPolicy;
use sea_orm::{
    ColumnTrait, DatabaseTransaction, EntityTrait, QueryFilter, QuerySelect,
    sea_query::{Expr, ExprTrait, Order, Query},
};
use serde_json::Value;
use uuid::Uuid;

use crate::entities::{
    page_body, page_publish_rebuild_source as source, page_published_landing_artifact as binding,
    page_static_landing_artifact as artifact,
};
use crate::error::PagesResult;
use crate::services::PageTemplateRecord;

use super::artifact_rebuild::verify_source;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum PublishedCompositionState {
    Current,
    Different,
    Blocked,
    Unverified,
}

#[derive(sea_orm::FromQueryResult)]
struct ArtifactProof {
    id: Uuid,
    page_id: Uuid,
    artifact_hash: String,
    source_hash: String,
    materialization_hash: Option<String>,
}

pub(in crate::services) struct LayoutFreshnessBatch {
    bindings: Vec<binding::Model>,
    bodies: BTreeMap<Uuid, page_body::Model>,
    artifacts: BTreeMap<Uuid, ArtifactProof>,
    sources: BTreeMap<Uuid, source::Model>,
    layout: Option<PageTemplateRecord>,
    symbols: Vec<Value>,
}

/// All reads occur under the caller's exact-tenant/locale report snapshot.
pub(in crate::services) async fn load_layout_freshness(
    txn: &DatabaseTransaction,
    tenant_id: Uuid,
    locale: &str,
    key: &str,
    page_ids: Vec<Uuid>,
) -> PagesResult<LayoutFreshnessBatch> {
    let bindings = binding::Entity::find()
        .filter(binding::Column::TenantId.eq(tenant_id))
        .filter(binding::Column::Locale.eq(locale))
        .filter(binding::Column::PageId.is_in(page_ids.iter().copied()))
        .all(txn)
        .await?;
    let body_ids = bindings.iter().map(|row| row.page_body_id);
    let bodies = page_body::Entity::find()
        .filter(page_body::Column::TenantId.eq(tenant_id))
        .filter(page_body::Column::Locale.eq(locale))
        .filter(page_body::Column::Id.is_in(body_ids))
        .all(txn)
        .await?
        .into_iter()
        .map(|row| (row.id, row))
        .collect();
    let artifacts = artifact::Entity::find()
        .select_only()
        .columns([
            artifact::Column::Id,
            artifact::Column::PageId,
            artifact::Column::ArtifactHash,
            artifact::Column::SourceHash,
            artifact::Column::MaterializationHash,
        ])
        .filter(artifact::Column::TenantId.eq(tenant_id))
        .filter(artifact::Column::Locale.eq(locale))
        .filter(artifact::Column::Id.is_in(bindings.iter().map(|row| row.artifact_id)))
        .into_model::<ArtifactProof>()
        .all(txn)
        .await?
        .into_iter()
        .map(|row| (row.id, row))
        .collect();

    // An artifact can be re-used by multiple publishes. Read at most one
    // retained source for each exact live binding, not its historical tail.
    let latest_proof = Query::select()
        .column(source::Column::Id)
        .from(source::Entity)
        .and_where(
            Expr::col((source::Entity, source::Column::TenantId))
                .equals((binding::Entity, binding::Column::TenantId)),
        )
        .and_where(
            Expr::col((source::Entity, source::Column::PageId))
                .equals((binding::Entity, binding::Column::PageId)),
        )
        .and_where(
            Expr::col((source::Entity, source::Column::Locale))
                .equals((binding::Entity, binding::Column::Locale)),
        )
        .and_where(
            Expr::col((source::Entity, source::Column::PageBodyId))
                .equals((binding::Entity, binding::Column::PageBodyId)),
        )
        .and_where(
            Expr::col((source::Entity, source::Column::ArtifactId))
                .equals((binding::Entity, binding::Column::ArtifactId)),
        )
        .order_by(source::Column::CreatedAt, Order::Desc)
        .order_by(source::Column::Id, Order::Desc)
        .limit(1)
        .to_owned();
    let selected_proofs = Query::select()
        .expr(Expr::from(latest_proof))
        .from(binding::Entity)
        .and_where(Expr::col(binding::Column::TenantId).eq(tenant_id))
        .and_where(Expr::col(binding::Column::Locale).eq(locale))
        .and_where(Expr::col(binding::Column::PageId).is_in(page_ids))
        .to_owned();
    let sources = source::Entity::find()
        .filter(source::Column::TenantId.eq(tenant_id))
        .filter(source::Column::Locale.eq(locale))
        .filter(source::Column::Id.in_subquery(selected_proofs))
        .all(txn)
        .await?
        .into_iter()
        .map(|row| (row.page_id, row))
        .collect();

    let layout = if key == "default" {
        Some(PageTemplateRecord {
            key: key.to_owned(),
            locale: locale.to_owned(),
            header_symbol_ids: Vec::new(),
            footer_symbol_ids: Vec::new(),
            revision: Uuid::nil(),
        })
    } else {
        crate::entities::page_template::Entity::find_by_id((
            tenant_id,
            locale.to_owned(),
            key.to_owned(),
        ))
        .one(txn)
        .await?
        .map(PageTemplateRecord::try_from)
        .transpose()?
    };
    let symbols = super::symbols::load_site_symbols_for_locale(txn, tenant_id, locale).await?;
    Ok(LayoutFreshnessBatch {
        bindings,
        bodies,
        artifacts,
        sources,
        layout,
        symbols,
    })
}

impl LayoutFreshnessBatch {
    pub(in crate::services) fn compare(
        self,
        engine: Option<&dyn PageBuilderStaticLandingPort>,
    ) -> BTreeMap<Uuid, PublishedCompositionState> {
        self.bindings
            .iter()
            .map(|binding| (binding.page_id, self.compare_binding(binding, engine)))
            .collect()
    }

    fn compare_binding(
        &self,
        binding: &binding::Model,
        engine: Option<&dyn PageBuilderStaticLandingPort>,
    ) -> PublishedCompositionState {
        use PublishedCompositionState::{Blocked, Current, Different, Unverified};
        let Some(engine) = engine else {
            return Unverified;
        };
        let (Some(body), Some(artifact), Some(source)) = (
            self.bodies.get(&binding.page_body_id),
            self.artifacts.get(&binding.artifact_id),
            self.sources.get(&binding.page_id),
        ) else {
            return Unverified;
        };
        if body.page_id != binding.page_id
            || artifact.page_id != binding.page_id
            || source.page_body_id != body.id
            || source.artifact_id != artifact.id
            || body.format != PAGE_BUILDER_DOCUMENT_FORMAT
            || source.source_format != body.format
            || source.source_revision != body.updated_at.to_string()
            || source.artifact_hash != artifact.artifact_hash
            || source.source_hash != artifact.source_hash
            || Some(source.materialization_hash.as_str())
                != artifact.materialization_hash.as_deref()
            || verify_source(source).is_err()
        {
            return Unverified;
        }
        // A retained hash includes the original sanitization format and policy.
        // Verify that envelope before comparing so a policy rollout or damaged
        // source snapshot cannot masquerade as a layout/section edit.
        let policy = PageBuilderStaticPublishPolicy::default();
        let Ok(policy_hash) = policy.policy_hash() else {
            return Unverified;
        };
        let published = PageBuilderSanitizedStaticLandingProject {
            format: PAGE_BUILDER_STATIC_SANITIZATION_FORMAT.to_string(),
            policy_format: policy.format,
            policy_hash,
            sanitized_project: source.sanitized_project.clone(),
            sanitized_hash: source.sanitized_hash.clone(),
        };
        if engine
            .verify_sanitized_static_landing_project(&published)
            .is_err()
        {
            return Unverified;
        }
        let Some(layout) = &self.layout else {
            return Blocked;
        };
        let candidate = super::layout::compose_layout_document(
            &body.content,
            &layout.header_symbol_ids,
            &layout.footer_symbol_ids,
            &self.symbols,
        )
        .and_then(|document| {
            serde_json::from_str::<Value>(&document).map_err(|error| {
                crate::error::PagesError::validation(format!("Invalid composed layout: {error}"))
            })
        })
        .and_then(|document| {
            engine
                .sanitize_static_landing_project(&document)
                .map_err(|error| {
                    crate::error::PagesError::validation(format!(
                        "Invalid composed layout: {error}"
                    ))
                })
        });
        match candidate {
            Ok(candidate) if candidate.sanitized_hash() == published.sanitized_hash() => Current,
            Ok(_) => Different,
            Err(error) => {
                tracing::debug!(page_id = %binding.page_id, locale = %binding.locale, %error, "Cannot compose current layout usage");
                Blocked
            }
        }
    }
}
