use crate::ProfileTaxonomyRuntime;
use rustok_api::Patch;
use rustok_api::StorageScope;
use rustok_core::{
    bound_write::{BoundWrite, WriteError},
    events::TransactionalEventBus,
};
use sea_orm::{ColumnTrait, DatabaseConnection, DbErr, QueryFilter, Set, SqlErr};
use uuid::Uuid;

use crate::{
    ProfileBackfillResult, ProfileError, ProfileOperation, ProfileOperationTimer, ProfileRecord,
    ProfileResult, ProfileVisibility, UpsertProfileInput,
    content_write::update_profile_content_with_event,
    entities,
    handle_write::update_profile_handle_with_event,
    locale_write::update_profile_locale_with_event,
    media_write::update_profile_media_with_event,
    profile_updated_event::profile_updated,
    upsert_write::{backfill_profile_with_event, upsert_profile_with_event},
    visibility_write::update_profile_visibility_with_event,
};

pub(crate) type ProfileWrite = BoundWrite<entities::profile::Entity>;

/// Bound storage, actor, subject, and locale context required by a user-initiated
/// profile mutation.
///
/// The actor is deliberately mandatory here: every self-service write must
/// produce an attributable `ProfileUpdated` event in the same transaction.
#[derive(Debug, Clone, Copy)]
pub struct ProfileMutationContext<'a> {
    pub scope: StorageScope,
    pub actor_id: Uuid,
    pub user_id: Uuid,
    pub default_locale: Option<&'a str>,
}

/// Owner-local request for provisioning one missing profile.
///
/// Backfill is system-initiated, so it intentionally has no human actor id.
#[derive(Debug, Clone, Copy)]
pub struct ProfileBackfillRequest<'a> {
    pub scope: StorageScope,
    pub user_id: Uuid,
    pub email: &'a str,
    pub display_name: Option<&'a str>,
    pub preferred_locale: Option<&'a str>,
    pub visibility: ProfileVisibility,
    pub default_locale: Option<&'a str>,
}

/// Public Profiles mutation facade whose construction requires the durable event bus.
///
/// Every method delegates to a Profiles-owned transaction that commits the owner write only after
/// the corresponding `ProfileUpdated` outbox envelope has been persisted.
#[derive(Clone)]
pub struct ProfileMutationService<'a> {
    db: &'a DatabaseConnection,
    event_bus: &'a TransactionalEventBus,
    taxonomy: Option<ProfileTaxonomyRuntime>,
}

impl<'a> ProfileMutationService<'a> {
    pub fn new(db: &'a DatabaseConnection, event_bus: &'a TransactionalEventBus) -> Self {
        Self {
            db,
            event_bus,
            taxonomy: None,
        }
    }

    pub fn with_taxonomy_runtime(mut self, runtime: Option<ProfileTaxonomyRuntime>) -> Self {
        self.taxonomy = runtime;
        self
    }

    async fn edit<'s>(
        &'s self,
        context: ProfileMutationContext<'s>,
    ) -> ProfileResult<ProfileEdit<'s>> {
        let write = ProfileWrite::lock(
            self.db,
            self.event_bus,
            context.scope,
            context.actor_id,
            context.user_id,
        )
        .await?
        .ok_or(ProfileError::ProfileNotFound(context.user_id))?;
        if self.taxonomy.is_none()
            && write
                .has_links::<entities::profile_tag::Entity>(
                    entities::profile_tag::Column::ProfileUserId,
                )
                .await?
        {
            return Err(ProfileError::TaxonomyUnavailable(
                "taxonomy provider is not configured".into(),
            ));
        }
        Ok(ProfileEdit {
            db: self.db,
            taxonomy: self.taxonomy.as_ref(),
            context,
            write,
        })
    }

    pub async fn upsert_profile_with_event(
        &self,
        context: ProfileMutationContext<'_>,
        input: UpsertProfileInput,
    ) -> ProfileResult<ProfileRecord> {
        upsert_profile_with_event(
            self.db,
            self.event_bus,
            self.taxonomy.as_ref(),
            context,
            input,
        )
        .await
    }

    pub async fn update_profile_handle_with_event(
        &self,
        context: ProfileMutationContext<'_>,
        handle: &str,
    ) -> ProfileResult<ProfileRecord> {
        update_profile_handle_with_event(self.edit(context).await?, handle).await
    }

    pub async fn update_profile_content_with_event(
        &self,
        context: ProfileMutationContext<'_>,
        display_name: &str,
        bio: Option<&str>,
    ) -> ProfileResult<ProfileRecord> {
        update_profile_content_with_event(self.edit(context).await?, display_name, bio).await
    }

    pub async fn update_profile_locale_with_event(
        &self,
        context: ProfileMutationContext<'_>,
        preferred_locale: Option<&str>,
    ) -> ProfileResult<ProfileRecord> {
        update_profile_locale_with_event(self.edit(context).await?, preferred_locale).await
    }

    pub async fn update_profile_visibility_with_event(
        &self,
        context: ProfileMutationContext<'_>,
        visibility: ProfileVisibility,
    ) -> ProfileResult<ProfileRecord> {
        update_profile_visibility_with_event(self.edit(context).await?, visibility).await
    }

    pub async fn update_profile_media_with_event(
        &self,
        context: ProfileMutationContext<'_>,
        avatar_media_id: Patch<Uuid>,
        banner_media_id: Patch<Uuid>,
    ) -> ProfileResult<ProfileRecord> {
        update_profile_media_with_event(self.edit(context).await?, avatar_media_id, banner_media_id)
            .await
    }

    pub async fn backfill_profile_with_event(
        &self,
        request: ProfileBackfillRequest<'_>,
    ) -> ProfileResult<ProfileBackfillResult> {
        backfill_profile_with_event(self.db, self.event_bus, self.taxonomy.as_ref(), request).await
    }
}

