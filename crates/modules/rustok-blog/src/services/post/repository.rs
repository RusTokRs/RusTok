use super::*;

impl PostService {
    pub(super) fn next_persisted_version(version: i32) -> BlogResult<i32> {
        version
            .checked_add(1)
            .filter(|next| *next > 0)
            .ok_or_else(|| {
                BlogError::invariant(format!(
                    "Blog post version {} is invalid or exhausted",
                    version
                ))
            })
    }

    pub(super) fn validate_persisted_version(post: &blog_post::Model) -> BlogResult<()> {
        if post.version > 0 {
            return Ok(());
        }
        const ERR_INVALID_VERSION: &str = "invalid persisted version";
        Err(BlogError::invariant(format!(
            "Blog post {} has {ERR_INVALID_VERSION} {}",
            post.id, post.version
        )))
    }

    pub(super) fn validate_post_identity(tenant_id: Uuid, post_id: Uuid) -> BlogResult<()> {
        if tenant_id.is_nil() {
            return Err(BlogError::validation("Tenant ID must not be nil"));
        }
        if post_id.is_nil() {
            return Err(BlogError::validation("Post ID must not be nil"));
        }
        Ok(())
    }

    pub(crate) async fn find_post(
        &self,
        tenant_id: Uuid,
        post_id: Uuid,
    ) -> BlogResult<blog_post::Model> {
        Self::validate_post_identity(tenant_id, post_id)?;
        blog_post::Entity::find_by_id(post_id)
            .filter(blog_post::Column::TenantId.eq(tenant_id))
            .one(&self.db)
            .await
            .map_err(BlogError::from)?
            .ok_or(BlogError::PostNotFound(post_id))
            .and_then(|post| {
                Self::validate_persisted_version(&post)?;
                Ok(post)
            })
    }

    /// Loads the current tenant-owned post under the caller's transaction.
    /// PostgreSQL uses a row lock; SQLite's later conditional write remains the
    /// serialization fence because SQLite does not implement SELECT FOR UPDATE.
    pub(super) async fn lock_post_in_tx(
        txn: &DatabaseTransaction,
        tenant_id: Uuid,
        post_id: Uuid,
    ) -> BlogResult<blog_post::Model> {
        Self::validate_post_identity(tenant_id, post_id)?;
        let post = blog_post::Entity::find_by_id(post_id)
            .filter(blog_post::Column::TenantId.eq(tenant_id))
            .lock_exclusive()
            .one(txn)
            .await
            .map_err(BlogError::from)?
            .ok_or(BlogError::PostNotFound(post_id))?;
        Self::validate_persisted_version(&post)?;
        Ok(post)
    }

    /// Confirms that an already-target-state or empty-patch no-op still refers
    /// to the same tenant, author, status and revision. The self-assignment is
    /// intentional: it acquires a write fence on SQLite and makes the no-op
    /// linearizable on both supported database profiles without changing the
    /// business revision or updated_at timestamp.
    pub(super) async fn confirm_post_snapshot_in_tx(
        txn: &DatabaseTransaction,
        tenant_id: Uuid,
        post: &blog_post::Model,
    ) -> BlogResult<()> {
        let result = blog_post::Entity::update_many()
            .col_expr(
                blog_post::Column::Version,
                sea_orm::sea_query::Expr::col(blog_post::Column::Version),
            )
            .filter(blog_post::Column::Id.eq(post.id))
            .filter(blog_post::Column::TenantId.eq(tenant_id))
            .filter(blog_post::Column::AuthorId.eq(post.author_id))
            .filter(blog_post::Column::Status.eq(post.status.clone()))
            .filter(blog_post::Column::Version.eq(post.version))
            .exec(txn)
            .await
            .map_err(BlogError::from)?;
        if result.rows_affected != 1 {
            return Err(BlogError::conflict(
                "Blog post changed concurrently before the no-op could be confirmed",
            ));
        }
        Ok(())
    }

    pub(super) async fn load_translations(
        &self,
        tenant_id: Uuid,
        post_id: Uuid,
    ) -> BlogResult<Vec<blog_post_translation::Model>> {
        if tenant_id.is_nil() {
            return Err(BlogError::validation("Tenant ID must not be nil"));
        }
        if post_id.is_nil() {
            return Err(BlogError::validation("Post ID must not be nil"));
        }
        blog_post_translation::Entity::find()
            .inner_join(blog_post::Entity)
            .filter(blog_post::Column::TenantId.eq(tenant_id))
            .filter(blog_post_translation::Column::PostId.eq(post_id))
            .all(&self.db)
            .await
            .map_err(BlogError::from)
    }

