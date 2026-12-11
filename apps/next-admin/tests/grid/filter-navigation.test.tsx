import assert from 'node:assert/strict';
import test from 'node:test';
import type {
  ColumnDef,
  ReactTable,
  StockFeatures
} from '@tanstack/react-table';
import { JSDOM } from 'jsdom';
import { NuqsTestingAdapter } from 'nuqs/adapters/testing';
import React, { act } from 'react';
import { flushSync } from 'react-dom';

const data = [
  { id: 'one', name: 'Before', kind: 'service' },
  { id: 'two', name: 'After', kind: 'public' }
];
const columns: ColumnDef<StockFeatures, (typeof data)[number]>[] = [
  { id: 'name', accessorKey: 'name', enableColumnFilter: true },
  {
    id: 'kind',
    accessorKey: 'kind',
    enableColumnFilter: true,
    meta: { options: [{ label: 'Service', value: 'service' }] }
  }
];

test('a later edit in the same debounce window keeps an earlier filter removal', async () => {
  const dom = new JSDOM('<div id="root"></div>', { url: 'http://localhost/' });
  Object.assign(globalThis, {
    window: dom.window,
    document: dom.window.document,
    location: dom.window.location,
    IS_REACT_ACT_ENVIRONMENT: true
  });
  const { createRoot } = await import('react-dom/client');
  const { useDataTable } =
    await import('../../src/shared/hooks/use-data-table');
  const root = createRoot(dom.window.document.getElementById('root')!);
  const navigations: URLSearchParams[] = [];
  let table: ReactTable<StockFeatures, (typeof data)[number]>;
  const debounceMs = 80;

  function GridHarness() {
    ({ table } = useDataTable({
      data,
      columns,
      clientPagination: true,
      pageCount: 1,
      debounceMs
    }));
    return null;
  }

  try {
    await act(async () => {
      root.render(
        <NuqsTestingAdapter
          searchParams='?name=before&kind=service&page=2'
          hasMemory
          onUrlUpdate={({ searchParams }) => navigations.push(searchParams)}
        >
          <GridHarness />
        </NuqsTestingAdapter>
      );
    });
    assert.deepEqual(table!.getColumn('kind')?.getFilterValue(), ['service']);

    await act(async () => {
      flushSync(() => table!.getColumn('kind')?.setFilterValue(undefined));
      table!.getColumn('name')?.setFilterValue('after');
    });

    await act(async () => {
      await new Promise((resolve) => setTimeout(resolve, debounceMs + 50));
    });

    const finalUrl = navigations.at(-1);
    assert.ok(finalUrl, 'the grid should commit the edited filters');
    assert.equal(finalUrl.get('name'), 'after');
    assert.equal(
      finalUrl.get('kind'),
      null,
      'the URL must clear the removed filter'
    );
    assert.deepEqual(
      table!.getRowModel().rows.map((row) => row.original.id),
      ['two']
    );
  } finally {
    await act(async () => root.unmount());
    dom.window.close();
  }
});
