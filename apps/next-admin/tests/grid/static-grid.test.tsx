import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import test from 'node:test';
import { FluentProvider } from '@rustok/next-fluent/client';
import { JSDOM } from 'jsdom';
import React from 'react';
import { renderToStaticMarkup } from 'react-dom/server';
import { PricingProductDetailView } from '../../../next-frontend/packages/rustok-pricing/src/components/pricing-product-detail';
import { DataTableStatic } from '../../../../UI/next/components/StaticGrid';

const columns = [
  { id: 'name', header: 'Name', cell: (role: { name: string }) => role.name },
  { id: 'actions', header: 'Actions', cell: () => <button>Edit</button> }
];
const roles = [{ name: 'Owner' }, { name: 'Reader' }];

test('the expanded detail sits after its data row across all columns', () => {
  const html = renderToStaticMarkup(
    <DataTableStatic
      rows={roles}
      columns={columns}
      getRowKey={(role) => role.name}
      ariaLabel='Roles'
      renderRowDetails={(role) =>
        role.name === 'Owner' ? 'Owner permissions' : null
      }
    />
  );
  const { document } = new JSDOM(html).window;
  const rows = [...document.querySelectorAll('tbody tr')];

  assert.equal(
    document.querySelector('[role=region]')?.getAttribute('aria-label'),
    'Roles'
  );
  assert.equal(rows.length, 3);
  assert.match(rows[0].textContent ?? '', /Owner/);
  assert.equal(rows[1].querySelector('td')?.colSpan, 2);
  assert.equal(rows[1].textContent, 'Owner permissions');
  assert.match(rows[2].textContent ?? '', /Reader/);
  assert.equal(document.querySelectorAll('button').length, 2);
});

test('the empty and loading states render within the shared grid', () => {
  const empty = renderToStaticMarkup(
    <DataTableStatic rows={[]} columns={columns} emptyState='No roles' />
  );
  assert.match(empty, /<td[^>]*colSpan="2"[^>]*>No roles<\/td>/i);

  const skeleton = renderToStaticMarkup(
    <DataTableStatic
      rows={roles}
      columns={columns}
      isLoading
      skeletonRows={2}
    />
  );
  const { document } = new JSDOM(skeleton).window;
  assert.equal(
    document.querySelector('[aria-busy]')?.getAttribute('aria-busy'),
    'true'
  );
  assert.equal(document.querySelectorAll('[data-slot=skeleton]').length, 4);
  assert.equal(document.querySelectorAll('button').length, 0);
});

test('the storefront price matrix displays the effective and base prices separately', () => {
  const messages = readFileSync(
    new URL('../../../next-frontend/messages/ru.ftl', import.meta.url),
    'utf8'
  );
  const html = renderToStaticMarkup(
    <FluentProvider locale='ru' messages={messages}>
      <PricingProductDetailView
        locale='ru'
        product={{
          id: 'product',
          status: 'published',
          resolutionContext: { currencyCode: 'EUR' },
          resolvedAt: null,
          translations: [
            { locale: 'ru', title: 'Пробный товар', handle: 'sample' }
          ],
          variants: [
            {
              id: 'variant',
              title: 'Стандартный вариант',
              sku: 'TEST-SKU',
              prices: [{ currencyCode: 'EUR', amount: '20', onSale: false }],
              effectivePrice: {
                currencyCode: 'EUR',
                amount: '16',
                onSale: true,
                discountPercent: '20',
                source: {
                  priceId: 'price',
                  kind: 'price_list_override',
                  ruleKind: null,
                  adjustmentPercent: null
                }
              }
            }
          ]
        }}
      />
    </FluentProvider>
  );
  const { document } = new JSDOM(html).window;
  assert.equal(document.querySelectorAll('[data-column-handle]').length, 5);
  assert.match(
    document
      .querySelector('[data-column-handle=variant]')!
      .getAttribute('aria-label')!,
    /Переместите столбец.*Вариант/
  );
  const cells = [...document.querySelectorAll('tbody td')].map(
    (cell) => cell.textContent
  );

  assert.equal(
    document.querySelector('[role=region]')?.getAttribute('aria-label'),
    'Матрица цен вариантов'
  );
  assert.equal(cells[1], 'TEST-SKU');
  assert.equal(cells[2], '20 EUR');
  assert.match(cells[3] ?? '', /16 EUR.*-20%/);
  assert.equal(cells[4], 'Распродажа');
});
