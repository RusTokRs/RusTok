/*
 * Copyright (c) 2026 RusTokRs.
 * Licensed under the Business Source License 1.1 with RusTok Additional Use Grant.
 * See the LICENSE file in the project root for full license terms.
 */
import test from 'node:test';
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { randomUUID } from 'node:crypto';
import { stripTypeScriptTypes } from 'node:module';
import vm from 'node:vm';
import { GraphqlError } from '../../../src/shared/api/graphql.ts';
import { isDefinitiveOwnerWriteRefusal } from '../../../src/shared/api/owner-write-confirmation.ts';
import { UNKNOWN_PRODUCT_WRITE } from './write-attempt.ts';

const read = (path) => readFileSync(new URL(path, import.meta.url), 'utf8');

const executable = (source) =>
  stripTypeScriptTypes(
    source.replace(/^import[\s\S]*?;\s*/gm, '').replace(/\bexport /g, '')
  );

// Exercise the real predicates, not a duplicate implementation.
const { productWriteOutcome } = vm.runInNewContext(
  executable(read('./api/write-outcome.ts')) + '\n({ productWriteOutcome });',
  { GraphqlError, UNKNOWN_PRODUCT_WRITE }
);

const refused = (code = 'PRODUCT_OPERATION_FAILED') =>
  new GraphqlError('Owner refused the write.', code, false, 'rejected');

test('isDefinitiveOwnerWriteRefusal admits only owner-rejected GraphqlErrors', () => {
  assert.equal(isDefinitiveOwnerWriteRefusal(refused()), true);
  assert.equal(
    isDefinitiveOwnerWriteRefusal(refused('IDEMPOTENCY_KEY_CONFLICT')),
    true,
    'a receipt bound to a different payload must rotate the intent key'
  );
  assert.equal(
    isDefinitiveOwnerWriteRefusal(
      new GraphqlError('Transient', 'PRODUCT_OPERATION_FAILED', true, 'unknown')
    ),
    false,
    'retryable transport failures stay ambiguous so the receipt can replay'
  );
  assert.equal(
    isDefinitiveOwnerWriteRefusal(
      new GraphqlError('Unknown', 'PRODUCT_OPERATION_FAILED', false, 'unknown')
    ),
    false,
    'unknown outcomes stay ambiguous so the receipt can replay'
  );
  assert.equal(isDefinitiveOwnerWriteRefusal(new Error('plain')), false);
  assert.equal(isDefinitiveOwnerWriteRefusal('conflict'), false);
  assert.equal(isDefinitiveOwnerWriteRefusal(null), false);
});

test('productWriteOutcome maps the secondary-mutation refusal codes', async () => {
  const operationFailed = await productWriteOutcome(() =>
    Promise.reject(refused('PRODUCT_OPERATION_FAILED'))
  );
  assert.equal(operationFailed.status, 'rejected');
  assert.equal(operationFailed.code, 'PRODUCT_OPERATION_FAILED');
  assert.ok(operationFailed.message);

  const keyConflict = await productWriteOutcome(() =>
    Promise.reject(refused('IDEMPOTENCY_KEY_CONFLICT'))
  );
  assert.equal(keyConflict.status, 'rejected');
  assert.equal(keyConflict.code, 'IDEMPOTENCY_KEY_CONFLICT');
  assert.ok(keyConflict.message);

  const unknown = await productWriteOutcome(() =>
    Promise.reject(new Error('socket hang up'))
  );
  assert.equal(unknown.status, 'unknown');
  assert.equal(unknown.message, UNKNOWN_PRODUCT_WRITE);
});

// The relation dialog handler is extracted from the real component source and
// executed with intercepted owner IO; the intent key lifecycle is the contract.
const relationDialog = read(
  '../../product-relations/src/components/products/product-relation-add-dialog.tsx'
);

