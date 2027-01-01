'use client';

import * as React from 'react';
import {
  Card,
  CardContent,
  CardDescription,
  CardHeader,
  CardTitle
} from '@/shared/ui/shadcn/card';
import { Button } from '@/shared/ui/shadcn/button';
import { Badge } from '@/shared/ui/shadcn/badge';
import { AdminGraphqlGatewayError } from '@/shared/api/graphql';
import { isCanonicalSessionId } from '@/shared/api/auth-session';
import { useFormatter, useTranslations } from '@rustok/next-fluent/client';
import { IconRefresh, IconShieldLock, IconTrash } from '@tabler/icons-react';
import { toast } from '@/shared/ui/toast/store';

export interface SessionRecord {
  id: string;
  ipAddress: string | null;
  userAgent: string | null;
  lastUsedAt: string | null;
  expiresAt: string;
  createdAt: string;
  current: boolean;
}

interface SessionsResponse {
  sessions?: { sessions?: unknown } | null;
}

const SESSION_DISPLAY_LIMIT = 50;

const SESSIONS_QUERY = `
query Sessions($limit: Int, $after: String) {
  sessions(limit: $limit, after: $after) {
    sessions {
      id
      ipAddress
      userAgent
      lastUsedAt
      expiresAt
      createdAt
      current
    }
  }
}
`;

const REVOKE_SESSION_MUTATION = `
mutation RevokeSession($sessionId: String!) {
  revokeSession(sessionId: $sessionId) {
    success
    revoked
  }
}
`;

const REVOKE_ALL_SESSIONS_MUTATION = `
mutation RevokeAllSessions {
  revokeAllSessions {
    success
    revokedCount
  }
}
`;

export type ProfileGraphqlRequest = <V, T>(
  query: string,
  variables?: V
) => Promise<T>;

type SessionList =
  | { kind: 'loading' | 'failed' }
  | {
      kind: 'ready';
      sessions: SessionRecord[];
      after: string | null;
      nextAfter: string | null;
    };

function isSessionRecord(value: unknown): value is SessionRecord {
  if (typeof value !== 'object' || value === null) return false;
  const row = value as Record<keyof SessionRecord, unknown>;
  return (
    isCanonicalSessionId(row.id) &&
    typeof row.current === 'boolean' &&
    typeof row.createdAt === 'string' &&
    typeof row.expiresAt === 'string' &&
    [row.ipAddress, row.userAgent, row.lastUsedAt].every(
      (field) => field === null || typeof field === 'string'
    )
  );
}

function observeSessions(
  value: unknown,
  expectedSessionId: string,
  after: string | null
): Extract<SessionList, { kind: 'ready' }> | null {
  if (
    !Array.isArray(value) ||
    value.length === 0 ||
    value.length > SESSION_DISPLAY_LIMIT + 1 ||
    !value.every(isSessionRecord)
  )
    return null;

  if (
    !value[0].current ||
    value[0].id !== expectedSessionId ||
    value.slice(1).some((row) => row.current || row.id === after) ||
    new Set(value.map((row) => row.id)).size !== value.length
  )
    return null;

  return {
    kind: 'ready',
    sessions: value.slice(0, SESSION_DISPLAY_LIMIT),
    after,
    nextAfter:
      value.length > SESSION_DISPLAY_LIMIT
        ? value[SESSION_DISPLAY_LIMIT - 1].id
        : null
  };
}

const SESSION_INSTANT_PATTERN =
  /^\d{4}-\d{2}-\d{2}T\d{2}:\d{2}:\d{2}(?:\.\d+)?(?:Z|[+-]\d{2}:\d{2})$/;

