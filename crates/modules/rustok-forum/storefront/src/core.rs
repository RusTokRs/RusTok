use std::num::NonZeroUsize;

use crate::model::{
    CreateStorefrontForumReplyDraft, CreateStorefrontForumTopicDraft, StorefrontForumComposerQuote,
    StorefrontForumQuoteContent, StorefrontForumQuoteTargetKind,
    StorefrontForumSavedQuoteReference,
};
use rustok_ui_core::{apply_ui_query_pairs, css_hex_accent_class};
use uuid::Uuid;

const FORUM_TOPIC_ROUTE_SHORT_ID_LEN: usize = 16;
const MAX_FORUM_ROUTE_LOCALE_LEN: usize = 64;
const MAX_FORUM_ROUTE_SLUG_LEN: usize = 255;

/// Copy the category rail cards need. Counts are not here on purpose: the surface renders them
/// from `ForumStorefrontCategoryCardViewModel::topic_count`, so a template carried through the
/// builder would be dead weight that looks like a configured label.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ForumStorefrontCategoryRailLabels {
    pub no_description: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ForumStorefrontCategoryCardViewModel {
    pub href: String,
    pub is_active: bool,
    pub container_class: &'static str,
    pub accent_class: &'static str,
    pub name: String,
    pub slug_badge: String,
    pub topic_count: i32,
    pub description: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ForumStorefrontTopicCardViewModel {
    pub href: String,
    pub is_active: bool,
    pub container_class: &'static str,
    pub status_class: &'static str,
    pub status_badge_class: &'static str,
    pub unread_badge_class: &'static str,
    pub status: String,
    pub effective_locale: String,
    pub is_pinned: bool,
    pub is_locked: bool,
    pub is_unread: bool,
    pub unread_count: i64,
    pub has_unread_topic_revision: bool,
    pub title: String,
    pub slug_label: String,
    pub reply_count: i32,
    pub is_solved: bool,
    pub vote_score: i32,
}

pub fn forum_storefront_count_label(template: &str, count: impl ToString) -> String {
    template.replace("{count}", count.to_string().as_str())
}

pub fn forum_storefront_slug_label(template: &str, slug: &str) -> String {
    template.replace("{slug}", slug)
}

pub fn forum_storefront_category_card_class(is_active: bool) -> &'static str {
    if is_active {
        "border-primary/40 bg-primary/5 shadow-sm"
    } else {
        "border-border bg-background hover:border-primary/20 hover:bg-muted/40"
    }
}

pub fn forum_storefront_topic_card_class(is_active: bool, is_unread: bool) -> &'static str {
    if is_active {
        "border-primary/40 bg-primary/5 shadow-sm"
    } else if is_unread {
        "border-sky-500/40 bg-sky-500/5 hover:border-sky-500/60 hover:shadow-sm"
    } else {
        "border-border bg-background hover:border-primary/25 hover:shadow-sm"
    }
}

pub fn forum_storefront_accent_class(color: Option<&str>) -> &'static str {
    css_hex_accent_class(color)
}

pub fn forum_storefront_status_badge_class(status_class: &'static str) -> &'static str {
    match status_class {
        "success" => {
            "rounded-full bg-emerald-500/15 px-2.5 py-1 text-[11px] font-medium text-emerald-700 dark:text-emerald-300"
        }
        "warning" => {
            "rounded-full bg-amber-500/15 px-2.5 py-1 text-[11px] font-medium text-amber-700 dark:text-amber-300"
        }
        "muted" => {
            "rounded-full bg-muted px-2.5 py-1 text-[11px] font-medium text-muted-foreground"
        }
        _ => {
            "rounded-full border border-border px-2.5 py-1 text-[11px] font-medium text-muted-foreground"
        }
    }
}

pub fn forum_storefront_unread_badge_class() -> &'static str {
    "inline-flex items-center gap-1.5 rounded-full bg-sky-500/15 px-2.5 py-1 text-[11px] font-semibold text-sky-700 dark:text-sky-300"
}

pub fn forum_storefront_category_card_view_model(
    module_route_base: &str,
    item: &crate::model::ForumCategoryListItem,
    selected_category_id: Option<&str>,
    tag_id: Option<Uuid>,
    search: Option<&str>,
    tab: Option<&str>,
    labels: &ForumStorefrontCategoryRailLabels,
) -> ForumStorefrontCategoryCardViewModel {
    let is_active = selected_category_id == Some(item.id.as_str());
    ForumStorefrontCategoryCardViewModel {
        href: forum_storefront_feed_href(
            category_href(item.effective_locale.as_str(), item.slug.as_str())
                .as_deref()
                .unwrap_or(module_route_base),
            tag_id,
            search,
            tab,
        ),
        is_active,
        container_class: forum_storefront_category_card_class(is_active),
        accent_class: forum_storefront_accent_class(item.color.as_deref()),
        name: item.name.clone(),
        slug_badge: forum_storefront_slug_label("#{slug}", item.slug.as_str()),
        topic_count: item.topic_count,
        description: item
            .description
            .as_ref()
            .filter(|description| !description.trim().is_empty())
            .cloned()
            .unwrap_or_else(|| labels.no_description.clone()),
    }
}

pub fn forum_storefront_topic_card_view_model(
    module_route_base: &str,
    item: &crate::model::ForumTopicListItem,
    _selected_category_id: Option<&str>,
    selected_topic_id: Option<&str>,
    slug_label: &str,
) -> ForumStorefrontTopicCardViewModel {
    let is_active = selected_topic_id == Some(item.id.as_str());
    let is_unread = item.is_unread.unwrap_or(false);
    let status_class = topic_status_class(item.status.as_str());
    ForumStorefrontTopicCardViewModel {
        href: topic_href(
            item.id.as_str(),
            item.effective_locale.as_str(),
            item.slug.as_str(),
        )
        .unwrap_or_else(|| module_route_base.to_string()),
        is_active,
        container_class: forum_storefront_topic_card_class(is_active, is_unread),
        status_class,
        status_badge_class: forum_storefront_status_badge_class(status_class),
        unread_badge_class: forum_storefront_unread_badge_class(),
        status: item.status.clone(),
        effective_locale: item.effective_locale.clone(),
        is_pinned: item.is_pinned,
        is_locked: item.is_locked,
        is_unread,
        unread_count: item.unread_count.unwrap_or(0),
        has_unread_topic_revision: item.has_unread_topic_revision.unwrap_or(false),
        title: item.title.clone(),
        slug_label: slug_label.to_string(),
        reply_count: item.reply_count,
        is_solved: item.solution_reply_id.is_some(),
        vote_score: item.vote_score.unwrap_or(0),
    }
}

pub fn category_href(locale: &str, slug: &str) -> Option<String> {
    let locale = normalize_route_locale(locale)?;
    let slug = normalize_route_slug(slug)?;
    Some(format!("/{locale}/forum/c/{slug}"))
}

/// Carry only a validated tag on an already admitted local route.
pub fn forum_storefront_tag_href(href: &str, tag: Option<Uuid>) -> String {
    match tag.filter(|id| !id.is_nil()) {
        Some(id) => apply_ui_query_pairs(href, &[("tag", Some(id.to_string()))]),
        None => href.to_owned(),
    }
}

/// Mirror the Forum owner's 200-code-point budget after lowercasing.
pub fn forum_storefront_search_query(value: &str) -> Option<&str> {
    let query = value.trim();
    (!query.is_empty() && query.to_lowercase().chars().take(201).count() <= 200).then_some(query)
}

pub fn forum_storefront_search_href(href: &str, value: Option<&str>) -> String {
    match value.and_then(forum_storefront_search_query) {
        Some(query) => apply_ui_query_pairs(href, &[("search", Some(query.to_owned()))]),
        None => href.to_owned(),
    }
}

/// Add a recognized feed tab to an already admitted local URL.
pub fn forum_storefront_feed_tab_href(href: &str, value: Option<&str>) -> String {
    match value
        .and_then(ForumTopicFeedMode::from_query)
        .and_then(ForumTopicFeedMode::query_value)
    {
        Some(tab) => apply_ui_query_pairs(href, &[("tab", Some(tab.to_owned()))]),
        None => href.to_owned(),
    }
}

/// Compose the public feed filters without copying cursors or personal state.
pub(crate) fn forum_storefront_feed_href(
    href: &str,
    tag: Option<Uuid>,
    search: Option<&str>,
    tab: Option<&str>,
) -> String {
    let href = forum_storefront_search_href(&forum_storefront_tag_href(href, tag), search);
    forum_storefront_feed_tab_href(&href, tab)
}

/// Feed return context is separate from topic admission and the reply anchor.
pub fn forum_storefront_topic_feed_href(
    href: &str,
    category: Option<&str>,
    tag: Option<&str>,
    search: Option<&str>,
    tab: Option<&str>,
) -> String {
    let (category, tag, search) = forum_feed_return_values(category, tag, search);
    let params = [
        ("feedCategory", category),
        ("feedTag", tag),
        ("feedSearch", search),
        (
            "feedTab",
            tab.and_then(ForumTopicFeedMode::from_query)
                .and_then(ForumTopicFeedMode::query_value)
                .map(str::to_owned),
        ),
    ];
    if params.iter().all(|(_, value)| value.is_none()) {
        href.to_owned()
    } else {
        apply_ui_query_pairs(href, &params)
    }
}

