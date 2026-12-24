#!/usr/bin/env node

// Guards the reply-anchor route contract: the forum module authors `?reply=<uuid>` links, the Next.js
// and both web storefronts consume them and serve the owner's canonical topic route prefix. See
// DECISIONS/2026-10-11-forum-reply-anchor-route-contract.md.

import { existsSync, readFileSync } from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";

const scriptDir = path.dirname(fileURLToPath(import.meta.url));
const repoRoot = process.env.RUSTOK_VERIFY_REPO_ROOT
  ? path.resolve(process.env.RUSTOK_VERIFY_REPO_ROOT)
  : path.resolve(scriptDir, "../..");
const failures = [];

const paths = {
  routeOwner: "crates/modules/rustok-forum/src/services/topic_route.rs",
  notificationSource: "crates/modules/rustok-forum/src/notification_source.rs",
  searchProjection: "crates/modules/rustok-forum/src/search_projection.rs",
  routeReader: "crates/modules/rustok-forum/src/seo_targets.rs",
  native: "crates/modules/rustok-forum/storefront/src/ui/leptos.rs",
  nativeTopicRoute: "apps/storefront/src/forum_topic_route.rs",
  paging: "apps/next-frontend/packages/rustok-forum/src/components/thread-navigation.ts",
  anchor: "apps/next-frontend/packages/rustok-forum/src/components/reply-anchor.ts",
  section: "apps/next-frontend/packages/rustok-forum/src/components/forum-section.tsx",
  threadPanel: "apps/next-frontend/packages/rustok-forum/src/components/thread-panel.tsx",
  detail: "apps/next-frontend/packages/rustok-forum/src/components/topic-detail-view.tsx",
  feed: "apps/next-frontend/packages/rustok-forum/src/components/topic-feed.tsx",
  sectionPage: "apps/next-frontend/src/features/section-home/forum-index.tsx",
  topicPage: "apps/next-frontend/src/app/[locale]/forum/t/[...slug]/page.tsx",
  staleTopicPage: "apps/next-frontend/src/app/[locale]/modules/forum/t/[...slug]/page.tsx",
  decision: "DECISIONS/2026-10-11-forum-reply-anchor-route-contract.md",
};

function read(relativePath) {
  const absolutePath = path.join(repoRoot, relativePath);
  if (!existsSync(absolutePath)) {
    failures.push(`${relativePath}: expected file is missing`);
    return "";
  }
  return readFileSync(absolutePath, "utf8");
}

function requireText(content, marker, label) {
  if (!content.includes(marker)) failures.push(`${label}: missing ${marker}`);
}

function forbidText(content, marker, label) {
  if (content.includes(marker)) failures.push(`${label}: forbidden ${marker}`);
}

// Producers: the anchor is authored by the owner, on the canonical route each host serves.
requireText(
  read(paths.routeOwner),
  'format!("/{locale}/forum/t/{short_id}/{slug}")',
  "owner topic route builder"
);
requireText(
  read(paths.notificationSource),
  '"/modules/forum?category={}&topic={}&reply={}"',
  "reply notification target route"
);
requireText(
  read(paths.searchProjection),
  'format!("{topic_route}?reply={reply_id}")',
  "reply search document route"
);

// An anchor selects a post to present; it must never change which topic a route resolves to.
const routeReader = read(paths.routeReader);
requireText(routeReader, '"topic" => topic_id = Uuid::parse_str', "canonical route reader stays topic-scoped");
forbidText(routeReader, '"reply" =>', "canonical route reader must not resolve a topic from an anchor");

// Consumers: the id is untrusted URL input, the walk is bounded, and a miss is reported.
const anchor = read(paths.anchor);
requireText(anchor, "FORUM_REPLY_ID_PATTERN", "anchor helper validates the reply id");
requireText(anchor, '[data-forum-post][data-target-kind="REPLY"]', "anchor helper resolves rendered posts");
requireText(read(paths.paging), "MAX_THREAD_NAVIGATION_PAGES", "anchor paging is bounded");
const native = read(paths.native);
requireText(native, 'read_route_query_value(&route_context, "reply")', "native thread consumes the reply anchor");
requireText(native, "ForumReplyNavigation::Reply", "native thread uses its existing cursor navigation");
requireText(native, "continueToReply", "native thread can resume the reply walk");
requireText(native, "forum_storefront_feed_return_href", "native topic can return to the scoped feed");
requireText(read(paths.nativeTopicRoute), "forum_storefront_topic_feed_href", "native redirect retains feed return context");

const section = read(paths.section);
requireText(section, "initialReplyId", "forum section consumes the reply anchor");
requireText(section, "loadThreadReplyPages", "forum section uses the shared bounded reply walk");

const threadPanel = read(paths.threadPanel);
requireText(threadPanel, "focusForumReplyPost", "thread panel scrolls to the linked post");
requireText(threadPanel, "focusReplyMissing", "thread panel reports an unreachable linked post");

const detail = read(paths.detail);
requireText(detail, "focusForumReplyPost", "topic view scrolls to the linked post");
requireText(detail, "linkedPostUnavailable", "topic view reports an unreachable linked post after exhaustion");
requireText(detail, "continueToLinkedPost", "topic view can resume the reply walk");