    pub(super) async fn load_translations_map(
        &self,
        tenant_id: Uuid,
        post_ids: &[Uuid],
    ) -> BlogResult<HashMap<Uuid, Vec<blog_post_translation::Model>>> {
        if tenant_id.is_nil() {
            return Err(BlogError::validation("Tenant ID must not be nil"));
        }
        if post_ids.is_empty() {
            return Ok(HashMap::new());
        }

        let translations = blog_post_translation::Entity::find()
            .inner_join(blog_post::Entity)
            .filter(blog_post::Column::TenantId.eq(tenant_id))
            .filter(blog_post_translation::Column::PostId.is_in(post_ids.to_vec()))
            .all(&self.db)
            .await
            .map_err(BlogError::from)?;

        let mut map: HashMap<Uuid, Vec<blog_post_translation::Model>> = HashMap::new();
        for translation in translations {
            map.entry(translation.post_id)
                .or_default()
                .push(translation);
        }
        Ok(map)
    }

    pub(super) async fn load_channel_slugs(
        &self,
        tenant_id: Uuid,
        post_id: Uuid,
    ) -> BlogResult<Vec<String>> {
        let records = blog_post_channel_visibility::Entity::find()
            .filter(blog_post_channel_visibility::Column::TenantId.eq(tenant_id))
            .filter(blog_post_channel_visibility::Column::PostId.eq(post_id))
            .order_by_asc(blog_post_channel_visibility::Column::ChannelSlug)
            .all(&self.db)
            .await
            .map_err(BlogError::from)?;
        Ok(records.into_iter().map(|item| item.channel_slug).collect())
    }

    pub(super) async fn load_channel_slugs_map(
        &self,
        tenant_id: Uuid,
        post_ids: &[Uuid],
    ) -> BlogResult<HashMap<Uuid, Vec<String>>> {
        if post_ids.is_empty() {
            return Ok(HashMap::new());
        }

        let records = blog_post_channel_visibility::Entity::find()
            .filter(blog_post_channel_visibility::Column::TenantId.eq(tenant_id))
            .filter(blog_post_channel_visibility::Column::PostId.is_in(post_ids.to_vec()))
            .order_by_asc(blog_post_channel_visibility::Column::ChannelSlug)
            .all(&self.db)
            .await
            .map_err(BlogError::from)?;

        let mut map: HashMap<Uuid, Vec<String>> = HashMap::new();
        for record in records {
            map.entry(record.post_id)
                .or_default()
                .push(record.channel_slug);
        }
        Ok(map)
    }

    pub(super) async fn replace_channel_visibility_in_tx(
        &self,
        txn: &DatabaseTransaction,
        tenant_id: Uuid,
        post_id: Uuid,
        channel_slugs: &[String],
    ) -> BlogResult<()> {
        // Empty visibility is tenant-wide and needs no Channel provider.
        if !channel_slugs.is_empty() {
            let provider = self.channel_write_reference.as_ref().ok_or_else(|| {
                BlogError::from(rustok_api::PortError::unavailable(
                    "blog.channel_write_provider_unavailable",
                    "Blog visibility writes are temporarily unavailable",
                ))
            })?;
            // The caller normalized and sorted slugs. Acquire references in that
            // order using its exact transaction, before replacing visibility.
            for slug in channel_slugs {
                let identity = provider
                    .lock_channel_reference(
                        txn,
                        tenant_id,
                        rustok_channel_ports::ChannelSelection::Slug(slug.clone()),
                    )
                    .await
                    .map_err(BlogError::from)?;
                if identity.id.is_nil() || identity.slug != *slug {
                    return Err(BlogError::invariant(
                        "Channel provider returned a different visibility reference",
                    ));
                }
            }
        }

        blog_post_channel_visibility::Entity::delete_many()
            .filter(blog_post_channel_visibility::Column::TenantId.eq(tenant_id))
            .filter(blog_post_channel_visibility::Column::PostId.eq(post_id))
            .exec(txn)
            .await
            .map_err(BlogError::from)?;

        for channel_slug in channel_slugs {
            blog_post_channel_visibility::ActiveModel {
                id: Set(Uuid::new_v4()),
                post_id: Set(post_id),
                tenant_id: Set(tenant_id),
                channel_slug: Set(channel_slug.clone()),
                created_at: Set(chrono::Utc::now().into()),
            }
            .insert(txn)
            .await
            .map_err(BlogError::from)?;
        }

        Ok(())
    }

