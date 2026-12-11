'use client';

import * as React from 'react';
import { useTranslations } from '@rustok/next-fluent/client';
import {
  Tabs,
  TabsContent,
  TabsList,
  TabsTrigger
} from '@/shared/ui/shadcn/tabs';
import { Button } from '@/shared/ui/shadcn/button';
import {
  IconShieldCheck,
  IconKey,
  IconUserPlus,
  IconPlus
} from '@tabler/icons-react';
import type { PlatformPermissionItem, RbacWriteCapabilities, RoleInfo } from '../api/roles';
import { RolesTable } from './roles-table';
import { AssignmentHistory } from './assignment-history';
import { PermissionsTable } from './permissions-table';
import { AssignRoleDialog } from './assign-role-dialog';
import { CreateRoleDialog } from './create-role-dialog';
import { EditRoleDialog } from './edit-role-dialog';
import { DeleteRoleDialog } from './delete-role-dialog';

interface RbacViewProps {
  roles: RoleInfo[];
  platformPermissions: PlatformPermissionItem[];
  writeCapabilities: RbacWriteCapabilities;
  historyAllowed: boolean;
  initialHistoryUser?: string | null;
  onAuthorityChanged: () => void;
  token?: string | null;
  tenantSlug: string;
  tenantId: string;
  expectedSessionId: string;
}

export function RbacView({
  roles: initialRoles,
  platformPermissions,
  writeCapabilities,
  historyAllowed,
  initialHistoryUser = null,
  onAuthorityChanged,
  token,
  tenantSlug,
  tenantId,
  expectedSessionId
}: RbacViewProps) {
  const t = useTranslations('rbac');
  const { manageRoleDefinitions, assignUserRoles } = writeCapabilities;
  const [roles, setRoles] = React.useState<RoleInfo[]>(initialRoles);
  // Dialog states
  const [createDialogOpen, setCreateDialogOpen] = React.useState(false);
  const [editDialogOpen, setEditDialogOpen] = React.useState(false);
  const [deleteDialogOpen, setDeleteDialogOpen] = React.useState(false);
  const [assignDialogOpen, setAssignDialogOpen] = React.useState(false);

  const [selectedRole, setSelectedRole] = React.useState<RoleInfo | null>(null);
  const [assignRoleId, setAssignRoleId] = React.useState<
    string | undefined
  >();

  const handleRoleCreated = (newRole: RoleInfo) => {
    setRoles((prev) => [newRole, ...prev]);
  };

  const handleRoleUpdated = (updatedRole: RoleInfo) => {
    setRoles((prev) =>
      prev.map((r) => (r.id && r.id === updatedRole.id ? updatedRole : r))
    );
    onAuthorityChanged();
  };

  const handleRoleDeleted = (deletedId: string) => {
    setRoles((prev) => prev.filter((r) => r.id !== deletedId));
  };

  const handleOpenEdit = (role: RoleInfo) => {
    setSelectedRole(role);
    setEditDialogOpen(true);
  };

  const handleOpenDelete = (role: RoleInfo) => {
    setSelectedRole(role);
    setDeleteDialogOpen(true);
  };

  const handleOpenAssign = (roleId?: string) => {
    setAssignRoleId(roleId);
    setAssignDialogOpen(true);
  };

  return (
    <div className='space-y-6'>
      <Tabs defaultValue={historyAllowed && initialHistoryUser ? 'assignment-history' : 'roles'} className='w-full'>
        <div className='flex flex-col justify-between gap-4 pb-2 sm:flex-row sm:items-center'>
          <TabsList>
            <TabsTrigger value='roles' className='flex items-center gap-2'>
              <IconShieldCheck className='h-4 w-4' />
              <span>{t('tab-roles', { count: roles.length })}</span>
            </TabsTrigger>
            <TabsTrigger
              value='permissions'
              className='flex items-center gap-2'
            >
              <IconKey className='h-4 w-4' />
              <span>{t('tab-permissions')}</span>
            </TabsTrigger>
            {historyAllowed && <TabsTrigger value='assignment-history'>{t('history-title')}</TabsTrigger>}
          </TabsList>

          <div className='flex items-center gap-2'>
            {assignUserRoles && <Button
              size='sm'
              variant='outline'
              disabled={!roles.some((role) => role.id)}
              onClick={() => handleOpenAssign()}
              className='flex items-center gap-1.5'
            >
              <IconUserPlus className='h-4 w-4' />
              <span>{t('btn-assign-role')}</span>
            </Button>}
            {manageRoleDefinitions && <Button
              size='sm'
              onClick={() => setCreateDialogOpen(true)}
              className='flex items-center gap-1.5'
            >
              <IconPlus className='h-4 w-4' />
              <span>{t('btn-create-role')}</span>
            </Button>}
          </div>
        </div>

        <TabsContent value='roles' className='mt-4 space-y-4'>
          <RolesTable
            roles={roles}
            onAssignRole={assignUserRoles ? handleOpenAssign : undefined}
            onEditRole={manageRoleDefinitions ? handleOpenEdit : undefined}
            onDeleteRole={manageRoleDefinitions ? handleOpenDelete : undefined}
            onCreateRole={manageRoleDefinitions ? () => setCreateDialogOpen(true) : undefined}
          />
        </TabsContent>

        <TabsContent value='permissions' className='mt-4 space-y-4'>
          <PermissionsTable
            roles={roles}
            platformPermissions={platformPermissions}
          />
        </TabsContent>
        {historyAllowed && (
          <TabsContent value='assignment-history' className='mt-4'>
            <AssignmentHistory tenantId={tenantId} tenantSlug={tenantSlug} expectedSessionId={expectedSessionId}
              initialUserId={initialHistoryUser} />
          </TabsContent>
        )}
      </Tabs>

      {/* Create Custom Role Dialog */}
      <CreateRoleDialog
        open={manageRoleDefinitions && createDialogOpen}
        onOpenChange={setCreateDialogOpen}
        platformPermissions={platformPermissions}
        onCreated={handleRoleCreated}
        token={token}
        tenantSlug={tenantSlug}
        tenantId={tenantId}
        expectedSessionId={expectedSessionId}
      />

      {/* Edit Role & Permissions Dialog */}
      <EditRoleDialog
        role={selectedRole}
        open={manageRoleDefinitions && editDialogOpen}
        onOpenChange={setEditDialogOpen}
        platformPermissions={platformPermissions}
        onUpdated={handleRoleUpdated}
        token={token}
        tenantSlug={tenantSlug}
        tenantId={tenantId}
        expectedSessionId={expectedSessionId}
      />

      {/* Delete Role Confirmation Dialog */}
      <DeleteRoleDialog
        role={selectedRole}
        open={manageRoleDefinitions && deleteDialogOpen}
        onOpenChange={setDeleteDialogOpen}
        onDeleted={handleRoleDeleted}
        token={token}
        tenantSlug={tenantSlug}
        tenantId={tenantId}
        expectedSessionId={expectedSessionId}
      />

      {/* Assign Role to User Dialog */}
      <AssignRoleDialog
        open={assignUserRoles && assignDialogOpen}
        onOpenChange={setAssignDialogOpen}
        defaultRoleId={assignRoleId}
        onSuccess={onAuthorityChanged}
        token={token}
        tenantSlug={tenantSlug}
        tenantId={tenantId}
        expectedSessionId={expectedSessionId}
      />
    </div>
  );
}
