'use client';

import { useTranslations } from '@rustok/next-fluent/client';

export default function Loading() {
  const t = useTranslations('app');
  return (
    <progress
      aria-label={t('routeLoading')}
      className='admin-route-loading pointer-events-none fixed inset-x-0 top-0 z-50'
    />
  );
}
