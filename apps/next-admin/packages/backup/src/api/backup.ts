import { GraphqlError, graphqlRequest } from '@/lib/graphql';

export interface ArchiveSummary {
  archiveSha256: string;
  archiveBytes: string;
  registeredAt: string;
  formatVersion: number;
  postgresMajor: number;
  moduleCount: number;
  objectCount: number;
}

export interface Overview {
  records: ArchiveSummary[];
  nextAfter: string | null;
  schedule: {
    revision: string;
    enabled: boolean;
    firstDueEpoch: string;
    intervalHours: number;
  } | null;
  observedEpoch: string;
  dueEpoch: string | null;
  outstanding: { claimId: string; dueEpoch: string } | null;
  captureAuthorized: false;
  restoreAuthorized: false;
}

export const OVERVIEW_QUERY = `
query BackupOverview($after: String, $limit: Int) {
  backupOverview(after: $after, limit: $limit) {
    records {
      archiveSha256
      archiveBytes
      registeredAt
      formatVersion
      postgresMajor
      moduleCount
      objectCount
    }
    nextAfter
    schedule {
      revision
      enabled
      firstDueEpoch
      intervalHours
    }
    observedEpoch
    dueEpoch
    outstanding {
      claimId
      dueEpoch
    }
    captureAuthorized
    restoreAuthorized
  }
}
`;

type Scope = {
  tenantId: string;
  tenantSlug: string;
  expectedSessionId: string;
};

export async function getOverview(
  scope: Scope,
  after: string | null
): Promise<Overview> {
  try {
    const data = await graphqlRequest<
      { after: string | null; limit: number },
      { backupOverview: Overview }
    >(OVERVIEW_QUERY, { after, limit: 25 }, undefined, scope.tenantSlug, {
      tenantId: scope.tenantId,
      expectedSessionId: scope.expectedSessionId
    });
    const overview = data.backupOverview;
    if (
      !overview ||
      !Array.isArray(overview.records) ||
      overview.captureAuthorized !== false ||
      overview.restoreAuthorized !== false
    ) {
      throw new Error('unavailable');
    }
    return overview;
  } catch (error) {
    // The shared gateway/GraphQL client alone transports auth. Never publish its raw error.
    if (error instanceof GraphqlError) {
      if (
        ['PERMISSION_DENIED', 'UNAUTHENTICATED', 'UNAUTHORIZED'].includes(
          error.code ?? ''
        )
      )
        throw new Error('forbidden');
      if (error.code === 'BAD_USER_INPUT') throw new Error('invalid');
    }
    throw new Error('unavailable');
  }
}

export interface ScheduleConfiguration {
  revision: string;
  enabled: boolean;
  firstDueEpoch: string;
  intervalHours: number;
  vaultId: string;
}
export interface ScheduleSettings {
  schedule: ScheduleConfiguration | null;
  observedEpoch: string;
  enrolledVaultIds: string[];
  captureAuthorized: false;
  restoreAuthorized: false;
}
export interface ScheduleChange {
  requestId: string;
  expectedRevision: string;
  enabled: boolean;
  firstDueEpoch: string;
  intervalHours: number;
  vaultId: string;
}
export interface ScheduleReceipt {
  requestId: string;
  schedule: ScheduleConfiguration;
  captureAuthorized: false;
  restoreAuthorized: false;
}

export const SCHEDULE_SETTINGS_QUERY = `
query BackupScheduleSettings {
  backupScheduleSettings {
    schedule {
      revision
      enabled
      firstDueEpoch
      intervalHours
      vaultId
    }
    observedEpoch
    enrolledVaultIds
    captureAuthorized
    restoreAuthorized
  }
}
`;
export const CHANGE_SCHEDULE_QUERY = `
mutation BackupChangeSchedule($input: BackupScheduleChangeInput!) {
  backupChangeSchedule(input: $input) {
    requestId
    schedule {
      revision
      enabled
      firstDueEpoch
      intervalHours
      vaultId
    }
    captureAuthorized
    restoreAuthorized
  }
}
`;