/// Boundary between the existing native facade and the five edit commands.
/// Each command works on a single locked profile and its owned children.
pub(crate) struct ProfileEdit<'a> {
    db: &'a DatabaseConnection,
    taxonomy: Option<&'a ProfileTaxonomyRuntime>,
    context: ProfileMutationContext<'a>,
    write: ProfileWrite,
}

impl ProfileEdit<'_> {
    pub(crate) fn default_locale(&self) -> Option<&str> {
        self.context.default_locale
    }

    pub(crate) fn translation_locale(&self) -> ProfileResult<String> {
        crate::services::resolve_profile_translation_locale(
            self.write.root(),
            self.default_locale(),
        )
    }

    pub(crate) async fn has_translation(&self, candidates: Vec<String>) -> ProfileResult<bool> {
        use entities::profile_translation as translation;
        Ok(self
            .write
            .has_child::<translation::Entity>(translation::Column::Locale, candidates)
            .await?)
    }

    pub(crate) async fn save_translation(
        mut self,
        locale: &str,
        display_name: String,
        bio: Option<&str>,
    ) -> ProfileResult<ProfileRecord> {
        use entities::profile_translation as translation;
        let now = chrono::Utc::now().into();
        self.write = self
            .write
            .upsert_child::<translation::Entity>(
                translation::copy_changes(
                    locale.to_owned(),
                    display_name,
                    bio.map(str::to_owned),
                    now,
                ),
                translation::Column::Locale,
                translation::EDITABLE,
            )
            .await?;
        self.save(
            entities::profile::ActiveModel {
                updated_at: Set(now),
                ..Default::default()
            },
            Some(locale),
        )
        .await
    }

    pub(crate) async fn save(
        self,
        changes: entities::profile::ActiveModel,
        locale: Option<&str>,
    ) -> ProfileResult<ProfileRecord> {
        let ProfileMutationContext {
            scope,
            user_id,
            default_locale,
            ..
        } = self.context;
        let handle = match &changes.handle {
            Set(handle) => Some(handle.clone()),
            _ => None,
        };
        let write = match self.write.update(changes).await {
            Ok(write) => write,
            Err(error) => {
                if let Some(handle) = handle {
                    return Err(map_profile_handle_write_db_err(
                        self.db, scope, user_id, handle, error,
                    )
                    .await);
                }
                return Err(error.into());
            }
        };
        let timer =
            ProfileOperationTimer::start(ProfileOperation::PublishUpdatedEvent, scope, user_id);
        let event = profile_updated(write.root());
        let result = write
            .commit_with_event(event)
            .await
            .map_err(|error| match error {
                WriteError::Storage(error) => ProfileError::Database(error),
                WriteError::Publication(error) => {
                    tracing::error!(%user_id, %error, "Profile update event publication failed");
                    ProfileError::EventPublishUnavailable
                }
            });
        timer.finish_profile_result(&result);
        result?;
        crate::services::ProfileStore::new(self.db, self.taxonomy, scope)
            .get_profile(user_id, locale, default_locale)
            .await
    }
}

pub(crate) async fn map_profile_handle_write_db_err(
    db: &DatabaseConnection,
    scope: StorageScope,
    user_id: Uuid,
    handle: String,
    err: DbErr,
) -> ProfileError {
    if matches!(err.sql_err(), Some(SqlErr::UniqueConstraintViolation(_))) {
        match scope
            .rows::<entities::profile::Entity>()
            .filter(entities::profile::Column::Handle.eq(handle.as_str()))
            .one(db)
            .await
        {
            Ok(Some(owner)) if owner.user_id != user_id => {
                return ProfileError::DuplicateHandle(handle);
            }
            Ok(Some(_)) | Ok(None) => {}
            Err(lookup_err) => return ProfileError::Database(lookup_err),
        }
    }
    ProfileError::Database(err)
}