function relationSubmitter(owner, overrides = {}) {
  const state = {
    keys: [],
    inputs: [],
    messages: [],
    closedWith: [],
    submitting: [],
    attemptKey: { current: null }
  };
  const context = {
    // Align `err instanceof Error` with the realm that builds the failures.
    Error,
    isDefinitiveOwnerWriteRefusal,
    crypto: { randomUUID },
    onAddRelation: async (input, idempotencyKey) => {
      state.inputs.push(structuredClone(input));
      state.keys.push(idempotencyKey);
      await owner(input, idempotencyKey);
    },
    setIsSubmitting: (value) => state.submitting.push(value),
    setErrorMessage: (message) => state.messages.push(message),
    onOpenChange: (open) => state.closedWith.push(open),
    resetAddAttempt: () => {
      state.attemptKey.current = null;
    },
    addAttemptKey: state.attemptKey,
    selectedProduct: { id: 'related-1' },
    productId: 'product-1',
    relationType: 'CROSS_SELL',
    positionInput: overrides.positionInput ?? '2'
  };
  const handleSubmit = vm.runInNewContext(
    stripTypeScriptTypes(
      relationDialog.slice(
        relationDialog.indexOf('  const handleSubmit = async'),
        relationDialog.indexOf(
          '\n  return (',
          relationDialog.indexOf('  const handleSubmit = async')
        )
      )
    ) + '\nhandleSubmit;',
    context
  );
  return { state, run: () => handleSubmit({ preventDefault: () => {} }) };
}

test('relation dialog retries an ambiguous failure with the same intent key', async () => {
  const { state, run } = relationSubmitter(async () => {
    throw new Error('network dropped mid-flight');
  });
  await run();
  await run();
  assert.equal(state.keys.length, 2);
  assert.equal(
    state.keys[0],
    state.keys[1],
    'an ambiguous retry must replay the same intent, not duplicate the relation'
  );
  assert.ok(state.messages.at(-1), 'the failure is still surfaced');
  assert.deepEqual(state.closedWith, [], 'the dialog stays open for recovery');
  assert.deepEqual(state.inputs[0], {
    productId: 'product-1',
    relatedProductId: 'related-1',
    relationType: 'CROSS_SELL',
    position: 2
  });
});

test('relation dialog rotates the intent key after a definitive refusal', async () => {
  const { state, run } = relationSubmitter(async () => {
    throw refused('PRODUCT_OPERATION_FAILED');
  });
  await run();
  await run();
  assert.equal(state.keys.length, 2);
  assert.notEqual(
    state.keys[0],
    state.keys[1],
    'a definitive refusal must never be replayed with the old key'
  );
  assert.ok(state.messages.at(-1));
  assert.deepEqual(state.closedWith, []);
});

test('relation dialog resets the intent key and closes after confirmation', async () => {
  const { state, run } = relationSubmitter(async () => {});
  await run();
  assert.equal(state.keys.length, 1);
  assert.equal(state.attemptKey.current, null);
  assert.deepEqual(state.closedWith, [false]);
  assert.equal(state.messages.at(-1), null);
});

test('relation dialog rejects an unparsable position without calling the owner', async () => {
  const { state, run } = relationSubmitter(async () => {}, {
    positionInput: ''
  });
  await run();
  assert.deepEqual(
    state.keys,
    [],
    'an invalid position must never reach the owner, let alone mint an intent key'
  );
  assert.equal(
    state.messages.at(-1),
    'Position must be a non-negative whole number.'
  );
  assert.deepEqual(state.closedWith, []);
});