const MAX_REVISION = BigInt('9223372036854775807');
const MAX_EPOCH = BigInt('253402300799');
function decimal(
  value: unknown,
  minimum: bigint,
  maximum: bigint
): value is string {
  return (
    typeof value === 'string' &&
    /^(0|[1-9][0-9]{0,18})$/.test(value) &&
    BigInt(value) >= minimum &&
    BigInt(value) <= maximum
  );
}
function uuid(value: unknown): value is string {
  return (
    typeof value === 'string' &&
    /^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/.test(
      value
    ) &&
    value !== '00000000-0000-0000-0000-000000000000'
  );
}
function validConfiguration(
  c: ScheduleConfiguration | null | undefined
): c is ScheduleConfiguration {
  return (
    !!c &&
    decimal(c.revision, BigInt(1), MAX_REVISION) &&
    typeof c.enabled === 'boolean' &&
    decimal(c.firstDueEpoch, BigInt(1), MAX_EPOCH) &&
    Number.isInteger(c.intervalHours) &&
    c.intervalHours >= 1 &&
    c.intervalHours <= 168 &&
    uuid(c.vaultId)
  );
}

function scheduleError(error: unknown): never {
  if (error instanceof GraphqlError) {
    if (
      ['PERMISSION_DENIED', 'UNAUTHENTICATED', 'UNAUTHORIZED'].includes(
        error.code ?? ''
      )
    )
      throw new Error('forbidden');
    if (error.code === 'BAD_USER_INPUT') throw new Error('invalid');
    if (error.code === 'CONFLICT') throw new Error('conflict');
  }
  throw new Error('unavailable');
}

export async function getScheduleSettings(
  scope: Scope
): Promise<ScheduleSettings> {
  try {
    const data = await graphqlRequest<
      Record<string, never>,
      { backupScheduleSettings: ScheduleSettings }
    >(SCHEDULE_SETTINGS_QUERY, {}, undefined, scope.tenantSlug, {
      tenantId: scope.tenantId,
      expectedSessionId: scope.expectedSessionId
    });
    const s = data.backupScheduleSettings;
    if (
      !s ||
      !decimal(s.observedEpoch, BigInt(1), MAX_EPOCH) ||
      s.captureAuthorized !== false ||
      s.restoreAuthorized !== false ||
      !Array.isArray(s.enrolledVaultIds) ||
      s.enrolledVaultIds.length > 100 ||
      s.enrolledVaultIds.some(
        (id, index) =>
          !uuid(id) || (index > 0 && s.enrolledVaultIds[index - 1] >= id)
      ) ||
      (s.schedule !== null &&
        (!validConfiguration(s.schedule) ||
          !s.enrolledVaultIds.includes(s.schedule.vaultId)))
    )
      throw new Error('unavailable');
    return s;
  } catch (error) {
    return scheduleError(error);
  }
}

export async function changeSchedule(
  scope: Scope,
  input: ScheduleChange
): Promise<ScheduleReceipt> {
  if (
    !uuid(input.requestId) ||
    !uuid(input.vaultId) ||
    !decimal(input.expectedRevision, BigInt(0), MAX_REVISION - BigInt(1)) ||
    !decimal(input.firstDueEpoch, BigInt(1), MAX_EPOCH) ||
    typeof input.enabled !== 'boolean' ||
    !Number.isInteger(input.intervalHours) ||
    input.intervalHours < 1 ||
    input.intervalHours > 168
  )
    throw new Error('invalid');
  try {
    const data = await graphqlRequest<
      { input: ScheduleChange },
      { backupChangeSchedule: ScheduleReceipt }
    >(CHANGE_SCHEDULE_QUERY, { input }, undefined, scope.tenantSlug, {
      tenantId: scope.tenantId,
      expectedSessionId: scope.expectedSessionId
    });
    const r = data.backupChangeSchedule;
    if (
      !r ||
      r.requestId !== input.requestId ||
      r.captureAuthorized !== false ||
      r.restoreAuthorized !== false ||
      !validConfiguration(r.schedule) ||
      r.schedule.revision !==
        (BigInt(input.expectedRevision) + BigInt(1)).toString() ||
      r.schedule.enabled !== input.enabled ||
      r.schedule.firstDueEpoch !== input.firstDueEpoch ||
      r.schedule.intervalHours !== input.intervalHours ||
      r.schedule.vaultId !== input.vaultId
    )
      throw new Error('unavailable');
    return r;
  } catch (error) {
    return scheduleError(error);
  }
}

export type ManualState =
  'PENDING' | 'CLAIMED' | 'PUBLISHED' | 'ABANDONED' | 'CANCELLED' | 'EXPIRED';