pub(crate) fn forum_storefront_feed_return_href(
    index_href: &str,
    category: Option<&str>,
    tag: Option<&str>,
    search: Option<&str>,
    tab: Option<&str>,
) -> Option<String> {
    let (category, tag, search) = forum_feed_return_values(category, tag, search);
    let tab = tab
        .and_then(ForumTopicFeedMode::from_query)
        .and_then(ForumTopicFeedMode::query_value)
        .map(str::to_owned);
    (category.is_some() || tag.is_some() || search.is_some() || tab.is_some()).then(|| {
        apply_ui_query_pairs(
            index_href,
            &[
                ("category", category),
                ("tag", tag),
                ("search", search),
                ("tab", tab),
            ],
        )
    })
}

fn forum_feed_return_values(
    category: Option<&str>,
    tag: Option<&str>,
    search: Option<&str>,
) -> (Option<String>, Option<String>, Option<String>) {
    (
        category.and_then(forum_query_uuid).map(|id| id.to_string()),
        tag.and_then(forum_query_uuid).map(|id| id.to_string()),
        search
            .and_then(forum_storefront_search_query)
            .map(str::to_owned),
    )
}

/// Derive navigation only from categories already admitted for this viewer.
pub(crate) fn category_context<'a>(
    categories: &'a [crate::model::ForumCategoryListItem],
    id: &str,
) -> (
    Vec<&'a crate::model::ForumCategoryListItem>,
    Vec<&'a crate::model::ForumCategoryListItem>,
) {
    use std::collections::{HashMap, HashSet};
    let by_id: HashMap<_, _> = categories
        .iter()
        .map(|item| (item.id.as_str(), item))
        .collect();
    let Some(current) = by_id.get(id) else {
        return (Vec::new(), Vec::new());
    };
    let mut ancestors = Vec::new();
    let mut seen = HashSet::from([id]);
    let mut parent_id = current.parent_id.as_deref();
    while let Some(parent) = parent_id {
        let Some(&category) = by_id.get(parent) else {
            break;
        };
        if !seen.insert(parent) {
            break;
        }
        ancestors.push(category);
        parent_id = category.parent_id.as_deref();
    }
    ancestors.reverse();
    let children = categories
        .iter()
        .filter(|item| item.parent_id.as_deref() == Some(id) && !seen.contains(item.id.as_str()))
        .collect();
    (ancestors, children)
}

const MAX_THREAD_NAVIGATION_PAGES: usize = 20;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum ForumReplyNavigation {
    NextPage,
    End,
    Reply(Uuid),
    Post(NonZeroUsize),
}

/// One user gesture may follow a bounded number of opaque owner cursors.
pub(crate) struct ForumReplyCursorWalk {
    remaining: usize,
    requested: std::collections::HashSet<String>,
}

impl ForumReplyCursorWalk {
    pub(crate) fn new(target: ForumReplyNavigation) -> Self {
        Self {
            remaining: match target {
                ForumReplyNavigation::NextPage => 1,
                ForumReplyNavigation::End
                | ForumReplyNavigation::Reply(_)
                | ForumReplyNavigation::Post(_) => MAX_THREAD_NAVIGATION_PAGES,
            },
            requested: Default::default(),
        }
    }

    pub(crate) fn request(&mut self, cursor: &str) -> bool {
        if self.remaining == 0 || !self.requested.insert(cursor.to_owned()) {
            return false;
        }
        self.remaining -= 1;
        true
    }

    pub(crate) fn accepts_next(&self, cursor: Option<&str>) -> bool {
        cursor.is_none_or(|cursor| !self.requested.contains(cursor))
    }
}

pub(crate) fn thread_post_number(value: &str) -> Option<NonZeroUsize> {
    // Accept the same decimal digit sets as the Next.js timeline, without
    // accepting signs, grouping separators or arbitrary Unicode numerals.
    let number = value.trim().chars().try_fold(0_u32, |number, ch| {
        let code = u32::from(ch);
        let digit = match ch {
            '0'..='9' => code - 0x30,
            '٠'..='٩' => code - 0x660,
            '۰'..='۹' => code - 0x6f0,
            '０'..='９' => code - 0xff10,
            _ => return None,
        };
        number.checked_mul(10)?.checked_add(digit)
    })?;
    NonZeroUsize::new(number as usize)
}

/// Keep a post aligned to its CSS scroll margin active, including fractional layout.
#[cfg(any(test, target_arch = "wasm32"))]
pub(crate) fn thread_reading_line(
    viewport_height: f64,
    scroll_margin_top: Option<f64>,
) -> Option<f64> {
    if !viewport_height.is_finite() || viewport_height <= 0.0 {
        return None;
    }
    let line = scroll_margin_top
        .filter(|value| value.is_finite() && *value >= 0.0)
        .map_or(viewport_height * 0.25, |margin| margin + 1.0);
    Some(line.min((viewport_height - 1.0).max(0.0)))
}

/// One-based post whose top has crossed the reading line. A missing DOM
/// measurement must not replace an otherwise valid current reading position.
#[cfg(any(test, target_arch = "wasm32"))]
pub(crate) fn thread_post_at_offset(
    loaded_posts: usize,
    line: f64,
    mut top_at: impl FnMut(usize) -> Option<f64>,
) -> Option<usize> {
    if loaded_posts == 0 || !line.is_finite() {
        return None;
    }
    let mut low = 0;
    let mut high = loaded_posts;
    while low < high {
        let middle = low + (high - low) / 2;
        let top = top_at(middle.checked_add(1)?)?;
        if !top.is_finite() {
            return None;
        }
        if top <= line {
            low = middle + 1;
        } else {
            high = middle;
        }
    }
    Some(low.max(1))
}

/// Compare the nearest candidates from independently placed opening/reply columns.
#[cfg(any(test, target_arch = "wasm32"))]
pub(crate) fn thread_reading_candidate(
    opening: Option<(usize, f64)>,
    reply: Option<(usize, f64)>,
    line: f64,
) -> Option<usize> {
    let opening = opening.filter(|(_, top)| top.is_finite());
    let reply = reply.filter(|(_, top)| top.is_finite());
    match (opening, reply) {
        (Some((opening_post, opening_top)), Some((reply_post, reply_top))) => {
            let choose_reply = if reply_top <= line {
                opening_top > line || reply_top > opening_top
            } else {
                opening_top > line && reply_top < opening_top
            };
            Some(if choose_reply {
                reply_post
            } else {
                opening_post
            })
        }
        (Some((post, _)), None) | (None, Some((post, _))) => Some(post),
        (None, None) => None,
    }
}

pub(crate) fn thread_reply_index(post: NonZeroUsize) -> Option<usize> {
    post.get().checked_sub(2)
}

/// Parse the canonical hyphenated non-nil ID accepted in Forum query parameters.
pub fn forum_query_uuid(value: &str) -> Option<Uuid> {
    let id = Uuid::parse_str(value).ok()?;
    (!id.is_nil() && id.to_string().eq_ignore_ascii_case(value)).then_some(id)
}

/// Return to the admitted source category, using its current route after a rename.
pub(crate) fn forum_storefront_discussion_return_href(
    index_href: &str,
    categories: &[crate::model::ForumCategoryListItem],
    category: Option<&str>,
    tag: Option<&str>,
    search: Option<&str>,
    tab: Option<&str>,
) -> String {
    let source = category.and_then(forum_query_uuid).and_then(|id| {
        let id = id.to_string();
        categories.iter().find(|item| item.id == id)
    });
    let path = source.and_then(|item| category_href(&item.effective_locale, &item.slug));
    if let Some(path) = path {
        return forum_storefront_feed_href(&path, tag.and_then(forum_query_uuid), search, tab);
    }
    forum_storefront_feed_return_href(index_href, category, tag, search, tab)
        .unwrap_or_else(|| index_href.to_owned())
}

/// Link a validated reply without replacing the topic's return filters.
pub(crate) fn forum_storefront_linked_reply_href(href: &str, reply_id: &str) -> Option<String> {
    let reply = forum_query_uuid(reply_id)?;
    Some(apply_ui_query_pairs(
        href,
        &[("reply", Some(reply.to_string()))],
    ))
}

pub(crate) const FORUM_THREAD_REPLIES_ANCHOR: &str = "forum-thread-replies";

pub(crate) fn thread_reply_anchor(id: &str) -> String {
    format!("forum-reply-{id}")
}

pub(crate) fn thread_post_numbers(
    replies: &[crate::model::ForumReplyDetail],
) -> std::collections::HashMap<&str, usize> {
    replies
        .iter()
        .enumerate()
        .map(|(index, reply)| (reply.id.as_str(), index + 2))
        .collect()
}

