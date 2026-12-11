'use client';

import { useCallback, useState, type FormEvent } from 'react';
import { useTranslations } from '@rustok/next-fluent/client';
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
  INVITE_LIST_LIMIT,
  isRevocableInvitation,
  prepareInvite,
  type UserInvitation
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
  const [action, setAction] = useState<Action | null>(null);
  const [revocation, setRevocation] = useState<'confirmed' | 'unknown' | null>(
    null
  );
  const load = useCallback(
    () => (canList ? loadUserInvitations(scope) : Promise.resolve([])),
    [canList, scope]
  );
  const { result, reload } = useAdminQuery(load, {
    retainResultOnReload: false
  });
  const close = () => setAction(null);
  const target =
    canManage &&
    canList &&
    result.status === 'ready' &&
    action?.kind === 'revoke'
      ? result.data.find(
          (invite) => invite.id === action.id && isRevocableInvitation(invite)
        )
      : undefined;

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
          <p className='text-muted-foreground text-sm'>
            {t('invites.recent', { limit: INVITE_LIST_LIMIT })}
          </p>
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
          {result.status === 'ready' &&
            (result.data.length === 0 ? (
              <p className='text-muted-foreground text-sm'>
                {t('invites.empty')}
              </p>
            ) : (
              <ul
                className='max-h-96 space-y-2 overflow-y-auto'
                aria-label={t('invites.title')}
                tabIndex={0}
              >
                {result.data.map((invite) => (
                  <li
                    key={invite.id}
                    className='flex flex-wrap items-center gap-3 rounded-md border p-3'
                  >
                    <span className='min-w-0 font-medium break-all'>
                      {invite.email}
                    </span>
                    <Badge variant='outline'>{invite.role}</Badge>
                    <Badge variant='secondary'>
                      {t(INVITE_STATUS_LABELS[invite.status])}
                    </Badge>
                    <span className='text-muted-foreground text-xs'>
                      {t('invites.expires')}{' '}
                      <time dateTime={invite.expiresAt}>
                        {invite.expiresAt}
                      </time>
                    </span>
                    {canManage && isRevocableInvitation(invite) && (
                      <Button
                        type='button'
                        size='sm'
                        variant='outline'
                        className='ml-auto'
                        disabled={action !== null}
                        onClick={() => {
                          setRevocation(null);
                          setAction({ kind: 'revoke', id: invite.id });
                        }}
                      >
                        {t('invites.revoke')}
                      </Button>
                    )}
                  </li>
                ))}
              </ul>
            ))}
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
