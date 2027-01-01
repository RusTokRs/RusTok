'use client';
import {
  DASHBOARD_PROFILE_QUERY,
  type DashboardProfile,
  useDashboardProfile
} from '@/entities/user/dashboard-profile';
import { PageContainer } from '@/widgets/app-shell';
import { Button } from '@/shared/ui/shadcn/button';
import {
  Card,
  CardContent,
  CardDescription,
  CardHeader,
  CardTitle
} from '@/shared/ui/shadcn/card';
import { Input } from '@/shared/ui/shadcn/input';
import { Label } from '@/shared/ui/shadcn/label';
import { AdminGraphqlGatewayError, graphqlRequest } from '@/shared/api/graphql';
import {
  useDashboardSessionScope,
  type DashboardSessionScope
} from '@/shared/hooks/use-dashboard-session-scope';
import { useTranslations } from '@rustok/next-fluent/client';
import { useCallback, useLayoutEffect, useRef, useState } from 'react';
import { toast } from '@/shared/ui/toast/store';
import { SessionsCard, type ProfileGraphqlRequest } from './sessions-card';

const UPDATE_PROFILE_MUTATION = `
mutation UpdateProfile($input: UpdateProfileInput!) {
  updateProfile(input: $input) {
    id email name role status
  }
}`;

const CHANGE_PASSWORD_MUTATION = `
mutation ChangePassword($input: ChangePasswordInput!) {
  changePassword(input: $input) {
    success
  }
}`;

const REQUEST_EMAIL_CHANGE_MUTATION = `
mutation RequestEmailChange($input: RequestEmailChangeInput!) {
  requestEmailChange(input: $input) {
    success
  }
}`;

const CONFIRM_EMAIL_CHANGE_MUTATION = `
mutation ConfirmEmailChange($input: ConfirmEmailChangeInput!) {
  confirmEmailChange(input: $input) {
    success
    email
  }
}`;

export default function ProfileViewPage() {
  const { scope, loading } = useDashboardSessionScope();
  const t = useTranslations('profile');
  return (
    <PageContainer
      pageTitle='Profile'
      pageDescription='Manage account information and password settings.'
    >
      {scope ? (
        <ScopedProfile key={scope.key} scope={scope} />
      ) : (
        <p className='text-muted-foreground text-sm'>
          {t(loading ? 'loading' : 'sessionChanged')}
        </p>
      )}
    </PageContainer>
  );
}

