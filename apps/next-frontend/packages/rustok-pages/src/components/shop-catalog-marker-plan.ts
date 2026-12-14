import { defaultTreeAdapter, html, parseFragment, type DefaultTreeAdapterTypes } from "parse5";
import { readShopArrival, SHOP_CATALOG_ATTRIBUTE, SHOP_CATALOG_CATEGORY_ATTRIBUTE, SHOP_CATALOG_MARKERS } from "./shop-catalog-slots";

export function readShopCatalogPlan(markup: string) {
  const plan: { categories: boolean; combined: boolean; arrivals: ReturnType<typeof readShopArrival> } = {
    categories: false, combined: false, arrivals: null,
  };
  if (!markup.includes(SHOP_CATALOG_ATTRIBUTE) && !/data-rustok-shop-catalog/i.test(markup)) return plan;
  // Match the actual React sink: a published fragment assigned to a div.
  const context = defaultTreeAdapter.createElement("div", html.NS.HTML, []);
  const fragment = parseFragment(context, markup, { scriptingEnabled: true });
  const stack: DefaultTreeAdapterTypes.ChildNode[] = [...fragment.childNodes].reverse();
  while (stack.length && !(plan.categories && plan.arrivals)) {
    const node = stack.pop()!;
    if (!defaultTreeAdapter.isElementNode(node)) continue;
    const attribute = (name: string) => node.attrs.find((attr) => !attr.namespace && attr.name === name)?.value ?? null;
    if (attribute("data-fly-page-body") !== null ||
        attribute("data-rustok-page-builder-storefront") !== null) continue;
    if (node.namespaceURI === html.NS.HTML && node.tagName === "div" &&
      node.childNodes.every((child) => defaultTreeAdapter.isCommentNode(child) ||
        (defaultTreeAdapter.isTextNode(child) && !child.value.trim()))) {
      const marker = attribute(SHOP_CATALOG_ATTRIBUTE);
      if (marker === SHOP_CATALOG_MARKERS.categories) plan.categories = true;
      else if (marker === SHOP_CATALOG_MARKERS.combined) plan.combined = true;
      else plan.arrivals ??= readShopArrival(marker, attribute(SHOP_CATALOG_CATEGORY_ATTRIBUTE));
    }
    for (let i = node.childNodes.length - 1; i >= 0; i--) stack.push(node.childNodes[i]);
  }
  return plan;
}
