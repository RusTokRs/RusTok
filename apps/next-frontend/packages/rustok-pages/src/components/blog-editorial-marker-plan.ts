import { defaultTreeAdapter, html, parseFragment, type DefaultTreeAdapterTypes } from "parse5";
import { BLOG_EDITORIAL_ATTRIBUTE, isBlogEditorialSlot, type BlogEditorialSlot } from "./blog-editorial-slots.ts";

export function readBlogEditorialPlan(markup: string): BlogEditorialSlot[] {
  if (!markup.toLowerCase().includes(BLOG_EDITORIAL_ATTRIBUTE)) return [];
  const context = defaultTreeAdapter.createElement("div", html.NS.HTML, []);
  const fragment = parseFragment(context, markup, { scriptingEnabled: true });
  const slots = new Set<BlogEditorialSlot>();
  const pending: DefaultTreeAdapterTypes.ChildNode[] = [...fragment.childNodes].reverse();
  while (pending.length) {
    const node = pending.pop();
    if (!node || !defaultTreeAdapter.isElementNode(node)) continue;
    const attr = (key: string) => node.attrs.find((a) => !a.namespace && a.name === key)?.value ?? null;
    if (node.tagName === "template" || attr("data-fly-page-body") !== null ||
        attr("data-rustok-page-builder-storefront") !== null) continue;
    const marker = attr(BLOG_EDITORIAL_ATTRIBUTE);
    if (node.namespaceURI === html.NS.HTML && node.tagName === "div" && isBlogEditorialSlot(marker) &&
        node.childNodes.every((child) => defaultTreeAdapter.isCommentNode(child) ||
          (defaultTreeAdapter.isTextNode(child) && !child.value.trim()))) {
      slots.add(marker);
    }
    for (let i = node.childNodes.length - 1; i >= 0; i--) pending.push(node.childNodes[i]);
  }
  return [...slots];
}
