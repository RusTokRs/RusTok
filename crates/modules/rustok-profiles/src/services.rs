use chrono::Utc;
use rustok_api::StorageScope;
use rustok_api::{PLATFORM_FALLBACK_LOCALE, PortActor, normalize_locale_tag};
use rustok_profiles_ports::{
    MAX_PROFILE_HANDLE_LENGTH, MIN_PROFILE_HANDLE_LENGTH, ProfileHandleError,
    normalize_profile_handle,
};
use rustok_taxonomy_ports::{MAX_TAXONOMY_TERM_NAMES_PER_CALL, TAXONOMY_TERM_NAMES_READ_CLAIM};
use sea_orm::{ColumnTrait, DatabaseConnection, DatabaseTransaction, QueryFilter, QueryOrder, Set};
use std::{
    collections::{HashMap, HashSet},
    time::Duration,
};
use tracing::instrument;
use uuid::Uuid;

use crate::ProfileTaxonomyRuntime;
use crate::dto::{ProfileStatus, ProfileSummary, ProfileVisibility, UpsertProfileInput};
use crate::entities::{self, ProfileRecord};
use crate::error::{ProfileError, ProfileResult};
use crate::mutations::ProfileWrite;
use rustok_api::bound_table::begin_storage_write;

const PROFILE_SCOPE_VALUE: &str = "profiles";
const MAX_DISPLAY_NAME_LENGTH: usize = 255;
const MAX_LOCALE_LENGTH: usize = 32;
const MAX_HANDLE_SUFFIX_ATTEMPTS: usize = 100;
pub const MAX_PROFILE_HANDLE_BATCH: usize = 64;

impl ProfileService {
    pub fn new(db: DatabaseConnection) -> Self {
        Self { db, taxonomy: None }
    }

    pub fn with_taxonomy_runtime(mut self, runtime: Option<ProfileTaxonomyRuntime>) -> Self {
        self.taxonomy = runtime;
        self
    }

    /// Bind once before issuing any native read or compatibility write.
    pub fn bind(&self, scope: StorageScope) -> ProfileStore<'_> {
        ProfileStore::new(&self.db, self.taxonomy.as_ref(), scope)
    }

    pub fn normalize_handle(handle: &str) -> ProfileResult<String> {
        normalize_profile_handle(handle).map_err(|error| match error {
            ProfileHandleError::Empty => ProfileError::EmptyHandle,
            ProfileHandleError::TooShort => ProfileError::HandleTooShort,
            ProfileHandleError::TooLong => ProfileError::HandleTooLong,
            ProfileHandleError::InvalidCharacters => ProfileError::InvalidHandle,
            ProfileHandleError::Reserved(handle) => ProfileError::ReservedHandle(handle),
        })
    }

    pub fn normalize_display_name(display_name: &str) -> ProfileResult<String> {
        let normalized = display_name.trim();
        if normalized.is_empty() {
            return Err(ProfileError::EmptyDisplayName);
        }

        if normalized.chars().count() > MAX_DISPLAY_NAME_LENGTH {
            return Err(ProfileError::DisplayNameTooLong);
        }

        Ok(normalized.to_string())
    }

    pub fn normalize_locale(locale: Option<&str>) -> ProfileResult<Option<String>> {
        let Some(locale) = locale else {
            return Ok(None);
        };

        let Some(normalized) = normalize_locale_tag(locale) else {
            return Err(ProfileError::InvalidLocale(locale.to_string()));
        };
        if normalized.len() > MAX_LOCALE_LENGTH {
            return Err(ProfileError::InvalidLocale(locale.to_string()));
        }

        Ok(Some(normalized))
    }

    pub fn locale_candidates(
        requested_locale: Option<&str>,
        preferred_locale: Option<&str>,
        default_locale: Option<&str>,
    ) -> ProfileResult<Vec<String>> {
        let mut locales = Vec::new();
        for candidate in [requested_locale, preferred_locale, default_locale] {
            if let Some(locale) = Self::normalize_locale(candidate)?
                && !locales.contains(&locale)
            {
                locales.push(locale);
            }
        }
        Ok(locales)
    }
}

/// One admitted native operation. The binding cannot be switched by an
/// individual query, tag synchronization, or compatibility method.
pub struct ProfileStore<'a> {
    db: &'a DatabaseConnection,
    taxonomy: Option<&'a ProfileTaxonomyRuntime>,
    scope: StorageScope,
}

impl<'a> ProfileStore<'a> {
    pub(crate) fn new(
        db: &'a DatabaseConnection,
        taxonomy: Option<&'a ProfileTaxonomyRuntime>,
        scope: StorageScope,
    ) -> Self {
        Self {
            db,
            taxonomy,
            scope,
        }
    }

    fn taxonomy(&self) -> ProfileResult<&ProfileTaxonomyRuntime> {
        self.taxonomy.ok_or_else(|| {
            ProfileError::TaxonomyUnavailable("taxonomy provider is not configured".into())
        })
    }

