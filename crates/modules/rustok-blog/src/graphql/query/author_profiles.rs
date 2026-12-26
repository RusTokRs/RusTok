//! GraphQL presentation helpers; canonical profile reads stay behind the public port.
use async_graphql::{Context, Result};
use rustok_profiles_ports::{GqlProfileSummary, ProfileSummaryAudience};
use std::collections::{HashMap, HashSet};
use uuid::Uuid;

use super::{BlogGraphqlRuntimeData, GqlPost, GqlPostListItem};

pub(super) fn map_post(
    scope: rustok_api::StorageScope,
    post: crate::PostResponse,
    author_profile: Option<GqlProfileSummary>,
) -> GqlPost {
    let mut gql: GqlPost = (scope, post).into();
    gql.author_profile = author_profile;
    gql
}

pub(super) fn map_post_list_item(
    item: crate::PostSummary,
    author_profile: Option<GqlProfileSummary>,
) -> GqlPostListItem {
    let mut gql: GqlPostListItem = item.into();
    gql.author_profile = author_profile;
    gql
}

pub(super) async fn load_author_profiles_map<I>(
    ctx: &Context<'_>,
    scope: rustok_api::StorageScope,
    author_ids: I,
    requested_locale: &str,
    tenant_default_locale: &str,
) -> Result<HashMap<Uuid, GqlProfileSummary>>
where
    I: IntoIterator<Item = Option<Uuid>>,
{
    let user_ids = author_ids
        .into_iter()
        .flatten()
        .collect::<HashSet<_>>()
        .into_iter()
        .collect::<Vec<_>>();

    if user_ids.is_empty() {
        return Ok(HashMap::new());
    }

    let Some(runtime_data) = ctx.data_opt::<BlogGraphqlRuntimeData>() else {
        tracing::warn!(
            storage = ?scope,
            author_count = user_ids.len(),
            "Blog author profile enrichment runtime data is unavailable; returning posts without profile presentation"
        );
        return Ok(HashMap::new());
    };
    let Some(reader) = runtime_data.profile_summary_reader() else {
        tracing::warn!(
            storage = ?scope,
            author_count = user_ids.len(),
            "Blog author profile provider is unavailable; returning posts without profile presentation"
        );
        return Ok(HashMap::new());
    };

    let audience = ctx
        .data_opt::<ProfileSummaryAudience>()
        .copied()
        .unwrap_or(ProfileSummaryAudience::Anonymous);

    let profiles = match reader
        .find_profile_summaries(
            scope,
            &user_ids,
            Some(requested_locale),
            Some(tenant_default_locale),
            audience,
        )
        .await
    {
        Ok(profiles) => profiles,
        Err(error) => {
            tracing::warn!(
                storage = ?scope,
                author_count = user_ids.len(),
                error_code = error.code(),
                "Blog author profile provider is unavailable; returning posts without profile presentation"
            );
            return Ok(HashMap::new());
        }
    };

    Ok(profiles
        .into_iter()
        .map(|(user_id, summary)| (user_id, summary.into()))
        .collect())
}
