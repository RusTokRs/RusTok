'use client';

import * as React from 'react';
import { Button } from '@/shared/ui/shadcn/button';
import {
  DropdownMenu,
  DropdownMenuContent,
  DropdownMenuItem,
  DropdownMenuLabel,
  DropdownMenuSeparator,
  DropdownMenuTrigger
} from '@/shared/ui/shadcn/dropdown-menu';
import {
  MoreHorizontal,
  ExternalLink,
  UserCheck,
  Copy,
  Shield
} from 'lucide-react';
import Link from 'next/link';
import { useRouter } from 'next/navigation';
import { toast } from 'sonner';
import { AssignRoleDialog, listRoles, type RoleInfo } from '@rustok/rbac-admin';
import { useDashboardSessionScope, type DashboardSessionScope } from '@/shared/hooks/use-dashboard-session-scope';
import { useTranslations } from '@rustok/next-fluent/client';
import type { User } from '@/entities/user';

interface CellActionProps {
  data: User;
}

function UserRoleDialog({ data, scope, onClose, onSuccess }: {
  data: User;
  scope: DashboardSessionScope;
  onClose: () => void;
  onSuccess: () => void;
}) {
  const t = useTranslations('users');
  const { tenantSlug, tenantId, sessionId } = scope;
  const [roles, setRoles] = React.useState<RoleInfo[]>([]);

  React.useEffect(() => {
    let active = true;
    listRoles({ tenantSlug, tenantId, expectedSessionId: sessionId })
      .then((result) => { if (active) setRoles(result); })
      .catch(() => { if (active) toast.error(t('toast.load.error')); });
    return () => { active = false; };
  }, [tenantSlug, tenantId, sessionId, t]);

  return <AssignRoleDialog
    open
    onOpenChange={(open) => { if (!open) onClose(); }}
    roles={roles}
    defaultUserId={data.id}
    defaultRoleSlug={data.role}
    tenantSlug={tenantSlug}
    tenantId={tenantId}
    expectedSessionId={sessionId}
    onSuccess={onSuccess}
  />;
}

export const CellAction: React.FC<CellActionProps> = ({ data }) => {
  const t = useTranslations('users');
  const router = useRouter();
  const { scope } = useDashboardSessionScope();
  const [roleDialogKey, setRoleDialogKey] = React.useState<string | null>(null);
  const targetKey = scope ? JSON.stringify([scope.key, data.id]) : null;

  const handleCopyId = () => {
    navigator.clipboard.writeText(data.id);
    toast.success(t('toast.id.copied'));
  };

  return (
    <>
      <DropdownMenu modal={false}>
        <DropdownMenuTrigger asChild>
          <Button variant='ghost' className='h-8 w-8 p-0'>
            <span className='sr-only'>{t('action.open.menu')}</span>
            <MoreHorizontal className='h-4 w-4' />
          </Button>
        </DropdownMenuTrigger>
        <DropdownMenuContent align='end'>
          <DropdownMenuLabel>{t('action.title')}</DropdownMenuLabel>
          <DropdownMenuItem onClick={handleCopyId}>
            <Copy className='mr-2 h-4 w-4' /> {t('action.copy.id')}
          </DropdownMenuItem>
          <DropdownMenuItem disabled={!targetKey} onClick={() => setRoleDialogKey(targetKey)}>
            <Shield className='mr-2 h-4 w-4' /> {t('action.change.role')}
          </DropdownMenuItem>
          <DropdownMenuSeparator />
          <DropdownMenuItem asChild>
            <Link href={`/dashboard/users/${data.id}`}>
              <UserCheck className='mr-2 h-4 w-4' /> {t('action.view.profile')}
            </Link>
          </DropdownMenuItem>
          <DropdownMenuItem asChild>
            <Link href={`/dashboard/users/${data.id}`} target='_blank'>
              <ExternalLink className='mr-2 h-4 w-4' />{' '}
              {t('action.open.new.tab')}
            </Link>
          </DropdownMenuItem>
        </DropdownMenuContent>
      </DropdownMenu>

      {scope && targetKey && roleDialogKey === targetKey && (
        <UserRoleDialog
          key={targetKey}
          data={data}
          scope={scope}
          onClose={() => setRoleDialogKey(null)}
          onSuccess={() => router.refresh()}
        />
      )}
    </>
  );
};
