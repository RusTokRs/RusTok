'use client';

import { useCallback, useMemo, useState, type FormEvent } from 'react';
import type { ColumnDef, StockFeatures } from '@tanstack/react-table';
import { useFormatter, useTranslations } from '@rustok/next-fluent/client';
import { useAdminQuery } from '@/shared/hooks/use-admin-query';
import { useAdminSubmission } from '@/shared/hooks/use-admin-submission';
import type { DashboardSessionScope } from '@/shared/hooks/use-dashboard-session-scope';
import {
  AlertDialog,
  AlertDialogCancel,
  AlertDialogContent,
  AlertDialogDescription,
  AlertDialogFooter,
  AlertDialogHeader,
  AlertDialogTitle
} from '@/shared/ui/shadcn/alert-dialog';
import { Badge } from '@/shared/ui/shadcn/badge';
import { Button } from '@/shared/ui/shadcn/button';
import {
  Card,
  CardContent,
  CardHeader,
  CardTitle
} from '@/shared/ui/shadcn/card';
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogFooter,
  DialogHeader,
  DialogTitle
} from '@/shared/ui/shadcn/dialog';
import { Input } from '@/shared/ui/shadcn/input';
import { DataTableShell } from '@/widgets/data-table/data-table-shell';
import { DataTableCursorPagination } from '@/widgets/data-table/data-table-pagination';
import { Label } from '@/shared/ui/shadcn/label';
import {
  Select,
  SelectContent,
  SelectItem,
  SelectTrigger,
  SelectValue
} from '@/shared/ui/shadcn/select';
import {
  issueInvitation,
  loadInviteRoles,
  loadUserInvitations,
  revokeInvitation
} from '../api/invitations';
import {
  buildInvitationLink,
  DEFAULT_INVITE_ROLE,
  EMPTY_INVITE_LEDGER_FILTERS,
  isRevocableInvitation,
  prepareInvite,
  prepareInviteLedgerFilters,
  type InviteLedgerFilters,
  type UserInvitation,
  type UserInviteStatus
} from '../model/user-invitation';

const INVITE_STATUS_LABELS = {
  ISSUED: 'invites.issued',
  USED: 'invites.used',
  EXPIRED: 'invites.expired',
  REVOKED: 'invites.revoked'
} as const;

type Action = { kind: 'issue' } | { kind: 'revoke'; id: string };