    #[instrument(skip(self, input), fields(scope = ?self.scope, user_id = %user_id))]
    #[deprecated(
        note = "use ProfileMutationService::upsert_profile_with_event so owner writes and durable ProfileUpdated publication remain atomic"
    )]
    pub async fn upsert_profile(
        &self,
        user_id: Uuid,
        input: UpsertProfileInput,
        default_locale: Option<&str>,
    ) -> ProfileResult<ProfileRecord> {
        let (txn, _, _) = self
            .prepare_profile(
                user_id,
                input,
                default_locale,
                crate::upsert_write::ExistingProfilePolicy::Update,
            )
            .await?
            .ok_or(ProfileError::ProfileNotFound(user_id))?;
        txn.commit().await?;
        self.get_profile(user_id, None, default_locale).await
    }

    #[deprecated(
        note = "use ProfileMutationService::update_profile_handle_with_event so owner writes and durable ProfileUpdated publication remain atomic"
    )]
    #[instrument(skip(self))]
    pub async fn update_profile_handle(
        &self,
        user_id: Uuid,
        handle: &str,
        default_locale: Option<&str>,
    ) -> ProfileResult<ProfileRecord> {
        let handle = ProfileService::normalize_handle(handle)?;
        self.ensure_handle_available(&handle, Some(user_id)).await?;

        let txn = begin_storage_write(self.db).await?;
        ProfileWrite::lock_on(&txn, self.scope, user_id)
            .await?
            .ok_or(ProfileError::ProfileNotFound(user_id))?;
        let active = entities::profile::ActiveModel {
            handle: Set(handle),
            updated_at: Set(Utc::now().into()),
            ..Default::default()
        };
        ProfileWrite::update_on(&txn, self.scope, user_id, active).await?;
        txn.commit().await?;

        self.get_profile(user_id, None, default_locale).await
    }

    #[deprecated(
        note = "use ProfileMutationService::update_profile_content_with_event so owner writes and durable ProfileUpdated publication remain atomic"
    )]
    #[instrument(skip(self))]
    pub async fn update_profile_content(
        &self,
        user_id: Uuid,
        display_name: &str,
        bio: Option<&str>,
        default_locale: Option<&str>,
    ) -> ProfileResult<ProfileRecord> {
        let display_name = ProfileService::normalize_display_name(display_name)?;
        let txn = begin_storage_write(self.db).await?;
        let profile = ProfileWrite::lock_on(&txn, self.scope, user_id)
            .await?
            .ok_or(ProfileError::ProfileNotFound(user_id))?;
        let translation_locale = resolve_profile_translation_locale(&profile, default_locale)?;

        let active = entities::profile::ActiveModel {
            updated_at: Set(Utc::now().into()),
            ..Default::default()
        };
        let saved = ProfileWrite::update_on(&txn, self.scope, user_id, active).await?;
        Self::upsert_translation_in_tx(&txn, &saved, &translation_locale, &display_name, bio)
            .await?;
        txn.commit().await?;

        self.get_profile(user_id, Some(translation_locale.as_str()), default_locale)
            .await
    }

    #[deprecated(
        note = "use ProfileMutationService::update_profile_locale_with_event so owner writes and durable ProfileUpdated publication remain atomic"
    )]
    #[instrument(skip(self))]
    pub async fn update_profile_locale(
        &self,
        user_id: Uuid,
        preferred_locale: Option<&str>,
        default_locale: Option<&str>,
    ) -> ProfileResult<ProfileRecord> {
        let preferred_locale = ProfileService::normalize_locale(preferred_locale)?;
        let requested_locale = preferred_locale
            .clone()
            .or(ProfileService::normalize_locale(default_locale)?)
            .ok_or_else(|| {
                ProfileError::InvalidLocale("effective profile locale is required".to_string())
            })?;
        let txn = begin_storage_write(self.db).await?;
        let root = ProfileWrite::lock_on(&txn, self.scope, user_id)
            .await?
            .ok_or(ProfileError::ProfileNotFound(user_id))?;
        if !ProfileWrite::has_child_on::<entities::profile_translation::Entity>(
            &txn,
            &root,
            entities::profile_translation::Column::Locale,
            ProfileService::locale_candidates(
                Some(&requested_locale),
                preferred_locale.as_deref(),
                default_locale,
            )?,
        )
        .await?
        {
            return Err(ProfileError::Validation(
                "profile copy is unavailable in the new preferred or tenant default language"
                    .into(),
            ));
        }
        let active = entities::profile::ActiveModel {
            preferred_locale: Set(preferred_locale),
            updated_at: Set(Utc::now().into()),
            ..Default::default()
        };
        ProfileWrite::update_on(&txn, self.scope, user_id, active).await?;
        txn.commit().await?;

        // Locale preference changes selection policy only. They must never copy
        // localized display copy into a different locale and fabricate a translation.
        self.get_profile(user_id, Some(requested_locale.as_str()), default_locale)
            .await
    }

    #[deprecated(
        note = "use ProfileMutationService::update_profile_visibility_with_event so owner writes and durable ProfileUpdated publication remain atomic"
    )]
    #[instrument(skip(self))]
    pub async fn update_profile_visibility(
        &self,
        user_id: Uuid,
        visibility: crate::dto::ProfileVisibility,
        default_locale: Option<&str>,
    ) -> ProfileResult<ProfileRecord> {
        let txn = begin_storage_write(self.db).await?;
        ProfileWrite::lock_on(&txn, self.scope, user_id)
            .await?
            .ok_or(ProfileError::ProfileNotFound(user_id))?;
        let active = entities::profile::ActiveModel {
            visibility: Set(visibility),
            updated_at: Set(Utc::now().into()),
            ..Default::default()
        };
        ProfileWrite::update_on(&txn, self.scope, user_id, active).await?;
        txn.commit().await?;

        self.get_profile(user_id, None, default_locale).await
    }

    #[deprecated(
        note = "use ProfileMutationService::update_profile_media_with_event so owner writes and durable ProfileUpdated publication remain atomic"
    )]
    #[instrument(skip(self))]
    pub async fn update_profile_media(
        &self,
        user_id: Uuid,
        avatar_media_id: Option<Uuid>,
        banner_media_id: Option<Uuid>,
        default_locale: Option<&str>,
    ) -> ProfileResult<ProfileRecord> {
        let txn = begin_storage_write(self.db).await?;
        ProfileWrite::lock_on(&txn, self.scope, user_id)
            .await?
            .ok_or(ProfileError::ProfileNotFound(user_id))?;
        let active = entities::profile::ActiveModel {
            avatar_media_id: Set(avatar_media_id),
            banner_media_id: Set(banner_media_id),
            updated_at: Set(Utc::now().into()),
            ..Default::default()
        };
        ProfileWrite::update_on(&txn, self.scope, user_id, active).await?;
        txn.commit().await?;

        self.get_profile(user_id, None, default_locale).await
    }

    pub async fn plan_backfill_profile(
        &self,
        user_id: Uuid,
        email: &str,
        display_name: Option<&str>,
        preferred_locale: Option<&str>,
        visibility: ProfileVisibility,
    ) -> ProfileResult<UpsertProfileInput> {
        let normalized_display_name = resolve_backfill_display_name(display_name, email, user_id)?;
        let handle = self
            .generate_available_handle(&normalized_display_name, email, user_id)
            .await?;

        Ok(UpsertProfileInput {
            handle,
            display_name: normalized_display_name,
            bio: None,
            tags: Vec::new(),
            avatar_media_id: None,
            banner_media_id: None,
            preferred_locale: ProfileService::normalize_locale(preferred_locale)?,
            visibility,
        })
    }

    #[deprecated(
        note = "use ProfileMutationService::backfill_profile_with_event so profile creation and durable ProfileUpdated publication remain atomic"
    )]
    pub async fn backfill_profile(
        &self,
        user_id: Uuid,
        email: &str,
        display_name: Option<&str>,
        preferred_locale: Option<&str>,
        visibility: ProfileVisibility,
        default_locale: Option<&str>,
    ) -> ProfileResult<ProfileBackfillResult> {
        match self
            .get_profile(user_id, preferred_locale, default_locale)
            .await
        {
            Ok(profile) => {
                return Ok(ProfileBackfillResult {
                    profile,
                    created: false,
                });
            }
            Err(ProfileError::ProfileNotFound(_)) => {}
            Err(error) => return Err(error),
        }

        let input = self
            .plan_backfill_profile(user_id, email, display_name, preferred_locale, visibility)
            .await?;
        let pending = self
            .prepare_profile(
                user_id,
                input,
                default_locale,
                crate::upsert_write::ExistingProfilePolicy::Skip,
            )
            .await?;
        let created = if let Some((txn, _, created)) = pending {
            txn.commit().await?;
            created
        } else {
            false
        };
        let profile = self
            .get_profile(user_id, preferred_locale, default_locale)
            .await?;
        Ok(ProfileBackfillResult { profile, created })
    }

    pub async fn get_profile(
        &self,
        user_id: Uuid,
        requested_locale: Option<&str>,
        default_locale: Option<&str>,
    ) -> ProfileResult<ProfileRecord> {
        self.find_profile_records_map(&[user_id], requested_locale, default_locale)
            .await?
            .remove(&user_id)
            .ok_or(ProfileError::ProfileNotFound(user_id))
    }

    pub(crate) async fn load_mention_identity_rows(
        &self,
        handles: impl IntoIterator<Item = String>,
    ) -> Result<Vec<entities::profile::Model>, sea_orm::DbErr> {
        crate::reader::mention_identity_selection(self.scope, handles)
            .all(self.db)
            .await
    }

    pub async fn find_profile_records_by_handles(
        &self,
        handles: &[String],
        requested_locale: Option<&str>,
        default_locale: Option<&str>,
    ) -> ProfileResult<HashMap<String, ProfileRecord>> {
        if handles.len() > MAX_PROFILE_HANDLE_BATCH {
            return Err(ProfileError::Validation(format!(
                "profile handle batch exceeds {MAX_PROFILE_HANDLE_BATCH} handles"
            )));
        }

        let mut normalized_handles = Vec::with_capacity(handles.len());
        for handle in handles {
            let normalized = ProfileService::normalize_handle(handle)?;
            if !normalized_handles.contains(&normalized) {
                normalized_handles.push(normalized);
            }
        }
        if normalized_handles.is_empty() {
            return Ok(HashMap::new());
        }

        let profiles = self
            .scope
            .rows::<entities::profile::Entity>()
            .filter(entities::profile::Column::Handle.is_in(normalized_handles))
            .all(self.db)
            .await?;

        if profiles.is_empty() {
            return Ok(HashMap::new());
        }

        let translations = self
            .load_translations_map(&profiles, requested_locale, default_locale)
            .await?;
        let tags = self
            .load_profile_tag_map(&profiles, requested_locale, default_locale)
            .await?;

        profiles
            .into_iter()
            .map(|profile| {
                let handle = profile.handle.clone();
                let user_id = profile.user_id;
                let translation =
                    select_translation(&translations, &profile, requested_locale, default_locale)?;
                let profile = map_profile(
                    profile,
                    translation,
                    tags.get(&user_id).cloned().unwrap_or_default(),
                )?;
                Ok((handle, profile))
            })
            .collect()
    }

    pub async fn get_profile_by_handle(
        &self,
        handle: &str,
        requested_locale: Option<&str>,
        default_locale: Option<&str>,
    ) -> ProfileResult<ProfileRecord> {
        let normalized_handle = ProfileService::normalize_handle(handle)?;
        let profile = self
            .scope
            .rows::<entities::profile::Entity>()
            .filter(entities::profile::Column::Handle.eq(normalized_handle.clone()))
            .one(self.db)
            .await?
            .ok_or(ProfileError::ProfileByHandleNotFound(normalized_handle))?;

        let translation = self
            .resolve_translation(
                profile.user_id,
                requested_locale,
                profile.preferred_locale.as_deref(),
                default_locale,
            )
            .await?;
        let profile_tags = self
            .load_profile_tag_map(
                std::slice::from_ref(&profile),
                requested_locale,
                default_locale,
            )
            .await?;

        map_profile(
            profile.clone(),
            translation,
            profile_tags
                .get(&profile.user_id)
                .cloned()
                .unwrap_or_default(),
        )
    }

    pub async fn get_profile_summary(
        &self,
        user_id: Uuid,
        requested_locale: Option<&str>,
        default_locale: Option<&str>,
    ) -> ProfileResult<ProfileSummary> {
        let profile = self
            .get_profile(user_id, requested_locale, default_locale)
            .await?;
        Ok(ProfileSummary {
            user_id: profile.user_id,
            handle: profile.handle,
            display_name: profile.display_name,
            tags: profile.tags,
            avatar_media_id: profile.avatar_media_id,
            preferred_locale: profile.preferred_locale,
            visibility: profile.visibility,
        })
    }

    pub async fn get_profile_summaries(
        &self,
        user_ids: &[Uuid],
        requested_locale: Option<&str>,
        default_locale: Option<&str>,
    ) -> ProfileResult<Vec<ProfileSummary>> {
        let profiles = self
            .find_profile_summaries_map(user_ids, requested_locale, default_locale)
            .await?;
        let mut summaries = Vec::with_capacity(user_ids.len());
        for user_id in user_ids {
            summaries.push(
                profiles
                    .get(user_id)
                    .cloned()
                    .ok_or(ProfileError::ProfileNotFound(*user_id))?,
            );
        }
        Ok(summaries)
    }

    pub(crate) async fn find_profile_summaries_map(
        &self,
        user_ids: &[Uuid],
        requested_locale: Option<&str>,
        default_locale: Option<&str>,
    ) -> ProfileResult<HashMap<Uuid, ProfileSummary>> {
        Ok(self
            .find_profile_records_map(user_ids, requested_locale, default_locale)
            .await?
            .into_iter()
            .map(|(user_id, profile)| {
                (
                    user_id,
                    ProfileSummary {
                        user_id: profile.user_id,
                        handle: profile.handle,
                        display_name: profile.display_name,
                        tags: profile.tags,
                        avatar_media_id: profile.avatar_media_id,
                        preferred_locale: profile.preferred_locale,
                        visibility: profile.visibility,
                    },
                )
            })
            .collect())
    }

    async fn ensure_handle_available(
        &self,
        handle: &str,
        except_user_id: Option<Uuid>,
    ) -> ProfileResult<()> {
        let existing = self
            .scope
            .rows::<entities::profile::Entity>()
            .filter(entities::profile::Column::Handle.eq(handle))
            .one(self.db)
            .await?;

        if let Some(existing) = existing
            && Some(existing.user_id) != except_user_id
        {
            return Err(ProfileError::DuplicateHandle(handle.to_string()));
        }

        Ok(())
    }

    async fn generate_available_handle(
        &self,
        display_name: &str,
        email: &str,
        user_id: Uuid,
    ) -> ProfileResult<String> {
        let fallback = format!("user-{}", short_user_suffix(user_id));
        let mut bases = Vec::new();

        for candidate in [
            slugify_handle_seed(display_name),
            slugify_handle_seed(email_local_part(email)),
            Some(fallback),
        ]
        .into_iter()
        .flatten()
        {
            if !bases.contains(&candidate) {
                bases.push(candidate);
            }
        }

        for base in bases {
            for suffix in 0..MAX_HANDLE_SUFFIX_ATTEMPTS {
                let Some(candidate) = build_handle_candidate(&base, suffix) else {
                    continue;
                };
                match self
                    .ensure_handle_available(&candidate, Some(user_id))
                    .await
                {
                    Ok(()) => return Ok(candidate),
                    Err(ProfileError::DuplicateHandle(_)) => continue,
                    Err(error) => return Err(error),
                }
            }
        }

        Err(ProfileError::DuplicateHandle(format!(
            "user-{}",
            short_user_suffix(user_id)
        )))
    }

    pub(crate) async fn prepare_profile(
        &self,
        user_id: Uuid,
        input: UpsertProfileInput,
        default_locale: Option<&str>,
        existing_policy: crate::upsert_write::ExistingProfilePolicy,
    ) -> ProfileResult<Option<(sea_orm::DatabaseTransaction, entities::profile::Model, bool)>> {
        let db = self.db;
        let scope = self.scope;
        let UpsertProfileInput {
            handle,
            display_name,
            bio,
            tags,
            avatar_media_id,
            banner_media_id,
            preferred_locale,
            visibility,
        } = input;
        let handle = ProfileService::normalize_handle(&handle)?;
        let display_name = ProfileService::normalize_display_name(&display_name)?;
        let preferred_locale = ProfileService::normalize_locale(preferred_locale.as_deref())?;
        let translation_locale = preferred_locale
            .clone()
            .or(ProfileService::normalize_locale(default_locale)?)
            .ok_or_else(|| {
                ProfileError::InvalidLocale("effective profile locale is required".to_string())
            })?;

        let txn = begin_storage_write(db).await?;
        let existing = ProfileWrite::lock_on(&txn, scope, user_id).await?;
        if existing_policy == crate::upsert_write::ExistingProfilePolicy::Skip && existing.is_some()
        {
            txn.rollback().await?;
            return Ok(None);
        }

        let handle_owner = scope
            .rows::<entities::profile::Entity>()
            .filter(entities::profile::Column::Handle.eq(handle.clone()))
            .one(&txn)
            .await?;
        if let Some(handle_owner) = handle_owner
            && handle_owner.user_id != user_id
        {
            txn.rollback().await?;
            return Err(ProfileError::DuplicateHandle(handle));
        }

        let created = existing.is_none();
        let now = Utc::now();
        let write_result = match existing {
            Some(_) => {
                let active = entities::profile::ActiveModel {
                    handle: Set(handle.clone()),
                    avatar_media_id: Set(avatar_media_id),
                    banner_media_id: Set(banner_media_id),
                    preferred_locale: Set(preferred_locale),
                    visibility: Set(visibility),
                    status: Set(ProfileStatus::Active),
                    updated_at: Set(now.into()),
                    ..Default::default()
                };
                ProfileWrite::update_on(&txn, scope, user_id, active).await
            }
            None => {
                ProfileWrite::insert_on(
                    &txn,
                    scope,
                    entities::profile::Model {
                        user_id,

                        handle: handle.clone(),
                        avatar_media_id,
                        banner_media_id,
                        preferred_locale,
                        visibility,
                        status: ProfileStatus::Active,
                        created_at: now.into(),
                        updated_at: now.into(),
                    },
                )
                .await
            }
        };
        let profile = match write_result {
            Ok(profile) => profile,
            Err(err) => {
                txn.rollback().await?;
                // PostgreSQL cannot row-lock an absent root. If another provisioning
                // operation won the insert, resolve the winner only in this binding.
                if created
                    && existing_policy == crate::upsert_write::ExistingProfilePolicy::Skip
                    && matches!(
                        err.sql_err(),
                        Some(sea_orm::SqlErr::UniqueConstraintViolation(_))
                    )
                    && scope
                        .rows::<entities::profile::Entity>()
                        .filter(entities::profile::Column::UserId.eq(user_id))
                        .one(db)
                        .await?
                        .is_some()
                {
                    return Ok(None);
                }
                return Err(crate::mutations::map_profile_handle_write_db_err(
                    db, scope, user_id, handle, err,
                )
                .await);
            }
        };

        ProfileStore::upsert_translation_in_tx(
            &txn,
            &profile,
            &translation_locale,
            &display_name,
            bio.as_deref(),
        )
        .await?;

        self.sync_profile_tags_in_tx(&txn, user_id, &translation_locale, &tags)
            .await?;

        Ok(Some((txn, profile, created)))
    }

    async fn upsert_translation_in_tx(
        tx: &DatabaseTransaction,
        saved: &entities::profile::Model,
        locale: &str,
        display_name: &str,
        bio: Option<&str>,
    ) -> ProfileResult<()> {
        use entities::profile_translation as translation;
        ProfileWrite::upsert_child_on::<translation::Entity>(
            tx,
            saved,
            translation::copy_changes(
                locale.to_owned(),
                display_name.to_owned(),
                bio.map(str::to_owned),
                Utc::now().into(),
            ),
            translation::Column::Locale,
            translation::EDITABLE,
        )
        .await?;
        Ok(())
    }

    async fn resolve_translation(
        &self,
        user_id: Uuid,
        requested_locale: Option<&str>,
        preferred_locale: Option<&str>,
        default_locale: Option<&str>,
    ) -> ProfileResult<Option<entities::profile_translation::Model>> {
        let candidates =
            ProfileService::locale_candidates(requested_locale, preferred_locale, default_locale)?;

        for locale in candidates {
            let translation = self
                .scope
                .children::<entities::profile::Entity, entities::profile_translation::Entity>()
                .filter(entities::profile_translation::Column::ProfileUserId.eq(user_id))
                .filter(entities::profile_translation::Column::Locale.eq(locale))
                .one(self.db)
                .await?;

            if translation.is_some() {
                return Ok(translation);
            }
        }

        Ok(None)
    }

    async fn find_profile_records_map(
        &self,
        user_ids: &[Uuid],
        requested_locale: Option<&str>,
        default_locale: Option<&str>,
    ) -> ProfileResult<HashMap<Uuid, ProfileRecord>> {
        let user_ids = unique_user_ids(user_ids);
        if user_ids.is_empty() {
            return Ok(HashMap::new());
        }

        let profiles = self
            .scope
            .rows::<entities::profile::Entity>()
            .filter(entities::profile::Column::UserId.is_in(user_ids))
            .all(self.db)
            .await?;

        if profiles.is_empty() {
            return Ok(HashMap::new());
        }

        let translations = self
            .load_translations_map(&profiles, requested_locale, default_locale)
            .await?;
        let tags = self
            .load_profile_tag_map(&profiles, requested_locale, default_locale)
            .await?;

        profiles
            .into_iter()
            .map(|profile| {
                let user_id = profile.user_id;
                let translation =
                    select_translation(&translations, &profile, requested_locale, default_locale)?;
                let profile = map_profile(
                    profile,
                    translation,
                    tags.get(&user_id).cloned().unwrap_or_default(),
                )?;
                Ok((user_id, profile))
            })
            .collect()
    }

    async fn load_profile_tag_map(
        &self,
        profiles: &[entities::profile::Model],
        requested_locale: Option<&str>,
        default_locale: Option<&str>,
    ) -> ProfileResult<HashMap<Uuid, Vec<String>>> {
        if profiles.is_empty() {
            return Ok(HashMap::new());
        }

        let profile_user_ids = profiles
            .iter()
            .map(|profile| profile.user_id)
            .collect::<Vec<_>>();
        let relations = self
            .scope
            .rows::<entities::profile_tag::Entity>()
            .filter(entities::profile_tag::Column::ProfileUserId.is_in(profile_user_ids))
            .order_by_asc(entities::profile_tag::Column::ProfileUserId)
            .order_by_asc(entities::profile_tag::Column::CreatedAt)
            .all(self.db)
            .await?;

        if relations.is_empty() {
            return Ok(HashMap::new());
        }

        let mut term_ids = Vec::new();
        let mut seen_terms = HashSet::new();
        let mut relations_by_profile: HashMap<Uuid, Vec<entities::profile_tag::Model>> =
            HashMap::new();
        for relation in relations {
            if seen_terms.insert(relation.term_id) {
                term_ids.push(relation.term_id);
            }
            relations_by_profile
                .entry(relation.profile_user_id)
                .or_default()
                .push(relation);
        }

        let taxonomy = self.taxonomy()?;
        let mut names = HashMap::new();
        for chunk in term_ids.chunks(MAX_TAXONOMY_TERM_NAMES_PER_CALL) {
            let context = self
                .scope
                .port_context(
                    PortActor::service(PROFILE_SCOPE_VALUE),
                    requested_locale
                        .or(default_locale)
                        .unwrap_or(PLATFORM_FALLBACK_LOCALE),
                    Uuid::new_v4().to_string(),
                )
                .with_deadline(Duration::from_secs(3))
                .with_claim(TAXONOMY_TERM_NAMES_READ_CLAIM);
            let result = taxonomy
                .read_port()
                .read_attached_tag_names(context, chunk.to_vec())
                .await
                .map_err(ProfileError::from_taxonomy_port)?;
            if result
                .iter()
                .any(|(id, value)| *id != value.id || !chunk.contains(id))
            {
                return Err(ProfileError::TaxonomyUnavailable(
                    "taxonomy returned out-of-scope tag evidence".into(),
                ));
            }
            names.extend(result);
        }

        let mut tags_by_profile = HashMap::new();
        for profile in profiles {
            let locale_chain = ProfileService::locale_candidates(
                requested_locale,
                profile.preferred_locale.as_deref(),
                default_locale,
            )?;
            if locale_chain.is_empty() {
                return Err(ProfileError::InvalidLocale(
                    "effective profile locale is required".to_string(),
                ));
            }

            let tags = relations_by_profile
                .get(&profile.user_id)
                .into_iter()
                .flatten()
                .filter_map(|relation| {
                    names
                        .get(&relation.term_id)
                        .map(|term| term.resolve_name_for_locale_chain(&locale_chain))
                })
                .collect::<Vec<_>>();
            if !tags.is_empty() {
                tags_by_profile.insert(profile.user_id, tags);
            }
        }

        Ok(tags_by_profile)
    }

    async fn sync_profile_tags_in_tx(
        &self,
        txn: &DatabaseTransaction,
        user_id: Uuid,
        locale: &str,
        tag_names: &[String],
    ) -> ProfileResult<()> {
        let normalized_tags = normalize_tag_names(tag_names);
        self.scope
            .delete_links_on::<entities::profile_tag::Entity>(
                txn,
                entities::profile_tag::Column::ProfileUserId,
                user_id,
            )
            .await?;

        if normalized_tags.is_empty() {
            return Ok(());
        }

        let term_ids = self
            .taxonomy()?
            .write_port()
            .ensure_profile_tags_in_tx(txn, self.scope, locale, &normalized_tags)
            .await
            .map_err(ProfileError::from_taxonomy_port)?;
        let mut unique = HashSet::new();
        if term_ids.is_empty()
            || term_ids.len() > normalized_tags.len()
            || term_ids.iter().any(|id| id.is_nil() || !unique.insert(*id))
        {
            return Err(ProfileError::TaxonomyUnavailable(
                "taxonomy returned invalid tag identities".into(),
            ));
        }

        let now = Utc::now();
        let links = term_ids.into_iter().enumerate().map(|(index, term_id)| {
            entities::profile_tag::Model {
                profile_user_id: user_id,
                term_id,
                // The reader sorts by creation time, preserving first occurrence order.
                created_at: (now + chrono::Duration::microseconds(index as i64)).into(),
            }
        });
        self.scope
            .insert_on::<entities::profile_tag::Entity>(txn, links)
            .await?;

        Ok(())
    }

    async fn load_translations_map(
        &self,
        profiles: &[entities::profile::Model],
        requested_locale: Option<&str>,
        default_locale: Option<&str>,
    ) -> ProfileResult<HashMap<(Uuid, String), entities::profile_translation::Model>> {
        let locales = collect_batch_locales(profiles, requested_locale, default_locale)?;
        if locales.is_empty() {
            return Ok(HashMap::new());
        }

        let profile_user_ids = profiles
            .iter()
            .map(|profile| profile.user_id)
            .collect::<Vec<_>>();
        let translations = self
            .scope
            .children::<entities::profile::Entity, entities::profile_translation::Entity>()
            .filter(entities::profile_translation::Column::ProfileUserId.is_in(profile_user_ids))
            .filter(entities::profile_translation::Column::Locale.is_in(locales))
            .all(self.db)
            .await?;

        Ok(translations
            .into_iter()
            .map(|translation| {
                (
                    (translation.profile_user_id, translation.locale.clone()),
                    translation,
                )
            })
            .collect())
    }
}

