import type {
  ArtifactInstallationInventoryItem,
  GovernedArtifactActivationCommand,
  GovernedArtifactActivationReceipt
} from '@/shared/api/modules';

const uuid = (value: unknown): value is string =>
  typeof value === 'string' &&
  value.length === 36 &&
  /^[0-9a-f]{8}(?:-[0-9a-f]{4}){3}-[0-9a-f]{12}$/.test(value) &&
  value !== '00000000-0000-0000-0000-000000000000';

const digest = (value: unknown) =>
  typeof value === 'string' &&
  value.length === 71 &&
  /^sha256:[a-f0-9]{64}$/.test(value);

const revision = (value: unknown): value is string =>
  typeof value === 'string' &&
  /^[1-9]/.test(value) &&
  !/[^0-9]/.test(value) &&
  (value.length < 19 ||
    (value.length === 19 && value <= '9223372036854775807'));

const positiveSafe = (value: number) =>
  Number.isSafeInteger(value) && value > 0;

export function validArtifactInventory(
  items: ArtifactInstallationInventoryItem[]
): boolean {
  return (
    Array.isArray(items) &&
    items.length <= 1000 &&
    items.every(
      (item) =>
        item &&
        uuid(item.installationId) &&
        typeof item.slug === 'string' &&
        item.slug.length > 0 &&
        typeof item.version === 'string' &&
        item.version.length > 0 &&
        digest(item.manifestDigest) &&
        digest(item.payloadDigest) &&
        [
          'resolved',
          'verifying',
          'admitted',
          'installed',
          'active',
          'failed',
          'inactive',
          'rolled_back'
        ].includes(item.status) &&
        ['not_required', 'pending', 'registered'].includes(
          item.permissionRegistration
        ) &&
        revision(item.revision)
    ) &&
    new Set(items.map((item) => item.installationId)).size === items.length
  );
}

/** State eligibility is only a UI hint; the owner decides policy/readiness. */
export function activationEligible(
  item: ArtifactInstallationInventoryItem
): boolean {
  return (
    ['admitted', 'installed', 'inactive'].includes(item.status) &&
    ['not_required', 'registered'].includes(item.permissionRegistration) &&
    revision(item.revision) &&
    positiveSafe(Number(item.revision)) &&
    Number(item.revision) < Number.MAX_SAFE_INTEGER
  );
}

export function activationInputValid(
  item: ArtifactInstallationInventoryItem,
  reason: string,
  observationSeconds: string
): boolean {
  return (
    activationEligible(item) &&
    uuid(item.installationId) &&
    Boolean(reason.trim()) &&
    [...reason.trim()].length <= 512 &&
    /^[1-9][0-9]*$/.test(observationSeconds) &&
    !/[^0-9]/.test(observationSeconds) &&
    positiveSafe(Number(observationSeconds)) &&
    Number(observationSeconds) <= 604800
  );
}

export function freezeActivation(
  item: ArtifactInstallationInventoryItem,
  reason: string,
  observationSeconds: string,
  key: string
): GovernedArtifactActivationCommand | null {
  if (!activationInputValid(item, reason, observationSeconds) || !uuid(key))
    return null;
  return {
    installationId: item.installationId,
    expectedRevision: Number(item.revision),
    observationSeconds: Number(observationSeconds),
    reason: reason.trim(),
    idempotencyKey: key
  };
}

export function validGovernedReceipt(
  command: GovernedArtifactActivationCommand,
  receipt: GovernedArtifactActivationReceipt
): boolean {
  return Boolean(
    receipt &&
    receipt.installationId === command.installationId &&
    uuid(receipt.operationId) &&
    positiveSafe(receipt.checkpointRevision) &&
    receipt.installationRevision === command.expectedRevision + 1 &&
    (receipt.predecessorInstallationId == null
      ? receipt.predecessorRevision == null
      : uuid(receipt.predecessorInstallationId) &&
        receipt.predecessorInstallationId !== command.installationId &&
        typeof receipt.predecessorRevision === 'number' &&
        positiveSafe(receipt.predecessorRevision)) &&
    Array.isArray(receipt.readinessReceiptIds) &&
    receipt.readinessReceiptIds.every(uuid) &&
    typeof receipt.resumed === 'boolean' &&
    (receipt.resumed || receipt.readinessReceiptIds.length > 0)
  );
}
