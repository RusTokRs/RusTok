/*
 * Copyright (c) 2026 RusTokRs.
 *
 * This file is part of RusTok.
 * Licensed under the Business Source License 1.1 with RusTok Additional Use Grant.
 * See the LICENSE file in the project root for full license terms.
 */

'use client';

import * as React from 'react';
import { useAdminQuery } from '@/shared/hooks/use-admin-query';
import { useDashboardSessionScope } from '@/shared/hooks/use-dashboard-session-scope';
import { useLocale } from '@rustok/next-fluent/client';
import { createBundle, deleteBundle, fetchBundles } from '../api/bundles';
import { usePathname, useRouter, useSearchParams } from 'next/navigation';
import { toast } from '@/shared/ui/toast/store';
import { Boxes, Plus } from 'lucide-react';
import { Button } from '@/components/ui/button';
import { BundlesTable } from '../components/bundles/bundles-table';
import { BundleCreateDialog } from '../components/bundles/bundle-create-dialog';
import type { CreateBundleInput } from '../api/types';

type BundleFilters = {
  search?: string;
  status?: string;
  bundleType?: string;
  page?: number;
};

export function BundlesPage({
  search,
  status,
  bundleType,
  page = 1
}: BundleFilters) {
  const { graphqlScope, scope, loading } = useDashboardSessionScope();
  if (loading) return <p role='status'>Loading bundles…</p>;
  if (!graphqlScope) return <p role='alert'>Sign in to manage bundles.</p>;
  return (
    <BundleDirectory
      key={scope?.key}
      scope={graphqlScope}
      search={search}
      status={status}
      bundleType={bundleType}
      page={page}
    />
  );
}

function BundleDirectory({
  scope,
  search,
  status,
  bundleType,
  page
}: BundleFilters & {
  scope: NonNullable<
    ReturnType<typeof useDashboardSessionScope>['graphqlScope']
  >;
}) {
  const router = useRouter();
  const pathname = usePathname();
  const searchParams = useSearchParams();
  const locale = useLocale();
  const [isCreateOpen, setIsCreateOpen] = React.useState(false);
  const load = React.useCallback(
    () =>
      fetchBundles(
        scope,
        { search, status, bundleType, page, perPage: 20 },
        locale
      ),
    [scope, search, status, bundleType, page, locale]
  );
  const { result, reload } = useAdminQuery(load);
  if (result.status === 'loading') return <p role='status'>Loading bundles…</p>;
  if (result.status === 'error') return <p role='alert'>{result.message}</p>;
  const { items: bundles, total, page: currentPage, perPage } = result.data;

  const onFilterChange = (filters: BundleFilters) => {
    const query = new URLSearchParams(searchParams.toString());
    for (const [name, value] of Object.entries(filters)) {
      if (value) query.set(name, String(value));
      else query.delete(name);
    }
    router.replace(pathname + '?' + query.toString());
  };

  const handleCreate = async (
    input: CreateBundleInput,
    idempotencyKey: string
  ) => {
    try {
      await createBundle(scope, input, locale, idempotencyKey);
    } catch (err) {
      toast.error(
        err instanceof Error ? err.message : 'Failed to create bundle.'
      );
      return;
    }
    reload();
  };

  const handleDelete = async (id: string) => {
    if (!confirm('Are you sure you want to delete this bundle?')) return;
    try {
      await deleteBundle(scope, id);
    } catch (err) {
      toast.error(
        err instanceof Error ? err.message : 'Failed to delete bundle.'
      );
      return;
    }
    reload();
  };

  return (
    <div className='flex flex-1 flex-col gap-6 p-6'>
      {/* Header Bar */}
      <div className='flex flex-wrap items-center justify-between gap-4 border-b pb-4'>
        <div className='space-y-1'>
          <div className='flex items-center gap-2'>
            <Boxes className='text-primary h-6 w-6' />
            <h1 className='text-xl font-bold tracking-tight'>
              Product Bundles & Kits
            </h1>
          </div>
          <p className='text-muted-foreground text-sm'>
            Manage curated product packages, kits, configurable sets, and
            package discounts.
          </p>
        </div>

        <Button onClick={() => setIsCreateOpen(true)} className='gap-1.5'>
          <Plus className='h-4 w-4' />
          New Bundle
        </Button>
      </div>

      {/* Main Table */}
      <BundlesTable
        bundles={bundles}
        total={total}
        page={currentPage}
        perPage={perPage}
        onPageChange={(p) => onFilterChange({ page: p })}
        onSearchChange={(search) => onFilterChange({ search, page: 1 })}
        onStatusFilterChange={(status) => onFilterChange({ status, page: 1 })}
        onTypeFilterChange={(bundleType) =>
          onFilterChange({ bundleType, page: 1 })
        }
        onDeleteBundle={handleDelete}
        onCreateClick={() => setIsCreateOpen(true)}
      />

      {/* Create Dialog */}
      <BundleCreateDialog
        open={isCreateOpen}
        onOpenChange={setIsCreateOpen}
        onCreate={handleCreate}
      />
    </div>
  );
}
