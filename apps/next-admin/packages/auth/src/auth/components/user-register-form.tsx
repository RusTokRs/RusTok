'use client';
import { submitAdminCredentials } from '@/shared/api/auth-credentials';
import { Button } from '@/shared/ui/shadcn/button';
import { Input } from '@/shared/ui/shadcn/input';
import { Label } from '@/shared/ui/shadcn/label';
import { useRef, useState } from 'react';
import { toast } from '@/shared/ui/toast/store';
import { useTranslations } from '@rustok/next-fluent/client';

export default function UserRegisterForm() {
  const t = useTranslations('register');
  const [name, setName] = useState('');
  const [email, setEmail] = useState('');
  const [password, setPassword] = useState('');
  const [tenantSlug, setTenantSlug] = useState('demo');
  const [isLoading, setIsLoading] = useState(false);
  const submitting = useRef(false);

  const onSubmit = async (e: React.FormEvent) => {
    e.preventDefault();
    if (submitting.current) return;
    if (!email.trim() || !password || !tenantSlug.trim()) {
      toast.error(t('errorRequired'));
      return;
    }
    submitting.current = true;
    setIsLoading(true);
    const outcome = await submitAdminCredentials({
      action: 'register',
      email: email.trim(),
      password,
      tenantSlug: tenantSlug.trim(),
      name: name.trim()
    });

    if (outcome.kind === 'confirmed') {
      toast.success(t('success'));
      window.location.replace(
        outcome.emailVerificationRequired ? '/verify-email' : '/dashboard'
      );
      return;
    }
    setPassword('');
    submitting.current = false;
    setIsLoading(false);
    toast.error(
      t(
        outcome.kind === 'rejected'
          ? 'errorFailed'
          : outcome.kind === 'rate-limited'
            ? 'credentialRateLimited'
            : 'sessionUnavailable'
      )
    );
  };

  return (
    <form onSubmit={onSubmit} className='w-full space-y-4'>
      <div className='space-y-2'>
        <Label htmlFor='tenant'>{t('tenantLabel')}</Label>
        <Input
          id='tenant'
          placeholder='demo'
          value={tenantSlug}
          onChange={(e) => setTenantSlug(e.target.value)}
          disabled={isLoading}
          required
        />
      </div>
      <div className='space-y-2'>
        <Label htmlFor='name'>{t('nameLabel')}</Label>
        <Input
          id='name'
          placeholder='Your Name'
          value={name}
          onChange={(e) => setName(e.target.value)}
          disabled={isLoading}
        />
      </div>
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
