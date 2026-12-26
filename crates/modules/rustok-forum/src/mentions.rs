use async_trait::async_trait;
use std::collections::{BTreeMap, BTreeSet, HashMap};

use rustok_api::{RichTextDocument, RichTextNode, normalize_locale_tag};
use rustok_profiles_ports::{
    ProfileMentionReadError, ProfileMentionReader, ProfileMentionTarget, normalize_profile_handle,
};
use serde::Serialize;
use uuid::Uuid;

use crate::error::{ForumError, ForumResult};

/// Forum's native outgoing transaction seam. Preparation uses the portable
/// Profiles contract; final admission participates in the same caller write
/// transaction and must not substitute another connection or commit it.
#[async_trait]
pub trait ForumMentionTransactionReader: ProfileMentionReader {
    async fn find_mention_targets_in_tx(
        &self,
        txn: &sea_orm::DatabaseTransaction,
        tenant_id: Uuid,
        handles: &[String],
    ) -> Result<HashMap<String, ProfileMentionTarget>, ProfileMentionReadError>;
}

/// Deployment-selected reader for Forum mention admission.
pub type SharedForumMentionReader = std::sync::Arc<dyn ForumMentionTransactionReader>;

pub const FORUM_MAX_MENTION_TARGETS_PER_REVISION: usize = 32;
pub const FORUM_MAX_QUOTE_REFERENCES_PER_REVISION: usize = 32;
pub const FORUM_MENTION_PROFILES_CAPABILITY: &str = "forum.mentions.profiles";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ForumMentionPolicy {
    pub max_targets: usize,
    pub allow_moderator_audience: bool,
}

impl Default for ForumMentionPolicy {
    fn default() -> Self {
        Self {
            max_targets: FORUM_MAX_MENTION_TARGETS_PER_REVISION,
            allow_moderator_audience: false,
        }
    }
}

impl ForumMentionPolicy {
    pub fn validated(self) -> ForumResult<Self> {
        if !(1..=FORUM_MAX_MENTION_TARGETS_PER_REVISION).contains(&self.max_targets) {
            return Err(ForumError::Validation(format!(
                "Forum mention limit must be between 1 and {FORUM_MAX_MENTION_TARGETS_PER_REVISION}"
            )));
        }
        Ok(self)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ForumMentionAudience {
    Moderators,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ForumMentionCandidates {
    handles: Vec<String>,
    audiences: Vec<ForumMentionAudience>,
}

impl ForumMentionCandidates {
    pub fn new(
        handles: impl IntoIterator<Item = String>,
        audiences: impl IntoIterator<Item = ForumMentionAudience>,
        policy: ForumMentionPolicy,
    ) -> ForumResult<Self> {
        let policy = policy.validated()?;
        let mut normalized_handles = BTreeSet::new();
        for handle in handles {
            let normalized = normalize_profile_handle(&handle).map_err(|_| {
                ForumError::Validation(
                    "Forum mention contains an invalid profile handle".to_string(),
                )
            })?;
            normalized_handles.insert(normalized);
        }
        let audiences = audiences.into_iter().collect::<BTreeSet<_>>();
        if audiences.contains(&ForumMentionAudience::Moderators) && !policy.allow_moderator_audience
        {
            return Err(ForumError::forbidden(
                "Mentioning the forum moderator audience requires moderation permission",
            ));
        }
        ensure_mention_limit(
            normalized_handles.len() + audiences.len(),
            policy.max_targets,
        )?;
        Ok(Self {
            handles: normalized_handles.into_iter().collect(),
            audiences: audiences.into_iter().collect(),
        })
    }

    pub fn handles(&self) -> &[String] {
        &self.handles
    }

    pub fn audiences(&self) -> &[ForumMentionAudience] {
        &self.audiences
    }

    pub fn target_count(&self) -> usize {
        self.handles.len() + self.audiences.len()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ForumContentTargetKind {
    Topic,
    Reply,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize)]
pub struct ForumContentTarget {
    kind: ForumContentTargetKind,
    id: Uuid,
}

impl ForumContentTarget {
    pub fn topic(id: Uuid) -> Self {
        Self {
            kind: ForumContentTargetKind::Topic,
            id,
        }
    }

    pub fn reply(id: Uuid) -> Self {
        Self {
            kind: ForumContentTargetKind::Reply,
            id,
        }
    }

    pub fn kind(&self) -> ForumContentTargetKind {
        self.kind
    }

    pub fn id(&self) -> Uuid {
        self.id
    }
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize)]
pub struct ForumRevisionIdentity {
    tenant_id: Uuid,
    target: ForumContentTarget,
    revision_id: i64,
    locale: String,
}

impl ForumRevisionIdentity {
    pub fn new(
        tenant_id: Uuid,
        target: ForumContentTarget,
        revision_id: i64,
        locale: impl Into<String>,
    ) -> ForumResult<Self> {
        if tenant_id.is_nil() || target.id().is_nil() {
            return Err(ForumError::Validation(
                "Forum revision identity requires non-nil tenant and target IDs".to_string(),
            ));
        }
        if revision_id <= 0 {
            return Err(ForumError::Validation(
                "Forum revision identity requires a positive revision ID".to_string(),
            ));
        }
        let locale = locale.into();
        let locale = normalize_locale_tag(&locale).ok_or_else(|| {
            ForumError::Validation("Forum revision identity requires a valid locale".to_string())
        })?;
        Ok(Self {
            tenant_id,
            target,
            revision_id,
            locale,
        })
    }

    pub fn tenant_id(&self) -> Uuid {
        self.tenant_id
    }

    pub fn target(&self) -> ForumContentTarget {
        self.target
    }

    pub fn revision_id(&self) -> i64 {
        self.revision_id
    }

    pub fn locale(&self) -> &str {
        &self.locale
    }
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize)]
pub struct ForumQuoteReference {
    target: ForumContentTarget,
    revision_id: i64,
}

impl ForumQuoteReference {
    pub fn new(target: ForumContentTarget, revision_id: i64) -> ForumResult<Self> {
        if target.id().is_nil() || revision_id <= 0 {
            return Err(ForumError::Validation(
                "Forum quote references require a non-nil target and positive revision ID"
                    .to_string(),
            ));
        }
        Ok(Self {
            target,
            revision_id,
        })
    }

    pub fn target(&self) -> ForumContentTarget {
        self.target
    }

    pub fn revision_id(&self) -> i64 {
        self.revision_id
    }
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize)]
pub struct ResolvedForumMention {
    user_id: Uuid,
    handle: String,
}

impl ResolvedForumMention {
    pub fn user_id(&self) -> Uuid {
        self.user_id
    }

