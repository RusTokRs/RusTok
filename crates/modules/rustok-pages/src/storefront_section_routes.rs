/*
 * Copyright (c) 2026 RusTokRs.
 *
 * This file is part of RusTok.
 * Licensed under the Business Source License 1.1 with RusTok Additional Use Grant.
 * See the LICENSE file in the project root for full license terms.
 *
 * You may not remove or alter this copyright notice or license header.
 */

//! Consumer projection of Channel-owned custom Web section indexes.
use rustok_api::ChannelContext;
use rustok_channel::{
    ChannelResult, ChannelService,
    homepage_web_routing::{DEFAULT_BLOG_SEGMENT, DEFAULT_FORUM_SEGMENT, HomepageWebRouting},
};
use sea_orm::DatabaseConnection;
use uuid::Uuid;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StorefrontSectionLocaleRoute {
    pub locale: String,
    pub blog_segment: Option<String>,
    pub forum_segment: Option<String>,
}

/// The host supplies trusted request context, admitted locales and module policy.
/// None on a row means the host keeps its native index path. No module data is
/// returned here: only the two exact, validated route aliases for this context.
pub async fn read_section_routes(
    db: &DatabaseConnection,
    tenant_id: Uuid,
    locales: &[String],
    selected: Option<&ChannelContext>,
    blog_enabled: bool,
    forum_enabled: bool,
) -> ChannelResult<Vec<StorefrontSectionLocaleRoute>> {
    let routing = match selected {
        Some(channel) if (blog_enabled || forum_enabled)
            && matches!(channel.target_type.as_deref(), None | Some("web_domain")) =>
        {
            ChannelService::new(db.clone())
                .storefront_homepage_web_routing(tenant_id, channel)
                .await?
        }
        _ => HomepageWebRouting::default(),
    };

    Ok(locales.iter().map(|locale| StorefrontSectionLocaleRoute {
        locale: locale.clone(),
        blog_segment: blog_enabled
            .then(|| routing.blog_segment(locale, locales))
            .filter(|segment| segment != DEFAULT_BLOG_SEGMENT),
        forum_segment: forum_enabled
            .then(|| routing.forum_segment(locale, locales))
            .filter(|segment| segment != DEFAULT_FORUM_SEGMENT),
    }).collect())
}
