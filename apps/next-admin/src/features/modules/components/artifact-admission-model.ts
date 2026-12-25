import type {
  ArtifactAdmissionConfirmation,
  ArtifactAdmissionPreview,
  ArtifactAdmissionReceipt,
  ArtifactAdmissionSelection,
  MarketplaceModule
} from '@/shared/api/modules';

const canonicalDigest = (value: string) =>
  typeof value === 'string' &&
  value.length === 71 &&
  /^sha256:[a-f0-9]{64}$/.test(value);
const canonicalUuid = (value: string) =>
  typeof value === 'string' &&
  value.length === 36 &&
  /^[a-f0-9]{8}(?:-[a-f0-9]{4}){3}-[a-f0-9]{12}$/.test(value) &&
  value !== '00000000-0000-0000-0000-000000000000';
const slugValid = (value: string) =>
  typeof value === 'string' &&
  value.length <= 48 &&
  /^[a-z0-9](?:[a-z0-9_]*[a-z0-9])?$/.test(value) &&
  !/[^a-z0-9_]/.test(value);
const positiveRevision = (value: string) =>
  typeof value === 'string' &&
  /^[1-9]/.test(value) &&
  !/[^0-9]/.test(value) &&
  (value.length < 19 ||
    (value.length === 19 && value <= '9223372036854775807'));

export function artifactAdmissionChoices(
  catalog: MarketplaceModule[]
): ArtifactAdmissionSelection[] {
  const unique = new Map<string, ArtifactAdmissionSelection>();
  for (const entry of catalog) {
    if (entry.kind !== 'optional' || entry.source !== 'registry') continue;
    for (const release of entry.versions) {
      if (
        release.yanked === false &&
        slugValid(entry.slug) &&
        typeof release.version === 'string' &&
        release.version.length > 0 &&
        release.version.length <= 128
      ) {
        const selection = { slug: entry.slug, version: release.version };
        unique.set(admissionSelectionKey(selection), selection);
      }
    }
  }
  return [...unique.values()];
}

export function admissionSelectionKey(
  selection: ArtifactAdmissionSelection
): string {
  return JSON.stringify([selection.slug, selection.version]);
}

/** Do not build a command from mutable catalog or an unmatched owner response. */
export function reviewedAdmission(
  selection: ArtifactAdmissionSelection,
  preview: ArtifactAdmissionPreview,
  key: string
): ArtifactAdmissionConfirmation | null {
  if (
    !preview ||
    preview.slug !== selection.slug ||
    preview.version !== selection.version ||
    ![
      preview.manifestDigest,
      preview.payloadDigest,
      preview.confirmationDigest
    ].every(canonicalDigest) ||
    ![
      preview.trustPolicyRevision,
      preview.capabilityPolicyRevision,
      preview.capabilityGrantRevision
    ].every(positiveRevision) ||
    !Array.isArray(preview.dependencies) ||
    !preview.dependencies.every(
      (node) =>
        node &&
        slugValid(node.slug) &&
        typeof node.version === 'string' &&
        node.version.length > 0 &&
        canonicalDigest(node.manifestDigest) &&
        canonicalDigest(node.payloadDigest)
    ) ||
    new Set(preview.dependencies.map((node) => node.slug)).size !==
      preview.dependencies.length ||
    !Array.isArray(preview.grantedCapabilities) ||
    !preview.grantedCapabilities.every(
      (name) => typeof name === 'string' && name.length > 0
    ) ||
    !canonicalUuid(key)
  )
    return null;
  return {
    slug: selection.slug,
    version: selection.version,
    confirmationDigest: preview.confirmationDigest,
    idempotencyKey: key
  };
}

export function validAdmissionReceipt(
  receipt: ArtifactAdmissionReceipt
): boolean {
  return Boolean(
    receipt &&
    canonicalUuid(receipt.installationId) &&
    typeof receipt.created === 'boolean' &&
    ['not_required', 'pending', 'registered'].includes(
      receipt.permissionRegistration
    )
  );
}
