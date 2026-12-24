use sea_orm::{
    ColumnTrait, ConnectionTrait, DatabaseConnection, DbBackend, EntityTrait, QueryFilter,
};
use uuid::Uuid;

use rustok_api::TenantLocale;
use rustok_channel::homepage_assignments::{ChannelHomepages, HomepageEdit};
use rustok_channel::{ChannelResponse, ChannelService};
use rustok_core::SecurityContext;
use rustok_core::events::TransactionalEventBus;
use rustok_pages::PageBuilderReviewedPublishRuntime;
use rustok_pages::dto::{
    CreatePageInput, PageBodyInput, PageBodyRevisionInput, PageTranslationInput, PublishPageInput,
    ReviewedPagePublishRuntimeInput, SavePageDocumentInput,
};
use rustok_pages::services::{PageBuilderArtifactService, PageService};

use crate::error::{StarterError, StarterResult};
use crate::model::PageStarter;

/// Imports landing pages declared in the blueprint.
pub async fn import_pages(
    db: &DatabaseConnection,
    event_bus: &TransactionalEventBus,
    tenant_id: Uuid,
    security: &SecurityContext,
    pages: &[PageStarter],
    locale: &str,
) -> StarterResult<(usize, usize)> {
    let service = PageService::new(db.clone(), event_bus.clone());
    let mut created = 0;
    let mut skipped = 0;

    let locale = TenantLocale::new(locale)
        .map_err(|error| StarterError::Validation(error.to_string()))?
        .into_inner();
    let locale = locale.as_str();
    let channels = ChannelService::new(db.clone());
    let channels = if db.get_database_backend() == DbBackend::Postgres {
        channels.with_index_events(event_bus.clone())
    } else {
        channels
    };

    for page in pages {
        let homepage_channel = if page.assign_as_homepage {
            Some(
                channels
                    .get_default_channel(tenant_id)
                    .await?
                    .ok_or_else(|| {
                        StarterError::Validation(
                            "An active default channel is required for the starter homepage".into(),
                        )
                    })?
                    .channel,
            )
        } else {
            None
        };
        // Idempotency: check if page translation with this slug already exists for this tenant
        let existing = rustok_pages::entities::page_translation::Entity::find()
            .filter(rustok_pages::entities::page_translation::Column::TenantId.eq(tenant_id))
            .filter(rustok_pages::entities::page_translation::Column::Locale.eq(locale))
            .filter(rustok_pages::entities::page_translation::Column::Slug.eq(&page.slug))
            .one(db)
            .await?;

        if let Some(existing) = existing {
            if let Some(channel) = &homepage_channel {
                // Repair a missed assignment after publication, without overwriting
                // a page body or replacing an operator's homepage decision.
                for language in
                    std::iter::once(locale).chain(page.translations.keys().map(String::as_str))
                {
                    assign_homepage(
                        db,
                        &channels,
                        tenant_id,
                        channel,
                        language,
                        existing.page_id,
                    )
                    .await?;
                }
            }
            tracing::info!(slug = %page.slug, "Page already exists, skipping");
            skipped += 1;
            continue;
        }

        let mut translations = vec![PageTranslationInput {
            locale: locale.to_owned(),
            title: page.title.clone(),
            slug: Some(page.slug.clone()),
            meta_title: Some(page.title.clone()),
            meta_description: None,
        }];
        for (language, translation) in &page.translations {
            translations.push(PageTranslationInput {
                locale: language.clone(),
                title: translation.title.clone(),
                slug: Some(page.slug.clone()),
                meta_title: Some(translation.title.clone()),
                meta_description: None,
            });
        }
        let input = CreatePageInput {
            template: page.template.clone(),
            publish: false,
            translations,
            body: Some(PageBodyInput {
                locale: locale.to_string(),
                document: page.body.document.clone(),
            }),
            channel_slugs: page.channels.clone().or_else(|| {
                homepage_channel
                    .as_ref()
                    .map(|channel| vec![channel.slug.clone()])
            }),
        };

        let created_page = service.create(tenant_id, security.clone(), input).await?;

        let mut version = created_page.version;
        let body_revision = created_page
            .body
            .as_ref()
            .map(|body| body.updated_at.clone())
            .ok_or_else(|| {
                StarterError::Validation(
                    "Starter page creation did not return a document revision".into(),
                )
            })?;
        let mut revisions = vec![PageBodyRevisionInput {
            locale: locale.to_owned(),
            revision: body_revision,
        }];
        // Save exact translations through the existing owner CAS before reviewed publication.
        for (language, translation) in &page.translations {
            let saved = service
                .save_document(
                    tenant_id,
                    security.clone(),
                    created_page.id,
                    SavePageDocumentInput {
                        expected_revision: format!("page:{}:initial", created_page.id),
                        body: PageBodyInput {
                            locale: language.clone(),
                            document: translation.body.document.clone(),
                        },
                    },
                )
                .await?;
            version = saved.version;
            let revision = saved
                .body
                .as_ref()
                .map(|body| body.updated_at.clone())
                .ok_or_else(|| {
                    StarterError::Validation(
                        "Starter translation save did not return a document revision".into(),
                    )
                })?;
            revisions.push(PageBodyRevisionInput {
                locale: language.clone(),
                revision,
            });
        }

        if page.publish {
            let reviewed = PageBuilderReviewedPublishRuntime::new(
                "starter-blueprint-landing",
                serde_json::json!({ "surface": "storefront", "channel": homepage_channel.as_ref().map(|channel| channel.slug.as_str()).unwrap_or("web") }),
            )
            .map_err(|e| crate::error::StarterError::Validation(e.to_string()))?;

            let idempotency_key = format!("starter-publish-{}-{}", page.slug, created_page.id);

            let publish_input = PublishPageInput {
                expected_version: version,
                expected_body_revisions: revisions,
                idempotency_key,
                runtime: ReviewedPagePublishRuntimeInput {
                    format: reviewed.format,
                    scenario_id: reviewed.scenario_id,
                    context: reviewed.context,
                    review_hash: reviewed.review_hash,
                },
            };

            service
                .publish_reviewed(tenant_id, security.clone(), created_page.id, publish_input)
                .await?;
        }

        if let Some(channel) = &homepage_channel {
            for language in
                std::iter::once(locale).chain(page.translations.keys().map(String::as_str))
            {
                assign_homepage(db, &channels, tenant_id, channel, language, created_page.id)
                    .await?;
            }
        }
        created += 1;
    }

    Ok((created, skipped))
}

