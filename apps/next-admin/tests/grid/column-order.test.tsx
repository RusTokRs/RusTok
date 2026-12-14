import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import test from 'node:test';
import { JSDOM } from 'jsdom';
import { NuqsTestingAdapter } from 'nuqs/adapters/testing';
import { FluentProvider } from '@rustok/next-fluent/client';
import React, { act } from 'react';

test('static and paginated admin grids move their own columns and reset only order', async () => {
  const dom = new JSDOM('<div id="root"></div>', {
    pretendToBeVisual: true,
    url: 'http://localhost/'
  });
  const { window } = dom;
  const { document } = window;
  Object.assign(globalThis, {
    React,
    window,
    document,
    location: window.location,
    HTMLElement: window.HTMLElement,
    Element: window.Element,
    Node: window.Node,
    getComputedStyle: window.getComputedStyle,
    ResizeObserver: class {
      observe() {}
      unobserve() {}
      disconnect() {}
    },
    IS_REACT_ACT_ENVIRONMENT: true
  });
  const { createRoot } = await import('react-dom/client');
  const { DataTableStatic, DataTableShell } =
    await import('../../src/widgets/data-table');
  const root = createRoot(document.getElementById('root')!);
  const navigations: URLSearchParams[] = [];
  const messages = readFileSync(
    new URL('../../messages/ru.ftl', import.meta.url),
    'utf8'
  );
  const data = [
    { name: 'Ada', role: 'Editor', status: 'Active', actions: 'Edit' }
  ];
  const ids = ['name', 'role', 'status', 'actions'] as const;
  let sorted = '';
  const render = async (hasRole: boolean) => {
    const columns = ids
      .filter((id) => hasRole || id !== 'role')
      .map((id) => ({
        id,
        accessorKey: id,
        header: id,
        sortable: true,
        cell: (row: (typeof data)[number]) => row[id]
      }));
    await act(async () =>
      root.render(
        <NuqsTestingAdapter
          searchParams='?page=2'
          onUrlUpdate={(event) => navigations.push(event.searchParams)}
        >
          <FluentProvider locale='ru' messages={messages}>
            <DataTableStatic
              rows={data}
              columns={columns}
              onSort={(id) => {
                sorted = id;
              }}
              sort={{ columnId: 'name', direction: 'asc' }}
            />
            <DataTableShell
              data={data}
              columns={columns.map(({ id, header, accessorKey }) => ({
                id,
                header,
                accessorKey
              }))}
              totalItems={40}
              pagination={<span>Page 2</span>}
            />
          </FluentProvider>
        </NuqsTestingAdapter>
      )
    );
  };
  const tables = () => document.querySelectorAll('table');
  const cells = (index: number, selector = 'tbody td') =>
    [...tables()[index].querySelectorAll(selector)].map(
      (node) => node.textContent
    );
  const grip = (index: number, id: string) =>
    tables()[index].querySelector<HTMLElement>(`[data-column-handle="${id}"]`)!;
  const key = async (element: HTMLElement, key: string) => {
    element.focus();
    await act(async () => {
      element.dispatchEvent(
        new window.KeyboardEvent('keydown', { key, bubbles: true })
      );
    });
    assert.equal(document.activeElement, element);
  };
  const reset = () =>
    [...document.querySelectorAll('button')].find(
      (element) => element.textContent === 'Вернуть исходный порядок столбцов'
    );
  const original = ['Ada', 'Editor', 'Active', 'Edit'];
  try {
    await render(true);
    assert.equal(tables().length, 2);
    assert.equal(grip(0, 'actions'), null);
    assert.equal(grip(1, 'actions'), null);
    assert.match(
      grip(0, 'name').getAttribute('aria-label')!,
      /Переместите столбец/
    );
    assert.equal(reset(), undefined);
    await key(grip(0, 'name'), 'ArrowRight');
    assert.deepEqual(cells(0), ['Editor', 'Ada', 'Active', 'Edit']);
    assert.deepEqual(
      cells(0, 'th').map((text) => text?.replace('▴', '').replace('↕', '')),
      ['role', 'name', 'status', 'actions']
    );
    assert.equal(
      grip(0, 'name').closest('th')?.getAttribute('aria-sort'),
      'ascending'
    );
    assert.deepEqual(cells(1), original);
    assert.equal(sorted, '');
    await act(async () => reset()!.click());
    assert.deepEqual(cells(0), original);

    // jsdom has no layout. Only hit testing and pointer capture need a stand-in.
    const source = grip(1, 'name');
    source.setPointerCapture = () => {};
    let hit = grip(0, 'status');
    document.elementFromPoint = () => hit;
    const pointer = async (type: string) =>
      act(async () => {
        source.dispatchEvent(
          new window.PointerEvent(type, {
            bubbles: true,
            pointerId: 4,
            button: 0,
            isPrimary: true
          })
        );
      });
    await pointer('pointerdown');
    await pointer('pointerup');
    assert.deepEqual(cells(1), original);
    hit = grip(1, 'status');
    await pointer('pointerdown');
    await pointer('pointermove');
    assert.equal(hit.hasAttribute('data-drop-target'), true);
    await pointer('pointercancel');
    await pointer('pointerup');
    assert.deepEqual(cells(1), original);
    assert.equal(hit.hasAttribute('data-drop-target'), false);
    await pointer('pointerdown');
    await pointer('pointerup');
    assert.deepEqual(cells(1), ['Editor', 'Active', 'Ada', 'Edit']);
    assert.deepEqual(cells(1, 'th'), ['role', 'status', 'name', 'actions']);
    assert.equal(grip(1, 'name').getAttribute('aria-valuenow'), '3');
    await key(grip(1, 'name'), 'ArrowLeft');
    assert.deepEqual(cells(1), ['Editor', 'Ada', 'Active', 'Edit']);
    await act(async () => reset()!.click());
    assert.deepEqual(cells(1), original);
    await key(grip(1, 'name'), 'End');
    await key(grip(0, 'name'), 'End');
    await render(false);
    assert.deepEqual(cells(0), ['Ada', 'Active', 'Edit']);
    assert.deepEqual(cells(1), ['Ada', 'Active', 'Edit']);
    assert.equal(reset(), undefined);
    assert.equal(navigations.length, 0);
  } finally {
    await act(async () => root.unmount());
    dom.window.close();
  }
});