pub fn topic_href(topic_id: &str, locale: &str, slug: &str) -> Option<String> {
    let topic_id = Uuid::parse_str(topic_id.trim()).ok()?;
    let locale = normalize_route_locale(locale)?;
    let slug = normalize_route_slug(slug)?;
    let compact = topic_id.simple().to_string();
    let short_id = &compact[..FORUM_TOPIC_ROUTE_SHORT_ID_LEN];
    Some(format!("/{locale}/forum/t/{short_id}/{slug}"))
}

fn normalize_route_locale(value: &str) -> Option<String> {
    let locale = rustok_api::normalize_locale_tag(value.trim())?;
    (locale.chars().count() <= MAX_FORUM_ROUTE_LOCALE_LEN).then_some(locale)
}

fn normalize_route_slug(value: &str) -> Option<String> {
    let mut normalized = String::with_capacity(value.len());
    let mut previous_dash = false;
    for ch in value.trim().chars().flat_map(char::to_lowercase) {
        if ch.is_ascii_alphanumeric() {
            normalized.push(ch);
            previous_dash = false;
        } else if !previous_dash {
            normalized.push('-');
            previous_dash = true;
        }
    }
    let normalized = normalized.trim_matches('-').to_string();
    (!normalized.is_empty() && normalized.len() <= MAX_FORUM_ROUTE_SLUG_LEN).then_some(normalized)
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ForumRelatedTopicRow {
    pub href: String,
    pub title: String,
    pub locale: String,
    pub reply_count: i32,
}

/// Limit suggestions to the already audience-admitted page of the topic's
/// actual category. Never replace an unavailable category with the all-topic feed.
pub(crate) fn forum_related_topic_rows(
    items: &[crate::model::ForumTopicListItem],
    topic_id: &str,
    category_id: &str,
) -> Vec<ForumRelatedTopicRow> {
    let Some(current_id) = forum_query_uuid(topic_id) else {
        return Vec::new();
    };
    let mut seen = std::collections::HashSet::from([current_id]);
    items
        .iter()
        .filter_map(|item| {
            if item.category_id != category_id {
                return None;
            }
            let id = forum_query_uuid(&item.id)?;
            if seen.contains(&id)
                || normalize_route_slug(&item.slug).as_deref() != Some(item.slug.as_str())
            {
                return None;
            }
            let href = topic_href(&item.id, &item.effective_locale, &item.slug)?;
            seen.insert(id);
            Some(ForumRelatedTopicRow {
                href,
                title: item.title.clone(),
                locale: item.effective_locale.clone(),
                reply_count: item.reply_count,
            })
        })
        .take(5)
        .collect()
}

pub fn topic_status_class(status: &str) -> &'static str {
    match status.to_ascii_lowercase().as_str() {
        "published" | "active" | "open" | "approved" => "success",
        "draft" | "pending" => "warning",
        "archived" | "closed" | "hidden" => "muted",
        _ => "default",
    }
}

/// Content locale a storefront composer write is authored in.
///
/// The locale comes from the host route context only; when the host publishes
/// none, the platform fallback applies, which is the same resolution the owner
/// read paths use.
pub fn forum_storefront_content_locale(locale: Option<&str>) -> String {
    locale
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .unwrap_or(rustok_api::PLATFORM_FALLBACK_LOCALE)
        .to_string()
}

/// Normalizes a composer quote target kind to the owner quote vocabulary.
pub fn forum_storefront_quote_target_kind(kind: &str) -> Option<&'static str> {
    match kind.trim().to_ascii_uppercase().as_str() {
        "TOPIC" => Some("TOPIC"),
        "REPLY" => Some("REPLY"),
        _ => None,
    }
}

/// A reply target only accepts an inline quote when the author pinned the exact
/// quoted revision, so an unresolved revision must fail closed in the composer
/// instead of inventing a revision number.
pub fn forum_storefront_quote_revision(revision_id: Option<i64>) -> Option<i64> {
    revision_id.filter(|value| *value > 0)
}

/// Parse the authored reference without substituting a current revision or locale.
pub(crate) fn saved_quote_request(
    reference: &StorefrontForumSavedQuoteReference,
) -> Option<(StorefrontForumQuoteTargetKind, i64)> {
    let kind = match reference.target_kind.as_str() {
        "topic" => StorefrontForumQuoteTargetKind::Topic,
        "reply" => StorefrontForumQuoteTargetKind::Reply,
        _ => return None,
    };
    let revision = reference.revision_id.parse::<i64>().ok()?;
    if revision <= 0
        || revision.to_string() != reference.revision_id
        || Uuid::parse_str(&reference.target_id).is_err()
        || rustok_api::normalize_locale_tag(&reference.locale).as_deref()
            != Some(reference.locale.as_str())
    {
        return None;
    }
    Some((kind, revision))
}

/// Recheck the exact response identity before showing its server-owned RichText view.
pub(crate) fn verified_saved_quote_view(
    reference: &StorefrontForumSavedQuoteReference,
    snapshot: &StorefrontForumQuoteContent,
) -> Option<rustok_api::RichTextView> {
    let (_, revision) = saved_quote_request(reference)?;
    if snapshot.target_kind != reference.target_kind
        || snapshot.target_id != reference.target_id
        || snapshot.revision_id != revision.to_string()
        || snapshot.locale != reference.locale
        || (reference.target_kind == "topic") != snapshot.title.is_some()
    {
        return None;
    }
    let document = serde_json::from_str::<rustok_api::RichTextDocument>(&snapshot.content).ok()?;
    Some(rustok_api::RichTextView {
        document,
        html: snapshot.content_html.clone(),
    })
}

/// The existing full-reply quote button may pin only the snapshot matching
/// the rendered text, effective locale and exact relation identity.
pub(crate) fn verified_reply_quote_revision(
    target_id: &str,
    locale: &str,
    revision_id: i64,
    rendered_text: &str,
    rendered_document: &rustok_api::RichTextDocument,
    snapshot: &StorefrontForumQuoteContent,
) -> Option<i64> {
    let locale = rustok_api::normalize_locale_tag(locale)?;
    let snapshot_locale = rustok_api::normalize_locale_tag(&snapshot.locale)?;
    if snapshot.target_kind == "reply"
        && snapshot.target_id == target_id
        && snapshot.revision_id == revision_id.to_string()
        && snapshot_locale == locale
        && snapshot.title.is_none()
        && !rendered_text.trim().is_empty()
        && rendered_text
            .split_whitespace()
            .eq(snapshot.content_plain_text.split_whitespace())
        && serde_json::from_str::<rustok_api::RichTextDocument>(&snapshot.content)
            .is_ok_and(|document| &document == rendered_document)
    {
        forum_storefront_quote_revision(Some(revision_id))
    } else {
        None
    }
}

/// Reason codes the storefront report action may send. These match the
/// Moderation owner vocabulary; unknown values fail closed in the Forum report
/// service instead of being rewritten here.
pub const FORUM_STOREFRONT_REPORT_REASON_CODES: &[&str] = &[
    "spam",
    "fraud",
    "harassment",
    "hate_or_abuse",
    "threats",
    "sexual_content",
    "violence",
    "illegal_goods",
    "counterfeit",
    "misinformation",
    "personal_data_exposure",
    "copyright",
    "impersonation",
    "manipulated_rating",
    "off_topic",
    "duplicate_content",
    "other",
];

/// True when the composer text carries something the owner can store. An empty
/// discussion document is rejected by the owner contract, so the composer keeps
/// the submit action disabled rather than sending a doomed write.
pub fn forum_storefront_composer_has_text(text: &str) -> bool {
    text.chars().any(|character| !character.is_whitespace())
}

