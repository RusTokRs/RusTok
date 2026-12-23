import { defaultTreeAdapter, html, parseFragment, type DefaultTreeAdapterTypes } from "parse5";

export const FORUM_WORKSPACE_ATTRIBUTE = "data-rustok-forum-workspace";
export const FORUM_WORKSPACE_MARKER = "v1";
export type ForumWorkspacePlan = {
  workspace: boolean; categories: boolean; topics: boolean;
  opening: boolean; replies: boolean; outline: boolean; tags: boolean; composer: boolean; breadcrumbs: boolean; actions: boolean; newTopic: boolean; listingHeader: boolean; feedFilters: boolean; relatedTopics: boolean;
};

export function hasForumWorkspaceSlot(markup: string): boolean {
  return readForumWorkspacePlan(markup).workspace;
}

export function readForumWorkspacePlan(markup: string): ForumWorkspacePlan {
  const plan = { workspace: false, categories: false, topics: false, opening: false, replies: false, outline: false, tags: false, composer: false, breadcrumbs: false, actions: false, newTopic: false, listingHeader: false, feedFilters: false, relatedTopics: false };
  if (!markup.toLowerCase().includes(FORUM_WORKSPACE_ATTRIBUTE)) return plan;
  const context = defaultTreeAdapter.createElement("div", html.NS.HTML, []);
  const fragment = parseFragment(context, markup, { scriptingEnabled: true });
  const pending: DefaultTreeAdapterTypes.ChildNode[] = [...fragment.childNodes].reverse();
  while (pending.length) {
    const node = pending.pop();
    if (!node || !defaultTreeAdapter.isElementNode(node)) continue;
    const attr = (key: string) => node.attrs.find((a) => !a.namespace && a.name === key)?.value ?? null;
    if (node.tagName === "template" || attr("data-fly-page-body") !== null ||
        attr("data-rustok-page-builder-storefront") !== null) continue;
    if (node.namespaceURI === html.NS.HTML && node.tagName === "div" &&
        node.childNodes.every((child) => defaultTreeAdapter.isCommentNode(child) ||
          (defaultTreeAdapter.isTextNode(child) && !child.value.trim()))) {
      const marker = attr(FORUM_WORKSPACE_ATTRIBUTE);
      if (marker === FORUM_WORKSPACE_MARKER) plan.workspace = true;
      if (marker === "categories-v1") plan.categories = true;
      if (marker === "topics-v1") plan.topics = true;
      if (marker === "opening-v1") plan.opening = true;
      if (marker === "replies-v1") plan.replies = true;
      if (marker === "outline-v1") plan.outline = true;
      if (marker === "tags-v1") plan.tags = true;
      if (marker === "composer-v1") plan.composer = true;
      if (marker === "breadcrumbs-v1") plan.breadcrumbs = true;
      if (marker === "actions-v1") plan.actions = true;
      if (marker === "new-topic-v1") plan.newTopic = true;
      if (marker === "listing-header-v1") plan.listingHeader = true;
      if (marker === "feed-filters-v1") plan.feedFilters = true;
      if (marker === "related-topics-v1") plan.relatedTopics = true;
    }
    pending.push(...[...node.childNodes].reverse());
  }
  return plan;
}
