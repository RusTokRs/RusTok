'use client';

import { notFound } from 'next/navigation';
import { useEnabledModulesContext } from '@/shared/lib/enabled-modules-context';

export function ModuleGuard({
  slug,
  children,
  fallback
}: {
  slug: string;
  children: React.ReactNode;
  fallback?: React.ReactNode;
}) {
  const { enabledModules } = useEnabledModulesContext();
  if (!enabledModules.includes(slug)) {
    if (fallback) {
      return <>{fallback}</>;
    }
    notFound();
  }

  return <>{children}</>;
}