/// Whether the storefront composer may post into this topic.
///
/// The owner accepts replies only into an open, unlocked topic (`TopicStatus::Open`
/// plus the `locked` flag, per `state_machine.rs`), and the topic detail already
/// carries both signals, so the affordance is hidden instead of failing after the
/// author pressed submit.
pub fn forum_storefront_topic_accepts_reply(status: &str, is_locked: bool) -> bool {
    !is_locked && status.eq_ignore_ascii_case("open")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn forum_topic_feed_return_related_topics_are_bounded_and_category_scoped() {
        let category = "550e8400-e29b-41d4-a716-446655440000";
        let current = "550e8400-e29b-41d4-a716-446655440001";
        let make = |n, category: &str| -> crate::model::ForumTopicListItem {
            serde_json::from_value(serde_json::json!({
                "id": format!("550e8400-e29b-41d4-a716-{n:012}"),
                "effectiveLocale": "ru", "categoryId": category, "title": format!("Topic {n}"),
                "slug": format!("topic-{n}"), "status": "published",
                "isPinned": false, "isLocked": false, "replyCount": n, "createdAt": ""
            }))
            .unwrap()
        };
        let mut current_topic = make(1, category);
        current_topic.id = current.to_owned();
        let mut items = vec![
            current_topic,
            make(2, "other"),
            make(3, category),
            make(3, category),
        ];
        items.extend((4..10).map(|n| make(n, category)));
        let rows = forum_related_topic_rows(&items, current, category);
        assert_eq!(rows.len(), 5);
        assert_eq!(rows[0].title, "Topic 3");
        assert_eq!(rows[4].title, "Topic 7");
        assert_eq!(rows[0].href, "/ru/forum/t/550e8400e29b41d4/topic-3");
        assert_eq!(rows[0].reply_count, 3);
        assert!(forum_related_topic_rows(&items, current, "not-visible").is_empty());
    }

    #[test]
    fn forum_topic_feed_return_is_independent_of_the_reply_anchor() {
        let category = "550e8400-e29b-41d4-a716-446655440000";
        let tag = "11111111-2222-7333-8444-555555555555";
        let search = "release & #notes";
        let path = format!("/ru/forum/t/550e8400e29b41d4/releases?reply={tag}");
        assert_eq!(
            forum_storefront_topic_feed_href(
                &path,
                Some(category),
                Some(tag),
                Some(search),
                Some("top")
            ),
            format!(
                "{path}&feedCategory={category}&feedTag={tag}&feedSearch=release+%26+%23notes&feedTab=top"
            )
        );
        assert_eq!(
            forum_storefront_feed_return_href(
                "/ru/forum",
                Some(category),
                Some(tag),
                Some(search),
                Some("top")
            ),
            Some(format!(
                "/ru/forum?category={category}&tag={tag}&search=release+%26+%23notes&tab=top"
            ))
        );
        assert_eq!(
            forum_storefront_feed_return_href(
                "/ru/forum",
                Some("//external"),
                Some("not-a-tag"),
                None,
                Some("unread&topic=other"),
            ),
            None
        );
    }

    #[test]
    fn forum_topic_feed_return_reopens_the_original_category_route() {
        let id = "550e8400-e29b-41d4-a716-446655440000";
        let tag = "11111111-2222-7333-8444-555555555555";
        let categories = [crate::model::ForumCategoryListItem {
            id: id.into(),
            effective_locale: "ru".into(),
            name: "Releases".into(),
            slug: "release-notes".into(),
            description: None,
            icon: None,
            color: None,
            image_url: None,
            cover_url: None,
            parent_id: None,
            topic_count: 1,
            reply_count: 1,
        }];
        assert_eq!(
            forum_storefront_discussion_return_href(
                "/ru/forum",
                &categories,
                Some(id),
                Some(tag),
                Some("R&D"),
                Some("unread"),
            ),
            format!("/ru/forum/c/release-notes?tag={tag}&search=R%26D&tab=unread")
        );
        assert_eq!(
            forum_storefront_discussion_return_href("/ru/forum", &[], None, None, None, None),
            "/ru/forum"
        );
    }

    #[test]
    fn forum_topic_feed_return_solution_link_preserves_context() {
        let href = "/ru/forum/t/550e8400e29b41d4/releases?feedTab=solved&feedSearch=notes";
        let reply = "11111111-2222-7333-8444-555555555555";
        assert_eq!(
            forum_storefront_linked_reply_href(href, reply),
            Some(format!("{href}&reply={reply}")),
        );
        assert_eq!(
            forum_storefront_linked_reply_href(href, "not-a-reply"),
            None
        );
    }

    #[test]
    fn forum_search_navigation_combines_tag_and_search_when_switching_categories() {
        let path = "/ru/forum/c/releases";
        let tag = forum_query_uuid("550e8400-e29b-41d4-a716-446655440000").unwrap();
        assert_eq!(
            forum_storefront_feed_href(path, Some(tag), Some(" R&D "), Some("solved")),
            format!("{path}?tag={tag}&search=R%26D&tab=solved")
        );
        assert_eq!(
            forum_storefront_feed_href(path, None, Some(" release notes "), None),
            format!("{path}?search=release+notes")
        );
        assert_eq!(
            forum_storefront_feed_href(path, None, None, Some("latest")),
            path
        );
        let index = "/ru/modules/forum";
        assert_eq!(
            forum_storefront_feed_href(index, Some(tag), Some(" R&D "), Some("unread")),
            format!("{index}?tag={tag}&search=R%26D&tab=unread")
        );
    }

    #[test]
    fn forum_search_navigation_reset_keeps_category_and_tag_only() {
        let category = "550e8400-e29b-41d4-a716-446655440000";
        let tag = "11111111-2222-7333-8444-555555555555";
        assert_eq!(
            forum_storefront_feed_return_href("/ru/forum", Some(category), Some(tag), None, None),
            Some(format!("/ru/forum?category={category}&tag={tag}"))
        );
    }

    #[test]
    fn forum_search_navigation_shares_a_valid_feed_tab() {
        let href = "/ru/forum/c/general?search=R%26D#feed";
        assert_eq!(
            forum_storefront_feed_tab_href(href, Some("solved")),
            "/ru/forum/c/general?search=R%26D&tab=solved#feed"
        );
        assert_eq!(forum_storefront_feed_tab_href(href, Some("latest")), href);
        assert_eq!(
            forum_storefront_feed_tab_href(href, Some("top&reply=other")),
            href
        );
    }

    #[test]
    fn forum_search_navigation_round_trips_scope_and_user_text() {
        let href = "/ru/forum/c/releases?tag=550e8400-e29b-41d4-a716-446655440000&search=old&search=stale#feed";
        assert_eq!(
            forum_storefront_search_href(href, Some("  R&D + #релиз  ")),
            "/ru/forum/c/releases?tag=550e8400-e29b-41d4-a716-446655440000&search=R%26D+%2B+%23%D1%80%D0%B5%D0%BB%D0%B8%D0%B7#feed"
        );
        assert_eq!(
            forum_storefront_search_href("/ru/forum", Some("  ")),
            "/ru/forum"
        );
        assert!(forum_storefront_search_query(&"İ".repeat(100)).is_some());
        assert!(forum_storefront_search_query(&"İ".repeat(101)).is_none());
        assert!(forum_storefront_search_query(&"🙂".repeat(200)).is_some());
        assert!(forum_storefront_search_query(&"🙂".repeat(201)).is_none());
    }

    #[test]
    fn forum_search_navigation_does_not_infer_category_for_a_searched_feed() {
        let mut selection = crate::model::ForumTopicSelection::default();
        assert!(!selection.has_explicit_filter());
        selection.search = Some("  ".into());
        assert!(!selection.has_explicit_filter());
        selection.search = Some("releases".into());
        assert!(selection.has_explicit_filter());
    }

    #[test]
    fn forum_tag_navigation_keeps_canonical_path_and_other_query_state() {
        let href = "/ru/forum/c/releases";
        let id = forum_query_uuid("550E8400-E29B-41D4-A716-446655440000").unwrap();
        assert_eq!(
            forum_storefront_tag_href(href, Some(id)),
            format!("{href}?tag={id}")
        );
        assert_eq!(forum_storefront_tag_href(href, None), href);
        assert_eq!(forum_storefront_tag_href(href, Some(Uuid::nil())), href);
        assert_eq!(
            forum_storefront_tag_href(
                &format!("{href}?tag=old&view=topics&tag=other#feed"),
                Some(id),
            ),
            format!("{href}?tag={id}&view=topics#feed")
        );
        assert!(forum_query_uuid(&format!("{id}&topic=other")).is_none());
    }

    #[test]
    fn forum_tag_navigation_card_replaces_tag_without_leaving_feed_scope() {
        let category = "550e8400-e29b-41d4-a716-446655440000";
        let tag = forum_query_uuid("11111111-2222-7333-8444-555555555555").unwrap();
        let base = forum_storefront_feed_return_href("/ru/forum", Some(category), None, None, None)
            .unwrap();
        assert_eq!(
            forum_storefront_feed_href(&base, Some(tag), Some(" R&D #релиз "), Some("solved")),
            format!(
                "/ru/forum?category={category}&tag={tag}&search=R%26D+%23%D1%80%D0%B5%D0%BB%D0%B8%D0%B7&tab=solved"
            ),
        );
        assert_eq!(
            forum_storefront_feed_href(
                &format!("/ru/forum/c/releases?tag={category}"),
                Some(tag),
                Some(" R&D "),
                Some("unread"),
            ),
            format!("/ru/forum/c/releases?tag={tag}&search=R%26D&tab=unread"),
        );
    }

    #[test]
    fn forum_tag_navigation_thread_replaces_only_the_return_tag() {
        let index = "/ru/forum";
        let category = "550e8400-e29b-41d4-a716-446655440000";
        let tag = forum_query_uuid("11111111-2222-7333-8444-555555555555").unwrap();
        let scoped = forum_storefront_feed_return_href(
            index,
            Some(category),
            Some(category),
            Some("release & notes"),
            Some("unread"),
        )
        .unwrap();
        assert_eq!(
            forum_storefront_tag_href(&scoped, Some(tag)),
            format!("{index}?category={category}&tag={tag}&search=release+%26+notes&tab=unread"),
        );
        assert_eq!(
            forum_storefront_tag_href(index, Some(tag)),
            format!("{index}?tag={tag}"),
        );
    }

    #[test]
    fn composer_gates_reply_on_topic_state() {
        assert!(forum_storefront_topic_accepts_reply("open", false));
        assert!(forum_storefront_topic_accepts_reply("OPEN", false));
        assert!(!forum_storefront_topic_accepts_reply("open", true));
        assert!(!forum_storefront_topic_accepts_reply("closed", false));
        assert!(!forum_storefront_topic_accepts_reply("archived", false));
        assert!(!forum_storefront_topic_accepts_reply("pending", false));
        assert_eq!(forum_storefront_quote_revision(Some(7)), Some(7));
        assert_eq!(forum_storefront_quote_revision(Some(0)), None);
        assert_eq!(forum_storefront_quote_revision(None), None);
        assert!(forum_storefront_composer_has_text(" a "));
        assert!(!forum_storefront_composer_has_text("   \n "));
    }

    #[test]
    fn reply_cursor_walk_separate_thread_columns_follow_visual_order() {
        assert_eq!(
            thread_reading_candidate(Some((1, 600.0)), Some((2, 50.0)), 200.0),
            Some(2)
        );
        assert_eq!(
            thread_reading_candidate(Some((1, 96.0)), Some((4, 350.0)), 97.0),
            Some(1)
        );
        assert_eq!(
            thread_reading_candidate(Some((1, 600.0)), Some((2, 300.0)), 200.0),
            Some(2)
        );
    }

    #[test]
    fn reply_cursor_walk_reading_line_matches_the_scroll_margin() {
        assert_eq!(thread_reading_line(800.0, Some(96.0)), Some(97.0));
        assert_eq!(thread_reading_line(800.0, None), Some(200.0));
        assert_eq!(thread_reading_line(75.0, Some(96.0)), Some(74.0));
        assert_eq!(thread_reading_line(0.0, Some(96.0)), None);
        assert_eq!(thread_reading_line(800.0, Some(f64::NAN)), Some(200.0));
        let tops = [96.0, 170.0, 250.0];
        assert_eq!(
            thread_post_at_offset(tops.len(), 97.0, |post| tops.get(post - 1).copied()),
            Some(1)
        );
    }

    #[test]
    fn reply_cursor_walk_reading_position_tracks_viewport_not_loaded_count() {
        let tops = [-200.0, 50.0, 400.0, 900.0];
        for (line, current) in [(-300.0, 1), (0.0, 1), (50.0, 2), (399.0, 2), (900.0, 4)] {
            assert_eq!(
                thread_post_at_offset(tops.len(), line, |post| tops.get(post - 1).copied()),
                Some(current)
            );
        }
        assert_eq!(thread_post_at_offset(0, 200.0, |_| None), None);
        assert_eq!(thread_post_at_offset(4, 200.0, |_| None), None);
        assert_eq!(thread_post_at_offset(4, 200.0, |_| Some(f64::NAN)), None);
        let mut measurements = 0;
        let position = thread_post_at_offset(10_000, 6_234.0, |post| {
            measurements += 1;
            Some(post as f64)
        });
        assert_eq!(position, Some(6_234));
        assert!(measurements <= 15);
    }

    #[test]
    fn reply_cursor_walk_validates_one_based_post_numbers_and_budget() {
        for invalid in [
            "",
            "0",
            "-1",
            "+2",
            "1.5",
            "2e3",
            "2 3",
            "4294967296",
            "999999999999999999999999",
            "٠",
            "٤٢٩٤٩٦٧٢٩٦",
            "١٫٥",
            "١٬٢٣٤",
            "١\u{200f}٢",
            "②",
            "2e٣",
        ] {
            assert_eq!(thread_post_number(invalid), None);
        }
        let opening = thread_post_number("1").unwrap();
        assert_eq!(thread_reply_index(opening), None);
        let second = thread_post_number("02").unwrap();
        assert_eq!(thread_reply_index(second), Some(0));
        let target = thread_post_number(" 32 ").unwrap();
        assert_eq!(thread_reply_index(target), Some(30));
        for localized in ["٣٢", "۳۲", "３２", " ٣2 ", "۰３۲"] {
            assert_eq!(thread_post_number(localized), Some(target));
        }
        assert_eq!(
            thread_post_number("٤٢٩٤٩٦٧٢٩٥").map(NonZeroUsize::get),
            Some(u32::MAX as usize)
        );

        let mut walk = ForumReplyCursorWalk::new(ForumReplyNavigation::Post(target));
        for index in 0..MAX_THREAD_NAVIGATION_PAGES {
            assert!(walk.request(&index.to_string()));
        }
        assert!(!walk.request("continuation"));
    }

    #[test]
    fn reply_cursor_walk_accepts_canonical_reply_links_only() {
        let id = "550e8400-e29b-41d4-a716-446655440000";
        assert_eq!(forum_query_uuid(id).unwrap().to_string(), id);
        assert!(forum_query_uuid(&id.to_uppercase()).is_some());
        assert!(forum_query_uuid("00000000-0000-0000-0000-000000000000").is_none());
        assert!(forum_query_uuid(&id.replace('-', "")).is_none());
        assert!(forum_query_uuid(&format!("{id}&extra=1")).is_none());
        let mut walk =
            ForumReplyCursorWalk::new(ForumReplyNavigation::Reply(forum_query_uuid(id).unwrap()));
        for index in 0..MAX_THREAD_NAVIGATION_PAGES {
            assert!(walk.request(&index.to_string()));
        }
        assert!(!walk.request("continuation"));
    }

    #[test]
    fn reply_cursor_walk_bounds_each_gesture_and_accepts_real_end() {
        let mut next = ForumReplyCursorWalk::new(ForumReplyNavigation::NextPage);
        assert!(next.request("first"));
        assert!(!next.request("second"));
        let mut jump = ForumReplyCursorWalk::new(ForumReplyNavigation::End);
        for i in 0..MAX_THREAD_NAVIGATION_PAGES {
            assert!(jump.request(&i.to_string()));
        }
        assert!(!jump.request("another"));
        assert!(jump.accepts_next(Some("another")));
        assert!(jump.accepts_next(None));
    }

    #[test]
    fn reply_cursor_walk_rejects_immediate_and_multistep_cycles() {
        let mut jump = ForumReplyCursorWalk::new(ForumReplyNavigation::End);
        assert!(jump.request("a"));
        assert!(!jump.accepts_next(Some("a")));
        assert!(jump.accepts_next(Some("b")));
        assert!(jump.request("b"));
        assert!(!jump.accepts_next(Some("a")));
        assert!(!jump.request("a"));
    }

    #[test]
    fn category_card_uses_the_localized_placeholder_only_for_blank_descriptions() {
        let mut item = crate::model::ForumCategoryListItem {
            id: "550e8400-e29b-41d4-a716-446655440000".into(),
            effective_locale: "ar".into(),
            name: "أدلة".into(),
            slug: "guides".into(),
            description: Some("  \n ".into()),
            icon: None,
            color: None,
            image_url: None,
            cover_url: None,
            parent_id: None,
            topic_count: 12,
            reply_count: 0,
        };
        let labels = ForumStorefrontCategoryRailLabels {
            no_description: "Описание отсутствует".into(),
        };
        let card = |item: &crate::model::ForumCategoryListItem| {
            forum_storefront_category_card_view_model(
                "/ru/forum",
                item,
                None,
                None,
                None,
                None,
                &labels,
            )
        };
        assert_eq!(card(&item).description, labels.no_description);
        item.description = Some("  وصف  ".into());
        assert_eq!(card(&item).description, "  وصف  ");
        assert_eq!(card(&item).topic_count, 12);
    }

    #[test]
    fn category_context_does_not_invent_unauthorized_breadcrumbs() {
        let item = |id: &str, parent: Option<&str>| crate::model::ForumCategoryListItem {
            id: id.into(),
            effective_locale: "en".into(),
            name: id.into(),
            slug: id.into(),
            description: None,
            icon: None,
            color: None,
            image_url: None,
            cover_url: None,
            parent_id: parent.map(str::to_owned),
            topic_count: 0,
            reply_count: 0,
        };
        let categories = [
            item("leaf", Some("branch")),
            item("root", Some("hidden")),
            item("branch", Some("root")),
        ];
        let (ancestors, children) = category_context(&categories, "branch");
        assert_eq!(
            ancestors
                .iter()
                .map(|category| category.id.as_str())
                .collect::<Vec<_>>(),
            ["root"]
        );
        assert_eq!(
            children
                .iter()
                .map(|category| category.id.as_str())
                .collect::<Vec<_>>(),
            ["leaf"]
        );
        assert!(category_context(&categories, "hidden").0.is_empty());
        let cycle = [item("a", Some("b")), item("b", Some("a"))];
        assert_eq!(category_context(&cycle, "a").0.len(), 1);
        assert!(category_context(&cycle, "a").1.is_empty());
    }

    #[test]
    fn builds_canonical_category_and_topic_hrefs() {
        assert_eq!(
            category_href("en-us", "General Discussion").as_deref(),
            Some("/en-US/forum/c/general-discussion")
        );
        assert_eq!(
            topic_href(
                "12345678-9abc-4def-8123-456789abcdef",
                "en-us",
                "Welcome Thread"
            )
            .as_deref(),
            Some("/en-US/forum/t/123456789abc4def/welcome-thread")
        );
    }

    #[test]
    fn canonical_hrefs_fail_closed_for_invalid_identity_locale_or_slug() {
        assert_eq!(category_href("invalid_locale!", "general"), None);
        assert_eq!(category_href("en", "---"), None);
        assert_eq!(topic_href("topic-1", "en", "welcome"), None);
        assert_eq!(
            topic_href("12345678-9abc-4def-8123-456789abcdef", "en", "---"),
            None
        );
    }

    #[test]
    fn maps_topic_status_to_stable_badge_class_keys() {
        assert_eq!(topic_status_class("PUBLISHED"), "success");
        assert_eq!(topic_status_class("pending"), "warning");
        assert_eq!(topic_status_class("closed"), "muted");
        assert_eq!(topic_status_class("unknown"), "default");
    }

    #[test]
    fn builds_storefront_copy_and_class_policies_without_framework_state() {
        assert_eq!(
            forum_storefront_count_label("{count} threads", 12_u64),
            "12 threads"
        );
        assert_eq!(
            forum_storefront_slug_label("slug: {slug}", "welcome"),
            "slug: welcome"
        );
        assert!(forum_storefront_category_card_class(true).contains("border-primary/40"));
        assert!(forum_storefront_topic_card_class(false, false).contains("hover:shadow-sm"));
        assert!(forum_storefront_topic_card_class(false, true).contains("border-sky-500/40"));
        assert_eq!(forum_storefront_accent_class(Some("#0ea5e9")), "bg-sky-500");
        assert!(forum_storefront_accent_class(Some(" ")).contains("from-sky-500"));
        assert!(forum_storefront_status_badge_class("success").contains("emerald"));
        assert!(forum_storefront_status_badge_class("warning").contains("amber"));
        assert!(forum_storefront_status_badge_class("muted").contains("bg-muted"));
        assert!(forum_storefront_status_badge_class("default").contains("border-border"));
        assert!(forum_storefront_unread_badge_class().contains("sky"));
    }

    #[test]
    fn rejects_persisted_css_declaration_injection() {
        let class =
            forum_storefront_accent_class(Some("#fff;background:url(https://attacker.invalid/x)"));
        assert!(class.contains("from-sky-500"));
    }
}

