'use client';

import { useSearchParams } from 'next/navigation';
import { useRef, useState } from 'react';
import { useTranslations } from '@rustok/next-fluent/client';
import { toast } from 'sonner';

import {
  confirmPasswordReset,
  PasswordResetUnconfirmedError,
  requestPasswordReset
} from '@/shared/api/auth-lifecycle';
import { Button } from '@/shared/ui/shadcn/button';
import { Input } from '@/shared/ui/shadcn/input';
import { Label } from '@/shared/ui/shadcn/label';

export default function ResetPasswordView() {
  const t = useTranslations('reset');
  const searchParams = useSearchParams();
  const initialToken = searchParams.get('token') ?? '';
  const [tenantSlug, setTenantSlug] = useState(
    searchParams.get('tenant') ?? 'demo'
  );
  const [email, setEmail] = useState(searchParams.get('email') ?? '');
  const [token, setToken] = useState(initialToken);
  const [password, setPassword] = useState('');
  const [confirmPassword, setConfirmPassword] = useState('');
  const [isLoading, setIsLoading] = useState(false);
  const confirming = useRef(false);
  const [outcome, setOutcome] = useState<'confirmed' | 'unconfirmed' | null>(
    null
  );
  const confirmationMode = initialToken.trim().length > 0;

  const onRequest = async (event: React.FormEvent<HTMLFormElement>) => {
    event.preventDefault();
    if (!tenantSlug.trim() || !email.trim()) {
      toast.error(t('errorRequired'));
      return;
    }

    setIsLoading(true);
    try {
      await requestPasswordReset(tenantSlug.trim(), email.trim());
      toast.success(t('requestSent'));
    } catch (error) {
      toast.error(error instanceof Error ? error.message : t('requestSent'));
    } finally {
      setIsLoading(false);
    }
  };

  const onConfirm = async (event: React.FormEvent<HTMLFormElement>) => {
    event.preventDefault();
    if (confirming.current || outcome) return;
    if (!tenantSlug.trim() || !token.trim() || !password) {
      toast.error(t('tokenRequired'));
      return;
    }
    if (password !== confirmPassword) {
      toast.error(t('passwordMismatch'));
      return;
    }

    confirming.current = true;
    setIsLoading(true);
    let result: 'confirmed' | 'unconfirmed';
    try {
      await confirmPasswordReset(tenantSlug.trim(), token.trim(), password);
      result = 'confirmed';
    } catch (error) {
      if (!(error instanceof PasswordResetUnconfirmedError)) {
        toast.error(error instanceof Error ? error.message : t('tokenExpired'));
        confirming.current = false;
        return;
      }
      result = 'unconfirmed';
    } finally {
      setIsLoading(false);
    }

    // Do not offer to replay a single-use operation after an ambiguous result.
    setOutcome(result);
    setToken('');
    setPassword('');
    setConfirmPassword('');
    const url = new URL(window.location.href);
    url.searchParams.delete('token');
    url.searchParams.delete('email');
    window.history.replaceState(null, '', url.pathname + url.search);
  };

  return (
    <main className='flex min-h-screen items-center justify-center bg-muted/30 p-6'>
      <section className='w-full max-w-md space-y-6 rounded-xl border bg-card p-8 shadow-sm'>
        <div className='space-y-2'>
          <h1 className='text-2xl font-semibold'>
            {confirmationMode || outcome ? t('tokenTitle') : t('title')}
          </h1>
          {!outcome && (
            <p className='text-sm text-muted-foreground'>
              {confirmationMode ? t('tokenSubtitle') : t('subtitle')}
            </p>
          )}
        </div>

        {outcome ? (
          <div className='space-y-3 text-sm'>
            <p role='status'>
              {outcome === 'confirmed'
                ? t('updated')
                : t('confirmationUnconfirmed')}
            </p>
            {outcome === 'unconfirmed' && (
              <a
                href='/reset-password'
                className='text-primary underline underline-offset-4'
              >
                {t('title')}
              </a>
            )}
          </div>
        ) : confirmationMode ? (
          <form onSubmit={onConfirm} className='space-y-4'>
            <div className='space-y-2'>
              <Label htmlFor='tenant'>{t('tenantLabel')}</Label>
              <Input
                id='tenant'
                value={tenantSlug}
                onChange={(event) => setTenantSlug(event.target.value)}
                disabled={isLoading}
                required
              />
            </div>
            <div className='space-y-2'>
              <Label htmlFor='token'>{t('tokenLabel')}</Label>
              <Input
                id='token'
                value={token}
                onChange={(event) => setToken(event.target.value)}
                disabled={isLoading}
                autoComplete='one-time-code'
                required
              />
            </div>
            <div className='space-y-2'>
              <Label htmlFor='password'>{t('newPasswordLabel')}</Label>
              <Input
                id='password'
                type='password'
                value={password}
                onChange={(event) => setPassword(event.target.value)}
                disabled={isLoading}
                autoComplete='new-password'
                required
              />
            </div>
            <div className='space-y-2'>
              <Label htmlFor='confirm-password'>
                {t('confirmPasswordLabel')}
              </Label>
              <Input
                id='confirm-password'
                type='password'
                value={confirmPassword}
                onChange={(event) => setConfirmPassword(event.target.value)}
                disabled={isLoading}
                autoComplete='new-password'
                required
              />
            </div>
            <Button type='submit' className='w-full' disabled={isLoading}>
              {isLoading ? t('tokenSubmit') + '...' : t('tokenSubmit')}
            </Button>
          </form>
        ) : (
          <form onSubmit={onRequest} className='space-y-4'>
            <div className='space-y-2'>
              <Label htmlFor='tenant'>{t('tenantLabel')}</Label>
              <Input
                id='tenant'
                value={tenantSlug}
                onChange={(event) => setTenantSlug(event.target.value)}
                disabled={isLoading}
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
                disabled={isLoading}
                required
              />
            </div>
            <Button type='submit' className='w-full' disabled={isLoading}>
              {isLoading ? t('requestSubmit') + '...' : t('requestSubmit')}
            </Button>
          </form>
        )}

        <div className='text-center text-sm'>
          <a
            href='/auth/sign-in'
            className='text-primary underline underline-offset-4'
          >
            {t('loginLink')}
          </a>
        </div>
      </section>
    </main>
  );
}
