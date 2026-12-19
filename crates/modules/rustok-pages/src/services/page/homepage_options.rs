//! Compact Pages-owned picker for an exact published storefront landing.
use rustok_content::entities::node::ContentStatus;
use sea_orm::{
    ColumnTrait, Condition, DatabaseConnection, EntityTrait, QueryFilter, QueryOrder, QuerySelect,
    QueryTrait,
    sea_query::{Expr, ExprTrait, Func, LikeExpr, Query},
};
use uuid::Uuid;

use super::helpers::{apply_public_page_channel_filter, status_to_storage};
use super::persistence::begin_page_read_snapshot;
use crate::{
    entities::{
        page, page_body, page_published_landing_artifact as binding,
        page_static_landing_artifact as artifact, page_translation as translation,
    },
    error::{PagesError, PagesResult},
};

const PAGE_SIZE: u64 = 20;
const MAX_OFFSET: u64 = 10_000;
const MAX_INCLUDED: usize = 8;
const MAX_SEARCH_CHARS: usize = 128;

pub(crate) struct HomepagePageOptionsFilter<'a> {
    pub tenant_id: Uuid,
    pub channel_slug: &'a str,
    pub locale: &'a str,
    pub search: Option<&'a str>,
    pub offset: i32,
    pub include_ids: &'a [Uuid],
}

#[derive(async_graphql::SimpleObject)]
pub(crate) struct HomepagePageOption {
    id: Uuid,
    title: String,
    slug: String,
}

#[derive(async_graphql::SimpleObject)]
pub(crate) struct HomepagePageOptions {
    options: Vec<HomepagePageOption>,
    included: Vec<HomepagePageOption>,
    next_offset: Option<i32>,
}

