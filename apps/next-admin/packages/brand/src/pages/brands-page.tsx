/*
 * Copyright (c) 2026 RusTokRs.
 *
 * This file is part of RusTok.
 * Licensed under the Business Source License 1.1 with RusTok Additional Use Grant.
 * See the LICENSE file in the project root for full license terms.
 */

'use client';

import * as React from 'react';
import type { GqlOpts } from '@/lib/graphql';
import { useLocale } from '@rustok/next-fluent/client';
import { useAdminQuery } from '@/shared/hooks/use-admin-query';
import { useDashboardSessionScope } from '@/shared/hooks/use-dashboard-session-scope';
import {
  listCatalogCategories,
  type CatalogCategorySummary
} from '@rustok/product-admin';
import { MediaImagePicker } from '@rustok/media-admin';
import { useEnabledModulesContext } from '@/shared/lib/enabled-modules-context';
import {
  Card,
  CardContent,
  CardHeader,
  CardTitle,
  CardDescription
} from '@/shared/ui/shadcn/card';
import { Input } from '@/shared/ui/shadcn/input';
import {
  Select,
  SelectContent,
  SelectItem,
  SelectTrigger,
  SelectValue
} from '@/shared/ui/shadcn/select';
import {
  listBrands,
  createBrand,
  updateBrand,
  deleteBrand
} from '../api/brands';
import type { BrandSummary, CreateBrandPayload } from '../api/types';
import { BrandsTable } from '../components/brands/brands-table';
import {
  BrandCreateDialog,
  type BrandLogoPickerRenderer
} from '../components/brands/brand-create-dialog';

export function BrandsPage() {
  const { enabledModules } = useEnabledModulesContext();
  const renderLogoPicker: BrandLogoPickerRenderer | undefined =
    enabledModules.includes('media')
      ? (onPick, disabled) => (
          <MediaImagePicker onPick={onPick} disabled={disabled} />
        )
      : undefined;
  const { scope, graphqlScope, loading } = useDashboardSessionScope();
  const locale = useLocale();
  const load = React.useCallback(async () => {
    if (!graphqlScope) throw new Error('Sign in to manage brands.');
    return listCatalogCategories(graphqlScope, locale);
  }, [graphqlScope, locale]);
  const { result } = useAdminQuery(load);
  if (loading || result.status === 'loading')
    return <p role='status'>Loading brands…</p>;
  if (!graphqlScope) return <p role='alert'>Sign in to manage brands.</p>;
  return (
    <>
      {result.status === 'error' && (
        <p role='alert'>Brand categories could not be loaded.</p>
      )}
      <BrandDirectory
        key={JSON.stringify([scope?.key, locale])}
        scope={graphqlScope}
        locale={locale}
        renderLogoPicker={renderLogoPicker}
        categories={result.status === 'ready' ? result.data : []}
      />
    </>
  );
}

function BrandDirectory({
  scope,
  locale,
  categories,
  renderLogoPicker
}: {
  scope: NonNullable<
    ReturnType<typeof useDashboardSessionScope>['graphqlScope']
  >;
  locale: string;
  categories: CatalogCategorySummary[];
  renderLogoPicker?: BrandLogoPickerRenderer;
}) {
  const opts: GqlOpts = React.useMemo(
    () => ({ ...scope, locale }),
    [scope, locale]
  );

  const [search, setSearch] = React.useState('');
  const [selectedCategoryId, setSelectedCategoryId] =
    React.useState<string>('all');
  const [statusFilter, setStatusFilter] = React.useState<string>('all');

  const fetchBrands = React.useCallback(
    () =>
      listBrands(
        opts,
        {
          search: search.trim() || null,
          categoryId: selectedCategoryId !== 'all' ? selectedCategoryId : null,
          isActive: statusFilter === 'all' ? null : statusFilter === 'active',
          page: 1,
          perPage: 100
        },
        locale
      ),
    [opts, search, selectedCategoryId, statusFilter, locale]
  );
  const { result, reload } = useAdminQuery(fetchBrands);
  const brands: BrandSummary[] =
    result.status === 'ready' ? result.data.items : [];
  const error = result.status === 'error' ? result.message : null;
  const loading = result.status === 'loading';

  const handleCreateBrand = async (payload: CreateBrandPayload) => {
    await createBrand(opts, payload);
    reload();
  };

  const handleDeleteBrand = async (id: string) => {
    await deleteBrand(opts, id);
    reload();
  };

  return (
    <div className='space-y-6'>
      <div className='flex items-center justify-between'>
        <div>
          <h2 className='text-lg font-semibold tracking-tight'>
            Brand Directory
          </h2>
          <p className='text-muted-foreground text-sm'>
            Manage manufacturers, co-branding partners, and category-scoped
            brand catalogs.
          </p>
        </div>
        <BrandCreateDialog
          onCreateBrand={handleCreateBrand}
          renderLogoPicker={renderLogoPicker}
        />
      </div>

      {/* Filter and Category Scoping Bar */}
      <div className='flex flex-wrap items-center gap-3'>
        <div className='w-full sm:w-64'>
          <Input
            placeholder='Search brand or slug...'
            value={search}
            onChange={(e) => setSearch(e.target.value)}
          />
        </div>

        {categories.length > 0 && (
          <div className='w-full sm:w-56'>
            <Select
              value={selectedCategoryId}
              onValueChange={setSelectedCategoryId}
            >
              <SelectTrigger>
                <SelectValue placeholder='All Categories' />
              </SelectTrigger>
              <SelectContent>
                <SelectItem value='all'>All Categories</SelectItem>
                {categories.map((c) => (
                  <SelectItem key={c.id} value={c.id}>
                    {c.name}
                  </SelectItem>
                ))}
              </SelectContent>
            </Select>
          </div>
        )}

        <div className='w-full sm:w-36'>
          <Select value={statusFilter} onValueChange={setStatusFilter}>
            <SelectTrigger>
              <SelectValue placeholder='Status' />
            </SelectTrigger>
            <SelectContent>
              <SelectItem value='all'>All Status</SelectItem>
              <SelectItem value='active'>Active</SelectItem>
              <SelectItem value='inactive'>Inactive</SelectItem>
            </SelectContent>
          </Select>
        </div>
      </div>

      {error ? (
        <Card className='border-destructive/50'>
          <CardContent className='text-destructive py-6 text-sm'>
            {error}
          </CardContent>
        </Card>
      ) : loading ? (
        <div className='text-muted-foreground py-12 text-center text-sm'>
          Loading brands...
        </div>
      ) : (
        <Card>
          <CardHeader className='pb-3'>
            <CardTitle className='text-base'>
              Brands ({brands.length})
            </CardTitle>
            <CardDescription>
              {selectedCategoryId !== 'all'
                ? 'Showing brands scoped to the selected category.'
                : 'All registered catalog brands across this tenant.'}
            </CardDescription>
          </CardHeader>
          <CardContent>
            <BrandsTable
              brands={brands}
              renderLogoPicker={renderLogoPicker}
              onDeleteBrand={handleDeleteBrand}
              onUpdateLogo={async (id, logoMediaId) => {
                await updateBrand(opts, id, { logoMediaId });
                reload();
              }}
            />
          </CardContent>
        </Card>
      )}
    </div>
  );
}
