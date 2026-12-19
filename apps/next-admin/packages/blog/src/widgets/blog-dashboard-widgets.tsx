'use client';

import React from 'react';
import { useTranslations } from '@rustok/next-fluent/client';
import { StatCard } from '@/widgets/stats-card';
import { IconDatabase } from '@tabler/icons-react';
import type { AdminRenderContext } from '@/modules/types';
import { fetchBlogStats } from '../api/stats';
import type { BlogStats } from '../api/stats';

export function BlogMetricsWidget({
  context
}: {
  context: AdminRenderContext;
}) {
  const [stats, setStats] = React.useState<BlogStats | null>(null);
  const [failed, setFailed] = React.useState(false);
  const t = useTranslations('blog');

  const expectedSessionId = context.expectedSessionId;
  const tenantSlug = context.tenantSlug;
  const tenantId = context.tenantId;

  React.useEffect(() => {
    // Never keep another tenant/session's metrics visible while the next
    // owner-scoped request is pending or its context is incomplete.
    setStats(null);
    setFailed(false);
    if (!expectedSessionId || !tenantSlug || !tenantId) {
      setFailed(true);
      return;
    }

    let cancelled = false;
    void (async () => {
      try {
        const result = await fetchBlogStats({
          expectedSessionId,
          tenantSlug,
          tenantId
        });
        if (!cancelled) setStats(result);
      } catch {
        if (!cancelled) setFailed(true);
      }
    })();

    return () => {
      cancelled = true;
    };
  }, [expectedSessionId, tenantSlug, tenantId]);

  const value = stats ? stats.total.toLocaleString() : failed ? '—' : '…';
  const helper = stats
    ? t('dashboard.publishedDraftCounts', {
        published: stats.published.toLocaleString(),
        draft: stats.draft.toLocaleString()
      })
    : failed
      ? t('dashboard.unavailable')
      : t('dashboard.loadingCounters');

  return (
    <StatCard
      title={t('dashboard.posts')}
      value={value}
      helper={helper}
      icon={<IconDatabase className='size-5' />}
    />
  );
}
