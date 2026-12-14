import { readFileSync } from 'node:fs';
import { stripTypeScriptTypes } from 'node:module';
import assert from 'node:assert/strict';
import test from 'node:test';
import vm from 'node:vm';

const workspace = readFileSync(
  new URL('./pages/product-editor-workspace.tsx', import.meta.url),
  'utf8'
);
const loaderSource = workspace.slice(
  workspace.indexOf('async function loadEditor('),
  workspace.indexOf('export function ProductEditorWorkspace(')
);

test('the Product editor reads only enabled catalog owners', async () => {
  const calls = [];
  const stub = (key, result) => async () => {
    calls.push(key);
    return result;
  };
  const languageSelection = {
    defaultLocale: 'fr',
    enabledLanguages: [
      { locale: 'fr', name: 'French', nativeName: 'Français' },
      { locale: 'en', name: 'English', nativeName: 'English' }
    ]
  };
  const loader = vm.runInNewContext(
    stripTypeScriptTypes(loaderSource) + '\nloadEditor',
    {
      listCatalogCategories: stub('categories', []),
      listBrands: stub('brand', { items: [] }),
      fetchSiteLanguageSelection: stub('site-languages', languageSelection),
      fetchProductDetail: stub('product', { primaryCategoryId: null }),
      fetchProductAttributeValues: stub('attributes', []),
      fetchProductRelations: stub('relations', []),
      fetchProductBundles: stub('bundles', [])
    }
  );

  const disabled = await loader({ locale: 'en' }, 'product', {
    brand: false,
    bundles: false,
    relations: false
  });
  assert.deepEqual(calls, [
    'categories',
    'product',
    'site-languages',
    'attributes'
  ]);
  assert.equal(disabled.languageSelection, languageSelection);
  assert.equal(disabled.brands, undefined);
  assert.equal(disabled.bundles.value, null);
  assert.equal(disabled.relations.value, null);

  calls.length = 0;
  await loader({ locale: 'en' }, 'product', {
    brand: true,
    bundles: false,
    relations: true
  });
  assert.deepEqual(calls, [
    'categories',
    'brand',
    'product',
    'site-languages',
    'attributes',
    'relations'
  ]);
});
