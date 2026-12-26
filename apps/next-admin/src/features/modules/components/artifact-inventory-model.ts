import type {
  ArtifactInstallationInventoryItem,
  ArtifactInventoryAction,
  ArtifactInventoryCommand,
  ArtifactInventoryReceipt,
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
        (item.scopeKind === 'tenant' ||
          (item.scopeKind === 'platform' &&
            item.status === 'active' &&
            item.previousInstallationId === null &&
            item.rollbackProhibited &&
            item.tenantIntent !== null)) &&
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
        revision(item.revision) &&
        revision(item.capabilityGrantRevision) &&
        typeof item.rollbackProhibited === 'boolean' &&
        (item.previousInstallationId === null ||
          (uuid(item.previousInstallationId) &&
            item.previousInstallationId !== item.installationId)) &&
        (item.tenantIntent === null ||
          (typeof item.tenantIntent?.enabled === 'boolean' &&
            revision(item.tenantIntent.expectedRevision) &&
            (item.tenantIntent.revision === '0'
              ? item.tenantIntent.enabled &&
                item.tenantIntent.expectedRevision === '1'
              : revision(item.tenantIntent.revision) &&
                item.tenantIntent.revision ===
                  item.tenantIntent.expectedRevision)))
    ) &&
    new Set(items.map((item) => item.installationId)).size === items.length
  );
}

/** State eligibility is only a UI hint; the owner decides policy/readiness. */
export function activationEligible(
  item: ArtifactInstallationInventoryItem
): boolean {
  return (
    item.scopeKind === 'tenant' &&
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

const safeRevision = (value: string) =>
  revision(value) &&
  positiveSafe(Number(value)) &&
  Number(value) < Number.MAX_SAFE_INTEGER;

export function rollbackTarget(
  item: ArtifactInstallationInventoryItem,
  rows: ArtifactInstallationInventoryItem[]
) {
  if (
    item.scopeKind !== 'tenant' ||
    item.status !== 'active' ||
    item.rollbackProhibited ||
    !item.previousInstallationId ||
    !safeRevision(item.revision)
  )
    return undefined;
  return rows.find(
    (target) =>
      target.installationId === item.previousInstallationId &&
      target.scopeKind === 'tenant' &&
      target.slug === item.slug &&
      ['admitted', 'installed', 'inactive', 'rolled_back'].includes(
        target.status
      ) &&
      ['registered', 'not_required'].includes(target.permissionRegistration) &&
      safeRevision(target.capabilityGrantRevision) &&
      safeRevision(target.revision)
  );
}

export function inventoryActions(
  item: ArtifactInstallationInventoryItem,
  rows: ArtifactInstallationInventoryItem[]
): ArtifactInventoryAction[] {
  const actions: ArtifactInventoryAction[] = [];
  if (activationEligible(item)) actions.push('activate');
  if (item.tenantIntent && safeRevision(item.tenantIntent.expectedRevision))
    actions.push(item.tenantIntent.enabled ? 'disable' : 'enable');
  if (item.scopeKind === 'tenant' && safeRevision(item.revision)) {
    if (item.status === 'active') actions.push('deactivate');
    if (
      item.status === 'inactive' &&
      !rows.some(
        (other) =>
          other.status === 'active' &&
          other.previousInstallationId === item.installationId
      )
    )
      actions.push('uninstall');
    if (rollbackTarget(item, rows)) actions.push('rollback');
  }
  return actions;
}

export function inventoryInputValid(
  item: ArtifactInstallationInventoryItem,
  rows: ArtifactInstallationInventoryItem[],
  action: ArtifactInventoryAction,
  reason: string,
  seconds: string
) {
  return (
    inventoryActions(item, rows).includes(action) &&
    uuid(item.installationId) &&
    Boolean(reason.trim()) &&
    [...reason.trim()].length <= 512 &&
    (action !== 'activate' || activationInputValid(item, reason, seconds))
  );
}

export function freezeInventoryCommand(
  item: ArtifactInstallationInventoryItem,
  rows: ArtifactInstallationInventoryItem[],
  action: ArtifactInventoryAction,
  reason: string,
  seconds: string,
  key: string
): ArtifactInventoryCommand | null {
  if (!uuid(key) || !inventoryInputValid(item, rows, action, reason, seconds))
    return null;
  if (action === 'activate') {
    const command = freezeActivation(item, reason, seconds, key);
    return command && { action, ...command };
  }
  const variables = {
    installationId: item.installationId,
    expectedRevision: Number(
      action === 'enable' || action === 'disable'
        ? item.tenantIntent?.expectedRevision
        : item.revision
    ),
    reason: reason.trim(),
    idempotencyKey: key
  };
  if (action === 'rollback') {
    const target = rollbackTarget(item, rows);
    return target
      ? {
          action,
          ...variables,
          targetInstallationId: target.installationId,
          targetCapabilityGrantRevision: Number(target.capabilityGrantRevision)
        }
      : null;
  }
  return { action, ...variables };
}

export function validInventoryReceipt(
  command: ArtifactInventoryCommand,
  result: ArtifactInventoryReceipt
): boolean {
  if (!result || result.action !== command.action || !result.receipt)
    return false;
  switch (result.action) {
    case 'activate':
      return (
        command.action === 'activate' &&
        validGovernedReceipt(command, result.receipt)
      );
    case 'enable':
    case 'disable':
      return (
        result.receipt.installationId === command.installationId &&
        result.receipt.enabled === (command.action === 'enable') &&
        result.receipt.revision === command.expectedRevision + 1 &&
        result.receipt.expectedRevision === result.receipt.revision
      );
    case 'deactivate':
    case 'uninstall':
      return (
        result.receipt.installationId === command.installationId &&
        uuid(result.receipt.operationId) &&
        result.receipt.revision === command.expectedRevision + 1
      );
    case 'rollback':
      return (
        command.action === 'rollback' &&
        uuid(result.receipt.operationId) &&
        result.receipt.sourceInstallationId === command.installationId &&
        result.receipt.targetInstallationId === command.targetInstallationId &&
        result.receipt.sourceRevision === command.expectedRevision + 1 &&
        positiveSafe(result.receipt.targetRevision)
      );
  }
}
