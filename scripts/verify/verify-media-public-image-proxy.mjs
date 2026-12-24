#!/usr/bin/env node
// Media-owned public-image proxy, remote descriptor parity, runtime provider selection,
// and Profiles consumer guardrails.

import { existsSync, readFileSync } from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";

const scriptDir = path.dirname(fileURLToPath(import.meta.url));
const repoRoot = process.env.RUSTOK_VERIFY_REPO_ROOT
  ? path.resolve(process.env.RUSTOK_VERIFY_REPO_ROOT)
  : path.resolve(scriptDir, "../..");
const failures = [];

function repoPath(relativePath) {
  return path.join(repoRoot, relativePath);
}

function readRepo(relativePath) {
  return readFileSync(repoPath(relativePath), "utf8");
}

function fail(message) {
  failures.push(message);
}

function assertExists(relativePath) {
  if (!existsSync(repoPath(relativePath))) fail(`${relativePath}: expected file`);
}

function assertContains(text, pattern, description) {
  const found = typeof pattern === "string" ? text.includes(pattern) : pattern.test(text);
  if (!found) fail(description);
}

function assertNotContains(text, pattern, description) {
  const found = typeof pattern === "string" ? text.includes(pattern) : pattern.test(text);
  if (found) fail(description);
}

const paths = {
  mediaService: "crates/modules/rustok-media/src/service.rs",
  mediaPublic: "crates/modules/rustok-media/src/public_image.rs",
  mediaLib: "crates/modules/rustok-media/src/lib.rs",
  mediaController: "crates/modules/rustok-media/src/controllers/mod.rs",
  mediaTest: "crates/modules/rustok-media/tests/public_image_proxy.rs",
  transportProto: "crates/modules/rustok-media/ports/proto/rustok/media/media.proto",
  transportClient: "crates/modules/rustok-media/ports/src/grpc/client.rs",
  transportServer: "crates/modules/rustok-media/ports/src/grpc/server.rs",
  transportTest: "crates/modules/rustok-media/tests/port_conformance.rs",
  brandGraphql: "crates/modules/rustok-commerce/src/graphql/brand_media.rs",
  brandLogo: "crates/modules/rustok-brand/ports/src/logo.rs",
  profileGraphql: "crates/modules/rustok-profiles/src/graphql/types.rs",
  profileNative: "crates/modules/rustok-profiles/storefront/src/transport/native_server_adapter.rs",
};

for (const value of Object.values(paths)) assertExists(value);

const mediaService = readRepo(paths.mediaService);
const mediaPublic = readRepo(paths.mediaPublic);
const mediaPorts = existsSync(repoPath("crates/modules/rustok-media/ports/src/ports.rs"))
  ? readRepo("crates/modules/rustok-media/ports/src/ports.rs")
  : "";
const combinedMediaPublic = `${mediaPublic}\n${mediaPorts}`;
const mediaLib = readRepo(paths.mediaLib);
const mediaController = readRepo(paths.mediaController);
const mediaTest = readRepo(paths.mediaTest);
const transportProto = readRepo(paths.transportProto);
const transportClient = readRepo(paths.transportClient);
const transportServer = readRepo(paths.transportServer);
const transportTest = readRepo(paths.transportTest);
const brandGraphql = readRepo(paths.brandGraphql);
const brandLogo = readRepo(paths.brandLogo);
const profileGraphql = readRepo(paths.profileGraphql);
const profileNative = readRepo(paths.profileNative);

for (const marker of [
  "pub(crate) fn media_item_from_storage(",
  "crate::public_image::public_image_path(",
  "blob.state == BlobState::Ready.as_str()",
  "pub trait MediaPublicImageReadPort",
  "pub struct MediaPublicImageService",
  "MediaImagePublicUrlPolicy::DirectPublic",
  "MediaImagePublicUrlPolicy::ProxyRequired",
  "MediaImagePublicUrlPolicy::NotAddressable",
  "blob.checksum_sha256",
  "Sha256::digest(&bytes)",
  "media.public_image_body_checksum_mismatch",
  "BlobState::Ready",
  'blob.mime_type.starts_with("image/")',
  "context.require_policy(PortCallPolicy::read())",
]) {
  assertContains(combinedMediaPublic, marker, `${paths.mediaPublic}: missing owner marker ${marker}`);
}
assertContains(mediaLib, "pub mod public_image;", `${paths.mediaLib}: public image module not wired`);
assertContains(mediaLib, "MediaPublicImageReadPort", "media lib: public image port not exported");
for (const marker of [
  "pub(crate) fn media_item_from_storage(",
  "crate::public_image::public_image_path(",
  "unwrap_or_default()",
]) {
  assertContains(mediaService, marker, `${paths.mediaService}: missing canonical public URL marker ${marker}`);
}
for (const marker of [
  ".unwrap_or_else(|| blob.object_key.clone())",
  ".unwrap_or_else(|| object_key.clone())",
]) {
  assertNotContains(mediaService, marker, `${paths.mediaService}: public_url must never fall back to a storage object key`);
  assertNotContains(mediaPublic, marker, `${paths.mediaPublic}: public_url must never fall back to a storage object key`);
}


for (const marker of [
  '"/api/media/public/images/{id}/{checksum_sha256}"',
  "read_public_image(tenant.id, id, &checksum_sha256)",
  "PUBLIC_IMAGE_CACHE_CONTROL",
  "max-age=31536000, immutable",
  "IF_NONE_MATCH",
  "ETAG",
  '"x-content-type-options", "nosniff"',
]) {
  assertContains(mediaController, marker, `${paths.mediaController}: missing HTTP marker ${marker}`);
}
assertNotContains(
  mediaController.slice(
    mediaController.indexOf("pub async fn public_image("),
    mediaController.indexOf("/// Delete a media asset."),
  ),
  "AuthContext",
  `${paths.mediaController}: capability route must not require authenticated media-library access`,
);

