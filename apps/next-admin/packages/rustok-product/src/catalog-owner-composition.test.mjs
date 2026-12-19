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
  const editReads = [];
  const stub = (key, result) => async () => {
    calls.push(key);
    return result;
  };
  const languageSelection = {
    defaultLocale: 'fr',
    enabledLanguages: [
      { locale: 'fr', name: 'French', nativeName: 'Français' },
      { locale: 'ru', name: 'Russian', nativeName: 'Русский' }
    ]
  };
  const loader = vm.runInNewContext(
    stripTypeScriptTypes(loaderSource) + '\nloadEditor',
    {
      listCatalogCategories: stub('categories', []),
      listBrands: stub('brand', { items: [] }),
      fetchSiteLanguageSelection: stub('site-languages', languageSelection),
      fetchProductDetail: stub('product', { primaryCategoryId: 'category' }),
      getCategoryEffectiveForm: async (_session, _category, locale) => {
        editReads.push(['form', locale]);
        return {};
      },
      fetchProductAttributeValues: async (_session, _product, locale) => {
        calls.push('attributes');
        editReads.push(['values', locale]);
        return [];
      },
      fetchProductRelations: stub('relations', []),
      fetchProductBundles: stub('bundles', [])
    }
  );

  const disabled = await loader({ locale: 'ru' }, 'product', {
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
  assert.equal(disabled.initialEditorLocale, 'ru');
  assert.deepEqual(editReads, [
    ['form', 'ru'],
    ['values', 'ru']
  ]);
  assert.equal(disabled.brands, undefined);
  assert.equal(disabled.bundles.value, null);
  assert.equal(disabled.relations.value, null);

  calls.length = 0;
  editReads.length = 0;
  const fallback = await loader({ locale: 'en' }, 'product', {
    brand: true,
    bundles: false,
    relations: true
  });
  assert.equal(fallback.initialEditorLocale, 'fr');
  assert.deepEqual(editReads, [
    ['form', 'fr'],
    ['values', 'fr']
  ]);
  assert.deepEqual(calls, [
    'categories',
    'brand',
    'product',
    'site-languages',
    'attributes',
    'relations'
  ]);
});

test('Next starts and seeds its attribute draft in the owner read locale', () => {
  const page = readFileSync(
    new URL('./pages/product-editor-page.tsx', import.meta.url),
    'utf8'
  );
  assert.match(workspace, /initialEditorLocale=\{initialEditorLocale\}/);
  assert.match(page, /: initialEditorLocale;/);
  assert.match(
    page,
    /\[initialEditorLocale\]:\s*toProductAttributeValueMap\(\s*initialAttributeValues\s*\)/
  );
  assert.match(
    page,
    /new Set\(\s*initialAttributeValuesLoaded && initialEditorLocale\s*\?\s*\[initialEditorLocale\]\s*:\s*\[\]\s*\)/
  );
});
