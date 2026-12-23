import { defaultTreeAdapter, html, parseFragment, type DefaultTreeAdapterTypes } from "parse5";

export const FORUM_WORKSPACE_ATTRIBUTE = "data-rustok-forum-workspace";
export const FORUM_WORKSPACE_MARKER = "v1";

export function hasForumWorkspaceSlot(markup: string): boolean {
  if (!markup.toLowerCase().includes(FORUM_WORKSPACE_ATTRIBUTE)) return false;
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
        attr(FORUM_WORKSPACE_ATTRIBUTE) === FORUM_WORKSPACE_MARKER &&
        node.childNodes.every((child) => defaultTreeAdapter.isCommentNode(child) ||
          (defaultTreeAdapter.isTextNode(child) && !child.value.trim()))) return true;
    pending.push(...[...node.childNodes].reverse());
  }
  return false;
}
