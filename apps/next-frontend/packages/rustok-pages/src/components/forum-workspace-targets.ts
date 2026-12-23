import type { ForumLayoutTargets } from "@/shared/ui/forum-layout-slots";

export type ForumWorkspaceTargets = ForumLayoutTargets & { workspace?: HTMLDivElement };

const markers = {
  "v1": "workspace",
  "categories-v1": "categories",
  "topics-v1": "topics",
  "opening-v1": "opening",
  "replies-v1": "replies",
  "outline-v1": "outline",
  "tags-v1": "tags",
  "composer-v1": "composer",
  "breadcrumbs-v1": "breadcrumbs",
  "actions-v1": "actions",
  "new-topic-v1": "newTopic",
  "listing-header-v1": "listingHeader",
  "feed-filters-v1": "feedFilters",
  "related-topics-v1": "relatedTopics",
} as const satisfies Record<string, keyof ForumWorkspaceTargets>;

const listing = new Set<keyof ForumWorkspaceTargets>(["categories", "topics", "breadcrumbs", "newTopic", "listingHeader", "feedFilters"]);
const thread = new Set<keyof ForumWorkspaceTargets>(["opening", "replies", "outline", "tags", "composer", "actions", "breadcrumbs", "relatedTopics"]);

function ownedByBody(body: HTMLDivElement, slot: HTMLDivElement): boolean {
  const nested = slot.closest("[data-rustok-page-builder-storefront]");
  return slot.namespaceURI === "http://www.w3.org/1999/xhtml" &&
    slot.closest("[data-fly-page-body]") === body &&
    (!nested || !body.contains(nested));
}

/**
 * Admit released, empty targets once per artifact. Previously admitted exact
 * nodes can be retained on CSS-only updates even while React owns their children.
 * A newly rendered post or nested live workspace cannot create a target.
 */
export function resolveForumWorkspaceTargets(
  body: HTMLDivElement,
  previous: ForumWorkspaceTargets = {},
): ForumWorkspaceTargets {
  const next: ForumWorkspaceTargets = {};
  const prior = Object.values(previous);
  for (const slot of body.querySelectorAll<HTMLDivElement>("div[data-rustok-forum-workspace]")) {
    if (!ownedByBody(body, slot)) continue;
    const marker = slot.getAttribute("data-rustok-forum-workspace") ?? "";
    if (!Object.prototype.hasOwnProperty.call(markers, marker)) continue;
    const key = markers[marker as keyof typeof markers];
    if (slot.closest("[data-rustok-forum-live-workspace]") ||
        prior.some(target => target && target !== slot && target.contains(slot))) continue;
    const retained = previous[key] === slot;
    if (!retained && (slot.children.length || slot.textContent?.trim())) continue;
    next[key] ??= slot;
  }
  return next;
}

/** Route admission is reapplied without discarding the artifact's known targets. */
export function selectForumWorkspaceTargets(
  body: HTMLDivElement,
  admitted: ForumWorkspaceTargets,
  allowParts: boolean,
  allowThreadParts: boolean,
): ForumWorkspaceTargets {
  const next: ForumWorkspaceTargets = {};
  for (const [marker, key] of Object.entries(markers)) {
    const slot = admitted[key];
    if (!slot || !ownedByBody(body, slot) || slot.getAttribute("data-rustok-forum-workspace") !== marker) continue;
    if (key === "workspace" || (allowParts && listing.has(key)) || (allowThreadParts && thread.has(key))) {
      next[key] = slot;
    }
  }
  return next;
}