/// A composer quote. `revision_id` pins the exact quoted source revision when the
/// caller already knows it; `None` keeps the quote as quoted text only, because
/// the owner contract rejects a fabricated revision.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ComposerQuote {
    pub target_kind: String,
    pub target_id: String,
    pub revision_id: Option<i64>,
    pub author_handle: Option<String>,
    pub snippet: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub enum ComposerMode {
    #[default]
    Reply,
    Topic,
}

#[derive(Clone, Debug, Default)]
pub struct ComposerState {
    pub is_open: bool,
    pub is_minimized: bool,
    pub mode: ComposerMode,
    pub topic_id: Option<String>,
    pub topic_title: Option<String>,
    pub category_id: Option<String>,
    pub parent_reply_id: Option<String>,
    pub title: String,
    pub tag_text: String,
    pub content: String,
    pub quotes: Vec<ComposerQuote>,
    pub is_submitting: bool,
    pub error: Option<String>,
    drafts: std::collections::HashMap<ComposerTarget, ComposerDraft>,
    editor_generation: Uuid,
}

#[derive(Clone, Debug, Hash, PartialEq, Eq)]
enum ComposerTarget {
    Reply(String, Option<String>),
    Topic(Option<String>),
}

#[derive(Clone, Debug, Default)]
struct ComposerDraft {
    title: String,
    tag_text: String,
    content: String,
    quotes: Vec<ComposerQuote>,
}

