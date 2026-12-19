'use client';

import Link from 'next/link';
import React from 'react';
import { useCallback } from 'react';
import { useDashboardProfile } from '@/entities/user/dashboard-profile';
import { useSession } from 'next-auth/react';
import { useAdminQuery } from '@/shared/hooks/use-admin-query';
import {
  useDashboardSessionScope,
  type DashboardSessionScope
} from '@/shared/hooks/use-dashboard-session-scope';
import { graphqlRequest } from '@/shared/api/graphql';
import { useEnabledModulesContext } from '@/shared/lib/enabled-modules-context';
import { Badge } from '@/shared/ui/shadcn/badge';
import { Button } from '@/shared/ui/shadcn/button';
import {
  Card,
  CardContent,
  CardDescription,
  CardFooter,
  CardHeader,
  CardTitle
} from '@/shared/ui/shadcn/card';
import { PageContainer } from '@/widgets/app-shell';
import { StatCard } from '@/widgets/stats-card';
import { getAdminComponentsForSlot, type AdminRenderContext } from '@/modules';
import { usersDirectoryCapability } from '@rustok/auth-admin';
import { useAdminCapabilityDecisions } from '@/shared/lib/admin-capability-access';
import { IconArrowUpRight, IconPackage, IconUsers } from '@tabler/icons-react';

type DashboardStats = {
  totalUsers: number;
  usersChange: number;
};

type ActivityItem = {
  id: string;
  type: string;
  description: string;
  timestamp: string;
  user?: {
    id: string;
    name?: string | null;
  } | null;
};

type DashboardStatsResponse = {
  dashboardStats: DashboardStats | null;
};

type RecentActivityResponse = {
  recentActivity: ActivityItem[];
};

const DASHBOARD_STATS_QUERY = `
query DashboardStats {
  dashboardStats {
    totalUsers
    usersChange
  }
}
`;

const RECENT_ACTIVITY_QUERY = `
query RecentActivity($limit: Int!) {
  recentActivity(limit: $limit) {
    id
    type
    description
    timestamp
    user { id name }
  }
}
`;

async function loadOverviewData(scope: DashboardSessionScope) {
  const { tenantSlug, tenantId, sessionId } = scope;
  const options = { tenantId, expectedSessionId: sessionId };
  const [statsData, activityData] = await Promise.all([
    graphqlRequest<undefined, DashboardStatsResponse>(
      DASHBOARD_STATS_QUERY,
      undefined,
      undefined,
      tenantSlug,
      options
    ),
    graphqlRequest<{ limit: number }, RecentActivityResponse>(
      RECENT_ACTIVITY_QUERY,
      { limit: 8 },
      undefined,
      tenantSlug,
      options
    )
  ]);
  if (!statsData.dashboardStats)
    throw new Error('Dashboard statistics are unavailable.');
  return {
    stats: statsData.dashboardStats,
    recentActivity: activityData.recentActivity
  };
}

function formatTimeAgo(value: string): string {
  const timestamp = new Date(value);
  if (Number.isNaN(timestamp.getTime())) return value;

  const diffMs = Date.now() - timestamp.getTime();
  const diffMinutes = Math.max(0, Math.floor(diffMs / 60_000));
  if (diffMinutes < 1) return 'just now';
  if (diffMinutes < 60) return `${diffMinutes}m ago`;

  const diffHours = Math.floor(diffMinutes / 60);
  if (diffHours < 24) return `${diffHours}h ago`;

  const diffDays = Math.floor(diffHours / 24);
  if (diffDays < 30) return `${diffDays}d ago`;

  return new Intl.DateTimeFormat(undefined, {
    dateStyle: 'medium',
    timeStyle: 'short'
  }).format(timestamp);
}