export function UserInvitations({
  scope,
  canList,
  canCreate,
  canManage
}: {
  scope: DashboardSessionScope;
  canList: boolean;
  canCreate: boolean;
  canManage: boolean;
}) {
  const t = useTranslations('users');
  const formatter = useFormatter();
  const [action, setAction] = useState<Action | null>(null);
  const [status, setStatus] = useState<UserInviteStatus | null>(null);
  const [searchDraft, setSearchDraft] = useState('');
  const [fromDraft, setFromDraft] = useState('');
  const [throughDraft, setThroughDraft] = useState('');
  const [invalidDates, setInvalidDates] = useState(false);
  const [filters, setFilters] = useState(EMPTY_INVITE_LEDGER_FILTERS);
  const hasFilters = !!(
    filters.search ||
    filters.issuedFrom ||
    filters.issuedThrough
  );
  const [cursors, setCursors] = useState<(string | null)[]>([null]);
  const after = cursors.at(-1) ?? null;
  const [revocation, setRevocation] = useState<'confirmed' | 'unknown' | null>(
    null
  );
  const load = useCallback(
    () =>
      canList
        ? loadUserInvitations(scope, status, after, filters)
        : Promise.resolve(null),
    [canList, scope, status, after, filters]
  );
  const { result, reload } = useAdminQuery(load, {
    retainResultOnReload: false
  });
  const page = result.status === 'ready' ? result.data : null;
  const nextAfter = page?.nextAfter;
  const close = () => setAction(null);
  const target =
    canManage && canList && page && action?.kind === 'revoke'
      ? page?.items.find(
          (invite) => invite.id === action.id && isRevocableInvitation(invite)
        )
      : undefined;

  const columns = useMemo<
    ColumnDef<StockFeatures, UserInvitation, unknown>[]
  >(() => {
    const fields: ColumnDef<StockFeatures, UserInvitation, unknown>[] = [
      { id: 'email', header: t('invites.emailLabel'), accessorKey: 'email' },
      {
        id: 'role',
        header: t('invites.roleColumn'),
        cell: ({ row }) => <Badge variant='outline'>{row.original.role}</Badge>
      },
      {
        id: 'status',
        header: t('invites.status'),
        cell: ({ row }) => (
          <Badge variant='secondary'>
            {t(INVITE_STATUS_LABELS[row.original.status])}
          </Badge>
        )
      },
      {
        id: 'dates',
        header: t('invites.datesUtc'),
        cell: ({ row }) => {
          const { createdAt, consumedAt, revokedAt, expiresAt } = row.original;
          const events = [
            { key: 'issued', label: t('invites.issued'), at: createdAt },
            { key: 'used', label: t('invites.used'), at: consumedAt },
            { key: 'revoked', label: t('invites.revoked'), at: revokedAt },
            { key: 'expires', label: t('invites.expires'), at: expiresAt }
          ];
          return (
            <dl className='space-y-1 text-xs'>
              {events.map(
                ({ key, label, at }) =>
                  at && (
                    <div key={key} className='flex flex-wrap gap-x-2'>
                      <dt className='text-muted-foreground'>{label}</dt>
                      <dd>
                        <time dateTime={at} title={at}>
                          {formatter.dateTime(Date.parse(at), {
                            dateStyle: 'medium',
                            timeStyle: 'medium',
                            timeZone: 'UTC'
                          })}
                        </time>
                      </dd>
                    </div>
                  )
              )}
            </dl>
          );
        }
      }
    ];
    if (canManage) {
      fields.push({
        id: 'actions',
        header: t('invites.actions'),
        cell: ({ row }) =>
          isRevocableInvitation(row.original) && (
            <Button
              type='button'
              size='sm'
              variant='outline'
              disabled={action !== null}
              onClick={() => {
                setRevocation(null);
                setAction({ kind: 'revoke', id: row.original.id });
              }}
            >
              {t('invites.revoke')}
            </Button>
          )
      });
    }
    return fields;
  }, [t, formatter, canManage, action]);

  function applyFilters(next: InviteLedgerFilters | null) {
    if (action || !canList) return;
    if (!next) {
      setInvalidDates(true);
      return;
    }
    setInvalidDates(false);
    setSearchDraft(next.search ?? '');
    setFromDraft(next.issuedFrom ?? '');
    setThroughDraft(next.issuedThrough ?? '');
    if (
      next.search !== filters.search ||
      next.issuedFrom !== filters.issuedFrom ||
      next.issuedThrough !== filters.issuedThrough
    ) {
      setFilters(next);
      setCursors([null]);
    }
    setRevocation(null);
  }

  function selectStatus(value: string) {
    if (
      action ||
      (value !== 'all' && !Object.hasOwn(INVITE_STATUS_LABELS, value))
    )
      return;
    setStatus(value === 'all' ? null : (value as UserInviteStatus));
    setCursors([null]);
  }

  function nextPage(next: string) {
    if (action) return;
    setCursors((current) =>
      current.at(-1) === after && !current.includes(next)
        ? [...current, next]
        : current
    );
  }

  function previousPage() {
    if (action) return;
    setCursors((current) =>
      current.length > 1 && current.at(-1) === after
        ? current.slice(0, -1)
        : current
    );
  }

  function revoked(confirmed: boolean) {
    setRevocation(confirmed ? 'confirmed' : 'unknown');
    close();
    reload();
  }

  return (
    <Card>
      <CardHeader className='flex flex-wrap items-center justify-between gap-2'>
        <CardTitle>{t('invites.title')}</CardTitle>
        <div className='flex flex-wrap gap-2'>
          {canList && (
            <Button
              type='button'
              size='sm'
              variant='outline'
              disabled={action !== null || result.status === 'loading'}
              onClick={() => {
                setRevocation(null);
                setCursors([null]);
                reload();
              }}
            >
              {t('refresh')}
            </Button>
          )}
          {canCreate && (
            <Button
              type='button'
              size='sm'
              disabled={action !== null}
              onClick={() => setAction({ kind: 'issue' })}
            >
              {t('invites.issueButton')}
            </Button>
          )}
        </div>
      </CardHeader>
      {canList && (
        <CardContent className='space-y-3'>
          <form
            className='flex flex-wrap items-center gap-2'
            onSubmit={(event) => {
              event.preventDefault();
              applyFilters(
                prepareInviteLedgerFilters(searchDraft, fromDraft, throughDraft)
              );
            }}
          >
            <Label htmlFor='invite-email-search'>
              {t('invites.searchLabel')}
            </Label>
            <Input
              id='invite-email-search'
              className='w-60'
              maxLength={254}
              autoComplete='off'
              value={searchDraft}
              onChange={(event) => setSearchDraft(event.target.value)}
              placeholder={t('invites.searchPlaceholder')}
              disabled={action !== null}
            />
            <Label htmlFor='invite-issued-from'>
              {t('invites.issuedFrom')}
            </Label>
            <Input
              id='invite-issued-from'
              type='date'
              className='w-40'
              min='0001-01-01'
              max='9999-12-31'
              value={fromDraft}
              onChange={(event) => setFromDraft(event.target.value)}
              aria-invalid={invalidDates}
              disabled={action !== null}
            />
            <Label htmlFor='invite-issued-through'>
              {t('invites.issuedThrough')}
            </Label>
            <Input
              id='invite-issued-through'
              type='date'
              className='w-40'
              min='0001-01-01'
              max='9999-12-31'
              value={throughDraft}
              onChange={(event) => setThroughDraft(event.target.value)}
              aria-invalid={invalidDates}
              disabled={action !== null}
            />
            <Button
              type='submit'
              variant='outline'
              size='sm'
              disabled={action !== null}
            >
              {t('invites.searchSubmit')}
            </Button>
            <Button
              type='button'
              variant='ghost'
              size='sm'
              disabled={
                action !== null ||
                !(
                  searchDraft ||
                  fromDraft ||
                  throughDraft ||
                  hasFilters ||
                  invalidDates
                )
              }
              onClick={() => applyFilters(EMPTY_INVITE_LEDGER_FILTERS)}
            >
              {t('invites.searchClear')}
            </Button>
          </form>
          {invalidDates && (
            <p role='alert' className='text-destructive text-sm'>
              {t('invites.invalidDates')}
            </p>
          )}
          <div className='flex flex-wrap items-center gap-2'>
            <Label htmlFor='invite-status-filter'>{t('invites.status')}</Label>
            <Select
              value={status ?? 'all'}
              onValueChange={selectStatus}
              disabled={action !== null}
            >
              <SelectTrigger id='invite-status-filter' className='w-44'>
                <SelectValue />
              </SelectTrigger>
              <SelectContent>
                <SelectItem value='all'>{t('invites.allStatuses')}</SelectItem>
                {Object.entries(INVITE_STATUS_LABELS).map(([value, label]) => (
                  <SelectItem key={value} value={value}>
                    {t(label)}
                  </SelectItem>
                ))}
              </SelectContent>
            </Select>
          </div>
          {revocation === 'confirmed' && (
            <p role='status'>{t('invites.revoked')}</p>
          )}
          {revocation === 'unknown' && (
            <p role='alert'>{t('invites.revokeUnconfirmed')}</p>
          )}
          {result.status === 'loading' && (
            <p role='status'>{t('invites.loading')}</p>
          )}
          {result.status === 'error' && (
            <p role='alert'>{t('invites.loadError')}</p>
          )}
          {page && (
            <DataTableShell
              ariaLabel={t('invites.title')}
              emptyMessage={t(
                hasFilters || status ? 'invites.noMatches' : 'invites.empty'
              )}
              columns={columns}
              enableSorting={false}
              data={page.items}
              getRowId={(row) => row.id}
              pagination={
                <DataTableCursorPagination
                  onPrevious={
                    cursors.length > 1 && !action ? previousPage : undefined
                  }
                  onNext={
                    nextAfter && !action && !cursors.includes(nextAfter)
                      ? () => nextPage(nextAfter)
                      : undefined
                  }
                />
              }
            />
          )}
        </CardContent>
      )}
      {canCreate && action?.kind === 'issue' && (
        <IssueInvitationDialog
          scope={scope}
          canManage={canManage}
          onClose={close}
          onSettled={canList ? reload : undefined}
        />
      )}
      {target && (
        <RevokeInvitationDialog
          key={target.id}
          scope={scope}
          target={target}
          onClose={close}
          onSettled={revoked}
        />
      )}
    </Card>
  );
}

