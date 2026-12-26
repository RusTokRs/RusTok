use rustok_blog::ports::taxonomy::BlogTaxonomyPort;
use sea_orm::DatabaseConnection;
use std::{collections::HashMap, sync::Arc};
use uuid::Uuid;

use rustok_api::Patch;
use rustok_blog::{
    CategoryService as BlogCategoryService, CreateCategoryInput, CreatePostInput,
    ListCategoriesFilter, PostService, UpdatePostInput,
};
use rustok_core::SecurityContext;
use rustok_core::events::TransactionalEventBus;

use crate::error::StarterResult;
use crate::model::{BlogPostStarter, TaxonomyCategoryStarter};

/// Imports blog categories using the canonical Blog CategoryService (which synchronizes with Taxonomy).
pub async fn import_blog_categories(
    db: &DatabaseConnection,
    event_bus: &TransactionalEventBus,
    tenant_id: Uuid,
    security: &SecurityContext,
    categories: &[TaxonomyCategoryStarter],
    locale: &str,
    taxonomy_port: Arc<dyn BlogTaxonomyPort>,
) -> StarterResult<(HashMap<String, Uuid>, usize, usize)> {
    let storage =
        rustok_api::StorageScope::try_from(tenant_id).map_err(rustok_blog::BlogError::from)?;
    let cat_service =
        BlogCategoryService::new(db.clone(), event_bus.clone()).with_taxonomy_port(taxonomy_port);
    let mut slug_to_id = HashMap::new();
    let mut created = 0;
    let mut skipped = 0;

    let (existing_items, _) = cat_service
        .list(
            storage,
            security.clone(),
            ListCategoriesFilter {
                locale: Some(locale.to_string()),
                per_page: 100,
                ..Default::default()
            },
        )
        .await?;
    let mut existing_slugs: HashMap<String, Uuid> = existing_items
        .into_iter()
        .map(|item| (item.slug, item.id))
        .collect();

    for (pos, cat) in categories.iter().enumerate() {
        if let Some(&existing_id) = existing_slugs.get(&cat.slug) {
            tracing::info!(slug = %cat.slug, "Blog category already exists, reusing ID");
            slug_to_id.insert(cat.slug.clone(), existing_id);
            skipped += 1;
            continue;
        }

        let id = cat_service
            .create(
                storage,
                security.clone(),
                CreateCategoryInput {
                    locale: locale.to_string(),
                    name: cat.name.clone(),
                    slug: Some(cat.slug.clone()),
                    description: cat.description.clone(),
                    parent_id: None,
                    position: Some(pos as i32),
                    settings: serde_json::json!({}),
                },
            )
            .await?;

        slug_to_id.insert(cat.slug.clone(), id);
        existing_slugs.insert(cat.slug.clone(), id);
        created += 1;
    }

    Ok((slug_to_id, created, skipped))
}

/// Imports blog posts with rich-text content, tags, category relations, and multi-locale translations.
pub async fn import_blog_posts(
    db: &DatabaseConnection,
    event_bus: &TransactionalEventBus,
    tenant_id: Uuid,
    security: &SecurityContext,
    posts: &[BlogPostStarter],
    category_map: &HashMap<String, Uuid>,
    locale: &str,
    taxonomy_port: Arc<dyn BlogTaxonomyPort>,
) -> StarterResult<(usize, usize)> {
    let storage =
        rustok_api::StorageScope::try_from(tenant_id).map_err(rustok_blog::BlogError::from)?;
    let post_service =
        PostService::new(db.clone(), event_bus.clone()).with_taxonomy_port(taxonomy_port);
    let mut created = 0;
    let mut skipped = 0;

    for post in posts {
        // Idempotency: check by slug in tenant scope via canonical PostService
        let existing = post_service
            .get_post_by_slug(storage, security.clone(), locale, &post.slug)
            .await?;

        let (post_id, mut current_version, available_locales) = if let Some(existing) = existing {
            tracing::info!(slug = %post.slug, "Blog post already exists, skipping creation");
            skipped += 1;
            (existing.id, existing.version, existing.available_locales)
        } else {
            let category_id = post
                .category_slug
                .as_ref()
                .and_then(|slug| category_map.get(slug).copied());

            let content =
                rustok_blog::richtext::article_document_from_plain_text(&post.content_markdown);

            let new_id = post_service
                .create_post(
                    storage,
                    security.clone(),
                    CreatePostInput {
                        command_id: Uuid::new_v4(),
                        locale: locale.to_string(),
                        title: post.title.clone(),
                        content,
                        excerpt: post.excerpt.clone(),
                        slug: Some(post.slug.clone()),
                        publish: post.publish,
                        tags: post.tags.clone(),
                        category_id,
                        featured_image_url: post.featured_image_url.clone(),
                        seo_title: Some(post.title.clone()),
                        seo_description: post.excerpt.clone(),
                        channel_slugs: None,
                        metadata: None,
                        scheduled_at: None,
                    },
                )
                .await?;

            created += 1;
            (new_id, 1, vec![locale.to_string()])
        };

        // Import additional translations declared on the post
        for (trans_locale, translation) in &post.translations {
            if trans_locale == locale || available_locales.iter().any(|l| l == trans_locale) {
                continue;
            }

            let content = rustok_blog::richtext::article_document_from_plain_text(
                &translation.content_markdown,
            );
            let update_input = UpdatePostInput {
                locale: Some(trans_locale.clone()),
                title: Some(translation.title.clone()),
                content: Some(content),
                excerpt: match translation.excerpt.clone() {
                    Some(e) => Patch::Set(e),
                    None => Patch::Keep,
                },
                slug: None,
                tags: None,
                category_id: Patch::Keep,
                featured_image_url: Patch::Keep,
                seo_title: Patch::Set(translation.title.clone()),
                seo_description: match translation.excerpt.clone() {
                    Some(e) => Patch::Set(e),
                    None => Patch::Keep,
                },
                channel_slugs: None,
                metadata: None,
                version: current_version,
                scheduled_at: Patch::Keep,
            };

            post_service
                .update_post(
                    storage,
                    post_id,
                    security.clone(),
                    uuid::Uuid::new_v4(),
                    update_input,
                )
                .await?;
            current_version += 1;
        }
    }

    Ok((created, skipped))
}
