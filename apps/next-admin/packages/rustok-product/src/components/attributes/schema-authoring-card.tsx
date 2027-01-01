/*
 * Copyright (c) 2026 RusTokRs.
 *
 * This file is part of RusTok.
 * Licensed under the Business Source License 1.1 with RusTok Additional Use Grant.
 * See the LICENSE file in the project root for full license terms.
 */

'use client';

import * as React from 'react';
import {
  buildAxisPolicyPatch,
  effectiveAxisPolicyLabel,
  isAxisAttribute
} from '../../schema-policy';
import {
  Select,
  SelectContent,
  SelectItem,
  SelectTrigger,
  SelectValue
} from '@/shared/ui/shadcn/select';
import { DataTableStatic } from '@/widgets/data-table/data-table-static';
import {
  Card,
  CardContent,
  CardDescription,
  CardHeader,
  CardTitle
} from '@/shared/ui/shadcn/card';
import { Button } from '@/shared/ui/shadcn/button';
import { Input } from '@/shared/ui/shadcn/input';
import { SearchableSelect } from '../shared/searchable-select';
import { SearchableCategorySelect } from '../categories/searchable-category-select';
import { Label } from '@/shared/ui/shadcn/label';
import { Loader2 } from 'lucide-react';
import { toast } from '@/shared/ui/toast/store';
import type {
  ProductEffectiveForm,
  ProductEffectiveFormAttribute,
  BindCategoryAttributePayload,
  BindSchemaAttributePayload,
  CatalogCategorySummary,
  CreateCategoryAttributeGroupPayload,
  CreateProductAttributeSchemaGroupPayload,
  ProductAttributeSchemaSummary,
  ProductAttributeSummary,
  SetCategorySchemaModePayload
} from '../../api/types';

interface SchemaAuthoringCardProps {
  locale: string;
  fetchEffectiveForm: (
    categoryId: string,
    locale: string
  ) => Promise<ProductEffectiveForm | null>;
  categories: CatalogCategorySummary[];
  schemas: ProductAttributeSchemaSummary[];
  attributes: ProductAttributeSummary[];
  onSetSchemaMode: (payload: SetCategorySchemaModePayload) => Promise<void>;
  onCreateSchemaGroup: (
    payload: CreateProductAttributeSchemaGroupPayload
  ) => Promise<void>;
  onCreateCategoryGroup: (
    payload: CreateCategoryAttributeGroupPayload
  ) => Promise<void>;
  onBindSchemaAttribute: (payload: BindSchemaAttributePayload) => Promise<void>;
  onBindCategoryAttribute: (
    payload: BindCategoryAttributePayload
  ) => Promise<void>;
}

const selectClassName =
  'border-input bg-background ring-offset-background focus-visible:ring-ring h-9 w-full rounded-md border px-3 py-1 text-sm focus-visible:ring-1 focus-visible:outline-none disabled:opacity-50';

/**
 * Category-schema authoring surface.
 *
 * The five owner commands behind this card (schema mode, schema groups,
 * category groups, schema attribute bindings, category attribute bindings) were
 * previously reachable only through raw GraphQL. Every section reports the
 * owner result instead of discarding it, and schema mode/group edits reuse the
 * owner-provided enums (`inherit`, `use_schema`, `clone_from_category`,
 * `custom`, and `addition`/`override`/`removal`).
 */
