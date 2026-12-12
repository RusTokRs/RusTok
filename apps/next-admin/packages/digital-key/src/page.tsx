'use client';

import { useTranslations } from '@rustok/next-fluent/client';
import { useDashboardSessionScope } from '@/shared/hooks/use-dashboard-session-scope';
import { useEnabledModulesContext } from '@/shared/lib/enabled-modules-context';
import { AccountingSection, PostMovement } from './accounting';
import { Inventory } from './inventory';
import { Orders } from './orders';

export function DigitalKeyPage() {
  const { enabledModules } = useEnabledModulesContext();
  const { scope, graphqlScope, loading } = useDashboardSessionScope();
  const t = useTranslations('digital.keys');
  if (loading)
    return (
      <p role='status' aria-busy='true'>
        …
      </p>
    );
  if (!scope || !graphqlScope || !enabledModules.includes('digital_key')) {
    return <p role='alert'>{t('unavailable')}</p>;
  }
  return (
    <div key={scope.key} className='space-y-6 p-4 md:p-6'>
      <h1 className='text-2xl font-semibold'>{t('inventory')}</h1>
      <Inventory scope={scope} />
      <Orders scope={scope} />
      {enabledModules.includes('accounting') && <PostMovement scope={scope} />}
      {enabledModules.includes('accounting') && (
        <AccountingSection
          scope={graphqlScope}
          flexEnabled={enabledModules.includes('flex')}
        />
      )}
    </div>
  );
}
