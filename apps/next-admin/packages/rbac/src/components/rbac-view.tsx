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
import { useAdminSubmission } from '@/shared/hooks/use-admin-submission';
import {
  loadRbacOverview,
  type PlatformPermissionItem,
  type RbacWriteCapabilities,
  type RoleInfo
} from '../api/roles';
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
  platformPermissions: initialPermissions,
  writeCapabilities: initialCapabilities,
  historyAllowed: initialHistoryAllowed,
  initialHistoryUser = null,
  onAuthorityChanged,
  token,
  tenantSlug,
  tenantId,
  expectedSessionId
}: RbacViewProps) {
  const t = useTranslations('rbac');
  const [writeCapabilities, setWriteCapabilities] =
    React.useState(initialCapabilities);
  const [platformPermissions, setPlatformPermissions] =
    React.useState(initialPermissions);
  const [historyAllowed, setHistoryAllowed] =
    React.useState(initialHistoryAllowed);
  const [activeTab, setActiveTab] = React.useState(
    initialHistoryAllowed && initialHistoryUser ? 'assignment-history' : 'roles'
  );
  const { manageRoleDefinitions, assignUserRoles } = writeCapabilities;
  const [catalogState, setCatalogState] = React.useState<
    'current' | 'reading' | 'stale'
  >('current');
  const [draftBlocked, setDraftBlocked] = React.useState(false);
  const recovery = useAdminSubmission();
  const catalogBlocked = catalogState !== 'current';
  const writeBlocked = draftBlocked || catalogBlocked || !manageRoleDefinitions;
  const [roles, setRoles] = React.useState<RoleInfo[]>(initialRoles);
  // Dialog states
  const [createDialogOpen, setCreateDialogOpen] = React.useState(false);
  const [editDialogOpen, setEditDialogOpen] = React.useState(false);
  const [deleteDialogOpen, setDeleteDialogOpen] = React.useState(false);
  const [assignDialogOpen, setAssignDialogOpen] = React.useState(false);

  const [selectedRole, setSelectedRole] = React.useState<RoleInfo | null>(null);
  const [assignRoleId, setAssignRoleId] = React.useState<string | undefined>();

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

  // The view is keyed by the verified tenant/session. Reconcile the read
  // without replacing the mounted form or treating a read as a write receipt.
  function refreshCatalog() {
    if (recovery.pending.current) return;
    setCatalogState('reading');
    setHistoryAllowed(false);
    setAssignDialogOpen(false);
    void recovery.submit(async () => {
      try {
        const current = await loadRbacOverview({
          token,
          tenantSlug,
          tenantId,
          expectedSessionId
        });
        if (!recovery.mounted.current) return;
        setRoles(current.roles);
        setPlatformPermissions(current.platformPermissions);
        setWriteCapabilities(current.rbacWriteCapabilities);
        setHistoryAllowed(current.rbacRoleAssignmentHistoryAllowed);
        setCatalogState('current');
      } catch {
        if (recovery.mounted.current) setCatalogState('stale');
      }
    });
  }

  function handleUnconfirmed() {
    setDraftBlocked(true);
    refreshCatalog();
  }

  function handleOpenCreate() {
    if (catalogBlocked || recovery.pending.current || !manageRoleDefinitions)
      return;
    setDraftBlocked(false);
    setCreateDialogOpen(true);
  }

  const handleOpenEdit = (role: RoleInfo) => {
    if (catalogBlocked || recovery.pending.current || !manageRoleDefinitions)
      return;
    setDraftBlocked(false);
    setSelectedRole(role);
    setEditDialogOpen(true);
  };

  const handleOpenDelete = (role: RoleInfo) => {
    if (catalogBlocked || recovery.pending.current || !manageRoleDefinitions)
      return;
    setDraftBlocked(false);
    setSelectedRole(role);
    setDeleteDialogOpen(true);
  };

  const handleOpenAssign = (roleId?: string) => {
    if (catalogBlocked || recovery.pending.current || !assignUserRoles) return;
    setAssignRoleId(roleId);
    setAssignDialogOpen(true);
  };

  return (
    <div className='space-y-6'>
      {catalogState === 'reading' && (
        <p role='status'>{t('recovery-reading')}</p>
      )}
      {catalogState === 'stale' && (
        <div className='flex items-center gap-2'>
          <p role='alert'>{t('recovery-failed')}</p>
          <Button variant='outline' onClick={refreshCatalog}>
            {t('btn-retry')}
          </Button>
        </div>
      )}
      <Tabs
        value={
          activeTab === 'assignment-history' && (!historyAllowed || catalogBlocked)
            ? 'roles'
            : activeTab
        }
        onValueChange={setActiveTab}
        className='w-full'
      >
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
            {historyAllowed && !catalogBlocked && (
              <TabsTrigger value='assignment-history'>
                {t('history-title')}
              </TabsTrigger>
            )}
          </TabsList>

          <div className='flex items-center gap-2'>
            {assignUserRoles && (
              <Button
                size='sm'
                variant='outline'
                disabled={catalogBlocked || !roles.some((role) => role.id)}
                onClick={() => handleOpenAssign()}
                className='flex items-center gap-1.5'
              >
                <IconUserPlus className='h-4 w-4' />
                <span>{t('btn-assign-role')}</span>
              </Button>
            )}
            {manageRoleDefinitions && (
              <Button
                size='sm'
                onClick={handleOpenCreate}
                disabled={catalogBlocked}
                className='flex items-center gap-1.5'
              >
                <IconPlus className='h-4 w-4' />
                <span>{t('btn-create-role')}</span>
              </Button>
            )}
          </div>
        </div>

        <TabsContent value='roles' className='mt-4 space-y-4'>
          <RolesTable
            roles={roles}
            onAssignRole={
              !catalogBlocked && assignUserRoles ? handleOpenAssign : undefined
            }
            onEditRole={
              !catalogBlocked && manageRoleDefinitions
                ? handleOpenEdit
                : undefined
            }
            onDeleteRole={
              !catalogBlocked && manageRoleDefinitions
                ? handleOpenDelete
                : undefined
            }
            onCreateRole={
              !catalogBlocked && manageRoleDefinitions
                ? handleOpenCreate
                : undefined
            }
          />
        </TabsContent>

        <TabsContent value='permissions' className='mt-4 space-y-4'>
          <PermissionsTable
            roles={roles}
            platformPermissions={platformPermissions}
          />
        </TabsContent>
        {historyAllowed && !catalogBlocked && (
          <TabsContent value='assignment-history' className='mt-4'>
            <AssignmentHistory
              tenantId={tenantId}
              tenantSlug={tenantSlug}
              expectedSessionId={expectedSessionId}
              initialUserId={initialHistoryUser}
            />
          </TabsContent>
        )}
      </Tabs>

      {/* Create Custom Role Dialog */}
      <CreateRoleDialog
        open={createDialogOpen}
        onOpenChange={setCreateDialogOpen}
        platformPermissions={platformPermissions}
        onCreated={handleRoleCreated}
        onUnconfirmed={handleUnconfirmed}
        writeBlocked={writeBlocked}
        draftBlocked={draftBlocked}
        token={token}
        tenantSlug={tenantSlug}
        tenantId={tenantId}
        expectedSessionId={expectedSessionId}
      />

      {/* Edit Role & Permissions Dialog */}
      <EditRoleDialog
        role={selectedRole}
        open={editDialogOpen}
        onOpenChange={setEditDialogOpen}
        platformPermissions={platformPermissions}
        onUpdated={handleRoleUpdated}
        onUnconfirmed={handleUnconfirmed}
        writeBlocked={writeBlocked}
        draftBlocked={draftBlocked}
        token={token}
        tenantSlug={tenantSlug}
        tenantId={tenantId}
        expectedSessionId={expectedSessionId}
      />

      {/* Delete Role Confirmation Dialog */}
      <DeleteRoleDialog
        role={selectedRole}
        open={deleteDialogOpen}
        onOpenChange={setDeleteDialogOpen}
        onDeleted={handleRoleDeleted}
        onUnconfirmed={handleUnconfirmed}
        writeBlocked={writeBlocked}
        draftBlocked={draftBlocked}
        token={token}
        tenantSlug={tenantSlug}
        tenantId={tenantId}
        expectedSessionId={expectedSessionId}
      />

      {/* Assign Role to User Dialog */}
      <AssignRoleDialog
        open={assignUserRoles && !catalogBlocked && assignDialogOpen}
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