export default function DashboardPage() {
  const canOpenUsers =
    useAdminCapabilityDecisions().get(usersDirectoryCapability)?.status ===
    'allowed';
  const { scope, loading } = useDashboardSessionScope();
  const { data: session } = useSession();
  const { enabledModules } = useEnabledModulesContext();
  const {
    observation: { profile }
  } = useDashboardProfile();
  const userName =
    profile?.name?.trim() || profile?.email || session?.user?.email || 'Admin';
  const load = useCallback(async () => {
    if (!scope) throw new Error('No active admin session');
    return loadOverviewData(scope);
  }, [scope]);
  const { result } = useAdminQuery(load);
  if (loading || result.status === 'loading')
    return <p role='status'>Loading dashboard…</p>;
  if (result.status === 'error' || !scope) {
    const error =
      result.status === 'error' ? result.message : 'No active admin session';
    return (
      <PageContainer
        pageTitle={`Welcome back, ${userName}`}
        pageDescription='Live RusTok workspace overview from apps/server.'
      >
        <Card className='border-destructive/30 bg-destructive/5'>
          <CardHeader>
            <CardTitle>Dashboard data is unavailable</CardTitle>
            <CardDescription>{error}</CardDescription>
          </CardHeader>
        </Card>
      </PageContainer>
    );
  }

  const { stats, recentActivity } = result.data;
  const renderContext: AdminRenderContext = {
    expectedSessionId: scope.sessionId,
    tenantSlug: scope.tenantSlug,
    tenantId: scope.tenantId,
    enabledModules
  };

  const metricComponents = getAdminComponentsForSlot(
    'dashboard:metric',
    enabledModules
  );
  const sectionComponents = getAdminComponentsForSlot(
    'dashboard:section',
    enabledModules
  );

  return (
    <PageContainer
      pageTitle={`Welcome back, ${userName}`}
      pageDescription='Live RusTok workspace overview from apps/server.'
    >
      <div className='flex flex-1 flex-col gap-6'>
        <div className='grid grid-cols-1 gap-4 md:grid-cols-2 xl:grid-cols-4'>
          <StatCard
            title='Total users'
            value={stats.totalUsers.toLocaleString()}
            change={stats.usersChange}
            helper='vs previous period'
            icon={<IconUsers className='size-5' />}
          />
          {metricComponents.map((comp) => (
            <React.Fragment key={JSON.stringify([scope.key, comp.id])}>
              {comp.render(renderContext)}
            </React.Fragment>
          ))}
        </div>

        {sectionComponents.length > 0 && (
          <div className='grid grid-cols-1 gap-4 lg:grid-cols-2'>
            {sectionComponents.map((comp) => (
              <React.Fragment key={JSON.stringify([scope.key, comp.id])}>
                {comp.render(renderContext)}
              </React.Fragment>
            ))}
          </div>
        )}

        <div className='grid grid-cols-1 gap-4 xl:grid-cols-[1.35fr_0.65fr]'>
          <Card>
            <CardHeader>
              <CardTitle>Recent activity</CardTitle>
              <CardDescription>
                Tenant-scoped events surfaced by the RusTok backend.
              </CardDescription>
            </CardHeader>
            <CardContent>
              {recentActivity.length === 0 ? (
                <div className='text-muted-foreground rounded-lg border border-dashed p-6 text-sm'>
                  No recent activity yet.
                </div>
              ) : (
                <div className='divide-y'>
                  {recentActivity.map((item) => (
                    <div
                      key={item.id}
                      className='flex items-start justify-between gap-4 py-3 first:pt-0 last:pb-0'
                    >
                      <div className='min-w-0'>
                        <div className='flex items-center gap-2'>
                          <Badge variant='secondary'>{item.type}</Badge>
                          <span className='truncate font-medium'>
                            {item.description}
                          </span>
                        </div>
                        <p className='text-muted-foreground mt-1 text-sm'>
                          by {item.user?.name ?? 'System'}
                        </p>
                      </div>
                      <span className='text-muted-foreground shrink-0 text-xs'>
                        {formatTimeAgo(item.timestamp)}
                      </span>
                    </div>
                  ))}
                </div>
              )}
            </CardContent>
          </Card>

          <div className='grid gap-4'>
            <Card>
              <CardHeader>
                <CardTitle>Enabled modules</CardTitle>
                <CardDescription>
                  Modules active for this workspace runtime.
                </CardDescription>
              </CardHeader>
              <CardContent>
                <div className='flex items-end justify-between gap-4'>
                  <div>
                    <div className='text-3xl font-semibold'>
                      {enabledModules.length}
                    </div>
                    <p className='text-muted-foreground text-sm'>
                      modules currently enabled
                    </p>
                  </div>
                  <IconPackage className='text-muted-foreground size-8' />
                </div>
                <div className='mt-4 flex flex-wrap gap-2'>
                  {enabledModules.slice(0, 10).map((slug) => (
                    <Badge key={slug} variant='outline'>
                      {slug}
                    </Badge>
                  ))}
                  {enabledModules.length > 10 && (
                    <Badge variant='secondary'>
                      +{enabledModules.length - 10}
                    </Badge>
                  )}
                </div>
              </CardContent>
              <CardFooter>
                <Button asChild variant='outline' className='w-full'>
                  <Link href='/dashboard/modules'>
                    Open modules
                    <IconArrowUpRight className='ml-2 size-4' />
                  </Link>
                </Button>
              </CardFooter>
            </Card>

            <Card>
              <CardHeader>
                <CardTitle>Quick actions</CardTitle>
                <CardDescription>
                  Operator surfaces that already use RusTok APIs.
                </CardDescription>
              </CardHeader>
              <CardContent className='grid gap-2'>
                {canOpenUsers && enabledModules.includes('auth') && (
                  <Button asChild variant='secondary'>
                    <Link href='/dashboard/users'>Manage users</Link>
                  </Button>
                )}
                <Button asChild variant='secondary'>
                  <Link href='/dashboard/apps'>App connections</Link>
                </Button>
                <Button asChild variant='secondary'>
                  <Link href='/dashboard/search'>Search diagnostics</Link>
                </Button>
              </CardContent>
            </Card>
          </div>
        </div>
      </div>
    </PageContainer>
  );
}