type IssueResult = { kind: 'issued'; link: string } | { kind: 'unknown' };

function IssueInvitationDialog({
  scope,
  canManage,
  onClose,
  onSettled
}: {
  scope: DashboardSessionScope;
  canManage: boolean;
  onClose: () => void;
  onSettled?: () => void;
}) {
  const t = useTranslations('users');
  const [email, setEmail] = useState('');
  const [roleId, setRoleId] = useState(DEFAULT_INVITE_ROLE);
  const [result, setResult] = useState<IssueResult | null>(null);
  const { mounted, pending, submitting, submit } = useAdminSubmission();
  const loadRoles = useCallback(
    () => (canManage ? loadInviteRoles(scope) : Promise.resolve([])),
    [canManage, scope]
  );
  const { result: roles, reload } = useAdminQuery(loadRoles, {
    retainResultOnReload: false
  });
  const choices = canManage && roles.status === 'ready' ? roles.data : [];
  const input = prepareInvite(email, roleId, choices);

  function close() {
    if (!pending.current) onClose();
  }

  async function save(event: FormEvent<HTMLFormElement>) {
    event.preventDefault();
    if (pending.current || result || !input) return;
    await submit(async () => {
      let receipt: IssueResult;
      try {
        const token = await issueInvitation(scope, input);
        if (!mounted.current) return;
        receipt = {
          kind: 'issued',
          link: buildInvitationLink(
            window.location.origin,
            token,
            scope.tenantSlug
          )
        };
      } catch {
        receipt = { kind: 'unknown' };
      }
      if (!mounted.current) return;
      setResult(receipt);
      onSettled?.();
    });
  }

  return (
    <Dialog
      open
      onOpenChange={(open) => {
        if (!open) close();
      }}
    >
      <DialogContent>
        <DialogHeader>
          <DialogTitle>{t('invites.issueTitle')}</DialogTitle>
          <DialogDescription>{t('invites.subtitle')}</DialogDescription>
        </DialogHeader>
        {result ? (
          <>
            {result.kind === 'issued' ? (
              <div className='grid gap-2'>
                <Label htmlFor='issued-invitation-link'>
                  {t('invites.issuedNotice')}
                </Label>
                <Input
                  id='issued-invitation-link'
                  readOnly
                  autoComplete='off'
                  spellCheck={false}
                  value={result.link}
                  onFocus={(event) => event.currentTarget.select()}
                />
              </div>
            ) : (
              <p role='alert'>{t('invites.issueUnconfirmed')}</p>
            )}
            <DialogFooter>
              <Button type='button' onClick={close}>
                {t('invites.done')}
              </Button>
            </DialogFooter>
          </>
        ) : (
          <form onSubmit={save} className='space-y-4'>
            <fieldset disabled={submitting} className='space-y-4'>
              <div className='grid gap-2'>
                <Label htmlFor='invite-user-email'>
                  {t('invites.emailLabel')}
                </Label>
                <Input
                  id='invite-user-email'
                  type='email'
                  required
                  autoComplete='off'
                  value={email}
                  onChange={(event) => setEmail(event.target.value)}
                />
              </div>
              {canManage && (
                <div className='grid gap-2'>
                  <Label htmlFor='invite-user-role'>
                    {t('invites.roleLabel')}
                  </Label>
                  <Select
                    value={roleId}
                    onValueChange={setRoleId}
                    disabled={submitting}
                  >
                    <SelectTrigger id='invite-user-role'>
                      <SelectValue placeholder={t('invites.selectRole')} />
                    </SelectTrigger>
                    <SelectContent>
                      <SelectItem value={DEFAULT_INVITE_ROLE}>
                        {t('invites.defaultRole')}
                      </SelectItem>
                      {choices.map((role) => (
                        <SelectItem key={role.id} value={role.id}>
                          {role.displayName} ({role.slug})
                        </SelectItem>
                      ))}
                    </SelectContent>
                  </Select>
                  {roles.status === 'loading' && (
                    <p role='status' className='text-muted-foreground text-xs'>
                      {t('invites.rolesLoading')}
                    </p>
                  )}
                  {roles.status === 'error' && (
                    <div className='flex flex-wrap items-center gap-2'>
                      <p
                        role='status'
                        className='text-muted-foreground text-xs'
                      >
                        {t('invites.rolesUnavailable')}
                      </p>
                      <Button
                        type='button'
                        size='sm'
                        variant='outline'
                        onClick={reload}
                      >
                        {t('refresh')}
                      </Button>
                    </div>
                  )}
                </div>
              )}
            </fieldset>
            <DialogFooter>
              <Button
                type='button'
                variant='outline'
                disabled={submitting}
                onClick={close}
              >
                {t('invites.cancel')}
              </Button>
              <Button type='submit' disabled={submitting || !input}>
                {submitting ? t('invites.issuing') : t('invites.issueSubmit')}
              </Button>
            </DialogFooter>
          </form>
        )}
      </DialogContent>
    </Dialog>
  );
}

