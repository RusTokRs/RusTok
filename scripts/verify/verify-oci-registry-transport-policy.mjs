#!/usr/bin/env node

import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '../..');
const publicationPath = path.join(root, 'crates/modules/rustok-modules/src/oci.rs');
const transportPath = path.join(root, 'crates/modules/rustok-modules/src/oci_transport.rs');

function fail(message) {
  throw new Error(`[verify-oci-registry-transport-policy] ${message}`);
}

try {
  const publication = fs.readFileSync(publicationPath, 'utf8');
  const transport = fs.readFileSync(transportPath, 'utf8');
  for (const marker of [
    'pub struct OciRegistryTransportPolicy',
    'pub enum OciRegistryProxyMode',
    'allow_redirects: bool',
    'allow_cross_host_auth: bool',
    'verify_tls: bool',
    'request_timeout_ms: u64',
    'max_retries: u8',
    'max_transfer_bytes: u64',
    'max_decompressed_bytes: u64',
  ]) {
    if (!transport.includes(marker)) fail(`OCI transport policy is missing marker: ${marker}`);
  }

  const clientConstruction = transport.slice(
    transport.indexOf('pub(crate) fn with_policy'),
    transport.indexOf('pub(crate) async fn pull_manifest'),
  );
  for (const marker of [
    'Client::builder()',
    '.https_only(true)',
    '.redirect(RedirectPolicy::none())',
    '.no_proxy()',
    '.timeout(timeout)',
    '.connect_timeout(timeout)',
    '.no_gzip()',
    '.no_brotli()',
    '.no_deflate()',
    '.no_zstd()',
    '.retry(reqwest::retry::never())',
    'policy.validate()?',
    'Semaphore::new(policy.max_concurrent_requests)',
  ]) {
    if (!clientConstruction.includes(marker)) {
      fail(`strict OCI client construction is missing: ${marker}`);
    }
  }

  const validation = transport.slice(
    transport.indexOf('pub fn validate(&self) -> Result<(), OciTransportError>'),
    transport.indexOf('const OCI_MANIFEST_ACCEPT'),
  );
  for (const marker of [
    'self.allow_redirects',
    'self.allow_cross_host_auth',
    '!self.verify_tls',
    'self.request_timeout_ms == 0',
    'self.max_retries > 3',
    'self.max_transfer_bytes == 0',
    'self.max_decompressed_bytes == 0',
    'self.max_decompressed_bytes > self.max_transfer_bytes',
  ]) {
    if (!validation.includes(marker)) fail(`OCI transport policy validation is missing: ${marker}`);
  }

  for (const marker of [
    'if same_origin(&registry_origin, &challenge.realm)',
    'Authorization::None',
    'OCI registry returned an upload location outside its origin',
    'response.bytes_stream()',
    'max_decompressed_bytes',
  ]) {
    if (!transport.includes(marker)) {
      fail(`strict OCI transport is missing a required boundary control: ${marker}`);
    }
  }

  if (!publication.includes('OciRegistryTransport::with_policy(OciRegistryTransportPolicy::strict())')) {
    fail('OCI adapters must construct the strict registry transport');
  }

  const dynamicPublication = publication.slice(
    publication.indexOf('impl OciArtifactPublisher for OciDistributionArtifactPublisher'),
    publication.indexOf('pub async fn resolve_cosign_signature'),
  );
  if (!/let digest = self\s*\.client\s*\.push_artifact\(/.test(dynamicPublication)
      || !dynamicPublication.includes('self.verify_published_reference(&target, digest).await')
      || dynamicPublication.includes('resolve_published_reference(')) {
    fail('dynamic module publication must verify the uploaded manifest by digest, not by tag');
  }

  const admission = fs.readFileSync(path.join(root, 'apps/server/src/services/artifact_initial_admission.rs'), 'utf8');
  const privateWorker = fs.readFileSync(path.join(root, 'crates/workers/rustok-registry-validation-worker/src/bin/rustok-registry-pull-worker.rs'), 'utf8');
  const pullTransport = fs.readFileSync(path.join(root, 'crates/workers/rustok-verification-transport/src/artifact_pull.rs'), 'utf8');
  for (const marker of ['RegistryAccess::Private', 'GrpcArtifactRegistry::connect_with_tls', 'config.registry_for(&command.reference).await?']) {
    if (!admission.includes(marker)) fail(`private initial admission missing boundary: ${marker}`);
  }
  for (const marker of ['CommandRegistryCredentialBroker', 'RegistryCredentialLease', 'RegistryAuth::Basic', 'acquire_pull(']) {
    if (admission.includes(marker)) fail(`application admission must not own registry credentials: ${marker}`);
  }
  for (const marker of ['acquire_pull(&target', 'OciDistributionArtifactRegistry::strict(auth)', 'lease.ensure_valid()', 'ArtifactPullGrpcService::new', 'MutualTlsListenerConfig::from_env_prefix']) {
    if (!privateWorker.includes(marker)) fail(`pull worker missing boundary: ${marker}`);
  }
  for (const marker of ['CosignArtifactSigner', 'publish_signed_oci_artifact', 'RegistryCredentialBroker::acquire', 'strict_anonymous', 'Database::connect']) {
    if (privateWorker.includes(marker)) fail(`pull worker must not expose publication or owner state: ${marker}`);
  }
  for (const marker of ['peer_certificate_fingerprint(&request)?', 'self.authorize(&peer, request.get_ref())?', 'self.admission.acquire().await?', 'timeout_at(deadline', 'Frame::Complete', 'package.verify(limits).await?', 'path.keep()']) {
    if (!pullTransport.includes(marker)) fail(`artifact pull stream missing boundary: ${marker}`);
  }
  if (pullTransport.indexOf('self.authorize(&peer, request.get_ref())?') > pullTransport.indexOf('self.admission.acquire().await?')) {
    fail('peer and repository authorization must precede registry IO/admission');
  }

  console.log('[verify-oci-registry-transport-policy] strict OCI transport policy verified');
} catch (error) {
  if (error instanceof Error && error.message.startsWith('[verify-oci-registry-transport-policy]')) {
    console.error(error.message);
    process.exit(1);
  }
  throw error;
}