assertContains(
  transportProto,
  "rpc GetPublicImageAsset(ImageDescriptorRequest) returns (JsonResponse);",
  `${paths.transportProto}: public image owner RPC missing`,
);
assertNotContains(
  transportProto,
  /GetPublicImage(?:Body|Bytes|Download)/,
  `${paths.transportProto}: binary image delivery must not enter gRPC`,
);
for (const marker of [
  "impl MediaPublicImageReadPort for GrpcMediaProvider",
  ".get_public_image_asset(with_deadline(payload, &context))",
  "Result<MediaPublicImageAsset, PortError>",
]) {
  assertContains(transportClient, marker, `${paths.transportClient}: missing remote client marker ${marker}`);
}
for (const marker of [
  "public_image_provider: Option<Arc<dyn MediaPublicImageReadPort>>",
  "MediaGrpcOperation::GetPublicImageAsset",
  "pub fn with_public_image_provider(",
  '"media.public_image_provider_unavailable"',
  ".get_public_image_asset(context, parse_id(&request.id)?, request.alt)",
]) {
  assertContains(transportServer, marker, `${paths.transportServer}: missing remote server marker ${marker}`);
}
assertNotContains(
  transportServer,
  "read_public_image(",
  `${paths.transportServer}: gRPC server must not read or return image bodies`,
);
for (const marker of [
  "MediaGrpcOperation::GetPublicImageAsset",
  ".with_public_image_provider(public_images.clone())",
  "storage-relative image should receive an owner capability URL",
  "public image deadline policy should cross the provider boundary",
  "deleted public image should retain typed not-found semantics",
  "exercise_provider(&remote, &remote, &remote",
]) {
  assertContains(transportTest, marker, `${paths.transportTest}: missing parity scenario ${marker}`);
}

for (const marker of [
  "pub struct MediaPublicImageProvider",
  "Arc<dyn MediaPublicImageReadPort>",
  "pub fn port(&self) -> Arc<dyn MediaPublicImageReadPort>",
]) {
  assertContains(mediaPorts, marker, `${paths.mediaPublic}: missing owner runtime provider marker ${marker}`);
}

for (const marker of [
  ".get::<MediaPublicImageProvider>()",
  "get_public_image_asset(context, media_id, None)",
  "rustok_brand_ports::brand_logo_public_url(tenant_id, media_id, &image)",
]) {
  assertContains(brandGraphql, marker, `${paths.brandGraphql}: missing public Brand logo boundary ${marker}`);
}
for (const marker of [
  "image.asset.id != media_id",
  "image.asset.tenant_id != tenant_id",
  "descriptor.normalized_public_url()",
]) {
  assertContains(brandLogo, marker, `${paths.brandLogo}: missing owner logo validation ${marker}`);
}
assertNotContains(brandGraphql, "public_image_path(", "Commerce must not construct Media URLs");

for (const [source, sourcePath] of [
  [profileGraphql, paths.profileGraphql],
  [profileNative, paths.profileNative],
]) {
  assertContains(source, "MediaPublicImageReadPort", `${sourcePath}: must use Media public image owner port`);
  assertContains(source, "MediaPublicImageProvider", `${sourcePath}: must select a typed runtime provider`);
  assertContains(source, "get_public_image_asset", `${sourcePath}: must request owner descriptor`);
  assertContains(source, "validate_profile_media_asset", `${sourcePath}: must revalidate profile uploader/tenant/MIME`);
  assertNotContains(source, "MediaPublicImageService::new(", `${sourcePath}: only the host may construct a public image provider`);
  assertNotContains(source, "GrpcMediaProvider", `${sourcePath}: consumer must not know the gRPC adapter type`);
  assertNotContains(source, "tonic::", `${sourcePath}: consumer must not own gRPC framing`);
  assertNotContains(source, "public_image_path(", `${sourcePath}: consumer must not construct Media capability URLs`);
  assertNotContains(source, '"/api/media/public/images', `${sourcePath}: consumer must not own Media route strings`);
}
for (const marker of [
  "data_opt::<Arc<ModuleRuntimeExtensions>>()",
  "extensions.get::<MediaPublicImageProvider>()",
  "use rustok_media_ports::{MediaPublicImageProvider, MediaPublicImageReadPort};",
]) {
  assertContains(profileGraphql, marker, `${paths.profileGraphql}: missing provider-selection marker ${marker}`);
}
for (const marker of [
  "shared_get::<MediaPublicImageProvider>()",
  "use rustok_media_ports::MediaPublicImageProvider;",
  "media: &dyn rustok_media_ports::MediaPublicImageReadPort",
]) {
  assertContains(profileNative, marker, `${paths.profileNative}: missing provider-selection marker ${marker}`);
}

for (const marker of [
  "missing_public_base_image_gets_owner_capability_url_and_immutable_body",
  "assert!(item.public_url.starts_with(&expected_item_prefix))",
  "assert_ne!(item.public_url, item.storage_path)",
  "assert_eq!(descriptor.url, item.public_url)",
  "starts_with(&expected_prefix)",
  "wrong checksum must not expose the object",
  "cross-tenant capability must not expose the object",
  'direct.url.starts_with("/media/")',
  "non_image_without_public_base_has_no_public_url",
  "public_image_rejects_same_size_corruption_and_recovers_after_restore",
]) {
  assertContains(mediaTest, marker, `${paths.mediaTest}: missing scenario ${marker}`);
}

if (failures.length > 0) {
  console.error("Media public image proxy verification failed:");
  for (const failure of failures) console.error(`- ${failure}`);
  process.exit(1);
}

console.log("Media public image proxy verification passed");