function RevokeInvitationDialog({
  scope,
  target,
  onClose,
  onSettled
}: {
  scope: DashboardSessionScope;
  target: UserInvitation;
  onClose: () => void;
  onSettled: (confirmed: boolean) => void;
}) {
  const t = useTranslations('users');
  const { mounted, pending, submitting, submit } = useAdminSubmission();

  async function revoke() {
    await submit(async () => {
      let confirmed = false;
      try {
        await revokeInvitation(scope, target);
        confirmed = true;
      } catch {
        // A missing receipt is not evidence the owner rolled back.
      }
      if (mounted.current) onSettled(confirmed);
    });
  }

  return (
    <AlertDialog
      open
      onOpenChange={(open) => {
        if (!open && !pending.current) onClose();
      }}
    >
      <AlertDialogContent>
        <AlertDialogHeader>
          <AlertDialogTitle>{t('invites.revokeTitle')}</AlertDialogTitle>
          <AlertDialogDescription>
            {t('invites.revokeDescription', { email: target.email })}
          </AlertDialogDescription>
        </AlertDialogHeader>
        <AlertDialogFooter>
          <AlertDialogCancel disabled={submitting}>
            {t('invites.cancel')}
          </AlertDialogCancel>
          <Button
            type='button'
            variant='destructive'
            disabled={submitting}
            onClick={() => void revoke()}
          >
            {submitting ? t('invites.revoking') : t('invites.revoke')}
          </Button>
        </AlertDialogFooter>
      </AlertDialogContent>
    </AlertDialog>
  );
}