pub(crate) enum ComposerSubmission {
    Topic(CreateStorefrontForumTopicDraft),
    Reply(CreateStorefrontForumReplyDraft),
}

impl ComposerState {
    fn invalidate_quote_lookups(&mut self) {
        self.editor_generation = Uuid::new_v4();
    }

    /// Bind the lookup to the current editor before awaiting transport.
    pub(crate) fn begin_reply_quote(
        &mut self,
        topic_id: String,
        topic_title: String,
    ) -> Option<Uuid> {
        if self.is_submitting {
            return None;
        }
        if !self.is_open {
            self.open_reply(topic_id, topic_title, None);
        }
        Some(self.editor_generation)
    }

    /// A closed, switched, reset or submitted editor cannot consume an old quote.
    pub(crate) fn finish_reply_quote(
        &mut self,
        generation: Uuid,
        quote: ComposerQuote,
        text: String,
    ) {
        if self.is_open && !self.is_submitting && self.editor_generation == generation {
            self.append_quote(quote, Some(text));
        }
    }

    fn target(&self) -> ComposerTarget {
        match self.mode {
            ComposerMode::Reply => ComposerTarget::Reply(
                self.topic_id.clone().unwrap_or_default(),
                self.parent_reply_id.clone(),
            ),
            ComposerMode::Topic => ComposerTarget::Topic(self.category_id.clone()),
        }
    }

    fn save_draft(&mut self) {
        self.drafts.insert(
            self.target(),
            ComposerDraft {
                title: self.title.clone(),
                tag_text: self.tag_text.clone(),
                content: self.content.clone(),
                quotes: self.quotes.clone(),
            },
        );
    }

    fn restore_draft(&mut self) {
        let draft = self.drafts.remove(&self.target()).unwrap_or_default();
        self.title = draft.title;
        self.tag_text = draft.tag_text;
        self.content = draft.content;
        self.quotes = draft.quotes;
        self.error = None;
    }

    pub fn select_category(&mut self, category_id: Option<String>) {
        if self.is_submitting || self.category_id == category_id {
            return;
        }
        self.invalidate_quote_lookups();
        let previous = self.target();
        self.save_draft();
        self.category_id = category_id;
        if self.drafts.contains_key(&self.target()) {
            self.restore_draft();
        } else {
            // Selecting an empty destination moves the current editor instead
            // of clearing text typed before choosing a posting category.
            self.drafts.remove(&previous);
            self.error = None;
        }
    }

    pub(crate) fn set_tag_text(&mut self, value: String) {
        if self.is_open && !self.is_submitting && self.mode == ComposerMode::Topic {
            self.tag_text = value;
        }
    }

    pub(crate) fn begin_submission(&mut self, locale: String) -> Option<ComposerSubmission> {
        if !self.can_submit() {
            return None;
        }
        let quotes = self.transport_quotes();
        let body_text = self.content.clone();
        let submission = match self.mode {
            ComposerMode::Topic => ComposerSubmission::Topic(CreateStorefrontForumTopicDraft {
                category_id: self.category_id.clone().unwrap_or_default(),
                title: self.title.trim().to_string(),
                tags: self
                    .tag_text
                    .split([',', '،'])
                    .map(str::trim)
                    .filter(|tag| !tag.is_empty())
                    .map(str::to_owned)
                    .collect(),
                body_text,
                locale,
                quotes,
            }),
            ComposerMode::Reply => ComposerSubmission::Reply(CreateStorefrontForumReplyDraft {
                topic_id: self.topic_id.clone().unwrap_or_default(),
                parent_reply_id: self.parent_reply_id.clone(),
                body_text,
                locale,
                quotes,
            }),
        };
        self.invalidate_quote_lookups();
        self.is_submitting = true;
        self.error = None;
        Some(submission)
    }

    pub fn fail_submission(&mut self, error: String) {
        self.is_submitting = false;
        self.error = Some(error);
    }

    pub fn open_reply(
        &mut self,
        topic_id: String,
        topic_title: String,
        parent_reply_id: Option<String>,
    ) {
        if self.is_submitting {
            return;
        }
        self.invalidate_quote_lookups();
        self.save_draft();
        self.mode = ComposerMode::Reply;
        self.category_id = None;
        self.topic_id = Some(topic_id);
        self.topic_title = Some(topic_title);
        self.parent_reply_id = parent_reply_id;
        self.restore_draft();
        self.is_open = true;
        self.is_minimized = false;
    }

    pub fn open_topic(&mut self, category_id: Option<String>) {
        if self.is_submitting {
            return;
        }
        self.invalidate_quote_lookups();
        self.save_draft();
        self.mode = ComposerMode::Topic;
        self.topic_id = None;
        self.topic_title = None;
        self.category_id = category_id;
        self.parent_reply_id = None;
        self.restore_draft();
        self.is_open = true;
        self.is_minimized = false;
    }

    pub fn close(&mut self) {
        if self.is_submitting {
            return;
        }
        self.invalidate_quote_lookups();
        self.is_open = false;
        self.is_minimized = false;
    }

    pub fn minimize(&mut self) {
        if self.is_submitting {
            return;
        }
        self.is_minimized = true;
    }