export interface ManualRequest {
  requestId: string;
  vaultId: string;
}
export interface ManualSettings {
  vaultId: string;
  captureAuthorized: false;
  restoreAuthorized: false;
}
export interface ManualStatus {
  requestId: string;
  vaultId: string;
  acceptedEpoch: string;
  expiresEpoch: string;
  state: ManualState;
  resolvedEpoch: string | null;
  claimId: string | null;
  claimedEpoch: string | null;
  archiveSha256: string | null;
  captureAuthorized: false;
  restoreAuthorized: false;
}
export const MANUAL_SETTINGS_QUERY = `
query BackupManualCaptureSettings {
  backupManualCaptureSettings {
    vaultId
    captureAuthorized
    restoreAuthorized
  }
}
`;
export const MANUAL_REQUEST_QUERY = `
mutation BackupRequestCapture($input: BackupManualCaptureInput!) {
  backupRequestCapture(input: $input) {
    requestId
    vaultId
    acceptedEpoch
    expiresEpoch
    state
    resolvedEpoch
    claimId
    claimedEpoch
    archiveSha256
    captureAuthorized
    restoreAuthorized
  }
}
`;
export const MANUAL_STATUS_QUERY = `
query BackupManualCaptureStatus($requestId: UUID!) {
  backupManualCaptureStatus(requestId: $requestId) {
    requestId
    vaultId
    acceptedEpoch
    expiresEpoch
    state
    resolvedEpoch
    claimId
    claimedEpoch
    archiveSha256
    captureAuthorized
    restoreAuthorized
  }
}
`;
export const MANUAL_CANCEL_QUERY = `
mutation BackupCancelCapture($requestId: UUID!) {
  backupCancelCapture(requestId: $requestId) {
    requestId
    vaultId
    acceptedEpoch
    expiresEpoch
    state
    resolvedEpoch
    claimId
    claimedEpoch
    archiveSha256
    captureAuthorized
    restoreAuthorized
  }
}
`;

export function validManualId(id: unknown): id is string {
  return uuid(id);
}

function manualError(error: unknown): never {
  if (error instanceof GraphqlError) {
    if (error.code === 'NOT_FOUND') throw new Error('not-found');
  }
  return scheduleError(error);
}

export function validateManualStatus(
  status: ManualStatus | null | undefined,
  id: string,
  expectedVault?: string
): ManualStatus {
  if (
    !status ||
    !uuid(id) ||
    status.requestId !== id ||
    !uuid(status.vaultId) ||
    (expectedVault !== undefined && status.vaultId !== expectedVault) ||
    !decimal(status.acceptedEpoch, BigInt(1), MAX_EPOCH) ||
    !decimal(status.expiresEpoch, BigInt(1), MAX_EPOCH) ||
    BigInt(status.expiresEpoch) - BigInt(status.acceptedEpoch) !==
      BigInt(300) ||
    status.captureAuthorized !== false ||
    status.restoreAuthorized !== false ||
    (status.resolvedEpoch !== null &&
      !decimal(status.resolvedEpoch, BigInt(1), MAX_EPOCH)) ||
    (status.claimedEpoch !== null &&
      !decimal(status.claimedEpoch, BigInt(1), MAX_EPOCH)) ||
    (status.claimId !== null && !uuid(status.claimId))
  ) {
    throw new Error('unavailable');
  }
  const accepted = BigInt(status.acceptedEpoch);
  const expires = BigInt(status.expiresEpoch);
  const within = (epoch: string | null) =>
    epoch !== null && BigInt(epoch) >= accepted && BigInt(epoch) < expires;
  const noClaim =
    status.claimId === null &&
    status.claimedEpoch === null &&
    status.archiveSha256 === null;
  const claimed =
    status.claimId !== null &&
    within(status.claimedEpoch) &&
    status.resolvedEpoch === null;
  let valid = false;
  switch (status.state) {
    case 'PENDING':
      valid = noClaim && status.resolvedEpoch === null;
      break;
    case 'CANCELLED':
      valid = noClaim && within(status.resolvedEpoch);
      break;
    case 'EXPIRED':
      valid =
        noClaim &&
        (status.resolvedEpoch === null ||
          BigInt(status.resolvedEpoch) >= BigInt(status.expiresEpoch));
      break;
    case 'CLAIMED':
    case 'ABANDONED':
      valid = claimed && status.archiveSha256 === null;
      break;
    case 'PUBLISHED':
      valid =
        claimed &&
        typeof status.archiveSha256 === 'string' &&
        /^[a-f0-9]{64}$/.test(status.archiveSha256);
      break;
  }
  if (!valid) throw new Error('unavailable');
  return status;
}

