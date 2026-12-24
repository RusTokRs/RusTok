import type {
  MarketplaceModule,
  RegistryGovernanceAction,
  RegistryMutationResult,
  RegistryPublishStatusContract
} from '@/shared/api/modules';

export const REQUEST_GOVERNANCE_ACTIONS = new Set([
  'validate',
  'approve',
  'reject',
  'request_changes',
  'hold',
  'resume'
]);

export const REVISION_FENCED_REQUEST_ACTIONS = new Set([
  'validate',
  'approve',
  'reject',
  'request_changes',
  'hold',
  'resume'
]);

export interface GovernanceCommand {
  expectedRequestRevision?: number;
  expectedPublisherId?: string;
  expectedGovernanceRevision?: number;
  retryRejected?: boolean;
  action: string;
  slug: string;
  requestId: string | null;
  version: string;
  dryRun: boolean;
  reason: string;
  reasonCode: string;
  newOwnerUserId: string;
}

/** The replay identity is the actual owner command, not unrelated form fields
 * and includes the reviewed revision for transactional review commands. */
export function governanceCommandIdentity(command: GovernanceCommand): string {
  const {
    action,
    slug,
    requestId,
    version,
    dryRun,
    reason,
    reasonCode,
    newOwnerUserId
  } = command;
  const target = REQUEST_GOVERNANCE_ACTIONS.has(action)
    ? [requestId, slug, version]
    : action === 'owner_transfer'
      ? [slug, newOwnerUserId]
      : [slug, version];
  return JSON.stringify([
    'governance',
    action,
    target,
    dryRun,
    ...(REVISION_FENCED_REQUEST_ACTIONS.has(action)
      ? [command.expectedRequestRevision]
      : []),
    ...(action === 'validate'
      ? [command.retryRejected === true]
      : [reason, reasonCode]),
    ...(action === 'approve' ? [command.expectedPublisherId] : []),
    ...(!REQUEST_GOVERNANCE_ACTIONS.has(action)
      ? [command.expectedGovernanceRevision]
      : [])
  ]);
}

/** Destructive confirmation is bound to the reviewed owner observation. */
export function governanceConfirmationIdentity(
  command: GovernanceCommand,
  observedRevision: number | string | null,
  policy: RegistryGovernanceAction
): string {
  return JSON.stringify([
    governanceCommandIdentity(command),
    observedRevision,
    policy.key,
    policy.reasonRequired,
    policy.reasonCodeRequired,
    [...policy.reasonCodes].sort(),
    policy.destructive
  ]);
}

/** Exact detail evidence for release/owner commands, separate from request revision. */
export function governanceDetailEvidence(
  module: MarketplaceModule,
  action: string
): string | null {
  const lifecycle = module.registryLifecycle;
  if (action === 'owner_transfer') {
    const binding = lifecycle?.ownerBinding;
    if (binding === null) return null;
    if (
      !binding ||
      !Number.isSafeInteger(binding.revision) ||
      binding.revision <= 0 ||
      typeof binding.owner !== 'string' ||
      !binding.owner ||
      typeof binding.updatedAt !== 'string' ||
      !binding.updatedAt
    )
      return null;
    return JSON.stringify([binding.revision, binding.owner]);
  }
  const release = lifecycle?.latestRelease;
  if (
    !release ||
    !Number.isSafeInteger(release.revision) ||
    release.revision <= 0 ||
    typeof release.version !== 'string' ||
    !release.version ||
    typeof release.status !== 'string' ||
    !release.status ||
    typeof release.publishedAt !== 'string' ||
    !release.publishedAt ||
    (release.yankedAt !== null && typeof release.yankedAt !== 'string')
  )
    return null;
  return JSON.stringify([
    release.revision,
    release.version,
    release.status,
    release.publishedAt,
    release.yankedAt
  ]);
}

export function isGovernanceAction(
  value: unknown
): value is RegistryGovernanceAction {
  if (typeof value !== 'object' || value === null) return false;
  const item = value as RegistryGovernanceAction;
  return (
    typeof item.key === 'string' &&
    item.key.length > 0 &&
    typeof item.reasonRequired === 'boolean' &&
    typeof item.reasonCodeRequired === 'boolean' &&
    Array.isArray(item.reasonCodes) &&
    item.reasonCodes.every((code) => typeof code === 'string') &&
    typeof item.destructive === 'boolean'
  );
}

function stringList(value: unknown): value is string[] {
  return (
    Array.isArray(value) && value.every((item) => typeof item === 'string')
  );
}

export function requireGovernanceStatus(
  status: RegistryPublishStatusContract,
  requestId: string,
  slug: string,
  minimumRevision: number
): RegistryPublishStatusContract {
  if (
    !status ||
    status.request_id !== requestId ||
    status.slug !== slug ||
    !Number.isSafeInteger(status.revision) ||
    status.revision <= 0 ||
    status.revision < minimumRevision ||
    typeof status.version !== 'string' ||
    !status.version ||
    typeof status.status !== 'string' ||
    typeof status.accepted !== 'boolean' ||
    !stringList(status.warnings) ||
    !stringList(status.errors) ||
    typeof status.approvalOverrideRequired !== 'boolean' ||
    (status.approvalPublisherId !== null &&
      (typeof status.approvalPublisherId !== 'string' ||
        !status.approvalPublisherId.trim())) ||
    !stringList(status.approvalOverrideReasonCodes) ||
    !Array.isArray(status.governanceActions) ||
    !status.governanceActions.every(isGovernanceAction) ||
    (status.governanceActions.some((item) => item.key === 'approve') &&
      !status.approvalPublisherId) ||
    new Set(status.governanceActions.map((action) => action.key)).size !==
      status.governanceActions.length
  ) {
    throw new Error(
      'Registry status does not match the selected request or reviewed revision'
    );
  }
  return status;
}

/** Only a matching owner receipt settles a command, including a non-accepted
 * result. The request schema version belongs to the request, not the receipt. */
export function requireGovernanceReceipt(
  result: RegistryMutationResult,
  command: GovernanceCommand
): RegistryMutationResult {
  const requestAction = REQUEST_GOVERNANCE_ACTIONS.has(command.action);
  const lifecycleStatus = command.dryRun
    ? 'dry_run'
    : command.action === 'owner_transfer'
      ? 'owner_transferred'
      : command.action === 'yank'
        ? 'yanked'
        : command.action === 'unyank'
          ? 'active'
          : undefined;
  if (
    !result ||
    result.action !== command.action ||
    result.dry_run !== command.dryRun ||
    result.slug !== command.slug ||
    result.version !== command.version ||
    (requestAction && result.request_id !== command.requestId) ||
    (command.action === 'owner_transfer' && result.request_id != null) ||
    (!requestAction && result.accepted && result.status !== lifecycleStatus) ||
    typeof result.accepted !== 'boolean' ||
    !stringList(result.warnings) ||
    !stringList(result.errors) ||
    (result.status != null && typeof result.status !== 'string') ||
    (result.next_step != null && typeof result.next_step !== 'string')
  ) {
    throw new Error('Governance receipt does not match the dispatched command');
  }
  return result;
}
