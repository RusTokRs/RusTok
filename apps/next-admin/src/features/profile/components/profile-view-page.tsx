'use client';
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
import { useConfirmedSignOut } from '@/shared/hooks/use-confirmed-sign-out';
import {
  useCallback,
  useEffect,
  useLayoutEffect,
  useRef,
  useState
} from 'react';
import { toast } from 'sonner';
import { SessionsCard, type ProfileGraphqlRequest } from './sessions-card';

type OwnerProfile = {
  id: string;
  email: string;
  name: string | null;
  role: string;
};

const PROFILE_QUERY = `query AdminProfile { me { id email name role } }`;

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
  const { signOut, isSigningOut } = useConfirmedSignOut(scope.sessionId);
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

  const [user, setUser] = useState<OwnerProfile | null>(null);
  const [loadError, setLoadError] = useState(false);
  const [observation, setObservation] = useState(0);
  const [name, setName] = useState('');
  const pending = useRef(false);
  const [operation, setOperation] = useState<
    'profile' | 'request-email' | 'confirm-email' | 'password' | null
  >(null);
  const busy = operation !== null || isSigningOut;

  const [newEmail, setNewEmail] = useState('');
  const [emailChangePassword, setEmailChangePassword] = useState('');
  const [emailChangeToken, setEmailChangeToken] = useState('');
  const [currentPassword, setCurrentPassword] = useState('');
  const [newPassword, setNewPassword] = useState('');

  useEffect(() => {
    let observing = true;
    void request<undefined, { me: OwnerProfile }>(PROFILE_QUERY)
      .then(({ me }) => {
        if (!observing) return;
        if (me?.id !== scope.actorId) throw new Error('Unconfirmed profile');
        setUser(me);
        setName(me.name ?? '');
      })
      .catch(() => {
        if (observing) setLoadError(true);
      });
    return () => {
      observing = false;
    };
  }, [request, scope.actorId, observation]);

  async function submit(
    kind: NonNullable<typeof operation>,
    run: () => Promise<void>
  ) {
    if (!user || !mounted.current || pending.current || isSigningOut) return;
    pending.current = true;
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
      pending.current = false;
      if (mounted.current) setOperation(null);
    }
  }

  const handleSaveProfile = async (e: React.FormEvent) => {
    e.preventDefault();
    await submit('profile', async () => {
      const { updateProfile } = await request<
        object,
        { updateProfile: OwnerProfile }
      >(UPDATE_PROFILE_MUTATION, { input: { name: name.trim() || null } });
      if (!mounted.current) return;
      if (updateProfile?.id !== scope.actorId)
        throw new Error('Unconfirmed profile');
      setUser(updateProfile);
      setName(updateProfile.name ?? '');
      toast.success(t('saved'));
    });
  };

  const handleRequestEmailChange = async (e: React.FormEvent) => {
    e.preventDefault();
    if (!newEmail.trim() || !emailChangePassword) {
      toast.error('Enter a new email address and your current password');
      return;
    }
    await submit('request-email', async () => {
      const { requestEmailChange } = await request<
        object,
        { requestEmailChange: { success: boolean } }
      >(REQUEST_EMAIL_CHANGE_MUTATION, {
        input: {
          newEmail: newEmail.trim(),
          currentPassword: emailChangePassword
        }
      });
      if (!mounted.current) return;
      if (requestEmailChange?.success !== true)
        throw new Error('Unconfirmed email change request');
      setEmailChangePassword('');
      toast.success('A confirmation token was sent to the new email address');
    });
  };

  const handleConfirmEmailChange = async (e: React.FormEvent) => {
    e.preventDefault();
    if (!emailChangeToken.trim()) {
      toast.error('Enter the confirmation token from your email');
      return;
    }
    await submit('confirm-email', async () => {
      const { confirmEmailChange } = await request<
        object,
        { confirmEmailChange: { success: boolean; email: string } }
      >(CONFIRM_EMAIL_CHANGE_MUTATION, {
        input: { token: emailChangeToken.trim() }
      });
      if (!mounted.current) return;
      if (confirmEmailChange?.success !== true || !confirmEmailChange.email) {
        throw new Error('Unconfirmed email change');
      }
      setEmailChangeToken('');
      setEmailChangePassword('');
      setUser((previous) =>
        previous ? { ...previous, email: confirmEmailChange.email } : previous
      );
      toast.success(
        'Email changed to ' +
          confirmEmailChange.email +
          '. Sign in again with the new address.'
      );
      await signOut();
    });
  };

  const handleChangePassword = async (e: React.FormEvent) => {
    e.preventDefault();
    if (!currentPassword || !newPassword) {
      toast.error('Both fields are required');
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
      toast.success('Password changed. Signing out of this session.');
      await signOut();
    });
  };

  if (!user) {
    return loadError ? (
      <div role='alert'>
        <p>{t('loadError')}</p>
        <Button
          onClick={() => {
            setLoadError(false);
            setObservation((previous) => previous + 1);
          }}
        >
          {t('retry')}
        </Button>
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
                onChange={(e) => setName(e.target.value)}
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
          <CardTitle>Change Email</CardTitle>
          <CardDescription>
            Confirm ownership of the new mailbox. Your current address remains
            active until confirmation.
          </CardDescription>
        </CardHeader>
        <CardContent className='space-y-5'>
          <form onSubmit={handleRequestEmailChange} className='space-y-4'>
            <div>
              <Label htmlFor='new-email'>New Email Address</Label>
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
              <Label htmlFor='email-change-password'>Current Password</Label>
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
                ? 'Sending...'
                : 'Send confirmation token'}
            </Button>
          </form>
          <form
            onSubmit={handleConfirmEmailChange}
            className='space-y-4 border-t pt-4'
          >
            <div>
              <Label htmlFor='email-change-token'>Confirmation Token</Label>
              <Input
                id='email-change-token'
                value={emailChangeToken}
                onChange={(e) => setEmailChangeToken(e.target.value)}
                placeholder='Paste the token from your email'
                autoComplete='one-time-code'
                disabled={busy}
              />
            </div>
            <Button type='submit' disabled={busy}>
              {operation === 'confirm-email'
                ? 'Confirming...'
                : 'Confirm new email'}
            </Button>
          </form>
        </CardContent>
      </Card>

      <Card>
        <CardHeader>
          <CardTitle>Change Password</CardTitle>
          <CardDescription>
            Keep credentials current for the active admin account.
          </CardDescription>
        </CardHeader>
        <CardContent>
          <form onSubmit={handleChangePassword} className='space-y-4'>
            <div>
              <Label htmlFor='current-password'>Current Password</Label>
              <Input
                id='current-password'
                type='password'
                value={currentPassword}
                onChange={(e) => setCurrentPassword(e.target.value)}
                placeholder='********'
                disabled={busy}
              />
            </div>
            <div>
              <Label htmlFor='new-password'>New Password</Label>
              <Input
                id='new-password'
                type='password'
                value={newPassword}
                onChange={(e) => setNewPassword(e.target.value)}
                placeholder='********'
                disabled={busy}
              />
            </div>
            <Button type='submit' disabled={busy}>
              {operation === 'password' ? 'Updating...' : 'Update password'}
            </Button>
          </form>
        </CardContent>
      </Card>

      <SessionsCard request={request} profileBusy={busy} />
    </div>
  );
}