async function manualCall<V extends Record<string, unknown>, T>(
  scope: Scope,
  query: string,
  variables: V
): Promise<T> {
  try {
    return await graphqlRequest<V, T>(
      query,
      variables,
      undefined,
      scope.tenantSlug,
      {
        tenantId: scope.tenantId,
        expectedSessionId: scope.expectedSessionId
      }
    );
  } catch (error) {
    return manualError(error);
  }
}

export async function getManualSettings(scope: Scope): Promise<ManualSettings> {
  const result = await manualCall<
    Record<string, never>,
    { backupManualCaptureSettings: ManualSettings }
  >(scope, MANUAL_SETTINGS_QUERY, {});
  const settings = result.backupManualCaptureSettings;
  if (
    !settings ||
    !uuid(settings.vaultId) ||
    settings.captureAuthorized !== false ||
    settings.restoreAuthorized !== false
  )
    throw new Error('unavailable');
  return settings;
}

export async function requestManualCapture(
  scope: Scope,
  input: ManualRequest
): Promise<ManualStatus> {
  if (!uuid(input.requestId) || !uuid(input.vaultId))
    throw new Error('invalid');
  const result = await manualCall<
    { input: ManualRequest },
    { backupRequestCapture: ManualStatus }
  >(scope, MANUAL_REQUEST_QUERY, { input });
  return validateManualStatus(
    result.backupRequestCapture,
    input.requestId,
    input.vaultId
  );
}

export async function getManualStatus(
  scope: Scope,
  requestId: string,
  expectedVault?: string
): Promise<ManualStatus> {
  if (!uuid(requestId)) throw new Error('invalid');
  const result = await manualCall<
    { requestId: string },
    { backupManualCaptureStatus: ManualStatus }
  >(scope, MANUAL_STATUS_QUERY, { requestId });
  return validateManualStatus(
    result.backupManualCaptureStatus,
    requestId,
    expectedVault
  );
}

export async function cancelManualCapture(
  scope: Scope,
  requestId: string,
  expectedVault?: string
): Promise<ManualStatus> {
  if (!uuid(requestId)) throw new Error('invalid');
  const result = await manualCall<
    { requestId: string },
    { backupCancelCapture: ManualStatus }
  >(scope, MANUAL_CANCEL_QUERY, { requestId });
  const status = validateManualStatus(
    result.backupCancelCapture,
    requestId,
    expectedVault
  );
  if (status.state !== 'CANCELLED') throw new Error('unavailable');
  return status;
}

export type VersionRelation =
  'NOT_COMPARABLE' | 'UNKNOWN_SOURCE' | 'EQUAL' | 'DIFFERENT';
export interface RestoreModuleReview {
  slug: string;
  sourceAlwaysOn: boolean | null;
  sourceDefaultEnabled: boolean | null;
  sourceDeclaredVersion: string | null;
  sourceRegistryVersion: string | null;
  targetAlwaysOn: boolean | null;
  targetRegistryVersion: string | null;
  versionRelation: VersionRelation;
}
export interface RestoreReview {
  archiveSha256: string;
  sourceCompositionSha256: string;
  migrationJournalSha256: string;
  migrationCount: number;
  modules: RestoreModuleReview[];
  membershipComplete: boolean;
  migrationCompatibilityVerified: false;
  restoreAuthorized: false;
}
export const RESTORE_REVIEW_QUERY = `
query BackupRestoreReview($archiveSha256: String!) {
  backupRestoreReview(archiveSha256: $archiveSha256) {
    archiveSha256
    sourceCompositionSha256
    migrationJournalSha256
    migrationCount
    membershipComplete
    migrationCompatibilityVerified
    restoreAuthorized
    modules {
      slug
      sourceAlwaysOn
      sourceDefaultEnabled
      sourceDeclaredVersion
      sourceRegistryVersion
      targetAlwaysOn
      targetRegistryVersion
      versionRelation
    }
  }
}
`;

function digest(value: unknown): value is string {
  return (
    typeof value === 'string' &&
    value.length === 64 &&
    /^[0-9a-f]{64}$/.test(value)
  );
}
function nullableBoolean(value: unknown): boolean {
  return value === null || typeof value === 'boolean';
}
function nullableVersion(value: unknown, declared = false): boolean {
  return (
    value === null ||
    (typeof value === 'string' &&
      value.length > 0 &&
      value.length <= 128 &&
      !(declared ? /[^a-zA-Z0-9.+_=^~<>*, -]/ : /[^a-zA-Z0-9.+_-]/).test(value))
  );
}
function expectedRelation(row: RestoreModuleReview): VersionRelation {
  if (row.sourceAlwaysOn === null || row.targetRegistryVersion === null)
    return 'NOT_COMPARABLE';
  if (row.sourceRegistryVersion === null) return 'UNKNOWN_SOURCE';
  return row.sourceRegistryVersion === row.targetRegistryVersion
    ? 'EQUAL'
    : 'DIFFERENT';
}