test('numeric fields in secondary dialogs fail closed instead of coercing', () => {
  const relation = read(
    '../../product-relations/src/components/products/product-relation-add-dialog.tsx'
  );
  assert.ok(
    relation.includes(
      "setErrorMessage('Position must be a non-negative whole number.');"
    ),
    'relation dialog must refuse unparsable positions'
  );

  const bundleItem = read(
    '../../product-bundles/src/components/products/product-bundle-item-dialog.tsx'
  );
  assert.ok(
    bundleItem.includes(
      "toast.error('Quantity must be a whole number of at least 1.');"
    ),
    'bundle item dialog must refuse unparsable quantities'
  );
  assert.ok(
    bundleItem.includes(
      "toast.error('Item discount must be between 0 and 100.');"
    ),
    'bundle item dialog must refuse unparsable discounts'
  );
  assert.ok(
    !bundleItem.includes(
      'parseFloat(discountPercent) / 100).toFixed(4)\n        : undefined;'
    ),
    'the discount rate must be validated, not coerced to "NaN"'
  );

  const options = read('./components/attributes/attribute-options-dialog.tsx');
  assert.ok(
    options.includes(
      "toast.error('Position must be a non-negative whole number');"
    ),
    'attribute options dialog must refuse unparsable positions'
  );
  assert.ok(
    !options.includes('Number(e.target.value) || 0'),
    'attribute options dialog must not coerce half-typed values to 0'
  );

  const schema = read('./components/attributes/schema-authoring-card.tsx');
  assert.equal(
    (schema.match(/parsePosition\(/g) ?? []).length,
    4,
    'all four schema authoring position fields must parse fail-closed'
  );
  assert.ok(
    !schema.includes('Number.isNaN(parsed) ? 0 : parsed'),
    'schema authoring must not coerce unparsable positions to 0'
  );
});

// Structural contracts: every secondary ADD surface must mint one intent key,
// keep it across ambiguous retries, rotate it on confirmation or definitive
// refusal, and hand it to the owner call alongside the input.
const secondaryContracts = [
  {
    label: 'relation add dialog intent',
    file: '../../product-relations/src/components/products/product-relation-add-dialog.tsx',
    mint: 'addAttemptKey.current ??= crypto.randomUUID();',
    rotate: 'if (isDefinitiveOwnerWriteRefusal(err)) resetAddAttempt();',
    resetFn: 'resetAddAttempt',
    resetCalls: 4,
    ownerCall:
      /await onAddRelation\(\s*\{[\s\S]*?\},\s*addAttemptKey\.current\s*\);/
  },
  {
    label: 'bundle create dialog intent',
    file: '../../product-bundles/src/components/bundles/bundle-create-dialog.tsx',
    mint: 'createAttemptKey.current ??= crypto.randomUUID();',
    rotate: 'if (isDefinitiveOwnerWriteRefusal(err)) resetCreateAttempt();',
    resetFn: 'resetCreateAttempt',
    resetCalls: 4,
    ownerCall:
      /await onCreate\(\s*\{[\s\S]*?\},\s*createAttemptKey\.current\s*\);/
  },
  {
    label: 'bundle item dialog intent',
    file: '../../product-bundles/src/components/products/product-bundle-item-dialog.tsx',
    mint: 'addAttemptKey.current ??= crypto.randomUUID();',
    rotate: 'if (isDefinitiveOwnerWriteRefusal(err)) resetAddAttempt();',
    resetFn: 'resetAddAttempt',
    resetCalls: 4,
    ownerCall: /await onAdd\(\s*\{[\s\S]*?\},\s*addAttemptKey\.current\s*\);/
  }
];

test('secondary ADD dialogs mint, keep, and rotate one intent key', () => {
  for (const contract of secondaryContracts) {
    const source = read(contract.file);
    assert.ok(
      source.includes(
        "import { isDefinitiveOwnerWriteRefusal } from '@/shared/api/owner-write-confirmation';"
      ),
      `${contract.label}: must classify failures with the shared predicate`
    );
    assert.ok(
      source.includes(contract.mint),
      `${contract.label}: must mint the intent key lazily per attempt`
    );
    assert.ok(
      contract.ownerCall.test(source),
      `${contract.label}: must pass the intent key to the owner call`
    );
    assert.ok(
      source.includes(contract.rotate),
      `${contract.label}: must rotate the key on a definitive refusal`
    );
    const resetCall = `${contract.resetFn}();`;
    const resets = source.split(resetCall).length - 1;
    assert.ok(
      resets >= contract.resetCalls,
      `${contract.label}: expected at least ${contract.resetCalls} reset call sites (success, refusal, reopen, field edits), found ${resets}`
    );
  }
});

test('media writes use the durable Product intent journal, not ephemeral card keys', () => {
  const media = read('./components/products/product-media-card.tsx');
  assert.ok(!media.includes('addAttemptKey'));
  assert.ok(!media.includes('editAttemptKey'));
  const attempt = read('./write-attempt.ts');
  for (const operation of [
    'image_add',
    'image_update',
    'image_delete',
    'image_reorder'
  ]) {
    assert.ok(
      attempt.includes(operation),
      'missing journal operation ' + operation
    );
  }
});

test('bundle card init intent is keyed and the item dialog key is forwarded', () => {
  const source = read(
    '../../product-bundles/src/components/products/product-bundle-card.tsx'
  );
  assert.ok(
    source.includes('initBundleAttemptKey.current ??= crypto.randomUUID();'),
    'bundle creation from the card must be keyed per intent'
  );
  assert.equal(
    (source.match(/initBundleAttemptKey\.current = null;/g) ?? []).length,
    2,
    'the init key must rotate on confirmation and on definitive refusal'
  );
  assert.ok(
    source.includes('await onAddBundleItem(input, idempotencyKey);'),
    'the item dialog intent key must be forwarded to the host action'
  );
  assert.ok(
    source.includes('isDefinitiveOwnerWriteRefusal'),
    'the init failure path must classify definitive refusals'
  );
});

test('API and server actions forward the caller intent key', () => {
  const products = read('./api/products.ts');
  const addProductImage = products.slice(
    products.indexOf('export async function addProductImage('),
    products.indexOf('export async function deleteProductImage(')
  );
  assert.ok(
    /idempotencyKey = crypto\.randomUUID\(\)/.test(addProductImage),
    'addProductImage must accept a caller key and default one when absent'
  );
  assert.ok(
    !addProductImage.includes('const idempotencyKey = crypto.randomUUID();'),
    'addProductImage must not silently replace the caller intent key'
  );

  const actions = read('./transport/editor-commands.ts').replace(/^  /gm, '');
  assert.equal(
    (actions.match(/idempotencyKey\?: string/g) ?? []).length,
    3,
    'only the remaining dialog-based secondary ADD actions use local intent keys'
  );
  assert.ok(
    actions.includes('addProductRelation(opts, input, idempotencyKey)')
  );
  assert.ok(
    actions.includes('createBundle(opts, input, locale, idempotencyKey)')
  );
  assert.ok(actions.includes('addBundleItem(opts, input, idempotencyKey)'));
  assert.ok(
    actions.includes(
      'addProductImage(opts, request.id, request.input, idempotencyKey)'
    ),
    'addImageAction must forward the durable request key to the API layer'
  );
  const imageActions = actions.slice(
    actions.indexOf('async function addImageAction('),
    actions.indexOf('async function fetchEffectiveFormAction(')
  );
  assert.equal(
    (
      imageActions.match(
        /getProductWriteAuthOpts\(request.scope, idempotencyKey\)/g
      ) ?? []
    ).length,
    4,
    'every image action must verify the original tenant/actor scope'
  );
  assert.ok(
    imageActions.includes('request.imageId,\n      idempotencyKey'),
    'deleteImageAction must forward the durable request key'
  );
  assert.ok(
    imageActions.includes('request.imageIds,\n      idempotencyKey'),
    'reorderImagesAction must forward the durable request key'
  );
});

test('host pages forward the intent key from the dialogs to the actions', () => {
  const editorHost = read('./pages/product-editor-workspace.tsx');
  assert.ok(
    editorHost.includes('onAddImage={addImageAction}'),
    'editor host must bind the durable media action directly'
  );
  assert.ok(
    editorHost.includes('onDeleteImage={deleteImageAction}') &&
      editorHost.includes('onReorderImages={reorderImagesAction}') &&
      editorHost.includes('onUpdateImage={updateImageAction}'),
    'all media actions must be available to normal editor and recovery mode'
  );
  assert.ok(
    editorHost.includes('addProductRelationAction(input, idempotencyKey)'),
    'editor host must forward the relation intent key'
  );
  assert.ok(
    editorHost.includes('createBundleAction(input, undefined, idempotencyKey)'),
    'editor host must forward the bundle intent key past the locale slot'
  );
  assert.ok(
    editorHost.includes('addBundleItemAction(input, idempotencyKey)'),
    'editor host must forward the bundle item intent key'
  );

  const relationsHost = read(
    '../../product-relations/src/pages/product-relations.tsx'
  );
  assert.ok(
    relationsHost.includes(
      'addProductRelation(graphqlScope, input, idempotencyKey)'
    ),
    'relations host must forward the intent key'
  );

  const bundlesHost = read('../../product-bundles/src/pages/bundles-page.tsx');
  assert.ok(
    bundlesHost.includes('createBundle(scope, input, locale, idempotencyKey)'),
    'bundles host must forward the intent key past the locale slot'
  );

  const editorPage = read('./pages/product-editor-page.tsx');
  for (const forward of [
    'onAddRelation(input, idempotencyKey)',
    'onCreateBundle(input, idempotencyKey)',
    'onAddBundleItem(input, idempotencyKey)'
  ]) {
    assert.ok(
      editorPage.includes(`await ${forward};`),
      `editor page must forward the intent key: ${forward}`
    );
  }
  for (const operation of [
    'image_add',
    'image_update',
    'image_delete',
    'image_reorder'
  ]) {
    assert.ok(
      editorPage.includes('executeImageWrite(') &&
        editorPage.includes("'" + operation + "'"),
      'editor page must journal ' + operation
    );
  }
  assert.ok(
    editorPage.includes('image_add: onAddImage ?? unavailable'),
    'recovery must resume pending image writes with the original owner action'
  );

  const bundlesPage = read('../../product-bundles/src/pages/bundles-page.tsx');
  assert.ok(
    bundlesPage.includes('createBundle(scope, input, locale, idempotencyKey)'),
    'bundles page must forward the intent key'
  );
});

test('media gallery follows refreshed owner props and rejects nil asset IDs', () => {
  const editor = read('./pages/product-editor-page.tsx');
  const card = read('./components/products/product-media-card.tsx');
  assert.match(
    editor,
    /const images: ProductImage\[\] = initialProduct\?\.images \?\? \[\]/
  );
  assert.doesNotMatch(editor, /\[images, setImages\]/);
  assert.match(
    card,
    /mediaIdInput\.trim\(\) === '00000000-0000-0000-0000-000000000000'/
  );
  assert.match(card, /setMediaIdInput\(''\);\s*setSelectedMedia\(null\)/);
  assert.match(card, /if \(onListMedia && !mediaLoading\)/);
});

test('image alt editing uses exact locale data and never submits a position', () => {
  const editor = read('./pages/product-editor-page.tsx');
  const card = read('./components/products/product-media-card.tsx');
  const api = read('./api/products.ts');
  assert.match(editor, /activeLocale=\{activeLocale\}/);
  assert.match(
    card,
    /image\.translations\.find\(\(entry\) => entry\.locale === activeLocale\)/
  );
  assert.match(card, /setEditLocale\(activeLocale\)/);
  assert.match(
    card,
    /\{\s*altText: editAltInput\.trim\(\),\s*locale: editLocale\s*\}/
  );
  assert.doesNotMatch(card, /setEditLocale\('en'\)/);
  assert.match(api, /images \{[\s\S]*?translations \{\s*locale\s*altText/);
});

const { createProductAttributeOption } = vm.runInNewContext(
  executable(read('./api/attributes.ts')) +
    '\n({ createProductAttributeOption });',
  {
    crypto: { randomUUID },
    requireOwnerWriteConfirmation: (value) => {
      if (value !== true) throw new Error('No owner acknowledgement');
      return true;
    }
  }
);

test('shared option create replays the exact payload and locale after an unknown reply', async () => {
  const requests = [];
  const session = {
    expectedSessionId: randomUUID(),
    tenantId: randomUUID(),
    tenantSlug: 'catalog',
    async graphql(query, params) {
      requests.push({ query, params });
      if (requests.length === 1) throw new Error('Response interrupted');
      return { createProductAttributeOption: true };
    }
  };
  const input = {
    attributeId: randomUUID(),
    code: ' large ',
    label: ' Большой ',
    position: 2
  };
  const key = randomUUID();
  await assert.rejects(
    createProductAttributeOption(session, input, 'ru', key),
    /interrupted/
  );
  assert.equal(
    await createProductAttributeOption(session, input, 'ru', key),
    true
  );
  assert.deepEqual(requests[0], requests[1]);
  assert.equal(requests[0].params.idempotencyKey, key);
  assert.equal(requests[0].params.locale, 'ru');
  assert.equal(requests[0].params.input.code, 'large');
  assert.equal(requests[0].params.input.label, 'Большой');
  await assert.rejects(
    createProductAttributeOption(session, input, 'ru', 'invalid'),
    /attempt key/
  );
  assert.equal(requests.length, 2);
});