function ScopedProfile({ scope }: { scope: DashboardSessionScope }) {
  const t = useTranslations('profile');
  const securityT = useTranslations('security');
  const mounted = useRef(false);
  useLayoutEffect(() => {
    mounted.current = true;
    return () => {
      mounted.current = false;
    };
  }, []);
  const request: ProfileGraphqlRequest = useCallback(
    <V, T>(query: string, variables?: V) =>
      graphqlRequest<V, T>(query, variables, undefined, scope.tenantSlug, {
        tenantId: scope.tenantId,
        expectedSessionId: scope.sessionId
      }),
    [scope]
  );

  const { observation, retry, accept } = useDashboardProfile();
  const user = observation.profile;
  const [draftName, setDraftName] = useState<string | null>(null);
  const name = draftName ?? user?.name ?? '';
  const pending = useRef<symbol | null>(null);
  const [busy, setBusy] = useState(false);
  const [sessionListRevision, setSessionListRevision] = useState(0);

  function beginMutation(): (() => void) | null {
    if (!mounted.current || pending.current !== null) return null;
    const lease = Symbol();
    pending.current = lease;
    setBusy(true);
    return () => {
      if (pending.current !== lease) return;
      pending.current = null;
      if (mounted.current) setBusy(false);
    };
  }
  const [operation, setOperation] = useState<
    'profile' | 'request-email' | 'confirm-email' | 'password' | null
  >(null);

  const [newEmail, setNewEmail] = useState('');
  const [emailChangePassword, setEmailChangePassword] = useState('');
  const [emailChangeToken, setEmailChangeToken] = useState('');
  const [currentPassword, setCurrentPassword] = useState('');
  const [newPassword, setNewPassword] = useState('');

  async function submit(
    kind: NonNullable<typeof operation>,
    run: () => Promise<void>
  ) {
    if (!user) return;
    const release = beginMutation();
    if (!release) return;
    setOperation(kind);
    try {
      await run();
    } catch (error) {
      if (!mounted.current) return;
      if (
        error instanceof AdminGraphqlGatewayError &&
        error.dispatch !== 'unknown'
      ) {
        toast.error(t('sessionOperationNotSent'));
      } else {
        toast.error(t('operationUnconfirmed'));
      }
    } finally {
      release();
      if (mounted.current) setOperation(null);
    }
  }

  const handleSaveProfile = async (e: React.FormEvent) => {
    e.preventDefault();
    await submit('profile', async () => {
      const { updateProfile } = await request<
        object,
        { updateProfile: DashboardProfile }
      >(UPDATE_PROFILE_MUTATION, { input: { name: name.trim() } });
      if (!mounted.current) return;
      if (!accept(updateProfile)) throw new Error('Unconfirmed profile');
      setDraftName(null);
      toast.success(t('saved'));
    });
  };

  const handleRequestEmailChange = async (e: React.FormEvent) => {
    e.preventDefault();
    if (!newEmail.trim() || !emailChangePassword) {
      toast.error(t('emailChangeRequired'));
      return;
    }
    await submit('request-email', async () => {
      const input = {
        newEmail: newEmail.trim(),
        currentPassword: emailChangePassword
      };
      setEmailChangePassword('');
      setEmailChangeToken('');
      const { requestEmailChange } = await request<
        object,
        { requestEmailChange: { success: boolean } }
      >(REQUEST_EMAIL_CHANGE_MUTATION, {
        input
      });
      if (!mounted.current) return;
      if (requestEmailChange?.success !== true)
        throw new Error('Unconfirmed email change request');
      toast.success(t('emailChangeRequested'));
    });
  };

  const handleConfirmEmailChange = async (e: React.FormEvent) => {
    e.preventDefault();
    if (!emailChangeToken.trim()) {
      toast.error(t('emailChangeTokenRequired'));
      return;
    }
    await submit('confirm-email', async () => {
      const proof = emailChangeToken.trim();
      setEmailChangeToken('');
      setEmailChangePassword('');
      setNewEmail('');
      let confirmedEmail: string | null = null;
      try {
        const { confirmEmailChange } = await request<
          object,
          { confirmEmailChange: { success: boolean; email: string } }
        >(CONFIRM_EMAIL_CHANGE_MUTATION, { input: { token: proof } });
        if (!mounted.current) return;
        const email = confirmEmailChange?.email;
        if (
          confirmEmailChange?.success === true &&
          typeof email === 'string' &&
          email.trim()
        ) {
          confirmedEmail = email;
        }
      } catch {
        if (!mounted.current) return;
      }
      // Even without a receipt, the operation may have changed the mailbox
      // and retired sessions. Re-read the same actor rather than replay it.
      setSessionListRevision((revision) => revision + 1);
      try {
        const { me } = await request<
          undefined,
          { me: DashboardProfile | null }
        >(DASHBOARD_PROFILE_QUERY);
        if (!mounted.current) return;
        if (me && accept(me)) {
          if (confirmedEmail !== null && me.email === confirmedEmail) {
            toast.success(t('emailChangeConfirmed'));
          } else {
            toast.warning(t('emailChangeUnconfirmed'));
          }
          return;
        }
      } catch {
        if (!mounted.current) return;
      }
      retry();
      toast.warning(
        t(
          confirmedEmail !== null
            ? 'emailChangeProfileUnconfirmed'
            : 'emailChangeRecoveryRequired'
        )
      );
    });
  };

  const handleChangePassword = async (e: React.FormEvent) => {
    e.preventDefault();
    if (!currentPassword || !newPassword) {
      toast.error(securityT('passwordRequired'));
      return;
    }
    await submit('password', async () => {
      const { changePassword } = await request<
        object,
        { changePassword: { success: boolean } }
      >(CHANGE_PASSWORD_MUTATION, { input: { currentPassword, newPassword } });
      if (!mounted.current) return;
      if (changePassword?.success !== true)
        throw new Error('Unconfirmed password change');
      setCurrentPassword('');
      setNewPassword('');
      // A new list observation supersedes any request started before the
      // owner retired the other sessions. The proving session stays active.
      setSessionListRevision((revision) => revision + 1);
      toast.success(securityT('passwordUpdated'));
    });
  };

  if (!user) {
    return observation.kind === 'failed' ? (
      <div role='alert'>
        <p>{t('loadError')}</p>
        <Button onClick={retry}>{t('retry')}</Button>
      </div>
    ) : (
      <p className='text-muted-foreground text-sm'>{t('loading')}</p>
    );
  }

  return (
    <div className='grid gap-4 md:grid-cols-2'>
      <Card>
        <CardHeader>
          <CardTitle>Account Information</CardTitle>
          <CardDescription>
            Update the profile data used across the admin workspace.
          </CardDescription>
        </CardHeader>
        <CardContent>
          <form onSubmit={handleSaveProfile} className='space-y-4'>
            <div>
              <Label htmlFor='profile-name'>Name</Label>
              <Input
                id='profile-name'
                value={name}
                onChange={(e) => setDraftName(e.target.value)}
                placeholder='Your name'
                disabled={busy}
              />
            </div>
            <div>
              <p className='text-muted-foreground text-xs font-medium tracking-wider uppercase'>
                Email
              </p>
              <p className='mt-1 text-sm font-medium'>{user.email}</p>
            </div>
            <div>
              <p className='text-muted-foreground text-xs font-medium tracking-wider uppercase'>
                Role
              </p>
              <p className='mt-1 text-sm font-medium'>{user.role}</p>
            </div>
            <div>
              <p className='text-muted-foreground text-xs font-medium tracking-wider uppercase'>
                Workspace
              </p>
              <p className='mt-1 text-sm font-medium'>{scope.tenantSlug}</p>
            </div>
            <Button type='submit' disabled={busy}>
              {operation === 'profile' ? 'Saving...' : 'Save changes'}
            </Button>
          </form>
        </CardContent>
      </Card>

      <Card>
        <CardHeader>
          <CardTitle>{t('emailChangeTitle')}</CardTitle>
          <CardDescription>{t('emailChangeHint')}</CardDescription>
        </CardHeader>
        <CardContent className='space-y-5'>
          <form onSubmit={handleRequestEmailChange} className='space-y-4'>
            <div>
              <Label htmlFor='new-email'>{t('newEmailLabel')}</Label>
              <Input
                id='new-email'
                type='email'
                autoComplete='email'
                value={newEmail}
                onChange={(e) => setNewEmail(e.target.value)}
                placeholder='name@example.com'
                disabled={busy}
              />
            </div>
            <div>
              <Label htmlFor='email-change-password'>
                {t('emailChangePasswordLabel')}
              </Label>
              <Input
                id='email-change-password'
                type='password'
                autoComplete='current-password'
                value={emailChangePassword}
                onChange={(e) => setEmailChangePassword(e.target.value)}
                placeholder='********'
                disabled={busy}
              />
            </div>
            <Button type='submit' disabled={busy}>
              {operation === 'request-email'
                ? t('emailChangeSending')
                : t('sendEmailChangeToken')}
            </Button>
          </form>
          <form
            onSubmit={handleConfirmEmailChange}
            className='space-y-4 border-t pt-4'
          >
            <div>
              <Label htmlFor='email-change-token'>
                {t('emailChangeTokenLabel')}
              </Label>
              <Input
                id='email-change-token'
                value={emailChangeToken}
                onChange={(e) => setEmailChangeToken(e.target.value)}
                placeholder={t('emailChangeTokenRequired')}
                autoComplete='one-time-code'
                disabled={busy}
              />
            </div>
            <Button type='submit' disabled={busy}>
              {operation === 'confirm-email'
                ? t('emailChangeConfirming')
                : t('confirmEmailChange')}
            </Button>
          </form>
        </CardContent>
      </Card>

      <Card>
        <CardHeader>
          <CardTitle>{securityT('passwordTitle')}</CardTitle>
          <CardDescription>{securityT('passwordSubtitle')}</CardDescription>
        </CardHeader>
        <CardContent>
          <form onSubmit={handleChangePassword} className='space-y-4'>
            <div>
              <Label htmlFor='current-password'>
                {securityT('currentPasswordLabel')}
              </Label>
              <Input
                id='current-password'
                type='password'
                autoComplete='current-password'
                value={currentPassword}
                onChange={(e) => setCurrentPassword(e.target.value)}
                placeholder='********'
                disabled={busy}
              />
            </div>
            <div>
              <Label htmlFor='new-password'>
                {securityT('newPasswordLabel')}
              </Label>
              <Input
                id='new-password'
                type='password'
                autoComplete='new-password'
                value={newPassword}
                onChange={(e) => setNewPassword(e.target.value)}
                placeholder='********'
                disabled={busy}
              />
            </div>
            <Button type='submit' disabled={busy}>
              {operation === 'password'
                ? securityT('passwordUpdating')
                : securityT('passwordSubmit')}
            </Button>
          </form>
        </CardContent>
      </Card>

      <SessionsCard
        key={sessionListRevision}
        expectedSessionId={scope.sessionId}
        request={request}
        profileBusy={busy}
        beginMutation={beginMutation}
      />
    </div>
  );
}
