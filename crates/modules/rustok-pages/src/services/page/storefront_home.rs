/*
 * Copyright (c) 2026 RusTokRs.
 *
 * This file is part of RusTok.
 * Licensed under the Business Source License 1.1 with RusTok Additional Use Grant.
 * See the LICENSE file in the project root for full license terms.
 *
 * You may not remove or alter this copyright notice or license header.
 */

use rustok_tenant::TenantService;
use sea_orm::{ColumnTrait, EntityTrait, QueryFilter, TransactionTrait};
use serde_json::Value;
use uuid::Uuid;

use crate::entities::page_translation;
use crate::{
    PageBuilderArtifactService, PagesCacheReadRuntime, PagesError, PagesResult,
    PublishedLandingArtifact,
};

use super::{PageService, normalize_locale};

const STOREFRONT_HOME_PAGE_ID: &str = "storefront_home_page_id";

/// Public homepage content; deliberately has no editor document or routing slug.
#[derive(Clone, Debug)]
pub struct PublishedHomePage {
    pub title: Option<String>,
    pub description: Option<String>,
    pub landing: PublishedLandingArtifact,
}

impl PageService {
    /// Read the configured home using an already-admitted tenant, locale and channel.
    /// Unassigned, retired or channel-hidden pages resolve to no custom home.
    pub async fn storefront_home(
        &self,
        tenant_id: Uuid,
        locale: &str,
        default_locale: &str,
        channel_slug: Option<&str>,
    ) -> PagesResult<Option<PublishedHomePage>> {
        self.storefront_home_with_cache(tenant_id, locale, default_locale, channel_slug, None)
            .await
    }

    pub(crate) async fn storefront_home_with_cache(
        &self,
        tenant_id: Uuid,
        locale: &str,
        default_locale: &str,
        channel_slug: Option<&str>,
        cache: Option<PagesCacheReadRuntime>,
    ) -> PagesResult<Option<PublishedHomePage>> {
        let Some(module) = TenantService::new(self.db.clone())
            .find_tenant_module(tenant_id, "pages")
            .await?
        else {
            return Ok(None);
        };
        if module.enabled == Some(false) {
            return Ok(None);
        }
        let Some(page_id) = configured_home_page_id(&module.settings)? else {
            return Ok(None);
        };
        let locale = normalize_locale(locale)?;
        let default_locale = normalize_locale(default_locale)?;
        let txn = self.db.begin().await?;
        let landing = PageBuilderArtifactService::new(self.db.clone())
            .with_cache(cache)
            .load_public_bound_artifact_in_tx(
                &txn,
                tenant_id,
                page_id,
                &locale,
                Some(&default_locale),
                channel_slug,
            )
            .await?;
        let Some(landing) = landing else {
            txn.commit().await?;
            return Ok(None);
        };
        // Use the artifact's language, not the requested locale when publication fell back.
        let metadata = page_translation::Entity::find()
            .filter(page_translation::Column::TenantId.eq(tenant_id))
            .filter(page_translation::Column::PageId.eq(page_id))
            .filter(page_translation::Column::Locale.eq(landing.locale.as_str()))
            .one(&txn)
            .await?;
        txn.commit().await?;
        let (title, description) = metadata.map_or((None, None), |translation| {
            (
                translation
                    .meta_title
                    .and_then(nonblank)
                    .or_else(|| nonblank(translation.title)),
                translation.meta_description.and_then(nonblank),
            )
        });
        Ok(Some(PublishedHomePage {
            title,
            description,
            landing,
        }))
    }
}

fn configured_home_page_id(settings: &Value) -> PagesResult<Option<Uuid>> {
    let invalid = || PagesError::validation("Pages storefront home setting must be a non-nil page UUID");
    let Some(value) = settings.get(STOREFRONT_HOME_PAGE_ID) else {
        return Ok(None);
    };
    let value = value.as_str().ok_or_else(invalid)?.trim();
    if value.is_empty() {
        return Ok(None);
    }
    Uuid::parse_str(value)
        .ok()
        .filter(|id| !id.is_nil())
        .map(Some)
        .ok_or_else(invalid)
}

fn nonblank(value: String) -> Option<String> {
    let trimmed = value.trim();
    (!trimmed.is_empty()).then(|| trimmed.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn configured_home_is_one_exact_page_id_or_unassigned() {
        let id = Uuid::new_v4();
        assert_eq!(configured_home_page_id(&serde_json::json!({})).unwrap(), None);
        assert_eq!(
            configured_home_page_id(&serde_json::json!({ "storefront_home_page_id": "" })).unwrap(),
            None,
        );
        assert_eq!(
            configured_home_page_id(&serde_json::json!({ "storefront_home_page_id": id })).unwrap(),
            Some(id),
        );
        for invalid in [
            serde_json::json!(Uuid::nil()),
            serde_json::json!("/pages/home"),
            serde_json::json!(["home", "alternative"]),
        ] {
            assert!(configured_home_page_id(
                &serde_json::json!({ "storefront_home_page_id": invalid }),
            ).is_err());
        }
    }
}
