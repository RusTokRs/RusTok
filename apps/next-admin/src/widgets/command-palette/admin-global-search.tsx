'use client';

import { useDeferredValue, useEffectEvent } from 'react';
import * as React from 'react';
import { useTranslations } from '@rustok/next-fluent/client';
import type { PaletteAction } from './model';
import { useRouter } from 'next/navigation';
import { useDashboardSessionScope } from '@/shared/hooks/use-dashboard-session-scope';
import { graphqlRequest } from '@/shared/api/graphql';

const ADMIN_GLOBAL_SEARCH_QUERY = `
  query AdminGlobalSearch($input: SearchPreviewInput!) {
    adminGlobalSearch(input: $input) {
      queryLogId
      total
      tookMs
      engine
      items {
        id
        entityType
        sourceModule
        title
        snippet
        score
        locale
        url
        payload
      }
    }
  }
`;

const TRACK_SEARCH_CLICK_MUTATION = `
  mutation TrackSearchClick($input: TrackSearchClickInput!) {
    trackSearchClick(input: $input) {
      success
      tracked
    }
  }
`;

type AdminGlobalSearchItem = {
  id: string;
  entityType: string;
  sourceModule: string;
  title: string;
  snippet: string | null;
  score: number;
  locale: string | null;
  url: string | null;
  payload: string;
};

type AdminGlobalSearchResponse = {
  adminGlobalSearch: {
    queryLogId: string | null;
    items: AdminGlobalSearchItem[];
  };
};

type TrackSearchClickResponse = {
  trackSearchClick: {
    success: boolean;
    tracked: boolean;
  };
};

function parsePayload(payload: string): Record<string, unknown> | null {
  try {
    const parsed = JSON.parse(payload);
    return parsed && typeof parsed === 'object' ? parsed : null;
  } catch {
    return null;
  }
}

function buildSearchFallbackHref(
  query: string,
  item?: AdminGlobalSearchItem
): string {
  const params = new URLSearchParams();
  if (query.trim().length > 0) {
    params.set('q', query.trim());
  }
  if (item) {
    params.set('focusId', item.id);
    params.set('entityType', item.entityType);
    params.set('sourceModule', item.sourceModule);
  }

  const encoded = params.toString();
  return encoded.length > 0
    ? `/dashboard/search?${encoded}`
    : '/dashboard/search';
}

function resolveAdminHref(query: string, item: AdminGlobalSearchItem): string {
  if (item.url && item.url.trim().length > 0) {
    return item.url;
  }

  const payload = parsePayload(item.payload);
  if (
    payload &&
    typeof payload.url === 'string' &&
    payload.url.trim().length > 0
  ) {
    return payload.url;
  }

  if (
    payload &&
    typeof payload.href === 'string' &&
    payload.href.trim().length > 0
  ) {
    return payload.href;
  }

  if (item.entityType === 'product') {
    return `/dashboard/product/${item.id}`;
  }

  if (item.entityType === 'node' && item.sourceModule === 'blog') {
    return `/dashboard/blog/${item.id}/edit`;
  }

  if (item.entityType === 'node' && item.sourceModule === 'forum') {
    return '/dashboard/forum/reply';
  }

  if (
    payload &&
    typeof payload.slug === 'string' &&
    item.sourceModule === 'pages'
  ) {
    return buildSearchFallbackHref(query, item);
  }

  return buildSearchFallbackHref(query, item);
}

export default function useAdminGlobalSearchActions(
  searchQuery: string,
  open: boolean,
  generation: number
): PaletteAction[] {
  const router = useRouter();
  const { scope } = useDashboardSessionScope();
  const t = useTranslations('app.command');
  const normalizedSearch = searchQuery.trim();
  const deferredSearch = useDeferredValue(normalizedSearch);

  const [response, setResponse] = React.useState<{
    scopeKey: string;
    generation: number;
    query: string;
    data: AdminGlobalSearchResponse['adminGlobalSearch'];
  } | null>(null);
  const searchResult =
    open &&
    response &&
    response.scopeKey === scope?.key &&
    response.generation === generation &&
    response.query === normalizedSearch
      ? response.data
      : null;

  const fetchSearchResults = useEffectEvent(async (query: string) => {
    if (!scope) {
      return null;
    }

    return graphqlRequest<
      {
        input: {
          query: string;
          limit: number;
          offset: number;
        };
      },
      AdminGlobalSearchResponse
    >(
      ADMIN_GLOBAL_SEARCH_QUERY,
      {
        input: {
          query,
          limit: 8,
          offset: 0
        }
      },
      undefined,
      scope.tenantSlug,
      { tenantId: scope.tenantId, expectedSessionId: scope.sessionId }
    );
  });

  const trackClick = React.useCallback(
    async (item: AdminGlobalSearchItem, href: string) => {
      if (!scope || !searchResult?.queryLogId) {
        return;
      }
      const { queryLogId, items } = searchResult;

      try {
        await graphqlRequest<
          {
            input: {
              queryLogId: string;
              documentId: string;
              position: number;
              href: string;
            };
          },
          TrackSearchClickResponse
        >(
          TRACK_SEARCH_CLICK_MUTATION,
          {
            input: {
              queryLogId,
              documentId: item.id,
              position:
                items.findIndex((candidate) => candidate.id === item.id) + 1,
              href
            }
          },
          undefined,
          scope.tenantSlug,
          { tenantId: scope.tenantId, expectedSessionId: scope.sessionId }
        );
      } catch {
        // Click tracking is best-effort and must not block navigation.
      }
    },
    [scope, searchResult]
  );

  React.useEffect(() => {
    if (
      !scope ||
      !open ||
      deferredSearch.length < 2 ||
      deferredSearch !== normalizedSearch
    ) {
      return;
    }
    let active = true;

    void (async () => {
      try {
        const data = await fetchSearchResults(deferredSearch);
        if (!data || !active) {
          return;
        }

        setResponse({
          scopeKey: scope.key,
          generation,
          query: deferredSearch,
          data: data.adminGlobalSearch
        });
      } catch {
        if (active) setResponse(null);
      }
    })();
    return () => {
      active = false;
    };
  }, [open, generation, deferredSearch, normalizedSearch, scope]);

  return React.useMemo(() => {
    if (!open || !scope || searchQuery.trim().length < 2) {
      return [];
    }

    const dynamicActions = (searchResult?.items ?? []).map((item) => {
      const href = resolveAdminHref(searchQuery.trim(), item);

      return {
        id: `admin-search-${item.sourceModule}-${item.entityType}-${item.id}-${item.locale ?? 'default'}`,
        name: item.title,
        keywords: [
          item.title,
          item.sourceModule,
          item.entityType,
          item.locale ?? ''
        ]
          .filter(Boolean)
          .join(' '),
        section: t('search'),
        subtitle:
          item.snippet ??
          `${item.sourceModule} | ${item.entityType}${item.locale ? ` | ${item.locale}` : ''}`,
        perform: () => {
          void trackClick(item, href);
          router.push(href);
        }
      };
    });

    return [
      {
        id: `open-search-control-plane-${searchQuery.trim()}`,
        name: t('openSearch', { query: searchQuery.trim() }),
        keywords: searchQuery.trim(),
        section: t('search'),
        subtitle: t('openSearchDescription'),
        perform: () => router.push(buildSearchFallbackHref(searchQuery.trim()))
      },
      ...dynamicActions
    ];
  }, [open, scope, searchQuery, searchResult, router, trackClick, t]);
}