export function SchemaAuthoringCard({
  locale,
  fetchEffectiveForm,
  categories,
  schemas,
  attributes,
  onSetSchemaMode,
  onCreateSchemaGroup,
  onCreateCategoryGroup,
  onBindSchemaAttribute,
  onBindCategoryAttribute
}: SchemaAuthoringCardProps) {
  const [pending, setPending] = React.useState<string | null>(null);
  const [previewCategory, setPreviewCategory] = React.useState('');
  const [preview, setPreview] = React.useState<ProductEffectiveForm | null>(
    null
  );
  const [previewError, setPreviewError] = React.useState<string | null>(null);
  const [previewLoading, setPreviewLoading] = React.useState(false);
  const [previewRefresh, setPreviewRefresh] = React.useState(0);
  React.useEffect(() => {
    let cancelled = false;
    setPreview(null);
    setPreviewError(null);
    if (!previewCategory) {
      setPreviewLoading(false);
      return;
    }
    setPreviewLoading(true);
    void fetchEffectiveForm(previewCategory, locale)
      .then((form) => {
        if (!cancelled) {
          setPreview(form);
          setPreviewLoading(false);
        }
      })
      .catch((error: unknown) => {
        if (!cancelled) {
          setPreviewError(
            error instanceof Error
              ? error.message
              : 'Effective policy could not be loaded.'
          );
          setPreviewLoading(false);
        }
      });
    return () => {
      cancelled = true;
    };
  }, [previewCategory, locale, previewRefresh, fetchEffectiveForm]);

  // 1. Category schema mode
  const [modeCategory, setModeCategory] = React.useState('');
  const [mode, setMode] = React.useState('inherit');
  const [modeSchema, setModeSchema] = React.useState('');
  const [modeCloneFrom, setModeCloneFrom] = React.useState('');

  // 2. Schema group
  const [groupSchema, setGroupSchema] = React.useState('');
  const [groupCode, setGroupCode] = React.useState('');
  const [groupLabel, setGroupLabel] = React.useState('');
  const [groupPosition, setGroupPosition] = React.useState('0');

  // 3. Schema attribute binding
  const [bindSchema, setBindSchema] = React.useState('');
  const [bindSchemaAttribute, setBindSchemaAttribute] = React.useState('');
  const [bindSchemaGroup, setBindSchemaGroup] = React.useState('');
  const [bindSchemaRequired, setBindSchemaRequired] = React.useState(false);
  const [bindSchemaDisabled, setBindSchemaDisabled] = React.useState(false);
  const [bindSchemaPosition, setBindSchemaPosition] = React.useState('0');
  const [bindSchemaAxisPolicy, setBindSchemaAxisPolicy] =
    React.useState('keep');
  const [bindSchemaDefaultAxis, setBindSchemaDefaultAxis] =
    React.useState('keep');

  // 4. Category group
  const [categoryGroupCategory, setCategoryGroupCategory] = React.useState('');
  const [categoryGroupCode, setCategoryGroupCode] = React.useState('');
  const [categoryGroupLabel, setCategoryGroupLabel] = React.useState('');
  const [categoryGroupPosition, setCategoryGroupPosition] = React.useState('0');

  // 5. Category attribute binding
  const [bindCategory, setBindCategory] = React.useState('');
  const [bindCategoryAttribute, setBindCategoryAttribute] = React.useState('');
  const [bindCategoryGroup, setBindCategoryGroup] = React.useState('');
  const [bindCategoryKind, setBindCategoryKind] = React.useState('addition');
  const [bindCategoryDisabled, setBindCategoryDisabled] = React.useState(false);
  const [bindCategoryPosition, setBindCategoryPosition] = React.useState('0');
  const [bindCategoryAxisPolicy, setBindCategoryAxisPolicy] =
    React.useState('keep');
  const [bindCategoryDefaultAxis, setBindCategoryDefaultAxis] =
    React.useState('keep');

  const run = async (
    key: string,
    action: () => Promise<void>,
    success: string
  ) => {
    setPending(key);
    try {
      await action();
      toast.success(success);
      setPreviewRefresh((value) => value + 1);
    } catch (error) {
      toast.error(
        error instanceof Error ? error.message : 'Schema authoring failed'
      );
    } finally {
      setPending(null);
    }
  };

  // Fail closed: a position that does not parse is an operator error, never a
  // silent 0 that would reorder the group to the front.
  const parsePosition = (raw: string): number | null => {
    const parsed = Number.parseInt(raw, 10);
    return Number.isInteger(parsed) ? parsed : null;
  };

  return (
    <Card>
      <CardHeader className='pb-3'>
        <CardTitle className='text-base'>Category Schema Authoring</CardTitle>
        <CardDescription>
          Schema mode, attribute groups and attribute bindings for categories
          and schema templates. Owner rejections surface as errors instead of
          silent no-ops.
        </CardDescription>
      </CardHeader>
      <CardContent className='space-y-6'>
        <section className='space-y-3 rounded-lg border p-4'>
          <h3 className='text-sm font-semibold'>
            Effective variant axis policies
          </h3>
          <p className='text-muted-foreground text-xs'>
            Category overrides take priority over reusable schemas. Changing a
            policy is refused if it would invalidate an existing product.
          </p>
          <Select value={previewCategory} onValueChange={setPreviewCategory}>
            <SelectTrigger aria-label='Preview category'>
              <SelectValue placeholder='Select a structural category' />
            </SelectTrigger>
            <SelectContent>
              {categories
                .filter((category) => category.kind === 'structural')
                .map((category) => (
                  <SelectItem key={category.id} value={category.id}>
                    {category.name}
                  </SelectItem>
                ))}
            </SelectContent>
          </Select>
          {previewError ? (
            <p role='alert' className='text-destructive text-sm'>
              {previewError}
            </p>
          ) : null}
          {preview ? (
            <DataTableStatic<ProductEffectiveFormAttribute>
              rows={preview.attributes}
              getRowKey={(attribute) => attribute.attributeId}
              columns={[
                {
                  id: 'label',
                  header: 'Attribute',
                  cell: (attribute) => attribute.label
                },
                {
                  id: 'scope',
                  header: 'Type / scope',
                  cell: (attribute) =>
                    `${attribute.valueType} / ${attribute.scope}`
                },
                {
                  id: 'policy',
                  header: 'Effective rule / source',
                  cell: effectiveAxisPolicyLabel
                }
              ]}
            />
          ) : previewLoading ? (
            <p role='status'>Loading effective policies…</p>
          ) : previewCategory && !previewError ? (
            <p>No effective form is available for this category.</p>
          ) : null}
        </section>

        <section className='space-y-3 rounded-lg border p-4'>
          <h3 className='text-sm font-semibold'>Category schema mode</h3>
          <div className='grid gap-3 md:grid-cols-2 xl:grid-cols-4'>
            <div className='grid gap-1.5'>
              <Label htmlFor='schema-mode-category'>Category</Label>
              <SearchableCategorySelect
                id='schema-mode-category'
                options={categories.map((category) => ({
                  id: category.id,
                  label: category.name
                }))}
                value={modeCategory}
                emptyValue=''
                emptyLabel='Select a category'
                searchPlaceholder='Search categories...'
                onChange={setModeCategory}
              />
            </div>
            <div className='grid gap-1.5'>
              <Label htmlFor='schema-mode-mode'>Mode</Label>
              <select
                id='schema-mode-mode'
                className={selectClassName}
                value={mode}
                onChange={(event) => setMode(event.target.value)}
              >
                <option value='inherit'>inherit</option>
                <option value='use_schema'>use_schema</option>
                <option value='clone_from_category'>clone_from_category</option>
                <option value='custom'>custom</option>
              </select>
            </div>
            <div className='grid gap-1.5'>
              <Label htmlFor='schema-mode-schema'>Schema (use_schema)</Label>
              <SearchableSelect
                id='schema-mode-schema'
                options={schemas.map((schema) => ({
                  value: schema.id,
                  label: schema.name
                }))}
                value={modeSchema}
                emptyValue=''
                emptyLabel='No schema'
                searchPlaceholder='Search schemas...'
                disabled={mode !== 'use_schema'}
                onChange={setModeSchema}
              />
            </div>
            <div className='grid gap-1.5'>
              <Label htmlFor='schema-mode-clone'>Clone from category</Label>
              <SearchableCategorySelect
                id='schema-mode-clone'
                options={categories.map((category) => ({
                  id: category.id,
                  label: category.name
                }))}
                value={modeCloneFrom}
                emptyValue=''
                emptyLabel='No source category'
                searchPlaceholder='Search categories...'
                disabled={mode !== 'clone_from_category'}
                onChange={setModeCloneFrom}
              />
            </div>
          </div>
          <Button
            type='button'
            size='sm'
            disabled={pending !== null}
            onClick={() => {
              if (!modeCategory) {
                toast.error('Select a category');
                return;
              }
              void run(
                'mode',
                () =>
                  onSetSchemaMode({
                    categoryId: modeCategory,
                    mode,
                    schemaId: mode === 'use_schema' ? modeSchema || null : null,
                    cloneFromCategoryId:
                      mode === 'clone_from_category'
                        ? modeCloneFrom || null
                        : null
                  }),
                'Category schema mode updated'
              );
            }}
          >
            {pending === 'mode' ? (
              <Loader2 className='mr-2 h-4 w-4 animate-spin' />
            ) : null}
            Apply mode
          </Button>
        </section>

        <section className='space-y-3 rounded-lg border p-4'>
          <h3 className='text-sm font-semibold'>Schema attribute group</h3>
          <div className='grid gap-3 md:grid-cols-2 xl:grid-cols-4'>
            <div className='grid gap-1.5'>
              <Label htmlFor='schema-group-schema'>Schema</Label>
              <SearchableSelect
                id='schema-group-schema'
                options={schemas.map((schema) => ({
                  value: schema.id,
                  label: schema.name
                }))}
                value={groupSchema}
                emptyValue=''
                emptyLabel='Select a schema'
                searchPlaceholder='Search schemas...'
                onChange={setGroupSchema}
              />
            </div>
            <div className='grid gap-1.5'>
              <Label htmlFor='schema-group-code'>Group code</Label>
              <Input
                id='schema-group-code'
                value={groupCode}
                placeholder='specs'
                onChange={(event) => setGroupCode(event.target.value)}
              />
            </div>
            <div className='grid gap-1.5'>
              <Label htmlFor='schema-group-label'>Group label</Label>
              <Input
                id='schema-group-label'
                value={groupLabel}
                placeholder='Specs'
                onChange={(event) => setGroupLabel(event.target.value)}
              />
            </div>
            <div className='grid gap-1.5'>
              <Label htmlFor='schema-group-position'>Position</Label>
              <Input
                id='schema-group-position'
                type='number'
                value={groupPosition}
                onChange={(event) => setGroupPosition(event.target.value)}
              />
            </div>
          </div>
          <Button
            type='button'
            size='sm'
            disabled={pending !== null}
            onClick={() => {
              if (!groupSchema || !groupCode.trim()) {
                toast.error('Select a schema and provide the group code');
                return;
              }
              const position = parsePosition(groupPosition);
              if (position === null) {
                toast.error('Position must be a whole number');
                return;
              }
              void run(
                'schema-group',
                () =>
                  onCreateSchemaGroup({
                    schemaId: groupSchema,
                    code: groupCode,
                    label: groupLabel.trim() || groupCode,
                    position
                  }),
                'Schema attribute group created'
              );
            }}
          >
            {pending === 'schema-group' ? (
              <Loader2 className='mr-2 h-4 w-4 animate-spin' />
            ) : null}
            Create schema group
          </Button>
        </section>

        <section className='space-y-3 rounded-lg border p-4'>
          <h3 className='text-sm font-semibold'>Schema attribute binding</h3>
          <div className='grid gap-3 md:grid-cols-2 xl:grid-cols-4'>
            <div className='grid gap-1.5'>
              <Label htmlFor='schema-bind-schema'>Schema</Label>
              <SearchableSelect
                id='schema-bind-schema'
                options={schemas.map((schema) => ({
                  value: schema.id,
                  label: schema.name
                }))}
                value={bindSchema}
                emptyValue=''
                emptyLabel='Select a schema'
                searchPlaceholder='Search schemas...'
                onChange={setBindSchema}
              />
            </div>
            <div className='grid gap-1.5'>
              <Label htmlFor='schema-bind-attribute'>Attribute</Label>
              <SearchableSelect
                id='schema-bind-attribute'
                options={attributes.map((attribute) => ({
                  value: attribute.id,
                  label: attribute.label
                }))}
                value={bindSchemaAttribute}
                emptyValue=''
                emptyLabel='Select an attribute'
                searchPlaceholder='Search attributes...'
                onChange={setBindSchemaAttribute}
              />
            </div>
            <div className='grid gap-1.5'>
              <Label htmlFor='schema-bind-group'>Group code (optional)</Label>
              <Input
                id='schema-bind-group'
                value={bindSchemaGroup}
                placeholder='specs'
                onChange={(event) => setBindSchemaGroup(event.target.value)}
              />
            </div>
            <div className='grid gap-1.5'>
              <Label htmlFor='schema-bind-position'>Position</Label>
              <Input
                id='schema-bind-position'
                type='number'
                value={bindSchemaPosition}
                onChange={(event) => setBindSchemaPosition(event.target.value)}
              />
            </div>
          </div>
          <div className='flex flex-wrap items-center gap-4 text-sm'>
            <label className='flex items-center gap-2'>
              <input
                type='checkbox'
                checked={bindSchemaRequired}
                onChange={(event) =>
                  setBindSchemaRequired(event.target.checked)
                }
              />
              Required
            </label>
            <label className='flex items-center gap-2'>
              <input
                type='checkbox'
                checked={bindSchemaDisabled}
                onChange={(event) =>
                  setBindSchemaDisabled(event.target.checked)
                }
              />
              Disabled
            </label>
          </div>
          <AxisPolicyFields
            id='schema-axis-policy'
            eligible={isAxisAttribute(
              attributes.find(
                (attribute) => attribute.id === bindSchemaAttribute
              ) ?? { valueType: '', scope: '' }
            )}
            policy={bindSchemaAxisPolicy}
            onPolicyChange={setBindSchemaAxisPolicy}
            defaultAxis={bindSchemaDefaultAxis}
            onDefaultAxisChange={setBindSchemaDefaultAxis}
            disabled={pending !== null}
          />
          <Button
            type='button'
            size='sm'
            disabled={pending !== null}
            onClick={() => {
              if (!bindSchema || !bindSchemaAttribute) {
                toast.error('Select a schema and an attribute');
                return;
              }
              const position = parsePosition(bindSchemaPosition);
              if (position === null) {
                toast.error('Position must be a whole number');
                return;
              }
              void run(
                'schema-bind',
                () =>
                  onBindSchemaAttribute({
                    schemaId: bindSchema,
                    attributeId: bindSchemaAttribute,
                    ...buildAxisPolicyPatch(
                      bindSchemaAxisPolicy,
                      bindSchemaDefaultAxis
                    ),
                    groupCode: bindSchemaGroup.trim() || null,
                    isRequired: bindSchemaRequired,
                    isDisabled: bindSchemaDisabled,
                    position
                  }),
                'Attribute bound to schema'
              );
            }}
          >
            {pending === 'schema-bind' ? (
              <Loader2 className='mr-2 h-4 w-4 animate-spin' />
            ) : null}
            Bind attribute to schema
          </Button>
        </section>

        <section className='space-y-3 rounded-lg border p-4'>
          <h3 className='text-sm font-semibold'>Category attribute group</h3>
          <div className='grid gap-3 md:grid-cols-2 xl:grid-cols-4'>
            <div className='grid gap-1.5'>
              <Label htmlFor='category-group-category'>Category</Label>
              <SearchableCategorySelect
                id='category-group-category'
                options={categories.map((category) => ({
                  id: category.id,
                  label: category.name
                }))}
                value={categoryGroupCategory}
                emptyValue=''
                emptyLabel='Select a category'
                searchPlaceholder='Search categories...'
                onChange={setCategoryGroupCategory}
              />
            </div>
            <div className='grid gap-1.5'>
              <Label htmlFor='category-group-code'>Group code</Label>
              <Input
                id='category-group-code'
                value={categoryGroupCode}
                placeholder='details'
                onChange={(event) => setCategoryGroupCode(event.target.value)}
              />
            </div>
            <div className='grid gap-1.5'>
              <Label htmlFor='category-group-label'>Group label</Label>
              <Input
                id='category-group-label'
                value={categoryGroupLabel}
                placeholder='Details'
                onChange={(event) => setCategoryGroupLabel(event.target.value)}
              />
            </div>
            <div className='grid gap-1.5'>
              <Label htmlFor='category-group-position'>Position</Label>
              <Input
                id='category-group-position'
                type='number'
                value={categoryGroupPosition}
                onChange={(event) =>
                  setCategoryGroupPosition(event.target.value)
                }
              />
            </div>
          </div>
          <Button
            type='button'
            size='sm'
            disabled={pending !== null}
            onClick={() => {
              if (!categoryGroupCategory || !categoryGroupCode.trim()) {
                toast.error('Select a category and provide the group code');
                return;
              }
              const position = parsePosition(categoryGroupPosition);
              if (position === null) {
                toast.error('Position must be a whole number');
                return;
              }
              void run(
                'category-group',
                () =>
                  onCreateCategoryGroup({
                    categoryId: categoryGroupCategory,
                    code: categoryGroupCode,
                    label: categoryGroupLabel.trim() || categoryGroupCode,
                    position
                  }),
                'Category attribute group created'
              );
            }}
          >
            {pending === 'category-group' ? (
              <Loader2 className='mr-2 h-4 w-4 animate-spin' />
            ) : null}
            Create category group
          </Button>
        </section>

        <section className='space-y-3 rounded-lg border p-4'>
          <h3 className='text-sm font-semibold'>Category attribute binding</h3>
          <div className='grid gap-3 md:grid-cols-2 xl:grid-cols-4'>
            <div className='grid gap-1.5'>
              <Label htmlFor='category-bind-category'>Category</Label>
              <SearchableCategorySelect
                id='category-bind-category'
                options={categories.map((category) => ({
                  id: category.id,
                  label: category.name
                }))}
                value={bindCategory}
                emptyValue=''
                emptyLabel='Select a category'
                searchPlaceholder='Search categories...'
                onChange={setBindCategory}
              />
            </div>
            <div className='grid gap-1.5'>
              <Label htmlFor='category-bind-attribute'>Attribute</Label>
              <SearchableSelect
                id='category-bind-attribute'
                options={attributes.map((attribute) => ({
                  value: attribute.id,
                  label: attribute.label
                }))}
                value={bindCategoryAttribute}
                emptyValue=''
                emptyLabel='Select an attribute'
                searchPlaceholder='Search attributes...'
                onChange={setBindCategoryAttribute}
              />
            </div>
            <div className='grid gap-1.5'>
              <Label htmlFor='category-bind-group'>Group code (optional)</Label>
              <Input
                id='category-bind-group'
                value={bindCategoryGroup}
                placeholder='details'
                onChange={(event) => setBindCategoryGroup(event.target.value)}
              />
            </div>
            <div className='grid gap-1.5'>
              <Label htmlFor='category-bind-kind'>Binding kind</Label>
              <select
                id='category-bind-kind'
                className={selectClassName}
                value={bindCategoryKind}
                onChange={(event) => setBindCategoryKind(event.target.value)}
              >
                <option value='addition'>addition</option>
                <option value='override'>override</option>
                <option value='removal'>removal</option>
              </select>
            </div>
          </div>
          <div className='grid gap-3 md:grid-cols-2 xl:grid-cols-4'>
            <div className='grid gap-1.5'>
              <Label htmlFor='category-bind-position'>Position</Label>
              <Input
                id='category-bind-position'
                type='number'
                value={bindCategoryPosition}
                onChange={(event) =>
                  setBindCategoryPosition(event.target.value)
                }
              />
            </div>
            <label className='flex items-end gap-2 text-sm'>
              <input
                type='checkbox'
                checked={bindCategoryDisabled}
                onChange={(event) =>
                  setBindCategoryDisabled(event.target.checked)
                }
              />
              Disabled
            </label>
          </div>
          <AxisPolicyFields
            id='category-axis-policy'
            eligible={isAxisAttribute(
              attributes.find(
                (attribute) => attribute.id === bindCategoryAttribute
              ) ?? { valueType: '', scope: '' }
            )}
            policy={bindCategoryAxisPolicy}
            onPolicyChange={setBindCategoryAxisPolicy}
            defaultAxis={bindCategoryDefaultAxis}
            onDefaultAxisChange={setBindCategoryDefaultAxis}
            disabled={pending !== null}
          />
          <Button
            type='button'
            size='sm'
            disabled={pending !== null}
            onClick={() => {
              if (!bindCategory || !bindCategoryAttribute) {
                toast.error('Select a category and an attribute');
                return;
              }
              const position = parsePosition(bindCategoryPosition);
              if (position === null) {
                toast.error('Position must be a whole number');
                return;
              }
              void run(
                'category-bind',
                () =>
                  onBindCategoryAttribute({
                    categoryId: bindCategory,
                    attributeId: bindCategoryAttribute,
                    ...buildAxisPolicyPatch(
                      bindCategoryAxisPolicy,
                      bindCategoryDefaultAxis
                    ),
                    groupCode: bindCategoryGroup.trim() || null,
                    bindingKind: bindCategoryKind,
                    isDisabled: bindCategoryDisabled,
                    position
                  }),
                'Attribute bound to category'
              );
            }}
          >
            {pending === 'category-bind' ? (
              <Loader2 className='mr-2 h-4 w-4 animate-spin' />
            ) : null}
            Bind attribute to category
          </Button>
        </section>
      </CardContent>
    </Card>
  );
}

