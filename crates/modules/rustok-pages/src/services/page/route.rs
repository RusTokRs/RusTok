use std::collections::{BTreeMap, HashMap};

use chrono::Utc;
use sea_orm::{
    ActiveModelTrait, ActiveValue::Set, ColumnTrait, DatabaseConnection, DatabaseTransaction,
    EntityTrait, QueryFilter, QueryOrder, QuerySelect,
};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use rustok_content::entities::node::ContentStatus;
use rustok_core::error::{ErrorKind, RichError};

use crate::dto::PageTranslationInput;
use crate::entities::{page, page_route_alias, page_route_publication, page_translation};
use crate::error::{PagesError, PagesResult};

use super::helpers::{normalize_locale, normalize_slug, status_to_storage, storage_to_status};
use super::persistence::begin_page_read_snapshot;

pub const PAGE_ROUTE_NOT_FOUND: &str = "PAGE_ROUTE_NOT_FOUND";
pub const PAGE_ROUTE_RESOLUTION_CONFLICT: &str = "PAGE_ROUTE_RESOLUTION_CONFLICT";

const ROUTE_DISPOSITION_REDIRECT: &str = "redirect";
const ROUTE_DISPOSITION_GONE: &str = "gone";
const PUBLISHED_SLUG_CHANGE_REASON: &str = "Published page slug changed";
const PAGE_DELETED_ROUTE_REASON: &str = "Page deleted";
const MAX_PAGE_ROUTE_ALIAS_REASON_LEN: usize = 500;

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PageRouteDisposition {
    Canonical,
    Redirect,
    Gone,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct PageRouteDescriptor {
    pub page_id: Uuid,
    pub locale: String,
    pub slug: String,
    /// A locale-prefixed URL whose slug is encoded as a query value.
    pub path: String,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct PageRouteResolution {
    pub requested_locale: String,
    pub requested_slug: String,
    pub requested_page_id: Option<Uuid>,
    pub disposition: PageRouteDisposition,
    pub canonical: Option<PageRouteDescriptor>,
    pub alias_id: Option<Uuid>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
struct CurrentPublishedRoute {
    page_id: Uuid,
    slug: String,
}

pub struct PageRouteService {
    db: DatabaseConnection,
}

impl PageRouteService {
    pub fn new(db: DatabaseConnection) -> Self {
        Self { db }
    }

    pub async fn canonical_descriptor(
        &self,
        tenant_id: Uuid,
        page_id: Uuid,
        locale: &str,
    ) -> PagesResult<PageRouteDescriptor> {
        let locale = normalize_locale(locale)?;
        let txn = begin_page_read_snapshot(&self.db).await?;
        let descriptor =
            Self::canonical_descriptor_in_snapshot(&txn, tenant_id, page_id, &locale).await?;
        txn.commit().await?;
        Ok(descriptor)
    }

    async fn canonical_descriptor_in_snapshot(
        txn: &DatabaseTransaction,
        tenant_id: Uuid,
        page_id: Uuid,
        locale: &str,
    ) -> PagesResult<PageRouteDescriptor> {
        let page = page::Entity::find_by_id(page_id)
            .filter(page::Column::TenantId.eq(tenant_id))
            .one(txn)
            .await?
            .ok_or_else(page_route_not_found)?;
        if storage_to_status(&page.status)? != ContentStatus::Published {
            return Err(page_route_not_found());
        }

        let translations = page_translation::Entity::find()
            .filter(page_translation::Column::TenantId.eq(tenant_id))
            .filter(page_translation::Column::PageId.eq(page_id))
            .filter(page_translation::Column::Locale.eq(locale))
            .all(txn)
            .await?;
        let translation = match translations.as_slice() {
            [translation] => translation,
            [] => return Err(page_route_not_found()),
            _ => return Err(page_route_resolution_conflict()),
        };
        let slug = normalize_slug(&translation.slug)?;

        Ok(PageRouteDescriptor {
            page_id,
            path: page_route_path(locale, &slug),
            locale: locale.to_string(),
            slug,
        })
    }

    pub async fn resolve(
        &self,
        tenant_id: Uuid,
        locale: &str,
        slug: &str,
    ) -> PagesResult<PageRouteResolution> {
        let locale = normalize_locale(locale)?;
        let slug = normalize_slug(slug)?;
        let txn = begin_page_read_snapshot(&self.db).await?;
        let resolution = Self::resolve_in_snapshot(&txn, tenant_id, locale, slug).await?;
        txn.commit().await?;
        Ok(resolution)
    }

    async fn resolve_in_snapshot(
        txn: &DatabaseTransaction,
        tenant_id: Uuid,
        locale: String,
        slug: String,
    ) -> PagesResult<PageRouteResolution> {
        let current = load_current_published_routes(txn, tenant_id, &locale, &slug).await?;
        let aliases = page_route_alias::Entity::find()
            .filter(page_route_alias::Column::TenantId.eq(tenant_id))
            .filter(page_route_alias::Column::Locale.eq(&locale))
            .filter(page_route_alias::Column::Slug.eq(&slug))
            .order_by_asc(page_route_alias::Column::CreatedAt)
            .all(txn)
            .await?;

        match (current.as_slice(), aliases.as_slice()) {
            ([route], []) => {
                let canonical =
                    Self::canonical_descriptor_in_snapshot(txn, tenant_id, route.page_id, &locale)
                        .await?;
                if canonical.slug != route.slug {
                    return Err(page_route_resolution_conflict());
                }
                Ok(PageRouteResolution {
                    requested_locale: locale,
                    requested_slug: slug,
                    requested_page_id: Some(route.page_id),
                    disposition: PageRouteDisposition::Canonical,
                    canonical: Some(canonical),
                    alias_id: None,
                })
            }
            ([], [alias]) => match alias.disposition.as_str() {
                ROUTE_DISPOSITION_GONE
                    if alias.target_page_id.is_none() && alias.target_locale.is_none() =>
                {
                    Ok(PageRouteResolution {
                        requested_locale: locale,
                        requested_slug: slug,
                        requested_page_id: Some(alias.page_id),
                        disposition: PageRouteDisposition::Gone,
                        canonical: None,
                        alias_id: Some(alias.id),
                    })
                }
                ROUTE_DISPOSITION_REDIRECT => {
                    let target_page_id = alias
                        .target_page_id
                        .ok_or_else(page_route_resolution_conflict)?;
                    let target_locale = alias
                        .target_locale
                        .as_deref()
                        .ok_or_else(page_route_resolution_conflict)?;
                    let target_exists = page::Entity::find_by_id(target_page_id)
                        .filter(page::Column::TenantId.eq(tenant_id))
                        .one(txn)
                        .await?
                        .is_some();
                    if !target_exists
                        && page_has_gone_tombstone(txn, tenant_id, target_page_id).await?
                    {
                        return Ok(PageRouteResolution {
                            requested_locale: locale,
                            requested_slug: slug,
                            requested_page_id: Some(alias.page_id),
                            disposition: PageRouteDisposition::Gone,
                            canonical: None,
                            alias_id: Some(alias.id),
                        });
                    }
                    let target_locale = normalize_locale(target_locale)?;
                    let canonical = Self::canonical_descriptor_in_snapshot(
                        txn,
                        tenant_id,
                        target_page_id,
                        &target_locale,
                    )
                    .await?;
                    Ok(PageRouteResolution {
                        requested_locale: locale,
                        requested_slug: slug,
                        requested_page_id: Some(alias.page_id),
                        disposition: PageRouteDisposition::Redirect,
                        canonical: Some(canonical),
                        alias_id: Some(alias.id),
                    })
                }
                _ => Err(page_route_resolution_conflict()),
            },
            ([], []) => Err(page_route_not_found()),
            _ => Err(page_route_resolution_conflict()),
        }
    }
}

pub(super) async fn ensure_route_alias_claim_available_in_tx(
    txn: &DatabaseTransaction,
    tenant_id: Uuid,
    locale: &str,
    slug: &str,
) -> PagesResult<()> {
    let locale = normalize_locale(locale)?;
    let slug = normalize_slug(slug)?;
    if page_route_alias::Entity::find()
        .filter(page_route_alias::Column::TenantId.eq(tenant_id))
        .filter(page_route_alias::Column::Locale.eq(&locale))
        .filter(page_route_alias::Column::Slug.eq(&slug))
        .one(txn)
        .await?
        .is_some()
    {
        return Err(PagesError::duplicate_slug(slug, locale));
    }
    Ok(())
}

pub(super) async fn record_published_route_snapshots_in_tx(
    txn: &DatabaseTransaction,
    tenant_id: Uuid,
    page_id: Uuid,
    page_status: &str,
) -> PagesResult<u32> {
    if storage_to_status(page_status)? != ContentStatus::Published {
        return Ok(0);
    }

    let translations = page_translation::Entity::find()
        .filter(page_translation::Column::TenantId.eq(tenant_id))
        .filter(page_translation::Column::PageId.eq(page_id))
        .order_by_asc(page_translation::Column::Locale)
        .all(txn)
        .await?;
    if translations.is_empty() {
        return Ok(0);
    }

    let existing_snapshots = page_route_publication::Entity::find()
        .filter(page_route_publication::Column::TenantId.eq(tenant_id))
        .filter(page_route_publication::Column::PageId.eq(page_id))
        .all(txn)
        .await?;
    let mut snapshots_by_route = HashMap::new();
    for snapshot in existing_snapshots {
        let key = (snapshot.locale.clone(), snapshot.slug.clone());
        if snapshots_by_route.insert(key, snapshot).is_some() {
            return Err(page_route_resolution_conflict());
        }
    }

    let mut inserted = 0_u32;
    for translation in translations {
        let locale = normalize_locale(&translation.locale)?;
        let slug = normalize_slug(&translation.slug)?;
        let key = (locale.clone(), slug.clone());
        match snapshots_by_route.get(&key) {
            None => {
                page_route_publication::ActiveModel {
                    id: Set(Uuid::new_v4()),
                    tenant_id: Set(tenant_id),
                    page_id: Set(page_id),
                    locale: Set(locale.clone()),
                    slug: Set(slug.clone()),
                    recorded_at: Set(Utc::now().into()),
                }
                .insert(txn)
                .await?;
                snapshots_by_route.insert(
                    key,
                    page_route_publication::Model {
                        id: Uuid::new_v4(),
                        tenant_id,
                        page_id,
                        locale,
                        slug,
                        recorded_at: Utc::now().into(),
                    },
                );
                inserted = inserted
                    .checked_add(1)
                    .ok_or_else(page_route_resolution_conflict)?;
            }
            Some(snapshot) if snapshot.page_id == page_id => {}
            Some(_) => return Err(page_route_resolution_conflict()),
        }
    }

    Ok(inserted)
}

pub(super) async fn record_delete_route_tombstones_in_tx(
    txn: &DatabaseTransaction,
    tenant_id: Uuid,
    page_id: Uuid,
) -> PagesResult<u32> {
    let snapshots = page_route_publication::Entity::find()
        .filter(page_route_publication::Column::TenantId.eq(tenant_id))
        .filter(page_route_publication::Column::PageId.eq(page_id))
        .order_by_asc(page_route_publication::Column::RecordedAt)
        .all(txn)
        .await?;
    if snapshots.is_empty() {
        return Ok(0);
    }
    let reason = normalize_alias_reason(PAGE_DELETED_ROUTE_REASON)?;
    let snapshot_slugs = snapshots
        .iter()
        .map(|snapshot| snapshot.slug.clone())
        .collect::<Vec<_>>();
    let locales = snapshots
        .iter()
        .map(|snapshot| snapshot.locale.clone())
        .collect::<Vec<_>>();

    let aliases = page_route_alias::Entity::find()
        .filter(page_route_alias::Column::TenantId.eq(tenant_id))
        .filter(page_route_alias::Column::Locale.is_in(locales))
        .filter(page_route_alias::Column::Slug.is_in(snapshot_slugs))
        .all(txn)
        .await?;
    let mut aliases_by_route = HashMap::new();
    for alias in aliases {
        let key = (alias.locale.clone(), alias.slug.clone());
        if aliases_by_route.insert(key, alias).is_some() {
            return Err(page_route_resolution_conflict());
        }
    }

    let mut inserted = 0_u32;
    for snapshot in snapshots {
        let key = (snapshot.locale.clone(), snapshot.slug.clone());
        match aliases_by_route.get(&key) {
            None => {
                record_gone_alias_in_tx(
                    txn,
                    tenant_id,
                    page_id,
                    &snapshot.locale,
                    &snapshot.slug,
                    &reason,
                )
                .await?;
                inserted = inserted
                    .checked_add(1)
                    .ok_or_else(page_route_resolution_conflict)?;
            }
            Some(alias)
                if alias.page_id == page_id
                    && alias.disposition == ROUTE_DISPOSITION_REDIRECT
                    && alias.target_page_id.is_some()
                    && alias.target_locale.is_some() =>
            {
                // Preserve immutable redirect history. Once the target page is
                // physically deleted, resolve() folds this route to Gone by the
                // target page's retained tombstone rather than rewriting history.
            }
            Some(alias)
                if alias.page_id == page_id
                    && alias.disposition == ROUTE_DISPOSITION_GONE
                    && alias.target_page_id.is_none()
                    && alias.target_locale.is_none()
                    && alias.reason == reason =>
            {
                // Exact replay is idempotent.
            }
            _ => return Err(page_route_resolution_conflict()),
        }
    }

    Ok(inserted)
}

pub(super) async fn record_published_slug_redirects_in_tx(
    txn: &DatabaseTransaction,
    tenant_id: Uuid,
    page_id: Uuid,
    page_status: &str,
    translations: &[PageTranslationInput],
) -> PagesResult<()> {
    if storage_to_status(page_status)? != ContentStatus::Published {
        return Ok(());
    }

    let existing = page_translation::Entity::find()
        .filter(page_translation::Column::TenantId.eq(tenant_id))
        .filter(page_translation::Column::PageId.eq(page_id))
        .all(txn)
        .await?;
    let mut existing_by_locale = BTreeMap::new();
    for translation in existing {
        let locale = normalize_locale(&translation.locale)?;
        if existing_by_locale.insert(locale, translation).is_some() {
            return Err(page_route_resolution_conflict());
        }
    }

    let mut pending = Vec::<(String, String)>::new();
    for translation in translations {
        let locale = normalize_locale(&translation.locale)?;
        let new_slug = normalize_slug(
            translation
                .slug
                .as_deref()
                .unwrap_or(translation.title.as_str()),
        )?;
        let Some(existing) = existing_by_locale.get(&locale) else {
            continue;
        };
        let old_slug = normalize_slug(&existing.slug)?;
        if old_slug != new_slug {
            pending.push((locale, old_slug));
        }
    }
    if pending.is_empty() {
        return Ok(());
    }

    let locales = pending
        .iter()
        .map(|(locale, _)| locale.clone())
        .collect::<Vec<_>>();
    let slugs = pending
        .iter()
        .map(|(_, slug)| slug.clone())
        .collect::<Vec<_>>();
    let aliases = page_route_alias::Entity::find()
        .filter(page_route_alias::Column::TenantId.eq(tenant_id))
        .filter(page_route_alias::Column::Locale.is_in(locales))
        .filter(page_route_alias::Column::Slug.is_in(slugs))
        .all(txn)
        .await?;
    let mut aliases_by_route = HashMap::new();
    for alias in aliases {
        let key = (alias.locale.clone(), alias.slug.clone());
        if aliases_by_route.insert(key, alias).is_some() {
            return Err(page_route_resolution_conflict());
        }
    }

    let reason = normalize_alias_reason(PUBLISHED_SLUG_CHANGE_REASON)?;
    for (locale, old_slug) in pending {
        let key = (locale.clone(), old_slug.clone());
        match aliases_by_route.get(&key) {
            None => {
                let alias_id = Uuid::new_v4();
                page_route_alias::ActiveModel {
                    id: Set(alias_id),
                    tenant_id: Set(tenant_id),
                    page_id: Set(page_id),
                    locale: Set(locale),
                    slug: Set(old_slug),
                    disposition: Set(ROUTE_DISPOSITION_REDIRECT.to_string()),
                    target_page_id: Set(Some(page_id)),
                    target_locale: Set(Some(key.0.clone())),
                    reason: Set(reason.clone()),
                    created_at: Set(Utc::now().into()),
                }
                .insert(txn)
                .await?;
            }
            Some(alias)
                if alias.page_id == page_id
                    && alias.disposition == ROUTE_DISPOSITION_REDIRECT
                    && alias.target_page_id == Some(page_id)
                    && alias.target_locale.as_deref() == Some(key.0.as_str())
                    && alias.reason == reason =>
            {
                // Exact replay is idempotent.
            }
            Some(_) => return Err(page_route_resolution_conflict()),
        }
    }

    Ok(())
}

async fn record_gone_alias_in_tx(
    txn: &DatabaseTransaction,
    tenant_id: Uuid,
    page_id: Uuid,
    locale: &str,
    slug: &str,
    reason: &str,
) -> PagesResult<Uuid> {
    let locale = normalize_locale(locale)?;
    let slug = normalize_slug(slug)?;
    let reason = normalize_alias_reason(reason)?;
    let alias_id = Uuid::new_v4();
    page_route_alias::ActiveModel {
        id: Set(alias_id),
        tenant_id: Set(tenant_id),
        page_id: Set(page_id),
        locale: Set(locale),
        slug: Set(slug),
        disposition: Set(ROUTE_DISPOSITION_GONE.to_string()),
        target_page_id: Set(None),
        target_locale: Set(None),
        reason: Set(reason),
        created_at: Set(Utc::now().into()),
    }
    .insert(txn)
    .await?;
    Ok(alias_id)
}

async fn page_has_gone_tombstone(
    txn: &DatabaseTransaction,
    tenant_id: Uuid,
    page_id: Uuid,
) -> PagesResult<bool> {
    Ok(page_route_alias::Entity::find()
        .filter(page_route_alias::Column::TenantId.eq(tenant_id))
        .filter(page_route_alias::Column::PageId.eq(page_id))
        .filter(page_route_alias::Column::Disposition.eq(ROUTE_DISPOSITION_GONE))
        .filter(page_route_alias::Column::TargetPageId.is_null())
        .filter(page_route_alias::Column::TargetLocale.is_null())
        .one(txn)
        .await?
        .is_some())
}

async fn load_current_published_routes(
    txn: &DatabaseTransaction,
    tenant_id: Uuid,
    locale: &str,
    slug: &str,
) -> PagesResult<Vec<CurrentPublishedRoute>> {
    let translations = page_translation::Entity::find()
        .filter(page_translation::Column::TenantId.eq(tenant_id))
        .filter(page_translation::Column::Locale.eq(locale))
        .filter(page_translation::Column::Slug.eq(slug))
        .all(txn)
        .await?;
    if translations.is_empty() {
        return Ok(Vec::new());
    }

    let page_ids = translations
        .iter()
        .map(|translation| translation.page_id)
        .collect::<Vec<_>>();
    let published_page_ids = page::Entity::find()
        .select_only()
        .column(page::Column::Id)
        .filter(page::Column::TenantId.eq(tenant_id))
        .filter(page::Column::Status.eq(status_to_storage(&ContentStatus::Published)))
        .filter(page::Column::Id.is_in(page_ids))
        .into_tuple::<Uuid>()
        .all(txn)
        .await?
        .into_iter()
        .collect::<std::collections::HashSet<_>>();

    translations
        .into_iter()
        .filter(|translation| published_page_ids.contains(&translation.page_id))
        .map(|translation| {
            Ok(CurrentPublishedRoute {
                page_id: translation.page_id,
                slug: normalize_slug(&translation.slug)?,
            })
        })
        .collect::<PagesResult<Vec<_>>>()
}

pub(crate) fn page_route_path(locale: &str, slug: &str) -> String {
    let query = url::form_urlencoded::Serializer::new(String::new())
        .append_pair("slug", slug)
        .finish();
    format!("/{locale}/modules/pages?{query}")
}

fn normalize_alias_reason(reason: &str) -> PagesResult<String> {
    let reason = reason.trim();
    if reason.is_empty()
        || reason.chars().count() > MAX_PAGE_ROUTE_ALIAS_REASON_LEN
        || reason.chars().any(char::is_control)
    {
        return Err(PagesError::validation("Page route alias reason is invalid"));
    }
    Ok(reason.to_string())
}

fn page_route_not_found() -> PagesError {
    PagesError::Rich(Box::new(
        RichError::new(ErrorKind::NotFound, "Page route not found")
            .with_user_message("The requested page route does not exist")
            .with_error_code(PAGE_ROUTE_NOT_FOUND),
    ))
}

fn page_route_resolution_conflict() -> PagesError {
    PagesError::Rich(Box::new(
        RichError::new(
            ErrorKind::Conflict,
            "Page route ownership or alias history is ambiguous",
        )
        .with_user_message("The requested page route cannot be resolved safely")
        .with_error_code(PAGE_ROUTE_RESOLUTION_CONFLICT),
    ))
}

#[cfg(test)]
mod snapshot_tests {
    use super::*;
    use crate::{CreatePageInput, PageService, PatchPageMetadataInput};
    use rustok_core::SecurityContext;
    use rustok_test_utils::mock_transactional_event_bus;
    use sea_orm::{ConnectOptions, ConnectionTrait, Database};
    use sea_orm_migration::SchemaManager;

    #[tokio::test]
    async fn concurrent_rename_keeps_the_old_read_consistent_and_redirects_the_next_read()
    -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
        let path =
            std::env::temp_dir().join(format!("pages_route_snapshot_{}.sqlite", Uuid::new_v4()));
        let mut options = ConnectOptions::new(format!("sqlite:file:{}?mode=rwc", path.display()));
        options
            .max_connections(1)
            .min_connections(1)
            .sqlx_logging(false);
        let reader = Database::connect(options.clone()).await?;
        // WAL permits the independent writer to commit while this read snapshot stays open.
        reader
            .execute_unprepared("PRAGMA journal_mode = WAL")
            .await?;
        let writer = Database::connect(options).await?;
        let manager = SchemaManager::new(&writer);
        for migration in crate::migrations::migrations() {
            migration.up(&manager).await?;
        }

        let tenant_id = Uuid::new_v4();
        let pages = PageService::new(writer, mock_transactional_event_bus());
        let translation = |slug: &str| PageTranslationInput {
            locale: "en".into(),
            title: "About".into(),
            slug: Some(slug.to_string()),
            meta_title: None,
            meta_description: None,
        };
        let draft = pages
            .create(
                tenant_id,
                SecurityContext::system(),
                CreatePageInput {
                    translations: vec![translation("about")],
                    template: None,
                    body: None,
                    channel_slugs: None,
                    publish: false,
                },
            )
            .await?;
        let published = pages
            .publish_non_builder_if_current(
                tenant_id,
                SecurityContext::system(),
                draft.id,
                Some(draft.version),
            )
            .await?;

        let snapshot = begin_page_read_snapshot(&reader).await?;
        let before = load_current_published_routes(&snapshot, tenant_id, "en", "about").await?;
        assert_eq!(before.len(), 1);
        assert_eq!(before[0].page_id, published.id);

        pages
            .patch_metadata(
                tenant_id,
                SecurityContext::system(),
                published.id,
                PatchPageMetadataInput {
                    expected_version: published.version,
                    translations: Some(vec![translation("company")]),
                    template: None,
                    channel_slugs: None,
                },
            )
            .await?;

        let old = PageRouteService::resolve_in_snapshot(
            &snapshot,
            tenant_id,
            "en".into(),
            "about".into(),
        )
        .await?;
        assert_eq!(old.disposition, PageRouteDisposition::Canonical);
        assert_eq!(old.canonical.expect("old canonical").slug, "about");
        snapshot.commit().await?;

        let routes = PageRouteService::new(reader);
        let fresh = routes.resolve(tenant_id, "en", "about").await?;
        assert_eq!(fresh.disposition, PageRouteDisposition::Redirect);
        assert_eq!(fresh.canonical.expect("new canonical").slug, "company");
        drop(routes);
        drop(pages);
        std::fs::remove_file(path)?;
        Ok(())
    }
}