pub(crate) async fn list_homepage_page_options(
    db: &DatabaseConnection,
    filter: HomepagePageOptionsFilter<'_>,
) -> PagesResult<HomepagePageOptions> {
    let offset = u64::try_from(filter.offset)
        .ok()
        .filter(|value| *value <= MAX_OFFSET)
        .ok_or_else(|| PagesError::validation("Invalid homepage page picker offset"))?;
    if filter.include_ids.len() > MAX_INCLUDED || filter.include_ids.iter().any(Uuid::is_nil) {
        return Err(PagesError::validation("Invalid included homepage page IDs"));
    }
    let pattern = search_pattern(filter.search)?;

    // The body and immutable artifact must both belong to the publication,
    // tenant and exact locale. No HTML/CSS or draft fields are read by the picker.
    let body_present = Query::select()
        .column(page_body::Column::Id)
        .from(page_body::Entity)
        .and_where(
            Expr::col((page_body::Entity, page_body::Column::Id))
                .equals((binding::Entity, binding::Column::PageBodyId)),
        )
        .and_where(
            Expr::col((page_body::Entity, page_body::Column::PageId))
                .equals((binding::Entity, binding::Column::PageId)),
        )
        .and_where(Expr::col((page_body::Entity, page_body::Column::TenantId)).eq(filter.tenant_id))
        .and_where(Expr::col((page_body::Entity, page_body::Column::Locale)).eq(filter.locale))
        .and_where(
            Expr::col((page_body::Entity, page_body::Column::Format))
                .eq(rustok_page_builder::PAGE_BUILDER_DOCUMENT_FORMAT),
        )
        .to_owned();
    let artifact_present = Query::select()
        .column(artifact::Column::Id)
        .from(artifact::Entity)
        .and_where(
            Expr::col((artifact::Entity, artifact::Column::Id))
                .equals((binding::Entity, binding::Column::ArtifactId)),
        )
        .and_where(
            Expr::col((artifact::Entity, artifact::Column::PageId))
                .equals((binding::Entity, binding::Column::PageId)),
        )
        .and_where(Expr::col((artifact::Entity, artifact::Column::TenantId)).eq(filter.tenant_id))
        .and_where(Expr::col((artifact::Entity, artifact::Column::Locale)).eq(filter.locale))
        .to_owned();
    let exact_bindings = Query::select()
        .column(binding::Column::PageId)
        .from(binding::Entity)
        .and_where(Expr::col((binding::Entity, binding::Column::TenantId)).eq(filter.tenant_id))
        .and_where(Expr::col((binding::Entity, binding::Column::Locale)).eq(filter.locale))
        .and_where(Expr::exists(body_present))
        .and_where(Expr::exists(artifact_present))
        .to_owned();

    let visible = apply_public_page_channel_filter(
        page::Entity::find()
            .filter(page::Column::TenantId.eq(filter.tenant_id))
            .filter(page::Column::Status.eq(status_to_storage(&ContentStatus::Published))),
        filter.tenant_id,
        Some(filter.channel_slug),
    )
    .select_only()
    .column(page::Column::Id)
    .into_query();
    let eligible = translation::Entity::find()
        .filter(translation::Column::TenantId.eq(filter.tenant_id))
        .filter(translation::Column::Locale.eq(filter.locale))
        .filter(Expr::col(translation::Column::PageId).in_subquery(visible))
        .filter(Expr::col(translation::Column::PageId).in_subquery(exact_bindings))
        .select_only()
        .columns([
            translation::Column::PageId,
            translation::Column::Title,
            translation::Column::Slug,
        ])
        .order_by_asc(translation::Column::Title)
        .order_by_asc(translation::Column::PageId);
    let searched = match pattern {
        Some(pattern) => {
            // Preserve exact-case matching as well for engines that only fold ASCII.
            let title = Expr::col(translation::Column::Title);
            let slug = Expr::col(translation::Column::Slug);
            let folded = pattern.to_lowercase();
            eligible.clone().filter(
                Condition::any()
                    .add(
                        title
                            .clone()
                            .like(LikeExpr::new(pattern.clone()).escape('!')),
                    )
                    .add(slug.clone().like(LikeExpr::new(pattern).escape('!')))
                    .add(
                        Expr::expr(Func::lower(title))
                            .like(LikeExpr::new(folded.clone()).escape('!')),
                    )
                    .add(Expr::expr(Func::lower(slug)).like(LikeExpr::new(folded).escape('!'))),
            )
        }
        None => eligible.clone(),
    };

    let txn = begin_page_read_snapshot(db).await?;
    let mut options = searched
        .offset(offset)
        .limit(PAGE_SIZE + 1)
        .into_tuple::<(Uuid, String, String)>()
        .all(&txn)
        .await?;
    let next = offset + PAGE_SIZE;
    let next_offset =
        (options.len() > PAGE_SIZE as usize && next <= MAX_OFFSET).then_some(next as i32);
    options.truncate(PAGE_SIZE as usize);
    let included = if filter.include_ids.is_empty() {
        Vec::new()
    } else {
        eligible
            .filter(translation::Column::PageId.is_in(filter.include_ids.iter().copied()))
            .limit(MAX_INCLUDED as u64)
            .into_tuple::<(Uuid, String, String)>()
            .all(&txn)
            .await?
    };
    txn.commit().await?;
    let project = |(id, title, slug)| HomepagePageOption { id, title, slug };
    Ok(HomepagePageOptions {
        options: options.into_iter().map(project).collect(),
        included: included.into_iter().map(project).collect(),
        next_offset,
    })
}

fn search_pattern(search: Option<&str>) -> PagesResult<Option<String>> {
    let Some(text) = search.map(str::trim).filter(|value| !value.is_empty()) else {
        return Ok(None);
    };
    if text.chars().count() > MAX_SEARCH_CHARS || text.chars().any(char::is_control) {
        return Err(PagesError::validation(
            "Invalid homepage page picker search",
        ));
    }
    let escaped = text
        .replace('!', "!!")
        .replace('%', "!%")
        .replace('_', "!_");
    Ok(Some(format!("%{escaped}%")))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn picker_search_treats_wildcards_as_literal_text() {
        assert_eq!(
            search_pattern(Some("  Sale_100%! ")).unwrap().as_deref(),
            Some("%Sale!_100!%!!%")
        );
        assert_eq!(search_pattern(Some(" ")).unwrap(), None);
        assert!(search_pattern(Some(&"a".repeat(MAX_SEARCH_CHARS + 1))).is_err());
    }
}
