use sea_orm::{ColumnTrait, DatabaseConnection, DbBackend, EntityTrait, QueryFilter};
use uuid::Uuid;

use rustok_api::RuntimeLocale;
use rustok_channel::homepage_assignments::{ChannelHomepages, HomepageEdit};
use rustok_channel::{ChannelResponse, ChannelService};
use rustok_channel_ports::ChannelLocaleConfiguration;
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
    service: &PageService,
    db: &DatabaseConnection,
    event_bus: &TransactionalEventBus,
    tenant_id: Uuid,
    security: &SecurityContext,
    pages: &[PageStarter],
    locale: &str,
) -> StarterResult<(usize, usize)> {
    let mut created = 0;
    let mut skipped = 0;

    let locale = RuntimeLocale::new(locale)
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
                // A missing slot may be an intentional operator clear. A retry
                // never recreates it based on a same-slug page alone.
                for language in
                    std::iter::once(locale).chain(page.translations.keys().map(String::as_str))
                {
                    assign_homepage(
                        db,
                        &channels,
                        service,
                        security,
                        tenant_id,
                        channel,
                        language,
                        existing.page_id,
                        &page.slug,
                        false,
                    )
                    .await?;
                }
            }
            tracing::info!(slug = %page.slug, "Page already exists, skipping");
            skipped += 1;
            continue;
        }

        // Blueprint translations are independent inventory. Only exact
        // languages already enabled by the selected Channel may be assigned
        // as homepages; installing content never activates a publication
        // language. Keep operator-cleared slots and historical retries intact.
        let homepage_languages = if let Some(channel) = &homepage_channel {
            let config = ChannelLocaleConfiguration::from_settings(&channel.settings)
                .map_err(|error| StarterError::Validation(error.message))?;
            let languages = std::iter::once(locale)
                .chain(page.translations.keys().map(String::as_str))
                .map(|tag| {
                    RuntimeLocale::new(tag)
                        .map_err(|error| StarterError::Validation(error.to_string()))
                })
                .collect::<StarterResult<Vec<_>>>()?
                .into_iter()
                .filter(|tag| config.policy.locales.contains(tag))
                .map(RuntimeLocale::into_inner)
                .collect::<Vec<_>>();
            if languages.is_empty() {
                return Err(StarterError::Validation("Starter homepage has no translation in an enabled Channel language; configure the Channel before importing".into()));
            }
            languages
        } else {
            Vec::new()
        };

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

            let idempotency_key = starter_publish_key(&page.slug, created_page.id);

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
            for language in homepage_languages.iter().map(String::as_str) {
                assign_homepage(
                    db,
                    &channels,
                    service,
                    security,
                    tenant_id,
                    channel,
                    language,
                    created_page.id,
                    &page.slug,
                    true,
                )
                .await?;
            }
        }
        created += 1;
    }

    Ok((created, skipped))
}

/// The Channel owner controls the root assignment, not the literal page slug.
/// Never overwrite an explicit (including cleared) slot or a migrated assignment.
fn starter_publish_key(slug: &str, page_id: Uuid) -> String {
    format!("starter-publish-{slug}-{page_id}")
}

#[allow(clippy::too_many_arguments)]
async fn assign_homepage(
    db: &DatabaseConnection,
    channels: &ChannelService,
    pages: &PageService,
    security: &SecurityContext,
    tenant_id: Uuid,
    channel: &ChannelResponse,
    locale: &str,
    page_id: Uuid,
    slug: &str,
    newly_created: bool,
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
    // A same-slug draft or a separately edited/re-published page is not a
    // receipt for this starter. Preserve it and require an explicit operator
    // decision rather than publishing/adopting someone else's source.
    if !pages
        .current_reviewed_publish_receipt(
            tenant_id,
            security,
            page_id,
            &starter_publish_key(slug, page_id),
        )
        .await?
    {
        return Err(StarterError::Validation(format!(
            "Starter homepage '{slug}' already exists without a current starter publication receipt; preserve it and reconcile the homepage assignment before retry"
        )));
    }
    if !newly_created {
        // Channel removes a cleared non-legacy slot. Its absence cannot prove
        // that the starter never assigned it. Only a fresh creation may assign.
        tracing::info!(%page_id, %locale, "Preserving missing homepage assignment on starter replay");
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
