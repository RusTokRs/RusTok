import { buildStorefrontWasmClient } from "./build-wasm-client.mjs";

buildStorefrontWasmClient({
  label: "Combined storefront islands",
  logPrefix: "combined-islands-client",
  profileEnv: "RUSTOK_COMBINED_ISLANDS_PROFILE",
  assetDirEnv: "RUSTOK_COMBINED_ISLANDS_ASSET_DIR",
  defaultAssetDir: "target/site/assets/combined-islands",
  feature: "blog-comment-island,product-buyer-island",
  bootstrapSource: "apps/storefront/public/assets/product-buyer-bootstrap.js",
  bootstrapTarget: "product-buyer-bootstrap.js",
  usage: "usage: build-combined-islands-client.mjs [--print-wasm-bindgen-version]",
});
