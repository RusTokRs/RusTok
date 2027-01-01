'use client';

import { useSearchParams } from 'next/navigation';
import { useRef, useState } from 'react';
import { useTranslations } from '@rustok/next-fluent/client';
import { toast } from '@/shared/ui/toast/store';

import {
  AuthConfirmationRejectedError,
  confirmEmailVerification,
  requestEmailVerification
} from '@/shared/api/auth-lifecycle';
import { Button } from '@/shared/ui/shadcn/button';
import { Input } from '@/shared/ui/shadcn/input';
import { Label } from '@/shared/ui/shadcn/label';
import { clearFinishedConfirmationLink } from './confirmation-link';

interface VerifyEmailViewProps {
  initialTenantSlug?: string;
  initialEmail?: string;
}

export default function VerifyEmailView({
  initialTenantSlug = 'demo',
  initialEmail = ''
}: VerifyEmailViewProps) {
  const t = useTranslations('register');
  const searchParams = useSearchParams();
  const [tenantSlug, setTenantSlug] = useState(
    searchParams.get('tenant') ?? initialTenantSlug
  );
  const [email, setEmail] = useState(searchParams.get('email') ?? initialEmail);
  const [initialToken] = useState(searchParams.get('token') ?? '');
  const [token, setToken] = useState(initialToken);
  const [isLoading, setIsLoading] = useState(false);
  type Outcome = 'confirmed' | 'unusable-token' | 'unconfirmed';
  const [outcome, setOutcome] = useState<Outcome | null>(null);
  const completed = useRef<Outcome | null>(null);
  const busy = useRef(false);

  const onResend = async (event: React.FormEvent<HTMLFormElement>) => {
    event.preventDefault();
    if (busy.current || completed.current === 'confirmed') return;
    if (!tenantSlug.trim() || !email.trim()) {
      toast.error(t('verifyRequired'));
      return;
    }

    busy.current = true;
    setIsLoading(true);
    try {
      await requestEmailVerification(tenantSlug.trim(), email.trim());
      if (completed.current !== null) {
        setToken('');
        completed.current = null;
        setOutcome(null);
      }
      toast.success(t('verifySent'));
    } catch {
      toast.error(t('verifyResendFailed'));
    } finally {
      busy.current = false;
      setIsLoading(false);
    }
  };

  const onConfirm = async (event: React.FormEvent<HTMLFormElement>) => {
    event.preventDefault();
    if (busy.current || completed.current) return;
    if (!tenantSlug.trim() || !token.trim()) {
      toast.error(t('verifyTokenRequired'));
      return;
    }

    busy.current = true;
    setIsLoading(true);
    const originalPath = window.location.pathname;
    let result: Outcome;
    try {
      await confirmEmailVerification(tenantSlug.trim(), token.trim());
      result = 'confirmed';
    } catch (error) {
      if (error instanceof AuthConfirmationRejectedError) {
        if (error.reason === 'unusable-token') {
          result = 'unusable-token';
        } else {
          toast.error(
            t(
              error.reason === 'rate-limited'
                ? 'verifyRateLimited'
                : 'verifyRejected'
            )
          );
          busy.current = false;
          return;
        }
      } else {
        result = 'unconfirmed';
      }
    } finally {
      setIsLoading(false);
    }

    completed.current = result;
    setOutcome(result);
    setToken('');
    clearFinishedConfirmationLink(originalPath, initialToken);
    busy.current = false;
  };

  return (
    <main className='bg-muted/30 flex min-h-screen items-center justify-center p-6'>
      <section className='bg-card w-full max-w-md space-y-6 rounded-xl border p-8 shadow-sm'>
        <div className='space-y-2'>
          <h1 className='text-2xl font-semibold'>{t('verifyTitle')}</h1>
          {outcome ? (
            <p
              role={outcome === 'confirmed' ? 'status' : 'alert'}
              className='text-sm'
            >
              {t(
                outcome === 'confirmed'
                  ? 'verifyConfirmed'
                  : outcome === 'unusable-token'
                    ? 'verifyTokenUnusable'
                    : 'verifyConfirmationUnconfirmed'
              )}
            </p>
          ) : (
            <p className='text-muted-foreground text-sm'>
              {t('verifySubtitle')}
            </p>
          )}
        </div>

        {outcome !== 'confirmed' && (
          <>
            <form onSubmit={onResend} className='space-y-4'>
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
              <Button
                type='submit'
                variant='outline'
                className='w-full'
                disabled={isLoading}
              >
                {isLoading ? t('verifySubmit') + '...' : t('verifySubmit')}
              </Button>
            </form>

            {!outcome && (
              <div className='border-t pt-5'>
                <form onSubmit={onConfirm} className='space-y-4'>
                  <div className='space-y-2'>
                    <Label htmlFor='verification-token'>
                      {t('verifyTokenLabel')}
                    </Label>
                    <Input
                      id='verification-token'
                      value={token}
                      onChange={(event) => setToken(event.target.value)}
                      disabled={isLoading}
                      autoComplete='one-time-code'
                      required
                    />
                  </div>
                  <Button type='submit' className='w-full' disabled={isLoading}>
                    {isLoading
                      ? t('verifyConfirm') + '...'
                      : t('verifyConfirm')}
                  </Button>
                </form>
              </div>
            )}
          </>
        )}

        <div className='text-center text-sm'>
          <a
            href='/auth/sign-in'
            rel='noreferrer'
            className='text-primary underline underline-offset-4'
          >
            {t('loginLink')}
          </a>
        </div>
      </section>
    </main>
  );
}
