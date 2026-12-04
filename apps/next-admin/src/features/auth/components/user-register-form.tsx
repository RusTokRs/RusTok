'use client';
import { Button } from '@/shared/ui/shadcn/button';
import { Input } from '@/shared/ui/shadcn/input';
import { Label } from '@/shared/ui/shadcn/label';
import { getSession, signIn } from 'next-auth/react';
import { useRouter } from 'next/navigation';
import { useState } from 'react';
import { toast } from 'sonner';
import { useTranslations } from '@rustok/next-fluent/client';

export default function UserRegisterForm() {
  const t = useTranslations('register');
  const router = useRouter();
  const [name, setName] = useState('');
  const [email, setEmail] = useState('');
  const [password, setPassword] = useState('');
  const [tenantSlug, setTenantSlug] = useState('demo');
  const [isLoading, setIsLoading] = useState(false);

  const onSubmit = async (e: React.FormEvent) => {
    e.preventDefault();
    if (!email || !password || !tenantSlug) {
      toast.error(t('errorRequired'));
      return;
    }
    setIsLoading(true);
    try {
      const result = await signIn('credentials', {
        action: 'register',
        email: email.trim(),
        password,
        name: name.trim(),
        tenantSlug: tenantSlug.trim(),
        redirect: false
      });
      if (!result || result.error || !result.ok) {
        toast.error(t('errorFailed'));
        return;
      }

      const session = await getSession().catch(() => null);
      if (!session?.user?.id) {
        toast.error(t('sessionUnavailable'));
        router.push('/auth/sign-in');
        router.refresh();
        return;
      }

      toast.success(t('success'));
      router.push(
        session.user.emailVerificationRequired ? '/verify-email' : '/dashboard'
      );
      router.refresh();
    } catch (err) {
      toast.error(err instanceof Error ? err.message : 'Registration failed');
    } finally {
      setIsLoading(false);
    }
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
