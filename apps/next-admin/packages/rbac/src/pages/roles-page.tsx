'use client';

import * as React from 'react';
import { useTranslations } from '@rustok/next-fluent/client';
import { useIsModuleEnabled } from '@/shared/hooks/use-enabled-modules';
import { useRbacReadAccess } from '@/shared/lib/rbac-read-access';
import { Alert, AlertDescription, AlertTitle } from '@/shared/ui/shadcn/alert';
import { Button } from '@/shared/ui/shadcn/button';
import { DataTableSkeleton } from '@/widgets/data-table';
import { loadRbacOverview, type RbacOverview } from '../api/roles';
import { RbacView } from '../components/rbac-view';

function OverviewLoader({ tenantSlug, tenantId, expectedSessionId, onAuthorityChanged }: {
  tenantSlug: string;
  tenantId: string;
  expectedSessionId: string;
  onAuthorityChanged: () => void;
}) {
  const t = useTranslations('rbac');
  const [attempt, setAttempt] = React.useState(0);
  const [result, setResult] = React.useState<{ data?: RbacOverview; failed?: boolean }>({});

  React.useEffect(() => {
    let active = true;
    setResult({});
    loadRbacOverview({ tenantSlug, tenantId, expectedSessionId })
      .then(data => {
        if (active) setResult({ data });
      })
      .catch(() => { if (active) setResult({ failed: true }); });
    return () => { active = false; };
  }, [tenantSlug, tenantId, expectedSessionId, attempt]);

  if (result.failed) return (
    <Alert variant='destructive'>
      <AlertTitle>{t('load-error-title')}</AlertTitle>
      <AlertDescription>{t('load-error-desc')}</AlertDescription>
      <Button variant='outline' onClick={() => setAttempt(n => n + 1)}>{t('btn-retry')}</Button>
    </Alert>
  );
  if (!result.data) return <DataTableSkeleton columnCount={3} rowCount={4} />;
  return <RbacView roles={result.data.roles}
    platformPermissions={result.data.platformPermissions}
    writeCapabilities={result.data.rbacWriteCapabilities}
    historyAllowed={result.data.rbacRoleAssignmentHistoryAllowed}
    onAuthorityChanged={onAuthorityChanged}
    tenantSlug={tenantSlug} tenantId={tenantId} expectedSessionId={expectedSessionId} />;
}

export default function RolesPage() {
  const t = useTranslations('rbac');
  const access = useRbacReadAccess();
  const moduleEnabled = useIsModuleEnabled('rbac');
  if (access.status === 'pending') return <DataTableSkeleton columnCount={3} rowCount={4} />;
  if (access.status !== 'allowed' || !access.scope || !moduleEnabled) return (
    <Alert variant='destructive'>
      <AlertTitle>{t('load-error-title')}</AlertTitle>
      <AlertDescription>{t('load-error-desc')}</AlertDescription>
      <Button variant='outline' onClick={access.retry}>{t('btn-retry')}</Button>
    </Alert>
  );
  return <OverviewLoader key={access.scope.key}
    tenantSlug={access.scope.tenantSlug} tenantId={access.scope.tenantId}
    expectedSessionId={access.scope.sessionId} onAuthorityChanged={access.retry} />;
}
