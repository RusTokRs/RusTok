'use client';

import type { DashboardSessionScope } from '@/shared/hooks/use-dashboard-session-scope';
import { useRbacReadAccess } from '@/shared/lib/rbac-read-access';
import {
  AssignRoleDialog,
  type AssignUserRolePayload
} from '@rustok/rbac-admin';

interface UserRoleDialogProps {
  userId: string;
  scope: DashboardSessionScope;
  onClose: () => void;
  onAssigned: (receipt: AssignUserRolePayload) => void;
}

export function UserRoleDialog(props: UserRoleDialogProps) {
  const access = useRbacReadAccess();
  const { scope, userId, onAssigned } = props;
  if (!access.canAssignUserRoles || access.scope?.key !== scope.key)
    return null;

  return (
    <AssignRoleDialog
      open
      onOpenChange={(open) => {
        if (!open) props.onClose();
      }}
      defaultUserId={userId}
      tenantSlug={scope.tenantSlug}
      tenantId={scope.tenantId}
      expectedSessionId={scope.sessionId}
      onSuccess={(receipt) => {
        onAssigned(receipt);
        access.retry();
      }}
    />
  );
}
