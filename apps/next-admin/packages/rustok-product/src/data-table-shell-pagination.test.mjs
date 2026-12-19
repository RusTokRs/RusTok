import test from 'node:test';
import assert from 'node:assert/strict';
import { readFile } from 'node:fs/promises';
import { stripTypeScriptTypes } from 'node:module';
import vm from 'node:vm';

const shellSource = await readFile(
  new URL(
    '../../../src/widgets/data-table/data-table-shell.tsx',
    import.meta.url
  ),
  'utf8'
);
const hookSource = await readFile(
  new URL('../../../src/shared/hooks/use-data-table.ts', import.meta.url),
  'utf8'
);
const paginationSource = await readFile(
  new URL(
    '../../../src/widgets/data-table/data-table-pagination.tsx',
    import.meta.url
  ),
  'utf8'
);

test('server data table forwards its resolved page size into useDataTable defaults', () => {
  assert.match(shellSource, /defaultPageSize = 20/);
  assert.match(
    shellSource,
    /initialState:\s*\{\s*pagination:\s*\{\s*pageIndex:\s*0,\s*pageSize\s*\}\s*\}/s
  );
  assert.match(hookSource, /initialState\?\.pagination\?\.pageSize \?\? 10/);
});

test('server pagination passes the owner total to the localized counter', () => {
  assert.match(
    shellSource,
    /rowCount: clientPagination \? undefined : rowCount/
  );
  assert.match(paginationSource, /const total = table\.getRowCount\(\)/);
  assert.match(
    paginationSource,
    /createPagination\(pageIndex \+ 1, pageSize, total\)/
  );
  assert.match(
    paginationSource,
    /t\('range',\s*\{\s*from: fromIndex\(pageWindow\),\s*to: toIndex\(pageWindow\),\s*total\s*\}\)/
  );
  assert.match(paginationSource, /t\('selection', \{ selected, total \}\)/);
});

test('server page navigation retains the owner default size when it only changes pages', () => {
  assert.match(shellSource, /resolvedPagination\?\.pageSize \?\? pageSize/);
  assert.match(shellSource, /serverPagination: resolvedPagination/);
  assert.match(
    hookSource,
    /serverPagination \?\? \{ pageIndex: page - 1, pageSize: perPage \}/
  );
  assert.match(
    hookSource,
    /if \(next\.pageSize !== pagination\.pageSize\) void setPerPage\(next\.pageSize\)/
  );
});

