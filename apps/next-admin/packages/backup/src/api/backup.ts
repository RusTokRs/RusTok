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