function AxisPolicyFields({
  id,
  eligible,
  policy,
  onPolicyChange,
  defaultAxis,
  onDefaultAxisChange,
  disabled
}: {
  id: string;
  eligible: boolean;
  policy: string;
  onPolicyChange: (value: string) => void;
  defaultAxis: string;
  onDefaultAxisChange: (value: string) => void;
  disabled: boolean;
}) {
  return (
    <div className='grid gap-3 md:grid-cols-2'>
      <div className='grid gap-1.5'>
        <Label htmlFor={id}>Variant axis policy</Label>
        <Select
          value={policy}
          onValueChange={onPolicyChange}
          disabled={disabled}
        >
          <SelectTrigger id={id}>
            <SelectValue />
          </SelectTrigger>
          <SelectContent>
            <SelectItem value='keep'>
              Keep existing (new binding: forbidden)
            </SelectItem>
            <SelectItem value='forbidden'>Forbidden</SelectItem>
            <SelectItem value='allowed' disabled={!eligible}>
              Allowed
            </SelectItem>
            <SelectItem value='required' disabled={!eligible}>
              Required
            </SelectItem>
          </SelectContent>
        </Select>
      </div>
      <div className='grid gap-1.5'>
        <Label htmlFor={`${id}-default`}>Default axis hint</Label>
        <Select
          value={defaultAxis}
          onValueChange={onDefaultAxisChange}
          disabled={disabled}
        >
          <SelectTrigger id={`${id}-default`}>
            <SelectValue />
          </SelectTrigger>
          <SelectContent>
            <SelectItem value='keep'>
              Keep existing (new binding: no)
            </SelectItem>
            <SelectItem value='false'>No</SelectItem>
            <SelectItem
              value='true'
              disabled={!eligible || policy === 'forbidden'}
            >
              Yes
            </SelectItem>
          </SelectContent>
        </Select>
      </div>
    </div>
  );
}