test('text filter values restored from the URL remain scalar strings', () => {
  assert.match(hookSource, /filters\.push\(\{\s*id: key,\s*value\s*\}\)/s);
  assert.doesNotMatch(hookSource, /value\.split\(/);
});

const productTableSource = await readFile(
  new URL(
    './components/products/product-table/product-table.tsx',
    import.meta.url
  ),
  'utf8'
);
const catalogFilterSource = await readFile(
  new URL(
    './components/products/product-table/product-catalog-filters.tsx',
    import.meta.url
  ),
  'utf8'
);

test('product catalog page selection is keyed by canonical product identity', () => {
  assert.match(productTableSource, /getRowId=\{\(product\) => product\.id\}/);
  assert.match(productTableSource, /defaultPageSize=\{perPage\}/);
  assert.match(
    shellSource,
    /getRowId\?: \(row: TData, index: number\) => string/
  );
  assert.match(shellSource, /getRowId,\s*routeQuery,\s*pageCount,/);
});

test('the URL remains authoritative when table filters change via browser history', () => {
  assert.match(hookSource, /lastUrlRouteSignature = React\.useRef/);
  assert.match(
    hookSource,
    /lastUrlRouteSignature\.current !== currentRouteSignature/
  );
  assert.match(hookSource, /setColumnFilters\(initialColumnFilters\)/);
});

test('overlapping local filter navigations and browser history cannot replay stale debounces', () => {
  assert.match(hookSource, /filterNavigationVersion = React\.useRef\(0\)/);
  const start = hookSource.indexOf('  const debouncedSetFilterValues =');
  const end = hookSource.indexOf('  function onPaginationChange', start);
  assert.ok(start >= 0 && end > start, 'load the actual data table debounce');
  const writes = [];
  const filterNavigationVersion = { current: 2 };
  const debounce = vm.runInNewContext(
    stripTypeScriptTypes(hookSource.slice(start, end)) +
      '\ndebouncedSetFilterValues;',
    {
      useDebouncedCallback: (callback) => callback,
      publishTableQuery: (values) => writes.push(values),
      filterNavigationVersion,
      debounceMs: 100
    }
  );
  debounce({ title: 'older' }, 1);
  debounce({ title: 'current' }, 2);
  filterNavigationVersion.current += 1;
  debounce({ title: 'before browser navigation' }, 2);
  assert.deepEqual(writes, [{ title: 'current' }]);
  assert.match(
    hookSource,
    /pendingLocalRouteSignatures\.current\.indexOf\(currentRouteSignature\)/
  );
  assert.match(
    hookSource,
    /const pendingRouteWrites = pendingLocalRouteSignatures\.current/
  );
  assert.match(
    hookSource,
    /pendingRouteWrites\.push\(expectedRouteSignature\)/
  );
  assert.match(hookSource, /pendingRouteWrites\.length > 0/);
  assert.match(
    hookSource,
    /pendingRouteWrites\[pendingRouteWrites\.length - 1\] !==\s+expectedRouteSignature/
  );
  assert.match(
    hookSource,
    /pendingLocalColumnFilterSignature = React\.useRef<string \| null>\(null\)/
  );
  assert.match(
    hookSource,
    /pendingLocalColumnFilterSignature\.current\s*=\s*columnFiltersSignature\(next\)/
  );
  assert.match(
    hookSource,
    /pendingLocalColumnFilterSignature\.current !== null/
  );
  assert.match(
    hookSource,
    /pendingLocalColumnFilterSignature\.current ===\s*columnFiltersSignature\(initialColumnFilters\)/
  );
  assert.match(
    hookSource,
    /no-op URL write has no route response to acknowledge it/
  );

  assert.match(
    hookSource,
    /pendingLocalRouteSignatures\.current\.splice\(\s*0,\s*matchedLocalNavigation\s*\+\s*1\s*,?\s*\)/
  );
  assert.match(hookSource, /pendingLocalRouteSignatures\.current = \[\]/);
  assert.match(
    hookSource,
    /window\.addEventListener\(\s*'popstate',\s*invalidatePendingFilterNavigation\s*\)/
  );
  assert.match(
    hookSource,
    /useIsomorphicLayoutEffect\(\(\) => \{\s*const invalidatePendingFilterNavigation/
  );

  assert.match(
    hookSource,
    /window\.removeEventListener\(\s*'popstate',\s*invalidatePendingFilterNavigation\s*\)/
  );
  assert.match(hookSource, /invalidatePendingFilterNavigation = \(\) => \{/);

  assert.match(hookSource, /useIsomorphicLayoutEffect\(/);
  assert.match(hookSource, /filterNavigationVersion\.current \+= 1/);
  assert.match(
    hookSource,
    /debouncedSetFilterValues\(\s*filterUpdates,\s*filterNavigationVersion\.current\s*,?\s*\)/
  );
  assert.match(hookSource, /routeQuerySignature\(currentRouteQuery\)/);
  assert.match(hookSource, /routeQuery\?: Record<string, string>/);
  assert.match(hookSource, /mergeTableStateIntoRouteQuery\(/);
  assert.match(hookSource, /filterValues,\s*page,\s*perPage/);
  assert.match(hookSource, /currentRouteQuery = routeQuery/);

  assert.match(
    hookSource,
    /pendingLocalRouteSignatures\.current\.indexOf\(currentRouteSignature\)/
  );
  const mergeStart = hookSource.indexOf(
    'function mergeTableStateIntoRouteQuery('
  );
  const mergeEnd = hookSource.indexOf(
    'function tableStateSignature(',
    mergeStart
  );
  assert.ok(
    mergeStart >= 0 && mergeEnd > mergeStart,
    'load the shared route merge'
  );
  const merge = vm.runInNewContext(
    stripTypeScriptTypes(hookSource.slice(mergeStart, mergeEnd)) +
      '\nmergeTableStateIntoRouteQuery;',
    { PAGE_KEY: 'page', PER_PAGE_KEY: 'perPage', SORT_KEY: 'sort' }
  );
  assert.equal(merge({ page: '4' }, {}, 1, 20, 20, []).page, '1');
  assert.equal(Object.hasOwn(merge({}, {}, 1, 20, 20, []), 'page'), false);
});

test('Product table passes non-table facet state into navigation reconciliation', () => {
  assert.match(productTableSource, /routeQuery=\{routeQuery\}/);
  assert.match(shellSource, /routeQuery\?: Record<string, string>/);
  assert.match(shellSource, /routeQuery,/);
});

test('catalog controls refresh their uncontrolled defaults after facet navigation', () => {
  assert.match(catalogFilterSource, /key=\{categoryId \?\? ''\}/);
  assert.match(catalogFilterSource, /key=\{attributeFilters\.join\(';'\)\}/);
  assert.match(catalogFilterSource, /key=\{sortBy \?\? 'published_at'\}/);
  assert.match(catalogFilterSource, /key=\{sortDirection \?\? 'desc'\}/);
});
