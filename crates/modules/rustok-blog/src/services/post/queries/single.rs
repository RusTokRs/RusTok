use super::*;
use rustok_core::PermissionScope;

impl PostService {
    #[instrument(skip(self, security))]
    pub async fn get_post(
        &self,
        tenant_id: Uuid,
        security: SecurityContext,
        post_id: Uuid,
        locale: &str,
    ) -> BlogResult<PostResponse> {
        self.get_post_with_locale_fallback(tenant_id, security, post_id, locale, None)
            .await
    }

    #[instrument(skip(self, security))]
    pub async fn get_post_with_locale_fallback(
        &self,
        tenant_id: Uuid,
        security: SecurityContext,
        post_id: Uuid,
        locale: &str,
        fallback_locale: Option<&str>,
    ) -> BlogResult<PostResponse> {
        self.get_post_with_locale_fallback_on_channel(
            tenant_id,
            security,
            post_id,
            locale,
            fallback_locale,
            None,
        )
        .await
    }

    /// Authorize creating a draft whose saved copy can be returned to the
    /// caller. This is a preflight only; the create command still owns writes.
    pub fn authorize_editorial_draft_creation(security: &SecurityContext) -> BlogResult<()> {
        enforce_create_author(security, Resource::BlogPosts, Action::Create)?;
        if can_read_non_public_posts(security)
            || security.get_scope(Resource::BlogPosts, Action::Read) == PermissionScope::Own
        {
            return Ok(());
        }
        Err(BlogError::forbidden("Permission denied"))
    }

    /// Authorize an editorial update before exporting its source. Use the same
    /// owner identity and scopes as the writer, plus the canonical draft read.
    pub async fn read_editable_editorial_draft(
        &self,
        tenant_id: Uuid,
        security: SecurityContext,
        post_id: Uuid,
        locale: &str,
        fallback_locale: Option<&str>,
    ) -> BlogResult<PostResponse> {
        enforce_scope(&security, Resource::BlogPosts, Action::Update)?;
        let post = self
            .get_post_with_locale_fallback(
                tenant_id,
                security.clone(),
                post_id,
                locale,
                fallback_locale,
            )
            .await?;
        enforce_owned_scope(
            &security,
            Resource::BlogPosts,
            Action::Update,
            post.author_id,
        )?;
        super::super::commands::ensure_editorial_draft(post.status, post.scheduled_at.is_some())?;
        Ok(post)
    }

    /// Public readers are scoped to the channel and its enabled Blog module;
    /// tenant-wide editors are independent of storefront channel visibility.
    #[instrument(skip(self, security))]
    pub async fn get_post_with_locale_fallback_on_channel(
        &self,
        tenant_id: Uuid,
        security: SecurityContext,
        post_id: Uuid,
        locale: &str,
        fallback_locale: Option<&str>,
        channel_slug: Option<&str>,
    ) -> BlogResult<PostResponse> {
        if tenant_id.is_nil() {
            return Err(BlogError::validation("Tenant ID must not be nil"));
        }
        if post_id.is_nil() {
            return Err(BlogError::validation("Post ID must not be nil"));
        }
        enforce_scope(&security, Resource::BlogPosts, Action::Read)?;
        let locale = normalize_locale(locale)?;
        let fallback_locale = fallback_locale.map(normalize_locale).transpose()?;
        let post = self.find_post(tenant_id, post_id).await?;
        // Public detail reads follow the same corpus contract as the public
        // list and Search/SEO projections. A published row missing its stamp
        // is damaged state, visible only to an editor who can repair it.
        // An author with Own scope may read their own post regardless of
        // publication status; tenant-wide readers (All) may read any post.
        let is_author = security
            .user_id
            .map(|u| u == post.author_id)
            .unwrap_or(false);
        let can_read_this_post = can_read_non_public_posts(&security)
            || (is_author
                && matches!(
                    security.get_scope(Resource::BlogPosts, Action::Read),
                    PermissionScope::Own
                ));
        if !can_read_this_post
            && (storage_to_status(&post.status)? != BlogPostStatus::Published
                || post.published_at.is_none())
        {
            return Err(BlogError::forbidden("Permission denied"));
        }
        let translations = self.load_translations(tenant_id, post_id).await?;
        let channel_slugs = self.load_channel_slugs(tenant_id, post_id).await?;
        if !can_read_this_post
            && (!self
                .channel_is_public_visible(tenant_id, channel_slug)
                .await?
                || !is_post_visible_for_channel(&channel_slugs, channel_slug))
        {
            return Err(BlogError::forbidden("Permission denied"));
        }
        let response = self
            .build_post_response(
                post,
                translations,
                channel_slugs,
                &locale,
                fallback_locale.as_deref(),
            )
            .await?;
        if !can_read_this_post
            && !self
                .public_response_is_current(&response, channel_slug)
                .await?
        {
            return Err(BlogError::PostNotFound(post_id));
        }
        Ok(response)
    }

