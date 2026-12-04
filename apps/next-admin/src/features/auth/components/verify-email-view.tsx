'use client';

import { useSearchParams, useRouter } from 'next/navigation';
import { useState } from 'react';
import { useTranslations } from '@rustok/next-fluent/client';
import { toast } from 'sonner';

import {
  confirmEmailVerification,
  requestEmailVerification,
  signOutAfterEmailVerification
} from '@/shared/api/auth-lifecycle';
import { Button } from '@/shared/ui/shadcn/button';
import { Input } from '@/shared/ui/shadcn/input';
import { Label } from '@/shared/ui/shadcn/label';

interface VerifyEmailViewProps {
  initialTenantSlug?: string;
  initialEmail?: string;
  requiresVerification?: boolean;
  sessionId?: string | null;
}

export default function VerifyEmailView({
  initialTenantSlug = 'demo',
  initialEmail = '',
  requiresVerification = false,
  sessionId = null
}: VerifyEmailViewProps) {
  const t = useTranslations('register');
  const router = useRouter();
  const searchParams = useSearchParams();
  const [tenantSlug, setTenantSlug] = useState(
    searchParams.get('tenant') ?? initialTenantSlug
  );
  const [email, setEmail] = useState(searchParams.get('email') ?? initialEmail);
  const [token, setToken] = useState(searchParams.get('token') ?? '');
  const [isLoading, setIsLoading] = useState(false);
  const [confirmed, setConfirmed] = useState(false);
  const [signOutPending, setSignOutPending] = useState(false);

  const onResend = async (event: React.FormEvent<HTMLFormElement>) => {
    event.preventDefault();
    if (!tenantSlug.trim() || !email.trim()) {
      toast.error(t('verifyRequired'));
      return;
    }

    setIsLoading(true);
    try {
      await requestEmailVerification(tenantSlug.trim(), email.trim());
      toast.success(t('verifySent'));
    } catch (error) {
      toast.error(error instanceof Error ? error.message : t('verifySent'));
    } finally {
      setIsLoading(false);
    }
  };

  const finishSignIn = async () => {
    if (requiresVerification && sessionId) {
      setIsLoading(true);
      try {
        await signOutAfterEmailVerification(sessionId);
      } catch (error) {
        setSignOutPending(true);
        toast.error(
          error instanceof Error
            ? error.message
            : 'Email verified. Sign out and sign in again to continue.'
        );
        setIsLoading(false);
        return;
      }
      setIsLoading(false);
    }
    router.push('/auth/sign-in');
    router.refresh();
  };

  const onConfirm = async (event: React.FormEvent<HTMLFormElement>) => {
    event.preventDefault();
    if (!tenantSlug.trim() || !token.trim()) {
      toast.error(t('verifyTokenRequired'));
      return;
    }

    setIsLoading(true);
    try {
      await confirmEmailVerification(tenantSlug.trim(), token.trim());
      setConfirmed(true);
      toast.success(t('verifyConfirmed'));
      if (!requiresVerification || !sessionId) {
        router.push('/auth/sign-in');
        router.refresh();
        return;
      }
      await finishSignIn();
    } catch (error) {
      toast.error(error instanceof Error ? error.message : t('verifyTokenInvalid'));
    } finally {
      setIsLoading(false);
    }
  };

  return (
    <main className='flex min-h-screen items-center justify-center bg-muted/30 p-6'>
      <section className='w-full max-w-md space-y-6 rounded-xl border bg-card p-8 shadow-sm'>
        <div className='space-y-2'>
          <h1 className='text-2xl font-semibold'>{t('verifyTitle')}</h1>
          <p className='text-sm text-muted-foreground'>{t('verifySubtitle')}</p>
        </div>

        <form onSubmit={onResend} className='space-y-4'>
          <div className='space-y-2'>
            <Label htmlFor='tenant'>{t('tenantLabel')}</Label>
            <Input
              id='tenant'
              value={tenantSlug}
              onChange={(event) => setTenantSlug(event.target.value)}
              disabled={isLoading || confirmed}
              required
            />
          </div>
          <div className='space-y-2'>
            <Label htmlFor='email'>{t('emailLabel')}</Label>
            <Input
              id='email'
              type='email'
              value={email}
              onChange={(event) => setEmail(event.target.value)}
              disabled={isLoading || confirmed}
              required
            />
          </div>
          <Button type='submit' variant='outline' className='w-full' disabled={isLoading || confirmed}>
            {isLoading ? t('verifySubmit') + '...' : t('verifySubmit')}
          </Button>
        </form>

        <div className='border-t pt-5'>
          <form onSubmit={onConfirm} className='space-y-4'>
            <div className='space-y-2'>
              <Label htmlFor='verification-token'>{t('verifyTokenLabel')}</Label>
              <Input
                id='verification-token'
                value={token}
                onChange={(event) => setToken(event.target.value)}
                disabled={isLoading || confirmed}
                autoComplete='one-time-code'
                required
              />
            </div>
            <Button type='submit' className='w-full' disabled={isLoading || confirmed}>
              {isLoading ? t('verifyConfirm') + '...' : t('verifyConfirm')}
            </Button>
          </form>
        </div>

        {signOutPending && (
          <Button
            type='button'
            variant='outline'
            className='w-full'
            disabled={isLoading}
            onClick={() => void finishSignIn()}
          >
            {t('loginLink')}
          </Button>
        )}

        {!signOutPending && (
          <div className='text-center text-sm'>
            <a href='/auth/sign-in' className='text-primary underline underline-offset-4'>
              {t('loginLink')}
            </a>
          </div>
        )}
      </section>
    </main>
  );
}