/// The Channel owner controls the root assignment, not the literal page slug.
/// Never overwrite an explicit (including cleared) slot or a migrated assignment.
async fn assign_homepage(
    db: &DatabaseConnection,
    channels: &ChannelService,
    tenant_id: Uuid,
    channel: &ChannelResponse,
    locale: &str,
    page_id: Uuid,
) -> StarterResult<()> {
    let current = channels
        .get_channel_for_tenant(tenant_id, channel.id)
        .await?;
    let profile = ChannelHomepages::from_channel_settings(&current.settings)?;
    if profile
        .shared
        .get(locale)
        .is_some_and(|row| row.contains_key("site"))
        || profile.legacy.contains_key("site")
    {
        return Ok(());
    }
    let artifact = PageBuilderArtifactService::new(db.clone())
        .load_public_bound_artifact_with_fallback(
            tenant_id,
            page_id,
            locale,
            None,
            Some(&channel.slug),
        )
        .await?;
    if !artifact.is_some_and(|landing| landing.locale == locale) {
        return Err(StarterError::Validation(
            "Starter homepage must have an exact published artifact visible on the default channel"
                .into(),
        ));
    }
    channels
        .set_homepage_assignment(
            tenant_id,
            channel.id,
            HomepageEdit {
                target_id: None,
                expected_revision: profile.revision,
                locale: locale.to_owned(),
                section: "site".into(),
                page_id: Some(page_id),
            },
        )
        .await?;
    Ok(())
}