    pub fn expand(&mut self) {
        self.is_minimized = false;
    }

    pub fn append_quote(&mut self, quote: ComposerQuote, quote_text: Option<String>) {
        if self.is_submitting {
            return;
        }
        // A text-only fallback is not a relation and cannot reserve the target
        // or suppress a later verified revision of that same post.
        if forum_storefront_quote_revision(quote.revision_id).is_some()
            && !self.quotes.iter().any(|q| {
                q.target_id == quote.target_id
                    && q.target_kind == quote.target_kind
                    && q.revision_id == quote.revision_id
            })
        {
            self.quotes.push(quote.clone());
        }

        if let Some(text) = quote_text {
            let quote_header = match &quote.author_handle {
                Some(handle) => format!("> @{handle}:\n"),
                None => "> Quote:\n".to_string(),
            };
            let quoted_lines = text
                .lines()
                .map(|l| format!("> {l}"))
                .collect::<Vec<_>>()
                .join("\n");
            let quote_block = format!("{quote_header}{quoted_lines}\n\n");
            self.content.push_str(&quote_block);
        }

        self.is_open = true;
        self.is_minimized = false;
    }

    pub fn remove_quote(&mut self, index: usize) {
        if !self.is_submitting && index < self.quotes.len() {
            self.quotes.remove(index);
        }
    }

    pub fn reset(&mut self) {
        self.invalidate_quote_lookups();
        self.drafts.remove(&self.target());
        self.title.clear();
        self.tag_text.clear();
        self.content.clear();
        self.quotes.clear();
        self.error = None;
        self.is_submitting = false;
        self.is_open = false;
        self.is_minimized = false;
    }

    /// Whether the owner contract can accept the current draft.
    ///
    /// A topic needs a title and a category and a reply needs its topic. The owner
    /// rejects an empty discussion document, so the submit action stays disabled
    /// instead of sending a doomed write.
    pub fn can_submit(&self) -> bool {
        if self.is_submitting || !forum_storefront_composer_has_text(self.content.as_str()) {
            return false;
        }
        match self.mode {
            ComposerMode::Topic => {
                !self.title.trim().is_empty()
                    && self
                        .category_id
                        .as_deref()
                        .is_some_and(|category_id| !category_id.trim().is_empty())
            }
            ComposerMode::Reply => self
                .topic_id
                .as_deref()
                .is_some_and(|topic_id| !topic_id.trim().is_empty()),
        }
    }

    /// Quotes that may be sent as owner relations, i.e. only the ones pinned to a
    /// positive source revision. Unpinned quotes stay in the post body as text.
    pub(crate) fn transport_quotes(&self) -> Vec<StorefrontForumComposerQuote> {
        self.quotes
            .iter()
            .filter_map(|quote| {
                forum_storefront_quote_revision(quote.revision_id).map(|revision_id| {
                    StorefrontForumComposerQuote {
                        target_kind: quote.target_kind.clone(),
                        target_id: quote.target_id.clone(),
                        revision_id,
                    }
                })
            })
            .collect()
    }
}

#[cfg(test)]
mod composer_tests {
    use super::*;

    fn quote() -> ComposerQuote {
        ComposerQuote {
            target_kind: "REPLY".into(),
            target_id: "quoted".into(),
            revision_id: Some(7),
            snippet: Some("quoted text".into()),
            ..Default::default()
        }
    }

    #[test]
    fn saved_quote_preview_never_substitutes_a_new_revision_or_locale() {
        let reference = StorefrontForumSavedQuoteReference {
            target_kind: "reply".into(),
            target_id: "00000000-0000-0000-0000-000000000001".into(),
            revision_id: "7".into(),
            locale: "de".into(),
        };
        let document = rustok_api::RichTextDocument::single_paragraph("historical");
        let mut snapshot = StorefrontForumQuoteContent {
            target_kind: "reply".into(),
            target_id: reference.target_id.clone(),
            revision_id: "7".into(),
            snapshot_id: "11".into(),
            locale: "de".into(),
            title: None,
            content: serde_json::to_string(&document).unwrap(),
            content_html: "<p>historical</p>".into(),
            content_plain_text: "historical".into(),
        };
        assert_eq!(
            verified_saved_quote_view(&reference, &snapshot)
                .unwrap()
                .document,
            document
        );
        snapshot.revision_id = "8".into();
        assert!(verified_saved_quote_view(&reference, &snapshot).is_none());
        snapshot.revision_id = "7".into();
        snapshot.locale = "en".into();
        assert!(verified_saved_quote_view(&reference, &snapshot).is_none());
        snapshot.locale = "de".into();
        snapshot.content = "invalid JSON".into();
        assert!(verified_saved_quote_view(&reference, &snapshot).is_none());
    }

    #[test]
    fn reply_quote_pins_only_the_matching_rendered_snapshot() {
        let rendered = rustok_api::RichTextDocument::single_paragraph("quoted text");
        let mut snapshot = StorefrontForumQuoteContent {
            target_kind: "reply".into(),
            target_id: "quoted".into(),
            revision_id: "7".into(),
            snapshot_id: "11".into(),
            locale: "en".into(),
            title: None,
            content: serde_json::to_string(&rendered).unwrap(),
            content_html: "<p>quoted text</p>".into(),
            content_plain_text: "quoted text".into(),
        };
        assert_eq!(
            verified_reply_quote_revision("quoted", "en", 7, "quoted  text", &rendered, &snapshot),
            Some(7)
        );
        assert_eq!(
            verified_reply_quote_revision("quoted", "ru", 7, "quoted text", &rendered, &snapshot),
            None
        );
        assert_eq!(
            verified_reply_quote_revision("other", "en", 7, "quoted text", &rendered, &snapshot),
            None
        );
        assert_eq!(
            verified_reply_quote_revision("quoted", "en", 8, "quoted text", &rendered, &snapshot),
            None
        );
        assert_eq!(
            verified_reply_quote_revision("quoted", "en", 7, "quoted", &rendered, &snapshot),
            None
        );
        snapshot.content = serde_json::to_string(&rustok_api::RichTextDocument::single_paragraph(
            "different document",
        ))
        .unwrap();
        assert_eq!(
            verified_reply_quote_revision("quoted", "en", 7, "quoted text", &rendered, &snapshot),
            None
        );
        snapshot.content = serde_json::to_string(&rendered).unwrap();
        snapshot.content_plain_text = "edited text".into();
        assert_eq!(
            verified_reply_quote_revision("quoted", "en", 7, "quoted text", &rendered, &snapshot),
            None
        );
    }

    #[test]
    fn quote_relations_deduplicate_exact_revision_not_post_identity() {
        let mut state = ComposerState::default();
        let mut fallback = quote();
        fallback.revision_id = None;
        state.append_quote(fallback, Some("text only".into()));
        assert!(state.quotes.is_empty());
        state.append_quote(quote(), None);
        state.append_quote(quote(), None);
        let mut later = quote();
        later.revision_id = Some(8);
        state.append_quote(later, None);
        assert_eq!(
            state
                .transport_quotes()
                .iter()
                .map(|q| q.revision_id)
                .collect::<Vec<_>>(),
            vec![7, 8]
        );
        assert!(state.content.contains("text only"));
    }

    #[test]
    fn delayed_reply_quote_cannot_reopen_or_mutate_a_replaced_editor() {
        let mut state = ComposerState::default();
        let generation = state.begin_reply_quote("a".into(), "A".into()).unwrap();
        state.close();
        state.finish_reply_quote(generation, quote(), "late".into());
        assert!(!state.is_open);
        assert!(state.quotes.is_empty());
        state.open_reply("a".into(), "A".into(), None);
        state.finish_reply_quote(generation, quote(), "late".into());
        assert!(state.quotes.is_empty());

        let generation = state.begin_reply_quote("a".into(), "A".into()).unwrap();
        state.open_topic(Some("category".into()));
        state.finish_reply_quote(generation, quote(), "late".into());
        assert!(state.quotes.is_empty());
        let generation = state.begin_reply_quote("a".into(), "A".into()).unwrap();
        assert_eq!(state.mode, ComposerMode::Topic);
        state.finish_reply_quote(generation, quote(), "verified".into());
        assert_eq!(state.quotes, vec![quote()]);
        assert!(state.content.contains("verified"));
    }

    #[test]
    fn quote_lookup_identity_changes_when_the_editor_is_invalidated() {
        let mut state = ComposerState::default();
        let first = state
            .begin_reply_quote("topic-a".into(), "Topic A".into())
            .expect("first quote lookup");
        state.close();
        let second = state
            .begin_reply_quote("topic-a".into(), "Topic A".into())
            .expect("lookup in the reopened editor");

        assert_ne!(first, second);
    }

