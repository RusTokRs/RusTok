import assert from 'node:assert/strict';
import test from 'node:test';
import {
  authNavItems,
  usersDirectoryCapability
} from '../../../packages/auth/src/nav.ts';
import { productNavItems } from '../../../packages/rustok-product/src/nav.ts';
import { navItems as brandNavItems } from '../../../packages/brand/src/nav.ts';
import { navItems as bundlesNavItems } from '../../../packages/product-bundles/src/nav.ts';
import { navItems as relationsNavItems } from '../../../packages/product-relations/src/nav.ts';
import {
  mcpAdminCapability,
  mcpAdminNavItems
} from '../../../packages/rustok-mcp/src/nav.ts';
import {
  getAdminNavItems,
  registerAdminCapabilityNav,
  registerAdminModule
} from '../../modules/registry.ts';
import { filterNavItems } from './nav-policy.ts';

test('Catalog owner entries are registered and filtered by their own slugs', () => {
  for (const [id, navItems] of [
    ['product', productNavItems],
    ['brand', brandNavItems],
    ['product_bundles', bundlesNavItems],
    ['product_relations', relationsNavItems]
  ]) {
    registerAdminModule({ id, name: id, navItems });
  }

  const links = (modules, role = 'manager') =>
    filterNavItems(getAdminNavItems(), role, modules, new Set()).flatMap(
      ({ url, items }) => (url === '#' ? items.map((item) => item.url) : [url])
    );
  const catalog = [
    '/dashboard/product',
    '/dashboard/product/categories',
    '/dashboard/product/attributes'
  ];

  assert.deepEqual(links(['product']), catalog);
  assert.deepEqual(links(['product', 'brand']), [
    ...catalog,
    '/dashboard/brands'
  ]);
  assert.deepEqual(links(['product', 'product_bundles']), [
    ...catalog,
    '/dashboard/bundles'
  ]);
  assert.deepEqual(links(['product', 'product_relations']), [
    ...catalog,
    '/dashboard/product-relations'
  ]);
  assert.deepEqual(links(['brand', 'product_bundles', 'product_relations']), [
    '/dashboard/brands',
    '/dashboard/bundles',
    '/dashboard/product-relations'
  ]);
  assert.deepEqual(
    links(
      ['product', 'brand', 'product_bundles', 'product_relations'],
      'customer'
    ),
    []
  );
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
    ...getAdminNavItems().filter(
      ({ moduleSlug }) => moduleSlug === 'sample_scaffold'
    )
  ];
  const visible = (modules) =>
    filterNavItems(items, 'admin', modules, new Set()).map(
      ({ title }) => title
    );

  assert.deepEqual(visible([]), ['Dashboard']);
  assert.deepEqual(visible(['sample-scaffold']), ['Dashboard']);
  assert.deepEqual(visible(['sample_scaffold']), ['Dashboard', 'Scaffold']);
  assert.deepEqual(visible([]), ['Dashboard']);
});

test('Users navigation requires the directory capability, not a role name', () => {
  registerAdminModule({ id: 'auth', name: 'Auth', navItems: authNavItems });
  const items = getAdminNavItems().filter(
    ({ moduleSlug }) => moduleSlug === 'auth'
  );
  const links = (modules, role, allowed = []) =>
    filterNavItems(items, role, modules, new Set(allowed)).flatMap(
      ({ url, items }) => (url === '#' ? items.map((item) => item.url) : [url])
    );

  assert.deepEqual(links([], 'admin', [usersDirectoryCapability]), []);
  assert.deepEqual(links(['auth'], 'customer'), ['/dashboard/profile']);
  assert.deepEqual(links(['auth'], 'manager'), ['/dashboard/profile']);
  assert.deepEqual(links(['auth'], 'manager', ['rbac.read']), [
    '/dashboard/profile'
  ]);
  assert.deepEqual(links(['auth'], 'CUSTOMER', [usersDirectoryCapability]), [
    '/dashboard/users',
    '/dashboard/profile'
  ]);
  assert.deepEqual(
    links(['auth'], 'tenant_operator', [usersDirectoryCapability]),
    ['/dashboard/users', '/dashboard/profile']
  );
  assert.ok(links(['auth'], 'admin').includes('/dashboard/apps'));
  assert.ok(!links(['auth'], 'super_admin').includes('/dashboard/users'));
});

test('MCP appears only with capability access, independently of tenant module policy', () => {
  registerAdminCapabilityNav(mcpAdminCapability, mcpAdminNavItems);
  const items = getAdminNavItems().filter(
    (item) => item.access?.capability === mcpAdminCapability
  );
  const links = (modules, role, allowed) =>
    filterNavItems(items, role, modules, new Set(allowed)).map(
      (item) => item.url
    );

  assert.equal(items.length, 1);
  assert.equal(items[0].moduleSlug, undefined);
  assert.deepEqual(links([], 'manager', [mcpAdminCapability]), [
    '/dashboard/mcp'
  ]);
  assert.deepEqual(links(['mcp'], 'super_admin', []), []);
  assert.deepEqual(links([], 'admin', ['rbac.read']), []);
});
