import assert from 'node:assert/strict';
import test from 'node:test';
import { authNavItems } from '../../../packages/auth/src/nav.ts';
import { productNavItems } from '../../../packages/rustok-product/src/nav.ts';
import { getAdminNavItems, registerAdminModule } from '../../modules/registry.ts';
import { filterNavItems } from './nav-policy.ts';

test('Catalog and optional sections follow their own module availability', () => {
  registerAdminModule({
    id: 'product',
    name: 'Products',
    navItems: productNavItems
  });
  const items = getAdminNavItems();
  const visible = (modules, role = 'manager') =>
    filterNavItems(items, role, modules, false);
  const links = (modules) => visible(modules)[0].items.map(({ url }) => url);

  assert.deepEqual(visible(['brand', 'product_bundles']), []);
  assert.deepEqual(visible(['product'], 'customer'), []);
  assert.deepEqual(links(['product']), [
    '/dashboard/product',
    '/dashboard/product/categories',
    '/dashboard/product/attributes'
  ]);
  assert.ok(links(['product', 'brand']).includes('/dashboard/brands'));
  assert.ok(!links(['product', 'brand']).includes('/dashboard/product/bundles'));
  assert.ok(
    links(['product', 'product_bundles']).includes('/dashboard/product/bundles')
  );
  assert.ok(!links(['product', 'product_bundles']).includes('/dashboard/brands'));
});

test('navigation does not render an empty container or a disabled module link', () => {
  registerAdminModule({
    id: 'sample_scaffold',
    name: 'Scaffold',
    navItems: [
      { title: 'Unwired', url: '#', items: [] },
      {
        title: 'Scaffold',
        url: '#',
        items: [{ title: 'Records', url: '/dashboard/sample-scaffold' }]
      }
    ]
  });
  const items = [
    { title: 'Dashboard', url: '/dashboard' },
    ...getAdminNavItems().filter(({ moduleSlug }) => moduleSlug === 'sample_scaffold')
  ];
  const visible = (modules) =>
    filterNavItems(items, 'admin', modules, false).map(({ title }) => title);

  assert.deepEqual(visible([]), ['Dashboard']);
  assert.deepEqual(visible(['sample-scaffold']), ['Dashboard']);
  assert.deepEqual(visible(['sample_scaffold']), ['Dashboard', 'Scaffold']);
  assert.deepEqual(visible([]), ['Dashboard']);
});

test('Auth owns account and access navigation without changing role admission', () => {
  registerAdminModule({ id: 'auth', name: 'Auth', navItems: authNavItems });
  const items = getAdminNavItems().filter(({ moduleSlug }) => moduleSlug === 'auth');
  const links = (modules, role) => filterNavItems(items, role, modules, false)
    .flatMap(({ url, items }) => url === '#' ? items.map((item) => item.url) : [url]);

  assert.deepEqual(links([], 'admin'), []);
  assert.deepEqual(links(['auth'], 'customer'), ['/dashboard/profile']);
  assert.deepEqual(links(['auth'], 'manager'), ['/dashboard/users', '/dashboard/profile']);
  assert.ok(links(['auth'], 'admin').includes('/dashboard/apps'));
});