    #[test]
    fn switching_topic_and_mode_restores_each_draft_without_moving_text() {
        let mut state = ComposerState::default();
        state.open_reply("a".into(), "A".into(), None);
        state.content = "reply A".into();
        state.quotes.push(quote());
        state.open_reply("b".into(), "B".into(), None);
        assert!(state.content.is_empty());
        assert!(state.quotes.is_empty());
        state.content = "reply B".into();
        state.open_topic(Some("category".into()));
        assert!(state.content.is_empty());
        state.title = "New topic".into();
        state.content = "topic body".into();
        state.open_reply("a".into(), "A".into(), None);
        assert_eq!(state.content, "reply A");
        assert_eq!(state.quotes, vec![quote()]);
        state.open_reply("b".into(), "B".into(), None);
        assert_eq!(state.content, "reply B");
        state.open_topic(Some("category".into()));
        assert_eq!(state.title, "New topic");
        assert_eq!(state.content, "topic body");
    }

    #[test]
    fn reply_parent_and_category_are_part_of_the_draft_target() {
        let mut state = ComposerState::default();
        state.open_reply("a".into(), "A".into(), Some("parent-a".into()));
        state.content = "answer to parent A".into();
        state.open_reply("a".into(), "A".into(), Some("parent-b".into()));
        assert!(state.content.is_empty());
        state.open_reply("a".into(), "A".into(), Some("parent-a".into()));
        assert_eq!(state.content, "answer to parent A");
        state.open_topic(Some("category-a".into()));
        state.title = "A".into();
        state.content = "category A draft".into();
        state.open_topic(Some("category-b".into()));
        assert!(state.content.is_empty());
        state.title = "B".into();
        state.content = "category B draft".into();
        state.select_category(Some("category-a".into()));
        assert_eq!(state.content, "category A draft");
        assert_eq!(state.title, "A");
        state.select_category(Some("category-b".into()));
        assert_eq!(state.content, "category B draft");
    }

    #[test]
    fn submission_freezes_target_and_quotes_and_failure_preserves_the_draft() {
        let mut state = ComposerState::default();
        state.open_reply("a".into(), "A".into(), Some("parent".into()));
        state.content = "pending reply".into();
        state.quotes.push(quote());
        let Some(ComposerSubmission::Reply(request)) = state.begin_submission("ru".into()) else {
            panic!("a complete reply must produce its transport command");
        };
        assert_eq!(request.topic_id, "a");
        assert_eq!(request.parent_reply_id.as_deref(), Some("parent"));
        assert_eq!(request.body_text, "pending reply");
        assert_eq!(request.locale, "ru");
        assert_eq!(request.quotes[0].revision_id, 7);
        assert!(state.begin_submission("en".into()).is_none());
        state.close();
        state.minimize();
        assert!(state.is_open);
        assert!(!state.is_minimized);
        state.open_reply("b".into(), "B".into(), None);
        state.open_topic(Some("other".into()));
        state.select_category(Some("other".into()));
        state.append_quote(quote(), Some("late quote".into()));
        state.remove_quote(0);
        assert_eq!(state.topic_id.as_deref(), Some("a"));
        assert_eq!(state.content, "pending reply");
        assert_eq!(state.quotes, vec![quote()]);
        assert!(state.is_open);
        state.fail_submission("temporary failure".into());
        assert!(!state.is_submitting);
        assert!(state.is_open);
        assert!(!state.is_minimized);
        assert_eq!(state.content, "pending reply");
        state.open_reply("a".into(), "A".into(), Some("parent".into()));
        assert_eq!(state.content, "pending reply");
        assert!(state.begin_submission("ru".into()).is_some());
    }

    #[test]
    fn success_discards_only_the_submitted_draft_and_does_not_resurrect_it() {
        let mut state = ComposerState::default();
        state.open_reply("b".into(), "B".into(), None);
        state.content = "keep B".into();
        state.open_reply("a".into(), "A".into(), None);
        state.content = "send A".into();
        assert!(state.begin_submission("en".into()).is_some());
        state.reset();
        state.open_reply("b".into(), "B".into(), None);
        assert_eq!(state.content, "keep B");
        state.open_reply("a".into(), "A".into(), None);
        assert!(state.content.is_empty());
    }

    #[test]
    fn choosing_an_empty_category_moves_the_current_text_without_erasing_it() {
        let mut state = ComposerState::default();
        state.open_topic(None);
        state.title = "draft title".into();
        state.content = "typed before selecting a category".into();
        state.select_category(Some("category".into()));
        assert_eq!(state.content, "typed before selecting a category");
        assert_eq!(state.title, "draft title");
        assert!(state.begin_submission("en".into()).is_some());
    }

    #[test]
    fn topic_tags_follow_the_draft_and_freeze_with_submission() {
        let mut state = ComposerState::default();
        state.open_topic(None);
        state.title = "New topic".into();
        state.content = "Draft body".into();
        state.set_tag_text(" Rust, , release notes ، مراجعة ".into());
        state.select_category(Some("releases".into()));
        state.open_topic(Some("other".into()));
        assert!(state.tag_text.is_empty());
        state.set_tag_text("other".into());
        state.select_category(Some("releases".into()));
        let Some(ComposerSubmission::Topic(draft)) = state.begin_submission("en".into()) else {
            panic!("a complete topic should produce a create command");
        };
        assert_eq!(draft.tags, ["Rust", "release notes", "مراجعة"]);
        state.set_tag_text("late edit".into());
        state.fail_submission("temporary failure".into());
        assert_eq!(state.tag_text, " Rust, , release notes ، مراجعة ");
        state.reset();
        state.open_reply("topic".into(), "Topic".into(), None);
        state.set_tag_text("wrong mode".into());
        assert!(state.tag_text.is_empty());
        state.open_topic(Some("other".into()));
        assert_eq!(state.tag_text, "other");
        state.open_topic(Some("releases".into()));
        assert!(state.tag_text.is_empty());
    }

    #[test]
    fn incomplete_drafts_do_not_start_a_write() {
        let mut state = ComposerState::default();
        assert!(state.begin_submission("en".into()).is_none());
        state.open_topic(None);
        state.content = "body".into();
        state.title = "title".into();
        assert!(state.begin_submission("en".into()).is_none());
        state.select_category(Some("category".into()));
        state.content = "body".into();
        state.title = "title".into();
        assert!(matches!(
            state.begin_submission("en".into()),
            Some(ComposerSubmission::Topic(_))
        ));
    }
}

/// Feed controls project one owner selection; they never transform loaded rows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ForumTopicFeedMode {
    Latest,
    Top,
    Unread,
    Solved,
}

impl ForumTopicFeedMode {
    pub fn from_query(value: &str) -> Option<Self> {
        match value {
            "latest" => Some(Self::Latest),
            "top" => Some(Self::Top),
            "solved" => Some(Self::Solved),
            "unread" => Some(Self::Unread),
            _ => None,
        }
    }

    pub fn query_value(self) -> Option<&'static str> {
        match self {
            Self::Latest => None,
            Self::Top => Some("top"),
            Self::Solved => Some("solved"),
            Self::Unread => Some("unread"),
        }
    }
}

impl crate::model::ForumTopicSelection {
    pub(crate) fn has_explicit_filter(&self) -> bool {
        if self.mode() != ForumTopicFeedMode::Latest {
            return true;
        }
        self.tag_id.is_some() || self.search.as_deref().is_some_and(|s| !s.trim().is_empty())
    }

    pub fn mode(&self) -> ForumTopicFeedMode {
        if self.unread_only {
            ForumTopicFeedMode::Unread
        } else if self.solved_only {
            ForumTopicFeedMode::Solved
        } else if self.order == crate::model::ForumTopicFeedOrder::Top {
            ForumTopicFeedMode::Top
        } else {
            ForumTopicFeedMode::Latest
        }
    }

    pub fn set_mode(&mut self, mode: ForumTopicFeedMode) {
        self.order = if mode == ForumTopicFeedMode::Top {
            crate::model::ForumTopicFeedOrder::Top
        } else {
            crate::model::ForumTopicFeedOrder::Latest
        };
        self.solved_only = mode == ForumTopicFeedMode::Solved;
        self.unread_only = mode == ForumTopicFeedMode::Unread;
    }
}

#[cfg(test)]
mod feed_selection_tests {
    use super::ForumTopicFeedMode;
    use crate::model::{ForumTopicFeedOrder, ForumTopicSelection};

    #[test]
    fn every_tab_resets_previous_predicates_and_preserves_search() {
        let mut selection = ForumTopicSelection {
            search: Some("older page match".into()),
            ..Default::default()
        };
        for mode in [
            ForumTopicFeedMode::Solved,
            ForumTopicFeedMode::Top,
            ForumTopicFeedMode::Unread,
            ForumTopicFeedMode::Latest,
        ] {
            selection.set_mode(mode);
            assert_eq!(selection.mode(), mode);
            assert_eq!(selection.search.as_deref(), Some("older page match"));
            assert_eq!(selection.unread_only, mode == ForumTopicFeedMode::Unread);
            assert_eq!(selection.solved_only, mode == ForumTopicFeedMode::Solved);
            assert_eq!(
                selection.order == ForumTopicFeedOrder::Top,
                mode == ForumTopicFeedMode::Top
            );
        }
    }
}
