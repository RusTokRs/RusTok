'use client';

import { useCallback } from 'react';
import { useAdminQuery } from '@/shared/hooks/use-admin-query';
import type { DashboardSessionScope } from '@/shared/hooks/use-dashboard-session-scope';
import { useRbacReadAccess } from '@/shared/lib/rbac-read-access';
import { AssignRoleDialog, listRoles, type AssignUserRolePayload } from '@rustok/rbac-admin';

interface UserRoleDialogProps {
  userId: string;
  scope: DashboardSessionScope;
  onClose: () => void;
  onAssigned: (receipt: AssignUserRolePayload) => void;
}

export function UserRoleDialog(props: UserRoleDialogProps) {
  const access = useRbacReadAccess();
  const { scope, userId, onAssigned } = props;
  if (!access.canAssignUserRoles || access.scope?.key !== scope.key) return null;

  return (
    <ScopedRoleCatalog
      {...props}
      key={JSON.stringify([scope.key, userId])}
      onAssigned={(receipt) => {
        onAssigned(receipt);
        access.retry();
      }}
    />
  );
}

function ScopedRoleCatalog({ userId, scope, onClose, onAssigned }: UserRoleDialogProps) {
  const { tenantSlug, tenantId, sessionId } = scope;
  const loadRoles = useCallback(
    () => listRoles({ tenantSlug, tenantId, expectedSessionId: sessionId }),
    [tenantSlug, tenantId, sessionId]
  );
  const { result, reload } = useAdminQuery(loadRoles);

  return (
    <AssignRoleDialog
      open
      onOpenChange={(open) => { if (!open) onClose(); }}
      roles={result.status === 'ready' ? result.data : []}
      catalogStatus={result.status}
      onRetryCatalog={reload}
      defaultUserId={userId}
      tenantSlug={tenantSlug}
      tenantId={tenantId}
      expectedSessionId={sessionId}
      onSuccess={onAssigned}
    />
  );
}