    /// Draft-only preview read used by token-authenticated preview requests.
    ///
    /// A preview token is the entire authorization of this read: the request has no
    /// principal, so the accessor is deliberately narrow instead of running the read
    /// under system authority. It resolves exactly one post of one tenant and returns
    /// `None` unless that post is currently a `Draft`, so a token stops resolving the
    /// moment the post is published, archived, or deleted.
    #[instrument(skip(self))]
    pub(crate) async fn get_draft_preview(
        &self,
        tenant_id: Uuid,
        post_id: Uuid,
        locale: &str,
        fallback_locale: Option<&str>,
    ) -> BlogResult<Option<PostResponse>> {
        if tenant_id.is_nil() {
            return Err(BlogError::validation("Tenant ID must not be nil"));
        }
        if post_id.is_nil() {
            return Err(BlogError::validation("Post ID must not be nil"));
        }
        let locale = normalize_locale(locale)?;
        let fallback_locale = fallback_locale.map(normalize_locale).transpose()?;
        let Some(post) = blog_post::Entity::find_by_id(post_id)
            .filter(blog_post::Column::TenantId.eq(tenant_id))
            .one(&self.db)
            .await
            .map_err(BlogError::from)?
        else {
            return Ok(None);
        };
        if storage_to_status(&post.status)? != BlogPostStatus::Draft {
            return Ok(None);
        }

        let translations = self.load_translations(tenant_id, post_id).await?;
        let channel_slugs = self.load_channel_slugs(tenant_id, post_id).await?;
        let response = self
            .build_post_response(
                post,
                translations,
                channel_slugs,
                &locale,
                fallback_locale.as_deref(),
            )
            .await?;
        Ok(Some(response))
    }

    /// Slug lookup for a caller without a channel in scope.
    #[instrument(skip(self, security))]
    pub async fn get_post_by_slug(
        &self,
        tenant_id: Uuid,
        security: SecurityContext,
        locale: &str,
        slug: &str,
    ) -> BlogResult<Option<PostResponse>> {
        self.get_post_by_slug_on_channel(tenant_id, security, locale, slug, None, None)
            .await
    }

    /// Resolves a slug within the tenant and enforces post visibility before
    /// loading localized response data. Tenant-wide readers can see any post.
    /// A reader with Own scope can see their own post within a visible channel.
    /// Other readers see only visible posts with an intact publication stamp.
    #[instrument(skip(self, security))]
    pub async fn get_post_by_slug_on_channel(
        &self,
        tenant_id: Uuid,
        security: SecurityContext,
        locale: &str,
        slug: &str,
        fallback_locale: Option<&str>,
        channel_slug: Option<&str>,
    ) -> BlogResult<Option<PostResponse>> {
        if tenant_id.is_nil() {
            return Err(BlogError::validation("Tenant ID must not be nil"));
        }
        enforce_scope(&security, Resource::BlogPosts, Action::Read)?;
        let locale = normalize_locale(locale)?;
        let fallback_locale = fallback_locale.map(normalize_locale).transpose()?;
        let normalized_slug = normalize_slug(slug);
        if normalized_slug.is_empty() {
            return Ok(None);
        }
        // Resolves the current slug first, then a route retired by a slug
        // change. The returned post always carries its current slug, so callers
        // can issue a permanent redirect when the requested slug was retired.
        let Some(post) = self
            .find_post_by_current_or_canonical_route(tenant_id, &normalized_slug)
            .await?
        else {
            return Ok(None);
        };

        let is_author = security
            .user_id
            .map(|u| u == post.author_id)
            .unwrap_or(false);
        let can_read_any_post = can_read_non_public_posts(&security);
        let can_read_this_post = can_read_any_post
            || (is_author
                && matches!(
                    security.get_scope(Resource::BlogPosts, Action::Read),
                    PermissionScope::Own
                ));
        if !can_read_this_post
            && (storage_to_status(&post.status)? != BlogPostStatus::Published
                || post.published_at.is_none())
        {
            return Ok(None);
        }

        let channel_slugs = self.load_channel_slugs(tenant_id, post.id).await?;
        let channel_is_public_visible = if can_read_any_post {
            true
        } else {
            self.channel_is_public_visible(tenant_id, channel_slug)
                .await?
        };
        if !slug_read_is_allowed(
            can_read_any_post,
            channel_is_public_visible,
            is_post_visible_for_channel(&channel_slugs, channel_slug),
        ) {
            return Ok(None);
        }
        let translations = self.load_translations(tenant_id, post.id).await?;
        let response = self
            .build_post_response(
                post,
                translations,
                channel_slugs,
                &locale,
                fallback_locale.as_deref(),
            )
            .await?;
        if !can_read_this_post
            && !self
                .public_response_is_current(&response, channel_slug)
                .await?
        {
            return Ok(None);
        }
        Ok(Some(response))
    }

    async fn public_response_is_current(
        &self,
        response: &PostResponse,
        channel_slug: Option<&str>,
    ) -> BlogResult<bool> {
        let versions = self
            .current_public_post_versions(response.tenant_id, &[response.id], channel_slug)
            .await?;
        Ok(versions.get(&response.id) == Some(&response.version))
    }
}

fn slug_read_is_allowed(
    can_read_any_post: bool,
    channel_is_public_visible: bool,
    post_is_visible_for_channel: bool,
) -> bool {
    can_read_any_post || (channel_is_public_visible && post_is_visible_for_channel)
}

#[cfg(test)]
mod tests {
    use super::slug_read_is_allowed;

    #[test]
    fn own_scope_still_requires_an_enabled_channel_and_post_assignment() {
        assert!(!slug_read_is_allowed(false, false, true));
        assert!(!slug_read_is_allowed(false, true, false));
        assert!(slug_read_is_allowed(false, true, true));
    }

    #[test]
    fn tenant_wide_read_scope_is_independent_of_channel_visibility() {
        assert!(slug_read_is_allowed(true, false, false));
    }
}
