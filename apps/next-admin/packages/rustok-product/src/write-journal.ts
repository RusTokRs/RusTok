/*
 * Copyright (c) 2026 RusTokRs.
 * Licensed under the Business Source License 1.1 with RusTok Additional Use Grant.
 * See the LICENSE file in the project root for full license terms.
 */
import { catalogBlocksProduct, withProductWriteLock } from './catalog-batch.ts';
import { publishProductPeerWrite } from './peer-write.ts';
import type {
  ProductWriteRequests,
  ProductWriteScope,
  ProductWriteOutcome,
  ProductVariantCreateRequest,
  ProductImageWriteOperation
} from './write-attempt.ts';

import {
  isDefinitionId,
  isAttributeDefinitionRequest,
  isAttributeDefinitionResult,
  isAttributeDefinitionRefusalCode,
  attributeDefinitionRefusalCode
} from './attribute-lifecycle.ts';
import type { AttributeDefinitionWriteRequest } from './attribute-lifecycle';

import {
  isAxesApplicationInput,
  isAxesDurableRefusalCode
} from './axis-reconfiguration.ts';

import {
  isVariantCreateInput,
  isVariantCreateRefusalCode,
  isVariantId,
  isVariantLifecycleRefusalCode,
  isVariantRevision,
  isVariantUpdateInput
} from './variant-create.ts';

export const PRODUCT_EDITOR_INTENT_QUERY_KEY = 'editor_intent' as const;
export const ATTRIBUTE_DEFINITION_INTENT_QUERY_KEY =
  'attribute_recovery' as const;
export const PRODUCT_VARIANT_INTENT_QUERY_KEY = 'variant_intent' as const;
type CatalogJournalKind =
  'product' | 'attribute_definition' | 'product_variant';
const journalPrefix = (kind: CatalogJournalKind) =>
  kind === 'product'
    ? 'rustok.product.editor_attempt'
    : kind === 'attribute_definition'
      ? 'rustok.product.attribute_definition_attempt'
      : 'rustok.product.variant_attempt';
const intentQuery = (kind: CatalogJournalKind) =>
  kind === 'product'
    ? PRODUCT_EDITOR_INTENT_QUERY_KEY
    : kind === 'attribute_definition'
      ? ATTRIBUTE_DEFINITION_INTENT_QUERY_KEY
      : PRODUCT_VARIANT_INTENT_QUERY_KEY;
export const PRODUCT_RECOVERY_UNAVAILABLE =
  'Product recovery is unavailable. No new operation will be sent. Restore browser storage and retry recovery; do not discard an unresolved attempt.';
export type ProductWriteOperation = keyof ProductWriteRequests;
export const isProductImageWriteOperation = (
  operation: unknown
): operation is ProductImageWriteOperation =>
  operation === 'image_add' ||
  operation === 'image_update' ||
  operation === 'image_delete' ||
  operation === 'image_reorder';
const retainsSettledRequest = (operation: unknown) =>
  operation === 'variant' ||
  operation === 'definition' ||
  isProductImageWriteOperation(operation);
export type ProductPendingAttempt = {
  [K in ProductWriteOperation]: {
    operation: K;
    key: string;
    request: ProductWriteRequests[K];
  };
}[ProductWriteOperation];
export type ProductJournalRecord =
  | AttributeDefinitionJournalRecord
  | { phase: 'pending'; attempt: ProductPendingAttempt }
  | {
      phase: 'settled';
      operation: Exclude<
        ProductWriteOperation,
        'variant' | 'definition' | ProductImageWriteOperation
      >;
      key: string;
      outcome: Exclude<ProductWriteOutcome, { status: 'unknown' }>;
    }
  | {
      phase: 'settled';
      operation: 'variant';
      key: string;
      request: ProductVariantCreateRequest;
      outcome: Exclude<ProductWriteOutcome, { status: 'unknown' }>;
    }
  | {
      [K in ProductImageWriteOperation]: {
        phase: 'settled';
        operation: K;
        key: string;
        request: ProductWriteRequests[K];
        outcome: Exclude<ProductWriteOutcome, { status: 'unknown' }>;
      };
    }[ProductImageWriteOperation];

// Terminal dictionary requests retain their full body, just like standalone SKU attempts.
export type AttributeDefinitionJournalRecord = {
  phase: 'settled';
  operation: 'definition';
  key: string;
  request: AttributeDefinitionWriteRequest;
  outcome: Exclude<ProductWriteOutcome, { status: 'unknown' }>;
};

