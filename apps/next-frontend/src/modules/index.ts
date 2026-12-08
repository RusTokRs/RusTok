import "./core";
import "@rustok/product-frontend";
import "../../packages/rustok-cart/src";
import "../../packages/rustok-blog/src";
import "../../packages/rustok-forum/src";
import "../../packages/rustok-pages/src";
import "../../packages/rustok-pricing/src";
import { registerSearchHomeSection } from "@rustok/search-frontend/register";
import { SearchSection } from "@/features/search/components/search-section";

registerSearchHomeSection(SearchSection);

export * from "./registry";