export function SessionsCard({
  expectedSessionId,
  request,
  profileBusy,
  beginMutation
}: {
  expectedSessionId: string;
  request: ProfileGraphqlRequest;
  profileBusy: boolean;
  beginMutation: () => (() => void) | null;
}) {
  const t = useTranslations('profile');
  const securityT = useTranslations('security');
  const formatter = useFormatter();
  function sessionTime(value: string | null): string {
    if (value === null) return securityT('sessionNotRecorded');
    const millis = SESSION_INSTANT_PATTERN.test(value)
      ? Date.parse(value)
      : NaN;
    if (!Number.isFinite(millis)) return securityT('sessionTimeUnavailable');
    return formatter.dateTime(millis, {
      dateStyle: 'medium',
      timeStyle: 'short',
      timeZone: 'UTC'
    });
  }

  const [list, setList] = React.useState<SessionList>({ kind: 'loading' });
  const [revoking, setRevoking] = React.useState<{ id: string | null } | null>(
    null
  );
  const lease = React.useRef<symbol | null>(null);
  const inFlight = React.useRef(false);

  React.useLayoutEffect(() => {
    lease.current = Symbol();
    return () => {
      lease.current = null;
      inFlight.current = false;
    };
  }, []);

  const fetchSessions = React.useCallback(
    async (after: string | null = null) => {
      const currentLease = lease.current;
      if (!currentLease || inFlight.current) return;
      inFlight.current = true;
      setList({ kind: 'loading' });
      try {
        const data = await request<
          { limit: number; after: string | null },
          SessionsResponse
        >(SESSIONS_QUERY, { limit: SESSION_DISPLAY_LIMIT + 1, after });
        if (lease.current !== currentLease) return;
        const observation = observeSessions(
          data.sessions?.sessions,
          expectedSessionId,
          after
        );
        setList(observation ?? { kind: 'failed' });
      } catch {
        if (lease.current === currentLease) setList({ kind: 'failed' });
      } finally {
        if (lease.current === currentLease) inFlight.current = false;
      }
    },
    [expectedSessionId, request]
  );

  React.useEffect(() => {
    void fetchSessions();
  }, [fetchSessions]);

  async function revoke(id: string | null) {
    const currentLease = lease.current;
    if (
      !currentLease ||
      inFlight.current ||
      profileBusy ||
      list.kind !== 'ready'
    )
      return;
    if (
      !list.sessions.some(
        (session) => !session.current && (id === null || session.id === id)
      )
    )
      return;

    const release = beginMutation();
    if (!release) return;
    inFlight.current = true;
    setRevoking({ id });
    let refreshList = false;
    try {
      if (id === null) {
        const { revokeAllSessions } = await request<
          undefined,
          {
            revokeAllSessions: { success: boolean; revokedCount: number };
          }
        >(REVOKE_ALL_SESSIONS_MUTATION);
        if (lease.current !== currentLease) return;
        if (
          revokeAllSessions?.success !== true ||
          !Number.isSafeInteger(revokeAllSessions.revokedCount) ||
          revokeAllSessions.revokedCount < 0
        )
          throw new Error('Unconfirmed revocation');
        toast.success(
          t(
            revokeAllSessions.revokedCount > 0
              ? 'sessionsRevoked'
              : 'sessionAlreadyEnded'
          )
        );
      } else {
        const { revokeSession } = await request<
          { sessionId: string },
          {
            revokeSession: { success: boolean; revoked: boolean };
          }
        >(REVOKE_SESSION_MUTATION, { sessionId: id });
        if (lease.current !== currentLease) return;
        if (
          revokeSession?.success !== true ||
          typeof revokeSession.revoked !== 'boolean'
        ) {
          throw new Error('Unconfirmed revocation');
        }
        toast.success(
          t(revokeSession.revoked ? 'sessionRevoked' : 'sessionAlreadyEnded')
        );
      }
      refreshList = true;
    } catch (error) {
      if (lease.current !== currentLease) return;
      setList({ kind: 'failed' });
      toast.error(
        t(
          error instanceof AdminGraphqlGatewayError &&
            error.dispatch !== 'unknown'
            ? 'sessionOperationNotSent'
            : 'sessionRevocationUnconfirmed'
        )
      );
    } finally {
      release();
      if (lease.current === currentLease) {
        inFlight.current = false;
        setRevoking(null);
        if (refreshList) void fetchSessions();
      }
    }
  }

  const sessions = list.kind === 'ready' ? list.sessions : [];
  const isLoading = list.kind === 'loading';
  const actionsDisabled = isLoading || revoking !== null || profileBusy;
  const isRevokingAll = revoking !== null && revoking.id === null;
  const otherSessionsCount = sessions.filter(
    (session) => !session.current
  ).length;

  return (
    <Card className='col-span-full'>
      <CardHeader className='flex flex-col gap-2 pb-3 sm:flex-row sm:items-center sm:justify-between'>
        <div>
          <CardTitle className='flex items-center gap-2 text-base font-semibold'>
            <IconShieldLock className='text-primary h-4 w-4' />
            {securityT('sessionsTitle')}
            {list.kind === 'ready' && !list.after && !list.nextAfter
              ? ` (${sessions.length})`
              : ''}
          </CardTitle>
          <CardDescription>{securityT('sessionsSubtitle')}</CardDescription>
        </div>
        <div className='flex items-center gap-2'>
          <Button
            variant='outline'
            size='sm'
            onClick={() => void fetchSessions()}
            disabled={actionsDisabled}
            className='h-8 px-2.5 text-xs'
          >
            <IconRefresh
              className={`mr-1 h-3.5 w-3.5 ${isLoading ? 'animate-spin' : ''}`}
            />
            Refresh
          </Button>
          {otherSessionsCount > 0 && (
            <Button
              variant='destructive'
              size='sm'
              onClick={() => void revoke(null)}
              disabled={actionsDisabled}
              className='h-8 px-2.5 text-xs'
            >
              <IconTrash className='mr-1 h-3.5 w-3.5' />
              {isRevokingAll ? 'Revoking...' : 'Sign Out All Other Sessions'}
            </Button>
          )}
        </div>
      </CardHeader>
      <CardContent>
        {isLoading && sessions.length === 0 ? (
          <div className='text-muted-foreground animate-pulse py-8 text-center text-sm'>
            Loading active sessions...
          </div>
        ) : list.kind === 'failed' ? (
          <div
            role='alert'
            className='text-muted-foreground py-8 text-center text-sm'
          >
            {t('sessionListError')}
          </div>
        ) : (
          <div className='bg-card divide-y overflow-hidden rounded-lg border'>
            {sessions.map((session) => {
              const isCurrent = session.current;
              const isRevoking = revoking?.id === session.id;

              return (
                <div
                  key={session.id}
                  className='hover:bg-muted/40 flex flex-col justify-between gap-3 p-3.5 transition-colors sm:flex-row sm:items-center'
                >
                  <div className='min-w-0 space-y-1'>
                    <div className='flex flex-wrap items-center gap-2'>
                      <span className='text-foreground text-sm font-semibold'>
                        {securityT('sessionLabel')}
                      </span>
                      {isCurrent && (
                        <Badge
                          variant='outline'
                          className='border-emerald-500/30 bg-emerald-50 py-0 text-[10px] text-emerald-700 dark:bg-emerald-950/40 dark:text-emerald-300'
                        >
                          {securityT('sessionCurrent')}
                        </Badge>
                      )}
                    </div>
                    <dl className='text-muted-foreground flex flex-wrap gap-x-3 gap-y-1 text-xs'>
                      <div>
                        <dt className='inline'>{securityT('sessionIp')}: </dt>
                        <dd className='inline'>
                          {session.ipAddress?.trim() ||
                            securityT('sessionNotRecorded')}
                        </dd>
                      </div>
                      <div>
                        <dt className='inline'>
                          {securityT('sessionCreatedUtc')}:{' '}
                        </dt>
                        <dd className='inline'>
                          {sessionTime(session.createdAt)}
                        </dd>
                      </div>
                      <div>
                        <dt className='inline'>
                          {securityT('sessionRefreshedUtc')}:{' '}
                        </dt>
                        <dd className='inline'>
                          {sessionTime(session.lastUsedAt)}
                        </dd>
                      </div>
                      <div>
                        <dt className='inline'>
                          {securityT('sessionExpiresUtc')}:{' '}
                        </dt>
                        <dd className='inline'>
                          {sessionTime(session.expiresAt)}
                        </dd>
                      </div>
                    </dl>
                    <details className='text-muted-foreground text-xs'>
                      <summary className='cursor-pointer'>
                        {securityT('sessionReportedClient')}
                      </summary>
                      <p className='break-all'>
                        {session.userAgent?.trim()
                          ? session.userAgent
                          : securityT('sessionNotRecorded')}
                      </p>
                    </details>
                  </div>

                  <div>
                    {!isCurrent ? (
                      <Button
                        variant='ghost'
                        size='sm'
                        onClick={() => void revoke(session.id)}
                        disabled={actionsDisabled}
                        className='text-destructive hover:bg-destructive/10 h-8 px-2.5 text-xs'
                      >
                        {isRevoking
                          ? securityT('sessionRevoking')
                          : securityT('sessionRevoke')}
                      </Button>
                    ) : null}
                  </div>
                </div>
              );
            })}
          </div>
        )}
        {list.kind === 'ready' && (list.after || list.nextAfter) && (
          <div className='mt-3 flex flex-wrap justify-end gap-2'>
            {list.after && (
              <Button
                variant='outline'
                size='sm'
                disabled={actionsDisabled}
                onClick={() => void fetchSessions()}
              >
                {securityT('sessionsFirst')}
              </Button>
            )}
            {list.nextAfter && (
              <Button
                variant='outline'
                size='sm'
                disabled={actionsDisabled}
                onClick={() => void fetchSessions(list.nextAfter)}
              >
                {securityT('sessionsNext')}
              </Button>
            )}
          </div>
        )}
      </CardContent>
    </Card>
  );
}
