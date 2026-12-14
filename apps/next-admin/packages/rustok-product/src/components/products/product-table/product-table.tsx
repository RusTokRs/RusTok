'use client';

import { useMemo } from 'react';
import { Button } from '@/shared/ui/shadcn/button';
import {
  MAX_CATALOG_BATCH,
  type CatalogOperation
} from '../../../catalog-batch';
import { DataTableShell } from '@/widgets/data-table/data-table-shell';
import type {
  ProductCatalogFacet,
  ProductCatalogSearchOption,
  ProductListItem
} from '../../../api/types';
import { catalogColumns, columns as readOnlyColumns } from './columns';
import { ProductCatalogFilters } from './product-catalog-filters';

interface ProductTableProps {
  data: ProductListItem[];
  totalItems: number;
  categoryOptions: ProductCatalogSearchOption[];
  attributeOptions: ProductCatalogSearchOption[];
  facets: ProductCatalogFacet[];
  categoryId?: string;
  attributeFilters: string[];
  sortBy?: string;
  sortDirection?: string;
  perPage: number;
  routeQuery: Record<string, string>;
  writeBlocked?: boolean;
  onCatalogOperation?: (
    operation: CatalogOperation,
    ids: string[]
  ) => Promise<boolean>;
}

export function ProductTable({
  data,
  totalItems,
  categoryOptions,
  attributeOptions,
  facets,
  categoryId,
  attributeFilters,
  sortBy,
  sortDirection,
  perPage,
  routeQuery,
  writeBlocked = false,
  onCatalogOperation
}: ProductTableProps) {
  const columns = useMemo(
    () =>
      onCatalogOperation
        ? catalogColumns(writeBlocked, onCatalogOperation)
        : readOnlyColumns,
    [writeBlocked, onCatalogOperation]
  );
  return (
    <div className='space-y-4'>
      <ProductCatalogFilters
        categoryOptions={categoryOptions}
        attributeOptions={attributeOptions}
        facets={facets}
        categoryId={categoryId}
        attributeFilters={attributeFilters}
        sortBy={sortBy}
        sortDirection={sortDirection}
        perPage={perPage}
        routeQuery={routeQuery}
      />
      <DataTableShell
        data={data}
        columns={columns}
        totalItems={totalItems}
        defaultPageSize={perPage}
        getRowId={(product) => product.id}
        routeQuery={routeQuery}
        renderToolbar={(table) => {
          if (!onCatalogOperation) return null;
          const selected = data
            .filter((item) => table.state.rowSelection[item.id])
            .map((item) => item.id);
          if (!selected.length) return null;
          const disabled = writeBlocked || selected.length > MAX_CATALOG_BATCH;
          const start = (operation: CatalogOperation) => {
            if (disabled || !onCatalogOperation) return;
            if (
              operation === 'DELETE' &&
              !window.confirm(
                `Delete ${selected.length} selected Products? This cannot be undone.`
              )
            )
              return;
            void onCatalogOperation(operation, selected).then((accepted) => {
              if (accepted) table.setRowSelection({});
            });
          };
          return (
            <div className='flex flex-wrap items-center gap-2'>
              <span className='text-xs'>
                {selected.length} selected on this page
              </span>
              <Button
                size='sm'
                variant='outline'
                disabled={disabled}
                onClick={() => start('ACTIVE')}
              >
                Publish
              </Button>
              <Button
                size='sm'
                variant='outline'
                disabled={disabled}
                onClick={() => start('DRAFT')}
              >
                Draft
              </Button>
              <Button
                size='sm'
                variant='outline'
                disabled={disabled}
                onClick={() => start('ARCHIVED')}
              >
                Archive
              </Button>
              <Button
                size='sm'
                variant='destructive'
                disabled={disabled}
                onClick={() => start('DELETE')}
              >
                Delete
              </Button>
              <Button
                size='sm'
                variant='ghost'
                onClick={() => table.setRowSelection({})}
              >
                Clear
              </Button>
            </div>
          );
        }}
      />
    </div>
  );
}
