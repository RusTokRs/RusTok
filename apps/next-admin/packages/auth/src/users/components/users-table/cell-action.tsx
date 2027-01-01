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
import { toast } from '@/shared/ui/toast/store';
import { useRbacReadAccess } from '@/shared/lib/rbac-read-access';
import { UserRoleDialog } from '../user-role-dialog';
import { useTranslations } from '@rustok/next-fluent/client';
import type { User } from '@/entities/user';

interface CellActionProps {
  data: User;
  onRoleAssigned: () => void;
}

export const CellAction: React.FC<CellActionProps> = ({
  data,
  onRoleAssigned
}) => {
  const t = useTranslations('users');
  const { scope, canAssignUserRoles } = useRbacReadAccess();
  const [roleDialogKey, setRoleDialogKey] = React.useState<string | null>(null);
  const targetKey =
    scope && canAssignUserRoles ? JSON.stringify([scope.key, data.id]) : null;
  React.useEffect(() => {
    setRoleDialogKey((open) => (open === targetKey ? open : null));
  }, [targetKey]);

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
          {targetKey && (
            <DropdownMenuItem onClick={() => setRoleDialogKey(targetKey)}>
              <Shield className='mr-2 h-4 w-4' /> {t('action.change.role')}
            </DropdownMenuItem>
          )}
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
          userId={data.id}
          scope={scope}
          onClose={() => setRoleDialogKey(null)}
          onAssigned={onRoleAssigned}
        />
      )}
    </>
  );
};
