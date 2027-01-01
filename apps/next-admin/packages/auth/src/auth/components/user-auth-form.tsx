'use client';
import type { LoginTenant } from '@/shared/api/auth-server';
import { adminSignInDestination } from '@/shared/api/auth-session';
import { submitAdminCredentials } from '@/shared/api/auth-credentials';
import { Button } from '@/shared/ui/shadcn/button';
import { Input } from '@/shared/ui/shadcn/input';
import { Label } from '@/shared/ui/shadcn/label';
import { useSearchParams } from 'next/navigation';
import { useRef, useState } from 'react';
import { toast } from '@/shared/ui/toast/store';
import { useTranslations } from '@rustok/next-fluent/client';

export default function UserAuthForm({ tenant }: { tenant: LoginTenant }) {
  const t = useTranslations('auth');
  const searchParams = useSearchParams();
  const callbackUrl = adminSignInDestination(searchParams.get('callbackUrl'));

  const [email, setEmail] = useState('');
  const [password, setPassword] = useState('');
  const [enteredSlug, setEnteredSlug] = useState('');
  const tenantSlug = tenant.mode === 'fixed' ? tenant.slug : enteredSlug.trim();
  const [isLoading, setIsLoading] = useState(false);
  const submitting = useRef(false);

  const onSubmit = async (e: React.FormEvent) => {
    e.preventDefault();
    if (submitting.current) return;
    if (!email.trim() || !password || !tenantSlug) {
      toast.error(t('errorRequired'));
      return;
    }

    submitting.current = true;
    setIsLoading(true);
    const outcome = await submitAdminCredentials({
      action: 'login',
      email: email.trim(),
      password,
      tenantSlug
    });

    if (outcome.kind === 'confirmed') {
      window.location.replace(
        outcome.emailVerificationRequired ? '/verify-email' : callbackUrl
      );
      return;
    }
    setPassword('');
    submitting.current = false;
    setIsLoading(false);
    toast.error(
      t(
        outcome.kind === 'rejected'
          ? 'errorSignInFailed'
          : outcome.kind === 'rate-limited'
            ? 'credentialRateLimited'
            : 'sessionUnavailable'
      )
    );
  };

  return (
    <form onSubmit={onSubmit} className='w-full space-y-4'>
      {tenant.mode === 'select' && (
        <div className='space-y-2'>
          <Label htmlFor='tenant'>{t('tenantLabel')}</Label>
          <Input
            id='tenant'
            placeholder='demo'
            value={enteredSlug}
            onChange={(e) => setEnteredSlug(e.target.value)}
            disabled={isLoading}
            required
          />
        </div>
      )}
      <div className='space-y-2'>
        <Label htmlFor='email'>{t('emailLabel')}</Label>
        <Input
          id='email'
          type='email'
          placeholder='admin@rustok.io'
          value={email}
          onChange={(e) => setEmail(e.target.value)}
          disabled={isLoading}
          required
        />
      </div>
      <div className='space-y-2'>
        <Label htmlFor='password'>{t('passwordLabel')}</Label>
        <Input
          id='password'
          type='password'
          placeholder='********'
          value={password}
          onChange={(e) => setPassword(e.target.value)}
          disabled={isLoading}
          required
        />
      </div>
      <Button type='submit' className='w-full' disabled={isLoading}>
        {isLoading ? `${t('submit')}...` : t('submit')}
      </Button>
    </form>
  );
}
