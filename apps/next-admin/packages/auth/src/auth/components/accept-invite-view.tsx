'use client';

import { useSearchParams } from 'next/navigation';
import { useRef, useState, type FormEvent } from 'react';
import { useTranslations } from '@rustok/next-fluent/client';

import {
  acceptInvite,
  AuthConfirmationRejectedError
} from '@/shared/api/auth-lifecycle';
import { Button } from '@/shared/ui/shadcn/button';
import { Input } from '@/shared/ui/shadcn/input';
import { Label } from '@/shared/ui/shadcn/label';
import { clearFinishedConfirmationLink } from './confirmation-link';

type Outcome = 'confirmed' | 'unusable-token' | 'unconfirmed';

export default function AcceptInviteView() {
  const t = useTranslations('acceptInvite');
  const search = useSearchParams();
  const [token, setToken] = useState(search.get('token') ?? '');
  const [tenant, setTenant] = useState(search.get('tenant') ?? '');
  const [name, setName] = useState('');
  const [password, setPassword] = useState('');
  const [confirmation, setConfirmation] = useState('');
  const [busy, setBusy] = useState(false);
  const [outcome, setOutcome] = useState<Outcome | null>(null);
  const [verificationHref, setVerificationHref] = useState('');
  const [error, setError] = useState<
    'errorRequired' | 'errorMismatch' | 'rateLimited' | 'rejected' | null
  >(null);
  const operation = useRef<'pending' | 'finished' | null>(null);

  async function onSubmit(event: FormEvent<HTMLFormElement>) {
    event.preventDefault();
    if (operation.current) return;
    const workspace = tenant.trim();
    if (!workspace || !token.trim() || !password) {
      setError('errorRequired');
      return;
    }
    if (password !== confirmation) {
      setError('errorMismatch');
      return;
    }

    operation.current = 'pending';
    setBusy(true);
    setError(null);
    const originalPath = window.location.pathname;
    let terminal: Outcome;
    try {
      await acceptInvite(
        workspace,
        token.trim(),
        password,
        name.trim() || undefined
      );
      setVerificationHref(
        '/verify-email?' + new URLSearchParams({ tenant: workspace })
      );
      terminal = 'confirmed';
    } catch (failure) {
      if (failure instanceof AuthConfirmationRejectedError) {
        if (failure.reason !== 'unusable-token') {
          setError(
            failure.reason === 'rate-limited' ? 'rateLimited' : 'rejected'
          );
          operation.current = null;
          setBusy(false);
          return;
        }
        terminal = 'unusable-token';
      } else {
        terminal = 'unconfirmed';
      }
    }

    operation.current = 'finished';
    setOutcome(terminal);
    setToken('');
    setName('');
    setPassword('');
    setConfirmation('');
    setBusy(false);
    clearFinishedConfirmationLink(originalPath, token);
  }

  return (
    <main className='bg-muted/30 flex min-h-screen items-center justify-center p-6'>
      <section className='bg-card w-full max-w-md space-y-6 rounded-xl border p-8 shadow-sm'>
        <h1 className='text-2xl font-semibold'>{t('title')}</h1>
        {outcome ? (
          <p
            role={outcome === 'confirmed' ? 'status' : 'alert'}
            className='text-sm'
          >
            {t(
              outcome === 'confirmed'
                ? 'acceptedNotice'
                : outcome === 'unusable-token'
                  ? 'tokenUnusable'
                  : 'unconfirmed'
            )}
          </p>
        ) : token.trim() ? (
          <>
            <p className='text-muted-foreground text-sm'>{t('subtitle')}</p>
            {error && (
              <p role='alert' className='text-destructive text-sm'>
                {t(error)}
              </p>
            )}
            <form onSubmit={onSubmit}>
              <fieldset disabled={busy} className='space-y-4'>
                <div className='space-y-2'>
                  <Label htmlFor='invite-workspace'>{t('tenantLabel')}</Label>
                  <Input
                    id='invite-workspace'
                    value={tenant}
                    maxLength={128}
                    onChange={(event) => setTenant(event.target.value)}
                    required
                  />
                </div>
                <div className='space-y-2'>
                  <Label htmlFor='invite-name'>{t('nameLabel')}</Label>
                  <Input
                    id='invite-name'
                    value={name}
                    autoComplete='name'
                    maxLength={1024}
                    onChange={(event) => setName(event.target.value)}
                  />
                </div>
                <div className='space-y-2'>
                  <Label htmlFor='invite-password'>{t('passwordLabel')}</Label>
                  <Input
                    id='invite-password'
                    type='password'
                    value={password}
                    autoComplete='new-password'
                    maxLength={1024}
                    onChange={(event) => setPassword(event.target.value)}
                    required
                  />
                </div>
                <div className='space-y-2'>
                  <Label htmlFor='invite-confirmation'>
                    {t('confirmLabel')}
                  </Label>
                  <Input
                    id='invite-confirmation'
                    type='password'
                    value={confirmation}
                    autoComplete='new-password'
                    maxLength={1024}
                    onChange={(event) => setConfirmation(event.target.value)}
                    required
                  />
                </div>
                <Button type='submit' disabled={busy} className='w-full'>
                  {busy ? t('submitting') : t('submit')}
                </Button>
              </fieldset>
            </form>
          </>
        ) : (
          <p role='alert' className='text-sm'>
            {t('missingToken')}
          </p>
        )}
        <div className='flex flex-wrap gap-4 text-sm'>
          {outcome === 'confirmed' && verificationHref && (
            <a
              href={verificationHref}
              rel='noreferrer'
              className='text-primary underline underline-offset-4'
            >
              {t('verifyEmail')}
            </a>
          )}
          <a
            href='/auth/sign-in'
            rel='noreferrer'
            className='text-primary underline underline-offset-4'
          >
            {t('goLogin')}
          </a>
        </div>
      </section>
    </main>
  );
}
