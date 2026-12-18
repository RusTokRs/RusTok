import { defaultTreeAdapter, html, parseFragment, type DefaultTreeAdapterTypes } from "parse5";
import {
  BLOG_EDITORIAL_ATTRIBUTE, BLOG_LATEST_LIMIT_ATTRIBUTE, isBlogEditorialSlot,
  readBlogLatestLimit, type BlogEditorialPlan, type BlogEditorialSlot,
} from "./blog-editorial-slots.ts";

export function readBlogEditorialPlan(markup: string): BlogEditorialPlan {
  if (!markup.toLowerCase().includes(BLOG_EDITORIAL_ATTRIBUTE)) return { slots: [], latestLimit: null };
  const context = defaultTreeAdapter.createElement("div", html.NS.HTML, []);
  const fragment = parseFragment(context, markup, { scriptingEnabled: true });
  const slots = new Set<BlogEditorialSlot>();
  let latestLimit: number | null = null;
  const pending: DefaultTreeAdapterTypes.ChildNode[] = [...fragment.childNodes].reverse();
  while (pending.length) {
    const node = pending.pop();
    if (!node || !defaultTreeAdapter.isElementNode(node)) continue;
    const attr = (key: string) => node.attrs.find((a) => !a.namespace && a.name === key)?.value ?? null;
    if (node.tagName === "template" || attr("data-fly-page-body") !== null ||
        attr("data-rustok-page-builder-storefront") !== null) continue;
    const marker = attr(BLOG_EDITORIAL_ATTRIBUTE);
    if (node.namespaceURI === html.NS.HTML && node.tagName === "div" && isBlogEditorialSlot(marker) && !slots.has(marker) &&
        node.childNodes.every((child) => defaultTreeAdapter.isCommentNode(child) ||
          (defaultTreeAdapter.isTextNode(child) && !child.value.trim()))) {
      slots.add(marker);
      if (marker === "latest-v1") latestLimit = readBlogLatestLimit(attr(BLOG_LATEST_LIMIT_ATTRIBUTE));
    }
    for (let i = node.childNodes.length - 1; i >= 0; i--) pending.push(node.childNodes[i]);
  }
  return { slots: [...slots], latestLimit };
}
