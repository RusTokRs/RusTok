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
  { id: 'one', name: 'Before', kind: 'service', score: -2, release: 0 },
  {
    id: 'two',
    name: 'After',
    kind: 'public,external',
    score: 15,
    release: 172_800_000
  }
];
const columns: ColumnDef<StockFeatures, (typeof data)[number]>[] = [
  { id: 'name', accessorKey: 'name', enableColumnFilter: true },
  {
    id: 'kind',
    accessorKey: 'kind',
    enableColumnFilter: true,
    meta: {
      options: [
        { label: 'Service', value: 'service' },
        { label: 'External', value: 'public,external' }
      ]
    }
  },
  {
    id: 'score',
    accessorKey: 'score',
    enableColumnFilter: true,
    meta: { variant: 'range' }
  },
  {
    id: 'release',
    accessorKey: 'release',
    enableColumnFilter: true,
    meta: { variant: 'dateRange' }
  }
];

test('grid route updates preserve pending edits, facet values and ranges', async () => {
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
        <React.StrictMode>
          <NuqsTestingAdapter
            searchParams='?name=before&kind=service&page=2'
            hasMemory
            onUrlUpdate={({ searchParams }) => navigations.push(searchParams)}
          >
            <GridHarness />
          </NuqsTestingAdapter>
        </React.StrictMode>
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

    await act(async () => {
      flushSync(() => table!.getColumn('name')?.setFilterValue('before'));
      table!.setSorting([{ id: 'name', desc: true }]);
    });
    await act(async () => {
      await new Promise((resolve) => setTimeout(resolve, debounceMs + 50));
    });
    const sortedUrl = navigations.at(-1);
    assert.equal(sortedUrl?.get('name'), 'before');
    assert.equal(sortedUrl?.get('kind'), null);
    assert.deepEqual(JSON.parse(sortedUrl?.get('sort') ?? 'null'), [
      { id: 'name', desc: true }
    ]);
    assert.equal(table!.state.pagination.pageIndex, 0);
    assert.deepEqual(
      table!.getRowModel().rows.map((row) => row.original.id),
      ['one']
    );

    await act(async () => {
      flushSync(() => table!.getColumn('name')?.setFilterValue(undefined));
      table!.getColumn('score')?.setFilterValue(['0', '15']);
    });
    await act(async () => {
      await new Promise((resolve) => setTimeout(resolve, debounceMs + 50));
    });
    assert.equal(navigations.at(-1)?.get('score'), '0,15');
    assert.deepEqual(
      table!.getColumn('score')?.getFacetedMinMaxValues(),
      [-2, 15]
    );
    assert.deepEqual(
      table!.getRowModel().rows.map((row) => row.original.id),
      ['two']
    );

    await act(async () => {
      flushSync(() => table!.getColumn('score')?.setFilterValue(undefined));
      table!.getColumn('release')?.setFilterValue(['', '0']);
    });
    await act(async () => {
      await new Promise((resolve) => setTimeout(resolve, debounceMs + 50));
    });
    assert.equal(navigations.at(-1)?.get('release'), ',0');
    assert.deepEqual(
      table!.getRowModel().rows.map((row) => row.original.id),
      ['one']
    );

    await act(async () => {
      flushSync(() => table!.getColumn('release')?.setFilterValue(undefined));
      table!.getColumn('kind')?.setFilterValue(['public,external']);
    });
    await act(async () => {
      await new Promise((resolve) => setTimeout(resolve, debounceMs + 50));
    });
    assert.equal(navigations.at(-1)?.get('kind'), 'public%2Cexternal');
    assert.deepEqual(table!.getColumn('kind')?.getFilterValue(), [
      'public,external'
    ]);
    assert.deepEqual(
      table!.getRowModel().rows.map((row) => row.original.id),
      ['two']
    );

    await act(async () => {
      flushSync(() => table!.getColumn('kind')?.setFilterValue(undefined));
      table!.getColumn('name')?.setFilterValue('before');
      table!.setPageSize(1);
    });
    await act(async () => {
      await new Promise((resolve) => setTimeout(resolve, debounceMs + 50));
    });
    assert.equal(navigations.at(-1)?.get('perPage'), '1');
    assert.equal(navigations.at(-1)?.get('kind'), null);
    assert.equal(navigations.at(-1)?.get('name'), 'before');
    assert.deepEqual(
      table!.getRowModel().rows.map((row) => row.original.id),
      ['one']
    );
  } finally {
    await act(async () => root.unmount());
    dom.window.close();
  }
});