    pub fn handle(&self) -> &str {
        &self.handle
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ForumResolvedMentions {
    users: Vec<ResolvedForumMention>,
    audiences: Vec<ForumMentionAudience>,
}

impl ForumResolvedMentions {
    pub(crate) fn from_import_admission(
        mentions: impl IntoIterator<Item = (Uuid, String)>,
        audiences: impl IntoIterator<Item = ForumMentionAudience>,
    ) -> ForumResult<Self> {
        let mut by_handle = BTreeMap::new();
        let mut user_ids = BTreeSet::new();

        for (user_id, handle) in mentions {
            if user_id.is_nil() {
                return Err(ForumError::Validation(
                    "Forum import mention admission requires non-nil user IDs".to_string(),
                ));
            }
            let normalized = normalize_profile_handle(&handle).map_err(|_| {
                ForumError::Validation(
                    "Forum import mention admission contains an invalid profile handle".to_string(),
                )
            })?;
            if normalized != handle {
                return Err(ForumError::Validation(
                    "Forum import mention admission handle must already be normalized".to_string(),
                ));
            }
            if by_handle.insert(normalized.clone(), user_id).is_some() {
                return Err(ForumError::Validation(
                    "Forum import mention admission repeats a normalized profile handle"
                        .to_string(),
                ));
            }
            if !user_ids.insert(user_id) {
                return Err(ForumError::Validation(
                    "Forum import mention admission maps multiple handles onto one user"
                        .to_string(),
                ));
            }
        }

        let mut unique_audiences = BTreeSet::new();
        for audience in audiences {
            if !unique_audiences.insert(audience) {
                return Err(ForumError::Validation(
                    "Forum import mention admission repeats an audience".to_string(),
                ));
            }
        }

        ensure_mention_limit(
            by_handle.len() + unique_audiences.len(),
            FORUM_MAX_MENTION_TARGETS_PER_REVISION,
        )?;

        Ok(Self {
            users: by_handle
                .into_iter()
                .map(|(handle, user_id)| ResolvedForumMention { user_id, handle })
                .collect(),
            audiences: unique_audiences.into_iter().collect(),
        })
    }

    pub fn users(&self) -> &[ResolvedForumMention] {
        &self.users
    }

    pub fn audiences(&self) -> &[ForumMentionAudience] {
        &self.audiences
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ForumMentionRevisionProjection {
    source: ForumRevisionIdentity,
    users: Vec<ResolvedForumMention>,
    audiences: Vec<ForumMentionAudience>,
}

impl ForumMentionRevisionProjection {
    pub fn new(
        source: ForumRevisionIdentity,
        resolved: ForumResolvedMentions,
    ) -> ForumResult<Self> {
        let users = resolved.users.into_iter().collect::<BTreeSet<_>>();
        let audiences = resolved.audiences.into_iter().collect::<BTreeSet<_>>();
        ensure_mention_limit(
            users.len() + audiences.len(),
            FORUM_MAX_MENTION_TARGETS_PER_REVISION,
        )?;
        Ok(Self {
            source,
            users: users.into_iter().collect(),
            audiences: audiences.into_iter().collect(),
        })
    }

    pub fn source(&self) -> &ForumRevisionIdentity {
        &self.source
    }

    pub fn users(&self) -> &[ResolvedForumMention] {
        &self.users
    }

    pub fn audiences(&self) -> &[ForumMentionAudience] {
        &self.audiences
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ForumMentionDiff {
    source: ForumRevisionIdentity,
    added_users: Vec<ResolvedForumMention>,
    removed_users: Vec<ResolvedForumMention>,
    unchanged_users: Vec<ResolvedForumMention>,
    added_audiences: Vec<ForumMentionAudience>,
    removed_audiences: Vec<ForumMentionAudience>,
    unchanged_audiences: Vec<ForumMentionAudience>,
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize)]
#[serde(tag = "kind", content = "value", rename_all = "snake_case")]
pub enum ForumMentionEventTarget {
    User(Uuid),
    Audience(ForumMentionAudience),
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize)]
pub struct ForumMentionEventCandidate {
    source: ForumRevisionIdentity,
    target: ForumMentionEventTarget,
}

impl ForumMentionEventCandidate {
    pub fn source(&self) -> &ForumRevisionIdentity {
        &self.source
    }

    pub fn target(&self) -> &ForumMentionEventTarget {
        &self.target
    }
}

pub fn extract_forum_mention_candidates(
    document: &RichTextDocument,
    policy: ForumMentionPolicy,
) -> ForumResult<ForumMentionCandidates> {
    let policy = policy.validated()?;
    let mut handles = BTreeSet::new();
    let mut audiences = BTreeSet::new();
    for node in &document.content {
        collect_document_mentions(node, policy, &mut handles, &mut audiences)?;
    }

    ForumMentionCandidates::new(handles, audiences, policy)
}

pub async fn resolve_forum_mentions(
    profiles: &dyn ProfileMentionReader,
    tenant_id: Uuid,
    candidates: ForumMentionCandidates,
    requested_locale: Option<&str>,
    tenant_default_locale: Option<&str>,
) -> ForumResult<ForumResolvedMentions> {
    resolve_forum_mentions_with_reader(
        Some(profiles),
        tenant_id,
        candidates,
        requested_locale,
        tenant_default_locale,
    )
    .await
}

pub(crate) async fn resolve_forum_mentions_with_reader(
    profiles: Option<&dyn ProfileMentionReader>,
    tenant_id: Uuid,
    candidates: ForumMentionCandidates,
    requested_locale: Option<&str>,
    tenant_default_locale: Option<&str>,
) -> ForumResult<ForumResolvedMentions> {
    ensure_mention_limit(
        candidates.target_count(),
        FORUM_MAX_MENTION_TARGETS_PER_REVISION,
    )?;
    let handles = candidates.handles.into_iter().collect::<Vec<_>>();
    if handles.is_empty() {
        return Ok(ForumResolvedMentions {
            users: Vec::new(),
            audiences: candidates.audiences,
        });
    }
    let profiles_by_handle = profiles
        .ok_or_else(mention_reader_unavailable)?
        .find_mention_targets(
            rustok_api::StorageScope::try_from(tenant_id)
                .map_err(|_| ForumError::mention_target_unavailable())?,
            &handles,
            requested_locale,
            tenant_default_locale,
        )
        .await
        .map_err(map_profile_mention_error)?;

    let mut users = BTreeMap::new();
    for handle in handles {
        let profile = profiles_by_handle
            .get(&handle)
            .ok_or_else(ForumError::mention_target_unavailable)?;
        validate_resolved_profile(tenant_id, &handle, profile)?;
        users.insert(
            profile.user_id,
            ResolvedForumMention {
                user_id: profile.user_id,
                handle: profile.handle.clone(),
            },
        );
    }
    Ok(ForumResolvedMentions {
        users: users.into_values().collect(),
        audiences: candidates.audiences,
    })
}

pub fn validate_forum_quote_references(
    source: &ForumRevisionIdentity,
    references: impl IntoIterator<Item = ForumQuoteReference>,
) -> ForumResult<Vec<ForumQuoteReference>> {
    let references = references.into_iter().collect::<BTreeSet<_>>();
    if references.len() > FORUM_MAX_QUOTE_REFERENCES_PER_REVISION {
        return Err(ForumError::Validation(format!(
            "Forum revision exceeds the {FORUM_MAX_QUOTE_REFERENCES_PER_REVISION}-quote limit"
        )));
    }
    for reference in &references {
        if reference.target() == source.target() && reference.revision_id() == source.revision_id()
        {
            return Err(ForumError::Validation(
                "Forum revision cannot quote itself".to_string(),
            ));
        }
    }
    Ok(references.into_iter().collect())
}

pub fn diff_forum_mentions(
    previous: Option<&ForumMentionRevisionProjection>,
    current: &ForumMentionRevisionProjection,
) -> ForumResult<ForumMentionDiff> {
    if let Some(previous) = previous {
        ensure_same_revision_stream(previous.source(), current.source())?;
        if previous.source() == current.source() {
            if previous != current {
                return Err(ForumError::Validation(
                    "Forum mention replay changed an existing revision projection".to_string(),
                ));
            }
        } else if current.source().revision_id() <= previous.source().revision_id() {
            return Err(ForumError::Validation(
                "Forum mention diff cannot move revision identity backwards".to_string(),
            ));
        }
    }

    let previous_users = previous
        .map(|value| {
            value
                .users()
                .iter()
                .cloned()
                .map(|mention| (mention.user_id(), mention))
                .collect::<BTreeMap<_, _>>()
        })
        .unwrap_or_default();
    let current_users = current
        .users()
        .iter()
        .cloned()
        .map(|mention| (mention.user_id(), mention))
        .collect::<BTreeMap<_, _>>();
    let previous_audiences = previous
        .map(|value| value.audiences().iter().copied().collect::<BTreeSet<_>>())
        .unwrap_or_default();
    let current_audiences = current.audiences().iter().copied().collect::<BTreeSet<_>>();

    Ok(ForumMentionDiff {
        source: current.source().clone(),
        added_users: current_users
            .iter()
            .filter(|(user_id, _)| !previous_users.contains_key(user_id))
            .map(|(_, mention)| mention.clone())
            .collect(),
        removed_users: previous_users
            .iter()
            .filter(|(user_id, _)| !current_users.contains_key(user_id))
            .map(|(_, mention)| mention.clone())
            .collect(),
        unchanged_users: current_users
            .iter()
            .filter(|(user_id, _)| previous_users.contains_key(user_id))
            .map(|(_, mention)| mention.clone())
            .collect(),
        added_audiences: current_audiences
            .difference(&previous_audiences)
            .copied()
            .collect(),
        removed_audiences: previous_audiences
            .difference(&current_audiences)
            .copied()
            .collect(),
        unchanged_audiences: current_audiences
            .intersection(&previous_audiences)
            .copied()
            .collect(),
    })
}

impl ForumMentionDiff {
    pub fn source(&self) -> &ForumRevisionIdentity {
        &self.source
    }

    pub fn added_users(&self) -> &[ResolvedForumMention] {
        &self.added_users
    }

    pub fn removed_users(&self) -> &[ResolvedForumMention] {
        &self.removed_users
    }

    pub fn unchanged_users(&self) -> &[ResolvedForumMention] {
        &self.unchanged_users
    }

    pub fn added_audiences(&self) -> &[ForumMentionAudience] {
        &self.added_audiences
    }

    pub fn removed_audiences(&self) -> &[ForumMentionAudience] {
        &self.removed_audiences
    }

    pub fn unchanged_audiences(&self) -> &[ForumMentionAudience] {
        &self.unchanged_audiences
    }

    pub fn event_candidates(&self) -> Vec<ForumMentionEventCandidate> {
        self.added_users
            .iter()
            .map(|mention| ForumMentionEventCandidate {
                source: self.source.clone(),
                target: ForumMentionEventTarget::User(mention.user_id()),
            })
            .chain(
                self.added_audiences
                    .iter()
                    .map(|audience| ForumMentionEventCandidate {
                        source: self.source.clone(),
                        target: ForumMentionEventTarget::Audience(*audience),
                    }),
            )
            .collect()
    }
}

fn collect_document_mentions(
    node: &RichTextNode,
    policy: ForumMentionPolicy,
    handles: &mut BTreeSet<String>,
    audiences: &mut BTreeSet<ForumMentionAudience>,
) -> ForumResult<()> {
    if node.kind == "codeBlock" {
        return Ok(());
    }
    if let Some(text) = node
        .text
        .as_deref()
        .filter(|_| node.kind == "text" && !node.marks.iter().any(|mark| mark.kind == "code"))
    {
        scan_text_mentions(text, policy, handles, audiences)?;
    }
    for child in &node.content {
        collect_document_mentions(child, policy, handles, audiences)?;
    }
    Ok(())
}

fn scan_text_mentions(
    text: &str,
    policy: ForumMentionPolicy,
    handles: &mut BTreeSet<String>,
    audiences: &mut BTreeSet<ForumMentionAudience>,
) -> ForumResult<()> {
    let mut index = 0;
    while index < text.len() {
        let byte = text.as_bytes()[index];
        if byte == b'@' && mention_boundary(text, index) {
            let start = index + 1;
            let end = text.as_bytes()[start..]
                .iter()
                .take_while(|value| {
                    value.is_ascii_alphanumeric() || **value == b'_' || **value == b'-'
                })
                .count()
                + start;
            if end > start {
                classify_mention_token(&text[start..end], policy, handles, audiences)?;
                ensure_mention_limit(handles.len() + audiences.len(), policy.max_targets)?;
                index = end;
                continue;
            }
        }
        index += text[index..]
            .chars()
            .next()
            .map(char::len_utf8)
            .unwrap_or(1);
    }
    Ok(())
}

fn mention_boundary(text: &str, at_index: usize) -> bool {
    match text[..at_index].chars().next_back() {
        None => true,
        Some(character) => {
            !character.is_ascii_alphanumeric()
                && character != '_'
                && character != '-'
                && character != '.'
                && character != '@'
        }
    }
}

fn classify_mention_token(
    token: &str,
    policy: ForumMentionPolicy,
    handles: &mut BTreeSet<String>,
    audiences: &mut BTreeSet<ForumMentionAudience>,
) -> ForumResult<()> {
    let normalized = token.to_ascii_lowercase();
    if normalized == "moderators" {
        if !policy.allow_moderator_audience {
            return Err(ForumError::forbidden(
                "Mentioning the forum moderator audience requires moderation permission",
            ));
        }
        audiences.insert(ForumMentionAudience::Moderators);
        return Ok(());
    }
    if let Ok(handle) = normalize_profile_handle(&normalized) {
        handles.insert(handle);
    }
    Ok(())
}

fn ensure_mention_limit(count: usize, max_targets: usize) -> ForumResult<()> {
    if count > max_targets {
        return Err(ForumError::Validation(format!(
            "Forum revision exceeds the {max_targets}-target mention limit"
        )));
    }
    Ok(())
}

pub(crate) fn validate_resolved_profile(
    tenant_id: Uuid,
    requested_handle: &str,
    profile: &ProfileMentionTarget,
) -> ForumResult<()> {
    if !profile.scope.matches(tenant_id)
        || profile.handle != requested_handle
        || profile.user_id.is_nil()
    {
        return Err(ForumError::mention_target_unavailable());
    }
    Ok(())
}

pub(crate) const fn mention_reader_unavailable() -> ForumError {
    ForumError::capability_unavailable(
        FORUM_MENTION_PROFILES_CAPABILITY,
        "FORUM_MENTION_PROFILES_UNAVAILABLE",
    )
}

fn map_profile_mention_error(error: ProfileMentionReadError) -> ForumError {
    match error {
        ProfileMentionReadError::TargetUnavailable => ForumError::mention_target_unavailable(),
        ProfileMentionReadError::StorageUnavailable => ForumError::capability_failure(
            FORUM_MENTION_PROFILES_CAPABILITY,
            "profiles.database",
            "Profile mention lookup failed",
            true,
        ),
        ProfileMentionReadError::LookupFailed => ForumError::capability_failure(
            FORUM_MENTION_PROFILES_CAPABILITY,
            "profiles.lookup_failed",
            "Profile mention lookup failed",
            false,
        ),
    }
}

fn ensure_same_revision_stream(
    previous: &ForumRevisionIdentity,
    current: &ForumRevisionIdentity,
) -> ForumResult<()> {
    if previous.tenant_id() != current.tenant_id()
        || previous.target() != current.target()
        || previous.locale() != current.locale()
    {
        return Err(ForumError::Validation(
            "Forum mention diff requires the same tenant, target and locale".to_string(),
        ));
    }
    Ok(())
}
