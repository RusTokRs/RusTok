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