#[derive(Debug, Clone)]
pub struct ProfileService {
    db: DatabaseConnection,
    taxonomy: Option<ProfileTaxonomyRuntime>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProfileBackfillResult {
    pub profile: ProfileRecord,
    pub created: bool,
}

fn unique_user_ids(user_ids: &[Uuid]) -> Vec<Uuid> {
    let mut seen = HashSet::with_capacity(user_ids.len());
    user_ids
        .iter()
        .copied()
        .filter(|id| seen.insert(*id))
        .collect()
}

fn resolve_backfill_display_name(
    display_name: Option<&str>,
    email: &str,
    user_id: Uuid,
) -> ProfileResult<String> {
    if let Some(display_name) = display_name
        .map(str::trim)
        .filter(|value| !value.is_empty())
    {
        return ProfileService::normalize_display_name(display_name);
    }

    if let Some(display_name) = humanize_display_name(email_local_part(email)) {
        return ProfileService::normalize_display_name(&display_name);
    }

    ProfileService::normalize_display_name(&format!("User {}", short_user_suffix(user_id)))
}

fn email_local_part(email: &str) -> &str {
    email.split('@').next().unwrap_or(email)
}

fn humanize_display_name(seed: &str) -> Option<String> {
    let mut words = Vec::new();
    let mut current = String::new();

    for ch in seed.chars() {
        if ch.is_ascii_alphanumeric() {
            current.push(ch.to_ascii_lowercase());
        } else if !current.is_empty() {
            words.push(std::mem::take(&mut current));
        }
    }

    if !current.is_empty() {
        words.push(current);
    }

    if words.is_empty() {
        return None;
    }

    Some(
        words
            .into_iter()
            .map(|word| {
                let mut chars = word.chars();
                match chars.next() {
                    Some(first) => {
                        format!("{}{}", first.to_ascii_uppercase(), chars.as_str())
                    }
                    None => String::new(),
                }
            })
            .collect::<Vec<_>>()
            .join(" "),
    )
}

fn slugify_handle_seed(seed: &str) -> Option<String> {
    let mut slug = String::new();
    let mut last_was_separator = false;

    for ch in seed.trim().chars() {
        if ch.is_ascii_alphanumeric() {
            slug.push(ch.to_ascii_lowercase());
            last_was_separator = false;
        } else if (ch == ' ' || ch == '-' || ch == '_' || !ch.is_ascii())
            && !last_was_separator
            && !slug.is_empty()
        {
            slug.push('-');
            last_was_separator = true;
        }
    }

    let slug = slug.trim_matches('-').to_string();
    if slug.is_empty() { None } else { Some(slug) }
}

fn build_handle_candidate(base: &str, suffix: usize) -> Option<String> {
    let suffix = if suffix == 0 {
        String::new()
    } else {
        format!("-{}", suffix + 1)
    };
    let max_base_len = MAX_PROFILE_HANDLE_LENGTH.checked_sub(suffix.len())?;
    if max_base_len < MIN_PROFILE_HANDLE_LENGTH {
        return None;
    }

    let trimmed_base = base
        .chars()
        .take(max_base_len)
        .collect::<String>()
        .trim_matches('-')
        .to_string();
    if trimmed_base.len() < MIN_PROFILE_HANDLE_LENGTH {
        return None;
    }

    ProfileService::normalize_handle(&format!("{trimmed_base}{suffix}")).ok()
}

fn short_user_suffix(user_id: Uuid) -> String {
    user_id.simple().to_string()[..8].to_string()
}

pub(crate) fn resolve_profile_translation_locale(
    profile: &entities::profile::Model,
    default_locale: Option<&str>,
) -> ProfileResult<String> {
    ProfileService::normalize_locale(profile.preferred_locale.as_deref())?
        .or(ProfileService::normalize_locale(default_locale)?)
        .ok_or_else(|| {
            ProfileError::InvalidLocale("effective profile locale is required".to_string())
        })
}

fn collect_batch_locales(
    profiles: &[entities::profile::Model],
    requested_locale: Option<&str>,
    default_locale: Option<&str>,
) -> ProfileResult<Vec<String>> {
    let mut locales = Vec::new();

    for locale in [
        ProfileService::normalize_locale(requested_locale)?,
        ProfileService::normalize_locale(default_locale)?,
    ]
    .into_iter()
    .flatten()
    {
        if !locales.contains(&locale) {
            locales.push(locale);
        }
    }

    for profile in profiles {
        if let Some(locale) = ProfileService::normalize_locale(profile.preferred_locale.as_deref())?
            && !locales.contains(&locale)
        {
            locales.push(locale);
        }
    }

    Ok(locales)
}

fn select_translation(
    translations: &HashMap<(Uuid, String), entities::profile_translation::Model>,
    profile: &entities::profile::Model,
    requested_locale: Option<&str>,
    default_locale: Option<&str>,
) -> ProfileResult<Option<entities::profile_translation::Model>> {
    for locale in ProfileService::locale_candidates(
        requested_locale,
        profile.preferred_locale.as_deref(),
        default_locale,
    )? {
        if let Some(translation) = translations.get(&(profile.user_id, locale)) {
            return Ok(Some(translation.clone()));
        }
    }

    Ok(None)
}

fn map_profile(
    profile: entities::profile::Model,
    translation: Option<entities::profile_translation::Model>,
    tags: Vec<String>,
) -> ProfileResult<ProfileRecord> {
    let translation = translation.ok_or(ProfileError::LocalizedCopyNotFound(profile.user_id))?;

    Ok(ProfileRecord {
        user_id: profile.user_id,
        handle: profile.handle,
        display_name: translation.display_name,
        bio: translation.bio,
        tags,
        avatar_media_id: profile.avatar_media_id,
        banner_media_id: profile.banner_media_id,
        preferred_locale: profile.preferred_locale,
        visibility: profile.visibility,
        status: profile.status,
    })
}

fn normalize_tag_names(tag_names: &[String]) -> Vec<String> {
    let mut normalized: Vec<String> = Vec::new();
    for tag_name in tag_names {
        let trimmed = tag_name.trim();
        if trimmed.is_empty() {
            continue;
        }
        if !normalized
            .iter()
            .any(|existing| existing.eq_ignore_ascii_case(trimmed))
        {
            normalized.push(trimmed.to_string());
        }
    }
    normalized
}

#[cfg(test)]
mod tests {
    use super::ProfileService;
    use crate::error::ProfileError;

