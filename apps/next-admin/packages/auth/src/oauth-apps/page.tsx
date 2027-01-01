'use client';

import { useEffect, useState } from 'react';
import { useDashboardSessionScope } from '@/shared/hooks/use-dashboard-session-scope';
import { toast } from '@/shared/ui/toast/store';

import { OAuthApp } from './model';
import {
  CreateAppDialog,
  EditAppDialog,
  RevokeAppDialog,
  RotateSecretDialog
} from './index';
import { listOAuthApps, type OAuthAppSession } from './api';
import { AccessSigningPanel } from './access-signing-panel';
import { OAuthAppsTable } from './table';
import { Button } from '@/shared/ui/shadcn/button';

export default function OAuthAppsPage() {
  const { scope, graphqlScope, loading } = useDashboardSessionScope();
  if (loading) return <p role='status'>Loading app connections…</p>;
  if (!graphqlScope)
    return <p role='alert'>Sign in to manage app connections.</p>;
  return <OAuthAppsWorkspace key={scope?.key} session={graphqlScope} />;
}

function OAuthAppsWorkspace({ session }: { session: OAuthAppSession }) {
  const [apps, setApps] = useState<OAuthApp[]>([]);
  const [isLoading, setIsLoading] = useState(false);

  const [createOpen, setCreateOpen] = useState(false);
  const [editApp, setEditApp] = useState<OAuthApp | null>(null);
  const [rotateApp, setRotateApp] = useState<OAuthApp | null>(null);
  const [revokeApp, setRevokeApp] = useState<OAuthApp | null>(null);

  useEffect(() => {
    let cancelled = false;

    const loadApps = async () => {
      setIsLoading(true);
      try {
        const nextApps = await listOAuthApps(session);
        if (!cancelled) {
          setApps(nextApps);
        }
      } catch (error) {
        if (!cancelled) {
          toast.error(
            error instanceof Error
              ? error.message
              : 'Failed to load app connections'
          );
        }
      } finally {
        if (!cancelled) {
          setIsLoading(false);
        }
      }
    };

    void loadApps();

    return () => {
      cancelled = true;
    };
  }, [session]);

  const upsertApp = (nextApp: OAuthApp) => {
    setApps((current) => {
      const existing = current.find((app) => app.id === nextApp.id);
      if (!existing) {
        return [nextApp, ...current];
      }

      return current.map((app) => (app.id === nextApp.id ? nextApp : app));
    });
  };

  const handleCreateSuccess = (app: OAuthApp) => {
    upsertApp(app);
  };

  const handleUpdateSuccess = (app: OAuthApp) => {
    upsertApp(app);
    setEditApp(null);
  };

  const handleRotateSuccess = (app: OAuthApp) => {
    upsertApp(app);
  };

  const handleRevokeSuccess = (appId: string) => {
    setApps((current) => current.filter((app) => app.id !== appId));
    setRevokeApp(null);
  };

  return (
    <div className='space-y-6'>
      <div className='flex flex-col gap-4 sm:flex-row sm:items-center sm:justify-between'>
        <div>
          <h2 className='text-2xl font-bold tracking-tight'>
            OAuth App Connections
          </h2>
          <p className='text-muted-foreground'>
            Manage manual integrations, review manifest-managed frontends, and
            rotate client credentials.
          </p>
        </div>
        <Button onClick={() => setCreateOpen(true)}>Create New App</Button>
      </div>

      <AccessSigningPanel session={session} />

      <OAuthAppsTable
        apps={apps}
        isLoading={isLoading}
        onEditApp={setEditApp}
        onRotateSecret={setRotateApp}
        onRevokeApp={setRevokeApp}
      />

      <CreateAppDialog
        session={session}
        open={createOpen}
        onOpenChange={setCreateOpen}
        onSuccess={handleCreateSuccess}
      />

      <EditAppDialog
        session={session}
        app={editApp}
        open={!!editApp}
        onOpenChange={(open) => !open && setEditApp(null)}
        onSuccess={handleUpdateSuccess}
      />

      <RotateSecretDialog
        session={session}
        app={rotateApp}
        open={!!rotateApp}
        onOpenChange={(open) => !open && setRotateApp(null)}
        onSuccess={handleRotateSuccess}
      />

      <RevokeAppDialog
        session={session}
        app={revokeApp}
        open={!!revokeApp}
        onOpenChange={(open) => !open && setRevokeApp(null)}
        onSuccess={handleRevokeSuccess}
      />
    </div>
  );
}