// Both storefronts display the owner flag only on replies they actually receive.
const nextApi = read("apps/next-frontend/packages/rustok-forum/src/api/forum.ts");
requireText(nextApi, "contentPlainText status parentReplyId isSolution createdAt", "Next.js reply flag selection");
const rustAdapter = read("crates/modules/rustok-forum/storefront/src/transport/graphql_adapter.rs");
requireText(rustAdapter, "contentPlainText status parentReplyId isSolution createdAt", "Leptos GraphQL reply flag selection");
const nativeAdapter = read("crates/modules/rustok-forum/storefront/src/transport/native_server_adapter.rs");
requireText(nativeAdapter, "is_solution: value.is_solution", "native reply flag mapping");
requireText(native, "let reply_is_solution = reply.is_solution;", "native badge retains the owner flag");
requireText(native, "None => reply_is_solution,", "native badge falls back to the owner flag before a write");
requireText(native, "Some(solution) => solution.as_deref() == Some(badge_id.as_str()),", "native badge reflects a confirmed change");
requireText(native, 'format!("#{number} · {outline_accepted_answer}")', "native outline labels the loaded solution");
requireText(detail, "forum('replies'), forum('acceptedAnswer')", "Next.js outline uses the localized solution label");
requireText(threadPanel, "<AcceptedAnswerBadge accepted={reply.isSolution}", "preview shows the accepted reply");
requireText(detail, "<AcceptedAnswerBadge accepted={reply.isSolution}", "full thread shows the accepted reply");
requireText(nextApi, "replyCount solutionReplyId canManageSolution createdAt updatedAt", "Next.js reads the solution pointer and capability");
requireText(rustAdapter, "replyCount solutionReplyId canManageSolution createdAt updatedAt", "Leptos GraphQL reads the solution pointer and capability");
requireText(nativeAdapter, "solution_reply_id: value.solution_reply_id.map", "native topic solution pointer mapping");
requireText(native, "forum_query_uuid(topic.solution_reply_id.as_deref()?)", "native shortcut uses the validated topic solution");
requireText(native, "forum_storefront_linked_reply_href(&scoped, &id.to_string())", "native shortcut keeps the topic return filters");
const solution = read("apps/next-frontend/packages/rustok-forum/src/components/topic-solution-link.tsx");
requireText(solution, "forumTopicFeedHref(solutionRoute, feedContext)", "Next.js solution shortcut keeps the return filters");
requireText(solution, "reply.id === solutionId", "a loaded solution keeps its in-page anchor");
requireText(detail, "<TopicSolutionLink topic={{ ...topic, solutionReplyId }} replies={visibleReplies}", "full thread uses the shared solution shortcut with the current solution");
requireText(threadPanel, "<TopicSolutionLink topic={topic} replies={replies} feedContext={feedContext}", "preview uses the shared solution shortcut");
requireText(section, "feedContext={{ category: selectedCategoryId, tag: tagId, search: normalizedSearchQuery, tab: activeTab }}", "preview passes the current feed filters");
requireText(native, "let scoped = forum_storefront_topic_feed_href(&base, category, tag, search, tab)", "Leptos solution shortcut uses the active or originating filters");
const badge = read("apps/next-frontend/packages/rustok-forum/src/components/accepted-answer-badge.tsx");
requireText(badge, "if (!accepted) return null", "regular replies have no badge");

const feed = read(paths.feed);
requireText(feed, "forumTopicHref(topic)", "topic feed uses the canonical owner locale and route");
requireText(feed, "forumTopicFeedHref(topicRoute, feedContext)", "topic feed preserves the return filters");
const categoryRoute = read("apps/next-frontend/packages/rustok-forum/src/components/category-route.ts");
requireText(categoryRoute, "/${effectiveLocale}/forum/t/${shortId}/${slug}", "shared topic URL uses owner locale, short identity and slug");
forbidText(feed, "/forum/t/${topic.id}", "new topic feed links must not use the UUID compatibility route");
forbidText(feed, "modules/forum/t/", "topic feed must not link a prefix the owner does not publish");

const sectionPage = read(paths.sectionPage);
requireText(sectionPage, "resolvedSearchParams.reply", "section route reads the reply anchor");

const topicPage = read(paths.topicPage);
requireText(topicPage, "slugParts.length === 2", "topic route requires exact owner segments");
requireText(topicPage, "slugParts.length === 1", "UUID compatibility route requires one segment");
forbidText(topicPage, "slugParts.length >= 2", "topic route must reject extra path segments");
requireText(topicPage, "query.reply", "topic route reads the reply anchor");
requireText(topicPage, "initialRepliesCursor", "topic route hands the reply cursor to the view");
requireText(topicPage, "encodeURIComponent(replyParam)", "canonical redirect preserves the anchor");
requireText(topicPage, "forumTopicFeedHref(target, feedContext)", "canonical redirect preserves independent feed return context");
requireText(topicPage, "forumFeedReturnHref(indexHref, feedContext)", "standalone topic returns to the scoped feed");
if (existsSync(path.join(repoRoot, paths.staleTopicPage))) {
  failures.push(`${paths.staleTopicPage}: a second live mount for one canonical topic route is forbidden`);
}

requireText(read(paths.decision), "## Decision", "reply anchor route contract decision");

if (failures.length > 0) {
  console.error("forum reply anchor consumption verification failed:");
  for (const failure of failures) console.error(`- ${failure}`);
  process.exit(1);
}

console.log("forum reply anchor consumption verification passed");