    pub(super) fn is_unique_constraint(error: &sea_orm::DbErr) -> bool {
        matches!(
            error.sql_err(),
            Some(sea_orm::SqlErr::UniqueConstraintViolation(_))
        )
    }

    pub(super) async fn ensure_slug_unique_in_tx(
        &self,
        txn: &DatabaseTransaction,
        tenant_id: Uuid,
        slug: &str,
        exclude_post_id: Option<Uuid>,
    ) -> BlogResult<()> {
        let mut query = blog_post::Entity::find()
            .filter(blog_post::Column::TenantId.eq(tenant_id))
            .filter(blog_post::Column::Slug.eq(slug));
        if let Some(exclude_post_id) = exclude_post_id {
            query = query.filter(blog_post::Column::Id.ne(exclude_post_id));
        }

        if query.one(txn).await.map_err(BlogError::from)?.is_some() {
            return Err(BlogError::duplicate_slug(slug.to_string()));
        }

        Ok(())
    }

    /// Claims `slug` for `post_id` and records the retired slug as a permanent
    /// redirect. A redirect that still holds the new canonical route is released
    /// first, so a redirect can never shadow a live canonical slug. Blog routes
    /// are global, so no locale is involved. `previous_slug` is the slug replaced
    /// on rename. Its route becomes a redirect to the post's canonical route.
    pub(super) async fn claim_post_route_in_tx(
        &self,
        txn: &DatabaseTransaction,
        tenant_id: Uuid,
        actor_id: Option<Uuid>,
        post_id: Uuid,
        slug: &str,
        previous_slug: Option<&str>,
    ) -> BlogResult<()> {
        let owner = BlogPostRouteOwner::new(self.event_bus.clone());
        owner
            .release_slug_route_in_tx(txn, tenant_id, actor_id, slug)
            .await?;
        if let Some(previous_slug) = previous_slug {
            owner
                .redirect_retired_slug_in_tx(txn, tenant_id, actor_id, post_id, previous_slug, slug)
                .await?;
        }
        Ok(())
    }

    /// Resolves a post by its current slug first, then through the Blog-owned
    /// redirect table, which holds routes retired by a slug change. Callers must
    /// redirect when the returned post's slug differs from the requested one. A
    /// redirect that points at another module resolves to `None`: Blog does not
    /// serve it.
    pub(super) async fn find_post_by_current_or_canonical_route(
        &self,
        tenant_id: Uuid,
        slug: &str,
    ) -> BlogResult<Option<blog_post::Model>> {
        if let Some(post) = blog_post::Entity::find()
            .filter(blog_post::Column::TenantId.eq(tenant_id))
            .filter(blog_post::Column::Slug.eq(slug))
            .one(&self.db)
            .await
            .map_err(BlogError::from)?
        {
            Self::validate_persisted_version(&post)?;
            return Ok(Some(post));
        }

        let Some(redirect) =
            BlogPostRouteOwner::find_redirect(&self.db, tenant_id, &canonical_post_route(slug))
                .await?
        else {
            return Ok(None);
        };
        if redirect.target_kind != BLOG_POST_TARGET_KIND {
            return Ok(None);
        }

        let post = blog_post::Entity::find_by_id(redirect.target_id)
            .filter(blog_post::Column::TenantId.eq(tenant_id))
            .one(&self.db)
            .await
            .map_err(BlogError::from)?;
        // A route whose post is gone is stale, not a corrupt read: another owner may
        // have deleted the post without Blog's delete path, or a delivery may still be
        // in flight. Answer "not found" and let `blog_route_reconciliation` remove the
        // row, instead of failing a public read with an internal error.
        let Some(post) = post else {
            rustok_telemetry::metrics::record_module_error(
                "blog",
                "dangling_route_redirect",
                "warning",
            );
            tracing::warn!(
                tenant_id = %tenant_id,
                source_route = %canonical_post_route(slug),
                target_id = %redirect.target_id,
                "Blog redirect points at a post that no longer exists; the route is left for reconciliation"
            );
            return Ok(None);
        };
        Self::validate_persisted_version(&post)?;
        Ok(Some(post))
    }

