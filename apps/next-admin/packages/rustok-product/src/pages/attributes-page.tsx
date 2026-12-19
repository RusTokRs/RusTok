'use client';

import * as React from 'react';
import { useTranslations } from '@rustok/next-fluent/client';
import { useAdminQuery } from '@/shared/hooks/use-admin-query';
import { useDashboardSessionScope } from '@/shared/hooks/use-dashboard-session-scope';
import {
  Card,
  CardContent,
  CardHeader,
  CardTitle,
  CardDescription
} from '@/shared/ui/shadcn/card';
import {
  bindSchemaAttribute,
  createProductAttribute,
  createProductAttributeOption,
  createProductAttributeSchema,
  createProductAttributeSchemaGroup,
  listProductAttributes,
  listProductAttributeSchemas
} from '../api/attributes';
import {
  bindCategoryAttribute,
  createCategoryAttributeGroup,
  getCategoryEffectiveForm,
  listCatalogCategories,
  setCatalogCategorySchemaMode
} from '../api/categories';
import {
  readAttributeLifecycle,
  updateAttributeDefinition
} from '../api/attribute-lifecycle';
import type { ProductWriteScope } from '../write-attempt';
import { AttributeLifecycleCard } from '../components/attributes/attribute-lifecycle-card';
import { AttributesTable } from '../components/attributes/attributes-table';
import { AttributeCreateDialog } from '../components/attributes/attribute-create-dialog';
import { AttributeSchemasCard } from '../components/attributes/attribute-schemas-card';
import { SchemaAuthoringCard } from '../components/attributes/schema-authoring-card';

interface AttributesPageProps {
  attributeId: string | null;
  optionId: string | null;
  invalidSelection: boolean;
  locale: string;
}

type Session = NonNullable<
  ReturnType<typeof useDashboardSessionScope>['graphqlScope']
> & {
  actorId: string;
};

export function AttributesPage(props: AttributesPageProps) {
  const { graphqlScope, scope, loading } = useDashboardSessionScope();
  if (loading) return <p role='status'>Loading attributes…</p>;
  if (!graphqlScope || !scope)
    return <p role='alert'>Sign in to manage attributes.</p>;
  return (
    <AttributeWorkspace
      key={scope.key}
      session={{ ...graphqlScope, actorId: scope.actorId }}
      {...props}
    />
  );
}

function AttributeWorkspace({
  session,
  attributeId,
  optionId,
  invalidSelection,
  locale
}: AttributesPageProps & {
  session: Session;
}) {
  const t = useTranslations('product');
  const opts = React.useMemo(() => ({ ...session, locale }), [session, locale]);
  const load = React.useCallback(
    () =>
      Promise.all([
        listProductAttributes(opts, locale),
        listProductAttributeSchemas(opts, locale),
        listCatalogCategories(opts, locale)
      ]),
    [opts, locale]
  );
  const { result, reload } = useAdminQuery(load);
  const scope: ProductWriteScope = {
    tenantId: session.tenantId,
    actorId: session.actorId
  };
  const write =
    <Payload,>(
      dispatch: (
        options: Session,
        payload: Payload,
        locale: string
      ) => Promise<unknown>
    ) =>
    async (payload: Payload) => {
      await dispatch(opts, payload, locale);
      reload();
    };

  const [attributes, schemas, categories] =
    result.status === 'ready' ? result.data : [[], [], []];
  return (
    <div className='space-y-6'>
      <AttributeLifecycleCard
        key={attributeId ?? ''}
        scope={scope}
        attributeId={attributeId}
        optionId={optionId}
        invalidSelection={invalidSelection}
        locale={locale}
        read={async (expected, requestedLocale, request) => {
          if (
            expected.tenantId !== scope.tenantId ||
            expected.actorId !== scope.actorId
          ) {
            throw new Error('Dictionary authentication context changed');
          }
          return readAttributeLifecycle(opts, requestedLocale, request);
        }}
        write={async (request, idempotencyKey) => {
          const outcome = await updateAttributeDefinition(
            opts,
            request,
            idempotencyKey
          );
          if (outcome.status === 'confirmed') reload();
          return outcome;
        }}
        heading={
          <div className='flex items-center justify-between'>
            <div>
              <h2 className='text-lg font-semibold tracking-tight'>
                Product Attributes & Schemas
              </h2>
              <p className='text-muted-foreground text-sm'>
                Define dynamic attributes, option dictionaries, and schema
                templates for catalog products.
              </p>
            </div>
            <AttributeCreateDialog
              onCreateAttribute={write(createProductAttribute)}
            />
          </div>
        }
      >
        {result.status === 'loading' ? (
          <p role='status'>{t('attributeLifecycle-loading')}</p>
        ) : result.status === 'error' ? (
          <p role='alert'>{result.message}</p>
        ) : (
          <div className='space-y-6'>
            <Card>
              <CardHeader className='pb-3'>
                <CardTitle className='text-base'>
                  Attributes Directory
                </CardTitle>
                <CardDescription>
                  Catalog-wide typed attributes with filtering, sorting, and
                  localized values support.
                </CardDescription>
              </CardHeader>
              <CardContent>
                <AttributesTable
                  attributes={attributes}
                  retryScope={JSON.stringify([
                    session.tenantId,
                    session.actorId,
                    session.expectedSessionId,
                    locale
                  ])}
                  onCreateOption={async (payload, attemptKey) => {
                    await createProductAttributeOption(
                      opts,
                      payload,
                      locale,
                      attemptKey
                    );
                    reload();
                  }}
                />
              </CardContent>
            </Card>

            <AttributeSchemasCard
              schemas={schemas}
              onCreateSchema={write(createProductAttributeSchema)}
            />

            <SchemaAuthoringCard
              locale={locale}
              fetchEffectiveForm={(categoryId, requestedLocale) =>
                getCategoryEffectiveForm(opts, categoryId, requestedLocale)
              }
              categories={categories}
              schemas={schemas}
              attributes={attributes}
              onSetSchemaMode={write(setCatalogCategorySchemaMode)}
              onCreateSchemaGroup={write(createProductAttributeSchemaGroup)}
              onCreateCategoryGroup={write(createCategoryAttributeGroup)}
              onBindSchemaAttribute={write(bindSchemaAttribute)}
              onBindCategoryAttribute={write(bindCategoryAttribute)}
            />
          </div>
        )}
      </AttributeLifecycleCard>
    </div>
  );
}
