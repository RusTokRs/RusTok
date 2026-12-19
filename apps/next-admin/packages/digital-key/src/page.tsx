'use client';

import { useCallback, useEffect, useState } from 'react';
import { useLocale, useTranslations } from '@rustok/next-fluent/client';
import {
  useDashboardSessionScope,
  type DashboardSessionScope
} from '@/shared/hooks/use-dashboard-session-scope';
import { useEnabledModulesContext } from '@/shared/lib/enabled-modules-context';
import { Button } from '@/shared/ui/shadcn/button';
import type { GqlOpts } from '@/lib/graphql';
import { AccountingSection, PostMovement } from './accounting';
import type { StockJournalFocus } from './accounting-api';
import { Inventory } from './inventory';
import { Orders } from './orders';
import { loadWorkspace, type Workspace } from './inventory-api';

export function DigitalKeyPage() {
  const { enabledModules } = useEnabledModulesContext();
  const { scope, graphqlScope, loading } = useDashboardSessionScope();
  const locale = useLocale();
  const t = useTranslations('digital.keys');
  if (loading)
    return (
      <p role='status' aria-busy='true'>
        {t('loadingKeys')}
      </p>
    );
  if (!scope || !graphqlScope || !enabledModules.includes('digital_key')) {
    return <p role='alert'>{t('unavailable')}</p>;
  }
  return (
    <StockWorkspace
      key={scope.key + locale}
      scope={scope}
      graphqlScope={graphqlScope}
      modules={enabledModules.join(',')}
    />
  );
}

export function StockWorkspace({
  scope,
  graphqlScope,
  modules
}: {
  scope: DashboardSessionScope;
  graphqlScope: GqlOpts;
  modules: string;
}) {
  const t = useTranslations('digital.keys');
  const [stockRevision, setStockRevision] = useState(0);
  const [journalRevision, setJournalRevision] = useState(0);
  const [journalFocus, setJournalFocus] = useState<StockJournalFocus>();
  const [refresh, setRefresh] = useState(0);
  const [result, setResult] = useState<{
    modules: string;
    access: Workspace | null;
  }>();
  const access = result?.modules === modules ? result.access : undefined;
  useEffect(() => {
    if (!access?.can_read_journal) setJournalFocus(undefined);
  }, [access?.can_read_journal]);

  const stockChanged = useCallback(() => setStockRevision((n) => n + 1), []);
  useEffect(() => {
    let pending: AbortController | undefined;
    function check() {
      pending?.abort();
      const request = new AbortController();
      pending = request;
      loadWorkspace(scope, request.signal).then(
        (access) => {
          if (!request.signal.aborted) setResult({ modules, access });
        },
        () => {
          if (!request.signal.aborted) setResult({ modules, access: null });
        }
      );
    }
    check();
    window.addEventListener('focus', check);
    return () => {
      pending?.abort();
      window.removeEventListener('focus', check);
    };
  }, [scope, modules, refresh]);
  return (
    <div className='space-y-6 p-4 md:p-6'>
      <div className='flex flex-wrap items-center justify-between gap-2'>
        <h1 className='text-2xl font-semibold'>{t('inventory')}</h1>
        <Button
          variant='outline'
          onClick={() => {
            setRefresh((n) => n + 1);
            stockChanged();
          }}
        >
          {t('refresh')}
        </Button>
      </div>
      {access === undefined && <p role='status'>{t('loadingKeys')}</p>}
      {access === null && <p role='alert'>{t('unavailable')}</p>}
      {access && (
        <>
          <Inventory
            key={String(access.can_reveal) + String(access.can_receive)}
            revealAllowed={access.can_reveal === true}
            scope={scope}
            revision={stockRevision}
            canReceive={access.can_receive === true}
            journalScope={access.can_read_journal ? graphqlScope : undefined}
            journalRevision={journalRevision}
            onOpenJournal={setJournalFocus}
          />
          <Orders
            scope={scope}
            canDecide={access.can_decide === true}
            onChange={stockChanged}
            refresh={refresh}
          />
          {access.can_post === true && (
            <PostMovement
              scope={scope}
              onPosted={() => setJournalRevision((n) => n + 1)}
            />
          )}
          {access.can_read_journal === true && (
            <AccountingSection
              scope={graphqlScope}
              access={access}
              revision={journalRevision}
              focus={journalFocus}
            />
          )}
        </>
      )}
    </div>
  );
}