function onlyWireFields(value: object, fields: string[]): boolean {
  return Object.keys(value).every(
    (key) =>
      fields.includes(key) ||
      (key === '__typename' &&
        typeof (value as Record<string, unknown>)[key] === 'string')
  );
}

// Mirrors the portable owner's diagnostic validation, including explicit nulls.
export function validateRestoreReview(
  value: RestoreReview | null | undefined,
  sha: string
): RestoreReview {
  if (
    !value ||
    !onlyWireFields(value, [
      'archiveSha256',
      'sourceCompositionSha256',
      'migrationJournalSha256',
      'migrationCount',
      'modules',
      'membershipComplete',
      'migrationCompatibilityVerified',
      'restoreAuthorized'
    ]) ||
    !digest(sha) ||
    value.archiveSha256 !== sha ||
    !digest(value.sourceCompositionSha256) ||
    !digest(value.migrationJournalSha256) ||
    !Number.isInteger(value.migrationCount) ||
    value.migrationCount < 1 ||
    value.migrationCount > 4096 ||
    value.migrationCompatibilityVerified !== false ||
    value.restoreAuthorized !== false ||
    !Array.isArray(value.modules) ||
    value.modules.length > 512 ||
    !value.modules.every(
      (row, index) =>
        !!row &&
        onlyWireFields(row, [
          'slug',
          'sourceAlwaysOn',
          'sourceDefaultEnabled',
          'sourceDeclaredVersion',
          'sourceRegistryVersion',
          'targetAlwaysOn',
          'targetRegistryVersion',
          'versionRelation'
        ]) &&
        typeof row.slug === 'string' &&
        /^[a-z0-9](?:[a-z0-9_]{0,46}[a-z0-9])?$/.test(row.slug) &&
        !/[^a-z0-9_]/.test(row.slug) &&
        (index === 0 || value.modules[index - 1].slug < row.slug) &&
        nullableBoolean(row.sourceAlwaysOn) &&
        nullableBoolean(row.sourceDefaultEnabled) &&
        nullableBoolean(row.targetAlwaysOn) &&
        nullableVersion(row.sourceDeclaredVersion, true) &&
        nullableVersion(row.sourceRegistryVersion) &&
        nullableVersion(row.targetRegistryVersion) &&
        (row.sourceAlwaysOn !== null || row.targetAlwaysOn !== null) &&
        (row.sourceAlwaysOn !== null ||
          (row.sourceDefaultEnabled === null &&
            row.sourceDeclaredVersion === null &&
            row.sourceRegistryVersion === null)) &&
        (row.sourceAlwaysOn !== true || row.sourceDefaultEnabled === true) &&
        (row.targetAlwaysOn !== null) ===
          (row.targetRegistryVersion !== null) &&
        row.versionRelation === expectedRelation(row)
    )
  )
    throw new Error('unavailable');
  const source = value.modules.filter((row) => row.sourceAlwaysOn !== null);
  const target = value.modules.filter((row) => row.targetAlwaysOn !== null);
  if (
    source.length < 1 ||
    source.length > 256 ||
    target.length < 1 ||
    target.length > 256 ||
    !target.some(
      (row) => row.slug === 'backup' && row.targetAlwaysOn === true
    ) ||
    value.membershipComplete !==
      source.every((row) => row.targetAlwaysOn !== null)
  )
    throw new Error('unavailable');
  return value;
}
export async function getRestoreReview(
  scope: Scope,
  archiveSha256: string
): Promise<RestoreReview> {
  if (!digest(archiveSha256)) throw new Error('invalid');
  try {
    const result = await graphqlRequest<
      { archiveSha256: string },
      { backupRestoreReview: RestoreReview }
    >(RESTORE_REVIEW_QUERY, { archiveSha256 }, undefined, scope.tenantSlug, {
      tenantId: scope.tenantId,
      expectedSessionId: scope.expectedSessionId
    });
    return validateRestoreReview(result.backupRestoreReview, archiveSha256);
  } catch (error) {
    if (error instanceof GraphqlError) {
      if (error.code === 'CONFLICT') throw new Error('passport-required');
      if (error.code === 'NOT_FOUND') throw new Error('not-found');
    }
    return scheduleError(error);
  }
}