export interface ProductJournalDriver {
  read(): string | null;
  write(value: string): void;
  exclusive<T>(work: () => Promise<T>): Promise<T>;
  admitNew?(): void;
}
const uuid =
  /^[0-9a-f]{8}-[0-9a-f]{4}-4[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$/i;
export const isProductEditorIntent = (value: unknown): value is string =>
  typeof value === 'string' && uuid.test(value);
const MAX_RECORD_LENGTH = 2 * 1024 * 1024;
const object = (value: unknown): value is Record<string, unknown> =>
  !!value && typeof value === 'object' && !Array.isArray(value);
const strings = (value: unknown): value is string[] =>
  Array.isArray(value) && value.every((item) => typeof item === 'string');
const only = (value: Record<string, unknown>, keys: string[]) =>
  Object.keys(value).every((key) => keys.includes(key));
const optionalText = (value: unknown) =>
  value === undefined || value === null || typeof value === 'string';
const revision = (value: unknown) =>
  value === null ||
  (Number.isInteger(value) &&
    (value as number) >= 0 &&
    (value as number) <= 2147483647);

const productAttributeValuePatchValid = (patch: unknown): boolean =>
  object(patch) &&
  only(patch, [
    'attributeId',
    'kind',
    'text',
    'integer',
    'decimal',
    'boolean',
    'date',
    'datetime',
    'optionId',
    'optionIds',
    'json'
  ]) &&
  typeof patch.attributeId === 'string' &&
  typeof patch.kind === 'string' &&
  ['text', 'decimal', 'date', 'datetime', 'optionId', 'json'].every((key) =>
    optionalText(patch[key])
  ) &&
  (patch.integer === undefined ||
    patch.integer === null ||
    Number.isSafeInteger(patch.integer)) &&
  (patch.boolean === undefined ||
    patch.boolean === null ||
    typeof patch.boolean === 'boolean') &&
  (patch.optionIds === undefined ||
    patch.optionIds === null ||
    strings(patch.optionIds));

const productAttributeValueBatchesValid = (value: unknown): boolean => {
  if (!Array.isArray(value)) return false;
  const locales = new Set<string>();
  return value.every((batch) => {
    if (
      !object(batch) ||
      !only(batch, ['locale', 'patches']) ||
      typeof batch.locale !== 'string' ||
      batch.locale.length === 0 ||
      batch.locale.length > 32 ||
      locales.has(batch.locale) ||
      !Array.isArray(batch.patches) ||
      !batch.patches.every(productAttributeValuePatchValid)
    )
      return false;
    locales.add(batch.locale);
    return true;
  });
};

/** Strictly validate a local projection; corrupt/foreign records are not silently discarded. */
export class ProductWriteJournal {
  readonly scope: ProductWriteScope;
  readonly resource: string;
  readonly intent: string;
  readonly resourceKind: CatalogJournalKind;
  private readonly driver: ProductJournalDriver;
  constructor(
    scope: ProductWriteScope,
    resource: string,
    intent: string,
    driver: ProductJournalDriver,
    resourceKind: CatalogJournalKind = 'product'
  ) {
    this.scope = Object.freeze({
      tenantId: scope.tenantId,
      actorId: scope.actorId
    });
    this.resource = resource;
    this.intent = intent;
    this.driver = driver;
    this.resourceKind = resourceKind;
    if (
      typeof scope.tenantId !== 'string' ||
      !scope.tenantId ||
      typeof scope.actorId !== 'string' ||
      !scope.actorId ||
      typeof resource !== 'string' ||
      !resource ||
      !isProductEditorIntent(intent)
    )
      throw new Error(PRODUCT_RECOVERY_UNAVAILABLE);
  }

  get storageKey(): string {
    return `${journalPrefix(this.resourceKind)}:${JSON.stringify([this.scope.tenantId, this.scope.actorId, this.resource, this.intent])}`;
  }

  private requestValid(
    operation: ProductWriteOperation,
    value: unknown
  ): boolean {
    if (
      !object(value) ||
      !object(value.scope) ||
      !only(value.scope, ['tenantId', 'actorId']) ||
      value.scope.tenantId !== this.scope.tenantId ||
      value.scope.actorId !== this.scope.actorId
    )
      return false;
    if (this.resourceKind === 'attribute_definition') {
      return (
        operation === 'definition' &&
        this.resource !== 'new' &&
        isAttributeDefinitionRequest(value) &&
        value.id === this.resource
      );
    }
    if (this.resourceKind === 'product_variant') {
      if (
        this.resource === 'new' ||
        value.id !== this.resource ||
        !isVariantId(value.id)
      )
        return false;
      if (operation === 'variant_update') {
        return (
          only(value, ['id', 'variantId', 'scope', 'input']) &&
          isVariantId(value.variantId) &&
          isVariantUpdateInput(value.input)
        );
      }
      if (operation === 'variant_delete') {
        return (
          only(value, ['id', 'variantId', 'expectedRevision', 'scope']) &&
          isVariantId(value.variantId) &&
          isVariantRevision(value.expectedRevision)
        );
      }
      return false;
    }
    if (operation === 'image_add') {
      const input = value.input;
      return (
        this.resource !== 'new' &&
        value.id === this.resource &&
        only(value, ['id', 'scope', 'input']) &&
        object(input) &&
        only(input, ['mediaId', 'position', 'altText', 'locale']) &&
        (input.position === undefined ||
          (Number.isInteger(input.position) &&
            (input.position as number) >= 0 &&
            (input.position as number) <= 2147483647)) &&
        typeof input.mediaId === 'string' &&
        uuid.test(input.mediaId) &&
        optionalText(input.altText) &&
        (input.altText === undefined ||
          input.altText === null ||
          (input.altText as string).length <= 2048) &&
        optionalText(input.locale) &&
        (input.locale === undefined ||
          input.locale === null ||
          ((input.locale as string).length > 0 &&
            (input.locale as string).length <= 32))
      );
    }
    if (operation === 'image_update') {
      const input = value.input;
      return (
        this.resource !== 'new' &&
        value.id === this.resource &&
        typeof value.imageId === 'string' &&
        uuid.test(value.imageId) &&
        only(value, ['id', 'imageId', 'scope', 'input']) &&
        object(input) &&
        only(input, ['position', 'altText', 'locale']) &&
        (input.position === undefined ||
          (Number.isInteger(input.position) &&
            (input.position as number) >= 0 &&
            (input.position as number) <= 2147483647)) &&
        optionalText(input.altText) &&
        (input.altText === undefined ||
          input.altText === null ||
          (input.altText as string).length <= 2048) &&
        optionalText(input.locale) &&
        (input.locale === undefined ||
          input.locale === null ||
          ((input.locale as string).length > 0 &&
            (input.locale as string).length <= 32)) &&
        (input.position !== undefined || input.altText !== undefined)
      );
    }
    if (operation === 'image_delete') {
      return (
        this.resource !== 'new' &&
        value.id === this.resource &&
        typeof value.imageId === 'string' &&
        uuid.test(value.imageId) &&
        only(value, ['id', 'imageId', 'scope'])
      );
    }
    if (operation === 'image_reorder') {
      return (
        this.resource !== 'new' &&
        value.id === this.resource &&
        only(value, ['id', 'imageIds', 'scope']) &&
        Array.isArray(value.imageIds) &&
        value.imageIds.length <= 256 &&
        value.imageIds.every(
          (imageId) => typeof imageId === 'string' && uuid.test(imageId)
        ) &&
        new Set(value.imageIds).size === value.imageIds.length
      );
    }
    if (
      operation === 'definition' ||
      operation === 'variant_update' ||
      operation === 'variant_delete'
    )
      return false;
    if (operation === 'variant') {
      return (
        this.resource !== 'new' &&
        value.id === this.resource &&
        only(value, ['id', 'scope', 'input', 'locale']) &&
        typeof value.locale === 'string' &&
        value.locale.length > 0 &&
        value.locale.length <= 32 &&
        isVariantCreateInput(value.input)
      );
    }
    if (operation === 'axes') {
      return (
        this.resource !== 'new' &&
        value.id === this.resource &&
        only(value, ['id', 'scope', 'input', 'locale']) &&
        typeof value.locale === 'string' &&
        value.locale.length > 0 &&
        value.locale.length <= 32 &&
        isAxesApplicationInput(value.input)
      );
    }
    if (operation !== 'save') {
      return (
        this.resource !== 'new' &&
        value.id === this.resource &&
        only(
          value,
          operation === 'status'
            ? ['id', 'scope', 'status', 'revision']
            : ['id', 'scope']
        ) &&
        (operation === 'delete' ||
          (['ACTIVE', 'DRAFT', 'ARCHIVED'].includes(value.status as string) &&
            revision(value.revision)))
      );
    }
    if (
      !only(value, [
        'scope',
        'id',
        'isNew',
        'translations',
        'vendor',
        'sellerId',
        'productType',
        'shippingProfileSlug',
        'primaryCategoryId',
        'tags',
        'brands',
        'status',
        'revision',
        'initialVariant',
        'variantAxes',
        'initialVariants',
        'attributeValueBatches',
        'activeLocale'
      ]) ||
      value.isNew !== (this.resource === 'new') ||
      (this.resource === 'new'
        ? value.id !== undefined
        : value.id !== this.resource) ||
      !strings(value.tags) ||
      typeof value.activeLocale !== 'string' ||
      !Array.isArray(value.translations) ||
      value.translations.length === 0 ||
      !productAttributeValueBatchesValid(value.attributeValueBatches)
    )
      return false;
    if (
      value.brands !== undefined &&
      (value.isNew ||
        !Array.isArray(value.brands) ||
        !value.brands.every(
          (brand) =>
            object(brand) &&
            only(brand, ['brandId', 'isPrimary', 'role', 'position']) &&
            typeof brand.brandId === 'string' &&
            typeof brand.isPrimary === 'boolean' &&
            typeof brand.role === 'string' &&
            typeof brand.position === 'number' &&
            Number.isInteger(brand.position) &&
            brand.position >= -2147483648 &&
            brand.position <= 2147483647
        ))
    )
      return false;
    if (
      ![
        'vendor',
        'sellerId',
        'productType',
        'shippingProfileSlug',
        'primaryCategoryId',
        'status'
      ].every((key) => optionalText(value[key])) ||
      (value.revision !== undefined && !revision(value.revision))
    )
      return false;
    if (
      !value.translations.every(
        (tr) =>
          object(tr) &&
          only(tr, [
            'locale',
            'title',
            'handle',
            'description',
            'metaTitle',
            'metaDescription'
          ]) &&
          typeof tr.locale === 'string' &&
          typeof tr.title === 'string' &&
          ['handle', 'description', 'metaTitle', 'metaDescription'].every(
            (key) => optionalText(tr[key])
          )
      )
    )
      return false;
    const scalarVariantValid = (
      variant: unknown,
      withAxes: boolean
    ): boolean => {
      if (
        !object(variant) ||
        !only(variant, [
          'sku',
          'barcode',
          'priceAmount',
          'currencyCode',
          'compareAtAmount',
          'inventoryQuantity',
          'inventoryPolicy',
          ...(withAxes ? ['axisValues'] : [])
        ]) ||
        ![
          'sku',
          'barcode',
          'priceAmount',
          'currencyCode',
          'inventoryPolicy'
        ].every((key) => typeof variant[key] === 'string') ||
        !optionalText(variant.compareAtAmount) ||
        !Number.isInteger(variant.inventoryQuantity) ||
        (variant.inventoryQuantity as number) < 0 ||
        (variant.inventoryQuantity as number) > 2147483647
      )
        return false;
      return (
        !withAxes ||
        (object(variant) &&
          Array.isArray(variant.axisValues) &&
          variant.axisValues.length <= 32 &&
          variant.axisValues.every(
            (value) =>
              object(value) &&
              only(value, ['attributeId', 'optionId']) &&
              typeof value.attributeId === 'string' &&
              typeof value.optionId === 'string'
          ))
      );
    };
    if (
      value.initialVariant !== undefined &&
      !scalarVariantValid(value.initialVariant, false)
    )
      return false;
    if (
      value.initialVariants !== undefined &&
      (!value.isNew ||
        value.initialVariant !== undefined ||
        !Array.isArray(value.initialVariants) ||
        value.initialVariants.length < 1 ||
        value.initialVariants.length > 128 ||
        !value.initialVariants.every((variant) =>
          scalarVariantValid(variant, true)
        ))
    )
      return false;
    if (
      value.variantAxes !== undefined &&
      (!value.isNew ||
        !Array.isArray(value.variantAxes) ||
        value.variantAxes.length > 32 ||
        !value.variantAxes.every(
          (axis) =>
            object(axis) &&
            only(axis, ['attributeId', 'position', 'allowedOptionIds']) &&
            typeof axis.attributeId === 'string' &&
            (axis.position === undefined ||
              axis.position === null ||
              (Number.isInteger(axis.position) &&
                (axis.position as number) >= 0 &&
                (axis.position as number) <= 2147483647)) &&
            strings(axis.allowedOptionIds) &&
            axis.allowedOptionIds.length >= 1 &&
            axis.allowedOptionIds.length <= 256
        ))
    )
      return false;
    return true;
  }

  /**
   * One-way in-memory migration for pending saves admitted by the previous
   * single-locale editor. The owner request remains equivalent after mapping
   * its patches into one explicit locale batch; the stored pending record is
   * not rewritten until its terminal acknowledgement.
   */
  private migrateLegacySaveAttributePatches(raw: unknown): unknown {
    if (
      this.resourceKind !== 'product' ||
      !object(raw) ||
      !object(raw.record) ||
      raw.record.phase !== 'pending' ||
      !object(raw.record.attempt) ||
      raw.record.attempt.operation !== 'save' ||
      !object(raw.record.attempt.request)
    )
      return raw;

    const oldRequest = raw.record.attempt.request;
    if (
      !Array.isArray(oldRequest.attributePatches) ||
      oldRequest.attributeValueBatches !== undefined
    )
      return raw;

    const request: Record<string, unknown> = {
      ...oldRequest,
      attributeValueBatches:
        oldRequest.attributePatches.length === 0
          ? []
          : [
              {
                locale: oldRequest.activeLocale,
                patches: oldRequest.attributePatches
              }
            ]
    };
    delete request.attributePatches;

    return {
      ...raw,
      record: {
        ...raw.record,
        attempt: {
          ...raw.record.attempt,
          request
        }
      }
    };
  }

  private validate(raw: unknown): ProductJournalRecord | null {
    if (
      !object(raw) ||
      !only(raw, ['scope', 'resource', 'intent', 'record']) ||
      !object(raw.scope) ||
      !only(raw.scope, ['tenantId', 'actorId']) ||
      raw.scope.tenantId !== this.scope.tenantId ||
      raw.scope.actorId !== this.scope.actorId ||
      raw.resource !== this.resource ||
      raw.intent !== this.intent ||
      (raw.record !== null && !object(raw.record))
    )
      throw new Error(PRODUCT_RECOVERY_UNAVAILABLE);
    const record = raw.record;
    const allowedOperations =
      this.resourceKind === 'product'
        ? [
            'save',
            'status',
            'delete',
            'axes',
            'variant',
            'image_add',
            'image_update',
            'image_delete',
            'image_reorder'
          ]
        : this.resourceKind === 'attribute_definition'
          ? ['definition']
          : ['variant_update', 'variant_delete'];
    // An explicit empty baseline differs from missing browser storage after reload.
    if (record === null) return null;
    if (record.phase === 'pending') {
      const attempt = record.attempt;
      if (
        only(record, ['phase', 'attempt']) &&
        object(attempt) &&
        only(attempt, ['operation', 'key', 'request']) &&
        allowedOperations.includes(attempt.operation as string) &&
        typeof attempt.key === 'string' &&
        uuid.test(attempt.key) &&
        this.requestValid(
          attempt.operation as ProductWriteOperation,
          attempt.request
        )
      )
        return record as ProductJournalRecord;
    } else if (
      record.phase === 'settled' &&
      only(
        record,
        retainsSettledRequest(record.operation)
          ? ['phase', 'operation', 'key', 'request', 'outcome']
          : ['phase', 'operation', 'key', 'outcome']
      ) &&
      allowedOperations.includes(record.operation as string) &&
      (this.resource !== 'new' || record.operation === 'save') &&
      typeof record.key === 'string' &&
      uuid.test(record.key) &&
      object(record.outcome) &&
      (!retainsSettledRequest(record.operation) ||
        this.requestValid(
          record.operation as ProductWriteOperation,
          (record as { request: unknown }).request
        ))
    ) {
      const outcome = record.outcome;
      if (
        outcome.status === 'rejected' &&
        only(
          outcome,
          record.operation === 'definition'
            ? ['status', 'code', 'message', 'definition']
            : ['status', 'code', 'message']
        ) &&
        typeof outcome.code === 'string' &&
        outcome.code.length > 0 &&
        (record.operation !== 'axes' ||
          isAxesDurableRefusalCode(outcome.code)) &&
        (record.operation !== 'variant' ||
          isVariantCreateRefusalCode(outcome.code)) &&
        ((record.operation !== 'variant_update' &&
          record.operation !== 'variant_delete') ||
          isVariantLifecycleRefusalCode(outcome.code)) &&
        (record.operation !== 'definition' ||
          (isAttributeDefinitionRefusalCode(outcome.code) &&
            (outcome.code === 'PRODUCT_VALIDATION'
              ? outcome.definition === undefined
              : isAttributeDefinitionResult(
                  outcome.definition,
                  (record.request as AttributeDefinitionWriteRequest).input
                ) &&
                !outcome.definition.applied &&
                outcome.definition.refusal !== null &&
                outcome.code ===
                  attributeDefinitionRefusalCode(
                    outcome.definition.refusal
                  )))) &&
        typeof outcome.message === 'string'
      )
        return record as ProductJournalRecord;
      if (
        outcome.status === 'confirmed' &&
        only(outcome, ['status', 'value']) &&
        object(outcome.value) &&
        only(
          outcome.value,
          record.operation === 'variant'
            ? ['id', 'revision', 'variantId']
            : record.operation === 'definition'
              ? ['id', 'revision', 'definition']
              : ['id', 'revision']
        ) &&
        (record.operation !== 'variant' ||
          isVariantId(outcome.value.variantId)) &&
        (record.operation !== 'definition' ||
          (isAttributeDefinitionResult(
            outcome.value.definition,
            (record.request as AttributeDefinitionWriteRequest).input
          ) &&
            outcome.value.definition.applied)) &&
        typeof outcome.value.id === 'string' &&
        outcome.value.id.length > 0 &&
        (this.resource === 'new'
          ? record.operation === 'save'
          : outcome.value.id === this.resource) &&
        (record.operation === 'delete' ||
        record.operation === 'axes' ||
        record.operation === 'variant' ||
        record.operation === 'definition' ||
        record.operation === 'variant_update' ||
        record.operation === 'variant_delete' ||
        isProductImageWriteOperation(record.operation)
          ? outcome.value.revision === null
          : outcome.value.revision !== null && revision(outcome.value.revision))
      )
        return record as ProductJournalRecord;
    }
    throw new Error(PRODUCT_RECOVERY_UNAVAILABLE);
  }

  read(): ProductJournalRecord | null {
    try {
      const text = this.driver.read();
      if (text === null) return null;
      if (text.length > MAX_RECORD_LENGTH)
        throw new Error(PRODUCT_RECOVERY_UNAVAILABLE);
      const raw = JSON.parse(text);
      return this.validate(this.migrateLegacySaveAttributePatches(raw));
    } catch {
      throw new Error(PRODUCT_RECOVERY_UNAVAILABLE);
    }
  }

  write(
    record: ProductJournalRecord,
    expected: ProductJournalRecord | null
  ): ProductJournalRecord {
    const projection = {
      scope: this.scope,
      resource: this.resource,
      intent: this.intent,
      record
    };
    // Validate before JSON as well: NaN/Infinity must not silently become null
    // (an explicit value-clear), nor may a serializer normalize foreign fields.
    this.validate(projection);
    const text = JSON.stringify(projection);
    if (text.length > MAX_RECORD_LENGTH)
      throw new Error(PRODUCT_RECOVERY_UNAVAILABLE);
    const canonical = this.validate(JSON.parse(text));
    if (!canonical || JSON.stringify(this.read()) !== JSON.stringify(expected))
      throw new Error(PRODUCT_RECOVERY_UNAVAILABLE);
    const transition =
      expected === null
        ? canonical.phase === 'pending'
        : expected.phase === 'pending' &&
          canonical.phase === 'settled' &&
          expected.attempt.operation === canonical.operation &&
          expected.attempt.key === canonical.key &&
          (!retainsSettledRequest(canonical.operation) ||
            JSON.stringify(expected.attempt.request) ===
              JSON.stringify((canonical as { request: unknown }).request));
    if (!transition) throw new Error(PRODUCT_RECOVERY_UNAVAILABLE);
    if (expected === null) this.driver.admitNew?.();
    this.driver.write(text);
    // Read-after-write detects an unsuccessful storage adapter before owner IO.
    if (this.driver.read() !== text)
      throw new Error(PRODUCT_RECOVERY_UNAVAILABLE);
    if (
      this.resourceKind !== 'attribute_definition' &&
      canonical.phase === 'settled' &&
      canonical.outcome.status === 'confirmed'
    ) {
      publishProductPeerWrite(this.scope, canonical.outcome.value.id);
    }
    return canonical;
  }

  exclusive<T>(work: () => Promise<T>): Promise<T> {
    return this.driver.exclusive(work);
  }
}

/**
 * Read existing editor intents without attaching their URL markers. Called only
 * under the common scope lock for new command admission; never for replay.
 */
export function pendingEditorWrites(
  scope: ProductWriteScope,
  resources: ReadonlySet<string>,
  exceptKey?: string
): boolean {
  const storage = window.localStorage;
  for (let i = 0; i < storage.length; i++) {
    const storageKey = storage.key(i);
    if (!storageKey || storageKey === exceptKey) continue;
    const kind = (['product', 'product_variant'] as const).find((kind) =>
      storageKey.startsWith(journalPrefix(kind) + ':')
    );
    if (!kind) continue;
    const parts: unknown = JSON.parse(
      storageKey.slice(journalPrefix(kind).length + 1)
    );
    if (!Array.isArray(parts) || parts.length !== 4)
      throw new Error(PRODUCT_RECOVERY_UNAVAILABLE);
    const [tenantId, actorId, resource, intent] = parts;
    if (
      tenantId !== scope.tenantId ||
      actorId !== scope.actorId ||
      !resources.has(resource)
    )
      continue;
    const detached = new ProductWriteJournal(
      scope,
      resource,
      intent,
      {
        read: () => {
          const raw = storage.getItem(storageKey);
          if (raw === null) throw new Error(PRODUCT_RECOVERY_UNAVAILABLE);
          return raw;
        },
        write: () => {
          throw new Error(PRODUCT_RECOVERY_UNAVAILABLE);
        },
        exclusive: async () => {
          throw new Error(PRODUCT_RECOVERY_UNAVAILABLE);
        }
      },
      kind
    );
    if (detached.read()?.phase === 'pending') return true;
  }
  return false;
}

/** No in-memory production fallback: durable admission and Web Locks are mandatory. */
export function browserProductWriteJournal(
  scope: ProductWriteScope,
  resource: string,
  newIntent = false
): ProductWriteJournal {
  return browserCatalogWriteJournal(scope, resource, newIntent, 'product');
}
export function browserAttributeDefinitionJournal(
  scope: ProductWriteScope,
  resource: string,
  newIntent = false,
  optionId?: string | null
): ProductWriteJournal {
  return browserCatalogWriteJournal(
    scope,
    resource,
    newIntent,
    'attribute_definition',
    optionId
  );
}
export function browserProductVariantWriteJournal(
  scope: ProductWriteScope,
  resource: string,
  newIntent = false
): ProductWriteJournal {
  return browserCatalogWriteJournal(
    scope,
    resource,
    newIntent,
    'product_variant'
  );
}
function attributeDocumentOption(
  url: URL,
  resource: string,
  expected?: string | null
): string | null {
  const attributes = url.searchParams.getAll('attribute_id');
  const options = url.searchParams.getAll('option_id');
  const option = options[0] ?? null;
  if (
    attributes.length !== 1 ||
    attributes[0] !== resource ||
    !isDefinitionId(resource) ||
    options.length > 1 ||
    (option !== null && !isDefinitionId(option)) ||
    (expected !== undefined && option !== expected)
  )
    throw new Error(PRODUCT_RECOVERY_UNAVAILABLE);
  return option;
}
function browserCatalogWriteJournal(
  scope: ProductWriteScope,
  resource: string,
  newIntent: boolean,
  kind: CatalogJournalKind,
  expectedOptionId?: string | null
): ProductWriteJournal {
  const queryKey = intentQuery(kind);
  if (!window.isSecureContext || !navigator.locks)
    throw new Error(PRODUCT_RECOVERY_UNAVAILABLE);
  const url = new URL(window.location.href);
  let documentOption =
    kind === 'attribute_definition'
      ? attributeDocumentOption(url, resource, expectedOptionId)
      : null;
  const verifySelection = () => {
    if (kind === 'attribute_definition')
      attributeDocumentOption(
        new URL(window.location.href),
        resource,
        documentOption
      );
  };
  const intents = url.searchParams.getAll(queryKey);
  if (intents.length > 1) throw new Error(PRODUCT_RECOVERY_UNAVAILABLE);
  let intent: string | null = intents[0] ?? null;
  if (intent !== null && !uuid.test(intent))
    throw new Error(PRODUCT_RECOVERY_UNAVAILABLE);
  const storage = window.localStorage;
  const storageKey = (intent: string) =>
    `${journalPrefix(kind)}:${JSON.stringify([scope.tenantId, scope.actorId, resource, intent])}`;
  const journal = (intent: string) => {
    const key = storageKey(intent);
    const verifyDocument = () => {
      verifySelection();
      const current = new URL(window.location.href);
      const markers = current.searchParams.getAll(queryKey);
      if (
        current.pathname !== url.pathname ||
        markers.length !== 1 ||
        markers[0] !== intent
      )
        throw new Error(PRODUCT_RECOVERY_UNAVAILABLE);
    };
    return new ProductWriteJournal(
      scope,
      resource,
      intent,
      {
        read: () => {
          verifySelection();
          const raw = storage.getItem(key);
          if (raw === null) throw new Error(PRODUCT_RECOVERY_UNAVAILABLE);
          return raw;
        },
        write: (value) => {
          verifyDocument();
          storage.setItem(key, value);
        },
        admitNew: () => {
          if (kind === 'attribute_definition') return;
          verifyDocument();
          if (
            catalogBlocksProduct(scope, resource, storage) ||
            pendingEditorWrites(scope, new Set([resource]), key)
          )
            throw new Error(PRODUCT_RECOVERY_UNAVAILABLE);
        },
        exclusive: async (work) => {
          const guarded = async () => {
            verifyDocument();
            return work();
          };
          if (kind !== 'attribute_definition')
            return withProductWriteLock(scope, guarded);
          return navigator.locks.request(
            key,
            { mode: 'exclusive', ifAvailable: true },
            async (lock) => {
              if (!lock) throw new Error(PRODUCT_RECOVERY_UNAVAILABLE);
              return guarded();
            }
          );
        }
      },
      kind
    );
  };
  if (newIntent) {
    // Rotation itself requires durable terminal proof, not merely a caller's boolean.
    if (!intent) throw new Error(PRODUCT_RECOVERY_UNAVAILABLE);
    const previous = journal(intent).read();
    if (previous?.phase !== 'settled')
      throw new Error(PRODUCT_RECOVERY_UNAVAILABLE);
    if (kind === 'attribute_definition') {
      if (previous.operation !== 'definition')
        throw new Error(PRODUCT_RECOVERY_UNAVAILABLE);
      // Ready has no body: publish its original target before committing a new baseline.
      // A failed full navigation/reload must not reinterpret the old URL as another option.
      documentOption = previous.request.input.optionId;
      url.searchParams.set('attribute_id', previous.request.id);
      if (documentOption === null) url.searchParams.delete('option_id');
      else url.searchParams.set('option_id', documentOption);
      window.history.replaceState(window.history.state, '', url);
      verifySelection();
    }
    intent = null;
  }
  if (!intent) {
    intent = crypto.randomUUID();
    // Validate scope before touching storage. Initialize/read back before the URL is attached;
    // no owner write can occur if either storage or the host history annotation fails.
    const initialized = journal(intent);
    const key = storageKey(intent);
    try {
      if (storage.getItem(key) !== null)
        throw new Error(PRODUCT_RECOVERY_UNAVAILABLE);
      const baseline = JSON.stringify({
        scope: { tenantId: scope.tenantId, actorId: scope.actorId },
        resource,
        intent,
        record: null
      });
      storage.setItem(key, baseline);
      if (storage.getItem(key) !== baseline)
        throw new Error(PRODUCT_RECOVERY_UNAVAILABLE);
    } catch (error) {
      if (
        error instanceof Error &&
        error.message === PRODUCT_RECOVERY_UNAVAILABLE
      ) {
        throw error;
      }
      throw new Error(PRODUCT_RECOVERY_UNAVAILABLE);
    }
    initialized.read();
    url.searchParams.set(queryKey, intent);
    window.history.replaceState(window.history.state, '', url);
    const attached = new URL(window.location.href).searchParams.getAll(
      queryKey
    );
    if (attached.length !== 1 || attached[0] !== intent)
      throw new Error(PRODUCT_RECOVERY_UNAVAILABLE);
  }
  const result = journal(intent);
  result.read(); // Existing pending/terminal records retain their original envelope and hash.
  return result;
}