    #[test]
    fn normalize_handle_lowercases_and_trims() {
        let normalized = ProfileService::normalize_handle("  Team-Lead_01 ").unwrap();
        assert_eq!(normalized, "team-lead_01");
    }

    #[test]
    fn normalize_handle_rejects_empty_values() {
        let err = ProfileService::normalize_handle("   ").unwrap_err();
        assert!(matches!(err, ProfileError::EmptyHandle));
    }

    #[test]
    fn normalize_handle_rejects_invalid_characters() {
        let err = ProfileService::normalize_handle("bad handle").unwrap_err();
        assert!(matches!(err, ProfileError::InvalidHandle));
    }

    #[test]
    fn normalize_handle_rejects_reserved_values() {
        let err = ProfileService::normalize_handle("Admin").unwrap_err();
        assert!(matches!(err, ProfileError::ReservedHandle(_)));
    }

    #[test]
    fn locale_candidates_keep_priority_and_drop_duplicates() {
        let locales =
            ProfileService::locale_candidates(Some("EN"), Some("ru"), Some("en")).unwrap();
        assert_eq!(locales, vec!["en".to_string(), "ru".to_string()]);
    }

    #[test]
    fn humanize_display_name_uses_email_local_part() {
        let display_name = super::resolve_backfill_display_name(
            None,
            "jane.doe-test@example.com",
            uuid::Uuid::nil(),
        )
        .unwrap();
        assert_eq!(display_name, "Jane Doe Test");
    }

    #[test]
    fn build_handle_candidate_adds_suffix_for_reserved_base() {
        assert_eq!(
            super::build_handle_candidate("admin", 1).as_deref(),
            Some("admin-2")
        );
    }

    #[test]
    fn slugify_handle_seed_discards_non_ascii_only_values() {
        assert_eq!(super::slugify_handle_seed("Привет мир"), None);
        assert_eq!(
            super::slugify_handle_seed("Jane Doe").as_deref(),
            Some("jane-doe")
        );
    }
}
