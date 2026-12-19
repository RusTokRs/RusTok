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
use std::{sync::Arc, time::Duration};

use rustok_api::{ChannelContext, HostRuntimeContext, PortActor, PortContext, PortError};
use rustok_channel_ports::{CHANNEL_SECTION_ROUTES_READ_CLAIM, ChannelSectionRoutesReadPort};
use uuid::Uuid;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StorefrontSectionLocaleRoute {
    pub locale: String,
    pub blog_segment: Option<String>,
    pub forum_segment: Option<String>,
}

/// The host supplies trusted context, admitted locales and module policy.
/// No custom route is returned for an unavailable module or a non-Web target.
pub async fn read_section_routes(
    host: Option<&HostRuntimeContext>,
    tenant_id: Uuid,
    locales: &[String],
    selected: Option<&ChannelContext>,
    blog_enabled: bool,
    forum_enabled: bool,
) -> Result<Vec<StorefrontSectionLocaleRoute>, PortError> {
    let Some(channel) = selected.filter(|channel| {
        (blog_enabled || forum_enabled)
            && matches!(channel.target_type.as_deref(), None | Some("web_domain"))
    }) else {
        return Ok(locales
            .iter()
            .map(|locale| StorefrontSectionLocaleRoute {
                locale: locale.clone(),
                blog_segment: None,
                forum_segment: None,
            })
            .collect());
    };
    let port = host
        .and_then(|host| host.shared_get::<Arc<dyn ChannelSectionRoutesReadPort>>())
        .ok_or_else(|| {
            PortError::unavailable(
                "pages.section_routes_unavailable",
                "Channel section routes are unavailable",
            )
        })?;
    let context = PortContext::new(
        tenant_id.to_string(),
        PortActor::service("pages.section-routes"),
        rustok_api::PLATFORM_FALLBACK_LOCALE,
        format!("pages.section-routes:{}", channel.id),
    )
    .with_claim(CHANNEL_SECTION_ROUTES_READ_CLAIM)
    .with_deadline(Duration::from_secs(2));
    let aliases = port.read_section_aliases(context, channel, locales).await?;
    if aliases.len() != locales.len()
        || aliases
            .iter()
            .zip(locales)
            .any(|(row, locale)| row.locale != *locale)
    {
        return Err(PortError::invariant_violation(
            "pages.section_routes_locale_mismatch",
            "Channel returned section routes outside the requested locale list",
        ));
    }
    Ok(aliases
        .into_iter()
        .map(|row| StorefrontSectionLocaleRoute {
            locale: row.locale,
            blog_segment: if blog_enabled { row.blog_segment } else { None },
            forum_segment: if forum_enabled {
                row.forum_segment
            } else {
                None
            },
        })
        .collect())
}
