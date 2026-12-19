import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import test from 'node:test';
import React, { act } from 'react';
import { JSDOM } from 'jsdom';
import { NuqsTestingAdapter } from 'nuqs/adapters/testing';
import { FluentProvider } from '@rustok/next-fluent/client';
import {
  listFields,
  makePatch,
  fieldLabel,
  type Field
} from '../../packages/digital-key/src/accounting-api';

const field: Field = {
  fieldKey: 'memo',
  fieldType: 'text',
  label: { ru: 'Заметка', en: 'Note' },
  isLocalized: true,
  isRequired: false,
  isActive: true
};

test('the editor finds localized fields after inactive history and saves only edits', async () => {
  const offsets: number[] = [];
  const fields = await listFields({
    graphql: async <V, T>(_q: string, variables?: V) => {
      const { offset } = variables as { offset: number };
      offsets.push(offset);
      return {
        fieldDefinitions:
          offset === 0
            ? Array.from({ length: 100 }, (_, i) => ({
                ...field,
                fieldKey: 'old' + i,
                isActive: false
              }))
            : [field]
      } as T;
    }
  });
  assert.deepEqual(offsets, [0, 100]);
  assert.equal(fieldLabel(fields[100], 'ru-RU'), 'Заметка');
  assert.deepEqual(makePatch(fields, { memo: 'Тест', old1: 'skip' }), {
    memo: 'Тест'
  });
  assert.deepEqual(makePatch(fields, { memo: '' }), { memo: null });
  assert.equal(makePatch([{ ...field, isRequired: true }], { memo: '' }), null);
});