    pub(super) async fn upsert_translation_in_tx(
        &self,
        txn: &DatabaseTransaction,
        tenant_id: Uuid,
        post_id: Uuid,
        locale: &str,
        input: PostTranslationUpsertInput,
    ) -> BlogResult<()> {
        let PostTranslationUpsertInput {
            title,
            excerpt,
            seo_title,
            seo_description,
            article_body,
            now,
        } = input;
        let locale = normalize_locale(locale)?;
        let existing = blog_post_translation::Entity::find()
            .inner_join(blog_post::Entity)
            .filter(blog_post::Column::TenantId.eq(tenant_id))
            .filter(blog_post_translation::Column::PostId.eq(post_id))
            .filter(blog_post_translation::Column::Locale.eq(locale.as_str()))
            .one(txn)
            .await
            .map_err(BlogError::from)?;

        match existing {
            Some(existing) => {
                let mut active: blog_post_translation::ActiveModel = existing.into();
                if let Some(title) = title {
                    validate_title(&title)?;
                    active.title = Set(title);
                }
                match excerpt {
                    Patch::Keep => {}
                    Patch::Set(value) => active.excerpt = Set(Some(value)),
                    Patch::Clear => active.excerpt = Set(None),
                }
                match seo_title {
                    Patch::Keep => {}
                    Patch::Set(value) => active.seo_title = Set(Some(value)),
                    Patch::Clear => active.seo_title = Set(None),
                }
                match seo_description {
                    Patch::Keep => {}
                    Patch::Set(value) => active.seo_description = Set(Some(value)),
                    Patch::Clear => active.seo_description = Set(None),
                }
                if let Some(article_body) = article_body {
                    active.body = Set(article_body);
                }
                active.updated_at = Set(now.into());
                active.update(txn).await.map_err(BlogError::from)?;
            }
            None => {
                let title = title
                    .ok_or_else(|| BlogError::validation("Title is required for a new locale"))?;
                validate_title(&title)?;
                let article_body = article_body
                    .ok_or_else(|| BlogError::validation("Content is required for a new locale"))?;

                let optional = |patch: Patch<String>| match patch {
                    Patch::Keep | Patch::Clear => None,
                    Patch::Set(value) => Some(value),
                };

                blog_post_translation::ActiveModel {
                    id: Set(Uuid::new_v4()),
                    post_id: Set(post_id),
                    locale: Set(locale),
                    title: Set(title),
                    excerpt: Set(optional(excerpt)),
                    seo_title: Set(optional(seo_title)),
                    seo_description: Set(optional(seo_description)),
                    body: Set(article_body),
                    created_at: Set(now.into()),
                    updated_at: Set(now.into()),
                }
                .insert(txn)
                .await
                .map_err(BlogError::from)?;
            }
        }

        Ok(())
    }
}

pub(crate) async fn load_post_subject_snapshot(
    db: &DatabaseConnection,
    tenant_id: Uuid,
    post_id: Uuid,
) -> BlogResult<Option<PostSubjectSnapshot>> {
    let Some(post) = blog_post::Entity::find_by_id(post_id)
        .filter(blog_post::Column::TenantId.eq(tenant_id))
        .one(db)
        .await
        .map_err(BlogError::from)?
    else {
        return Ok(None);
    };

    PostService::validate_persisted_version(&post)?;

    let channel_slugs = blog_post_channel_visibility::Entity::find()
        .filter(blog_post_channel_visibility::Column::TenantId.eq(tenant_id))
        .filter(blog_post_channel_visibility::Column::PostId.eq(post_id))
        .order_by_asc(blog_post_channel_visibility::Column::ChannelSlug)
        .all(db)
        .await
        .map_err(BlogError::from)?
        .into_iter()
        .map(|row| row.channel_slug)
        .collect();

    Ok(Some(PostSubjectSnapshot {
        status: storage_to_status(&post.status)?,
        channel_slugs,
        version: post.version,
    }))
}