test('stock remains usable across accounting, Flex and operator permission changes', async (t) => {
  const dom = new JSDOM('<div id="root"></div>', {
    pretendToBeVisual: true,
    url: 'http://localhost/'
  });
  const { window } = dom;
  const { document } = window;
  Object.assign(globalThis, {
    React,
    HTMLFormElement: window.HTMLFormElement,
    HTMLInputElement: window.HTMLInputElement,
    ResizeObserver: class {
      observe() {}
      unobserve() {}
      disconnect() {}
    },
    Event: window.Event,
    CustomEvent: window.CustomEvent,
    DocumentFragment: window.DocumentFragment,
    window,
    document,
    location: window.location,
    HTMLElement: window.HTMLElement,
    Element: window.Element,
    Node: window.Node,
    MutationObserver: window.MutationObserver,
    getComputedStyle: window.getComputedStyle,
    IS_REACT_ACT_ENVIRONMENT: true
  });
  const { createRoot } = await import('react-dom/client');
  const { StockWorkspace } =
    await import('../../packages/digital-key/src/page');
  const scope = {
    key: 'test',
    actorId: 'user',
    tenantId: 'tenant',
    sessionId: 'session',
    tenantSlug: 'shop'
  };
  const root = createRoot(document.getElementById('root')!);
  let accounting = false;
  let flex = true;
  let manage = true;
  let reveal = false;
  let approved = false;
  let insufficient = true;
  let stored = 'stored';
  let reads = 0;
  let loads = 0;
  let fieldLoads = 0;
  let stockLinkReads = 0;
  let failStockLinks = false;
  let journalFocus: unknown;
  const stockUnit = {
    id: 'key-1',
    batch_id: 'batch',
    pool: 'XBOX',
    source: 'fixture',
    location: 'local',
    received_at: 10000,
    recorded_by: 'user',
    unit_cost: '2.50',
    currency: 'USD',
    issued_at: null,
    sale: null
  };

  const order = {
    id: 'test',
    invoice_number: 'N123',
    order_id: 'O1',
    store_id: 'store',
    received_at: 10000,
    paid_at: 10000,
    sales_channel: 'Magento',
    lines: [{ line_id: 'line', pool: 'XBOX', quantity: 1 }]
  };
  t.mock.method(globalThis, 'fetch', async (url: string) => {
    const params = new URL(url, window.location.href).searchParams;
    switch (params.get('view')) {
      case 'workspace':
        return Response.json({
          can_reveal: reveal,
          can_receive: manage,
          can_decide: manage,
          can_read_journal: accounting,
          can_post: accounting && manage,
          can_read_fields: accounting && flex,
          can_edit_fields: accounting && flex && manage,
          can_create_fields: accounting && flex && manage
        });
      case 'orders':
        return Response.json(approved ? [] : [order]);
      case 'order':
        if (params.has('decision')) {
          assert.equal(params.get('decision'), 'approve');
          if (insufficient)
            return Response.json(
              { code: 'DIGITAL_KEYS_INSUFFICIENT_STOCK' },
              { status: 409 }
            );
          approved = true;
          return Response.json({ id: order.id });
        }
        return Response.json(order);
      default:
        loads++;
        return Response.json({
          units: [
            stockUnit,
            {
              ...stockUnit,
              id: 'key-2',
              issued_at: 20000,
              sale: {
                receipt_id: 'batch',
                channel: 'Magento',
                store_id: 'shop',
                order_id: 'order',
                paid_at: 10000
              }
            }
          ],
          next_before_id: null,
          can_reveal: reveal
        });
    }
  });
  const graphqlScope = {
    graphql: async <V, T>(query: string, variables?: V) => {
      assert.ok(accounting);
      if (query.includes('DigitalKeyStockJournalLinks')) {
        stockLinkReads++;
        if (failStockLinks) throw Error('Journal temporarily unavailable');
        assert.deepEqual(variables, {
          receiveIds: ['batch'],
          issueIds: ['batch']
        });
        return {
          accountingDigitalKeyLinks: {
            receives: [
              {
                documentId: 'batch',
                incomplete: false,
                entries: [
                  { id: 'journal', transactionNumber: 'J1', isStorno: false }
                ]
              }
            ],
            issues: [
              {
                documentId: 'batch',
                incomplete: true,
                entries: [
                  { id: 'issue', transactionNumber: 'J2', isStorno: true }
                ]
              }
            ]
          }
        } as T;
      }
      if (query.includes('DigitalKeyJournal')) {
        journalFocus = variables;
        return {
          accountingJournal: {
            entries: [
              {
                id: 'journal',
                transactionNumber: 'J1',
                documentId: 'batch',
                postedAt: '2026-01-01T12:00:00Z',
                isStorno: false,
                initiatedByUserId: null
              }
            ],
            nextBeforeId: null
          }
        } as T;
      }
      assert.ok(flex);
      if (query.includes('DigitalKeyFields')) {
        fieldLoads++;
        return { fieldDefinitions: [field] } as T;
      }
      if (query.includes('DigitalKeyValuesUpdate')) {
        assert.ok(manage);
        assert.deepEqual(variables, {
          input: {
            entityType: 'accounting.document',
            entityId: 'journal',
            locale: 'en',
            values: { memo: 'updated' }
          }
        });
        stored = 'updated';
        return {
          updateAttachedValues: {
            entityId: 'journal',
            values: { memo: stored }
          }
        } as T;
      }
      if (query.includes('DigitalKeyValues')) {
        reads++;
        return {
          attachedValues: { values: { memo: stored } },
          accountingDocumentAnnotationEditor: null
        } as T;
      }
      throw Error('Unexpected query');
    }
  };
  const render = async (locale: string) => {
    const messages = readFileSync(
      new URL(`../../messages/${locale}.ftl`, import.meta.url),
      'utf8'
    );
    await act(async () =>
      root.render(
        <NuqsTestingAdapter>
          <FluentProvider locale={locale} messages={messages}>
            <StockWorkspace
              key={locale}
              scope={scope}
              graphqlScope={graphqlScope}
              modules='digital_key'
            />
          </FluentProvider>
        </NuqsTestingAdapter>
      )
    );
  };
  const text = () => document.body.textContent!;
  const click = async (title: string, selector = 'button') => {
    const element = [...document.querySelectorAll<HTMLElement>(selector)].find(
      (e) => e.textContent?.includes(title)
    );
    assert.ok(element, 'Missing ' + title + ' in ' + text());
    await act(async () => {
      element.click();
      await new Promise((resolve) => setTimeout(resolve, 5));
    });
  };
  const focus = async () => {
    await act(async () => {
      window.dispatchEvent(new window.Event('focus'));
    });
  };
  try {
    await render('en');
    assert.match(text(), /Import file/);
    assert.doesNotMatch(
      text(),
      /Add keys|Digital key accounting|Post stock movement/
    );
    assert.equal(fieldLoads, 0);
    assert.equal(stockLinkReads, 0);
    assert.doesNotMatch(text(), /Receipt journal|Issue journal/);

    reveal = true;
    await focus();
    assert.match(text(), /Add keys/);
    await click('Add keys');
    reveal = false;
    await focus();
    assert.doesNotMatch(text(), /Add keys/);
    assert.ok(!document.querySelector('textarea'));
    await click('Orders and handoff', 'summary');
    await click('N123');
    assert.match(text(), /XBOX × 1/);
    await click('Issue keys');
    assert.equal(approved, false);
    await click('Confirm');
    assert.equal(approved, false);
    assert.match(text(), /Insufficient stock/);
    insufficient = false;
    const beforeIssue = loads;
    await click('Issue keys');
    await click('Confirm');
    assert.ok(approved);
    assert.ok(loads > beforeIssue);
    accounting = true;
    await focus();
    assert.match(text(), /Post stock movement/);
    assert.equal(stockLinkReads, 1);
    assert.match(text(), /Receipt journal/);
    assert.match(text(), /Issue journal/);
    assert.match(text(), /View all in journal/);
    const links = [
      ...document.querySelectorAll<HTMLAnchorElement>(
        'a[href="#digital-key-journal"]'
      )
    ];
    assert.deepEqual(
      links.map((link) => link.textContent?.trim()),
      ['J1', 'J1', 'J2', 'View all in journal']
    );
    await click('J1', 'a[href="#digital-key-journal"]');
    assert.deepEqual(journalFocus, {
      before: null,
      documentId: 'batch',
      number: 'J1'
    });
    await click('J1');
    const memo = document.querySelector<HTMLInputElement>(
      'input[value="stored"]'
    );
    assert.ok(memo);
    await act(async () => {
      Object.getOwnPropertyDescriptor(
        window.HTMLInputElement.prototype,
        'value'
      )!.set!.call(memo, 'updated');
      memo.dispatchEvent(new window.Event('input', { bubbles: true }));
    });
    await click('Save fields');
    assert.equal(stored, 'updated');
    assert.equal(reads, 2);
    flex = false;
    await focus();
    assert.match(text(), /J1/);
    assert.doesNotMatch(text(), /Accounting document fields|Save fields/);
    assert.equal(fieldLoads, 1);
    failStockLinks = true;
    await click('Refresh');
    assert.match(text(), /Journal unavailable/);
    assert.doesNotMatch(text(), /Not posted/);
    assert.match(text(), /XBOX/);
    failStockLinks = false;
    accounting = false;
    await focus();
    assert.doesNotMatch(
      text(),
      /J1|Post stock movement|Accounting document fields/
    );
    assert.match(text(), /Import file/);
    assert.doesNotMatch(text(), /Receipt journal|Issue journal/);
    accounting = true;
    flex = true;
    manage = false;
    await focus();
    await click('Digital key accounting', 'summary');
    await click('J1');
    assert.ok(document.querySelector('input[value="updated"]:disabled'));
    assert.doesNotMatch(
      text(),
      /Add field|Save fields|Post stock movement|Import file/
    );
    await render('ru');
    assert.match(text(), /Цифровые ключи/);
    await click('Учёт цифровых ключей', 'summary');
    await click('J1');
    assert.match(text(), /Заметка/);
  } finally {
    await act(async () => root.unmount());
    dom.window.close();
  }
});
