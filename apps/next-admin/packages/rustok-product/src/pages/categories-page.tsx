'use client';

import { useCallback, useState, type ReactNode } from 'react';
import { useLocale } from '@rustok/next-fluent/client';
import { useEnabledModulesContext } from '@/shared/lib/enabled-modules-context';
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
  createCatalogCategory,
  listCatalogCategories
} from '../api/categories';
import type { CreateCatalogCategoryPayload } from '../api/types';
import { getCategoryImagePermissions } from '../api/category-image';
import {
  CategoryImageDialog,
  type CategoryImagePickerRenderer
} from '../components/categories/category-image-dialog';
import { CategoriesTable } from '../components/categories/categories-table';
import { CategoryCreateDialog } from '../components/categories/category-create-dialog';

export function CategoriesPage({
  renderImagePicker,
  renderImagePreview
}: {
  renderImagePicker?: CategoryImagePickerRenderer;
  renderImagePreview?: (id: string) => ReactNode;
} = {}) {
  const { scope, graphqlScope, loading } = useDashboardSessionScope();
  const locale = useLocale();
  const { enabledModules } = useEnabledModulesContext();
  const [intent, setIntent] = useState<{
    scopeKey: string;
    locale: string;
    id: string;
  } | null>(null);
  const canManageModule =
    enabledModules.includes('product') &&
    enabledModules.includes('taxonomy') &&
    enabledModules.includes('media');
  const loadPermissions = useCallback(
    () =>
      graphqlScope && canManageModule
        ? getCategoryImagePermissions(graphqlScope)
        : Promise.resolve({ manage: false, preview: false, choose: false }),
    [graphqlScope, canManageModule]
  );
  const { result: imagePermissions } = useAdminQuery(loadPermissions, {
    retainResultOnReload: false
  });

  const load = useCallback(async () => {
    if (!graphqlScope) throw new Error('Sign in to manage categories.');
    return listCatalogCategories(graphqlScope, locale);
  }, [graphqlScope, locale]);
  const { result, reload } = useAdminQuery(load);
  if (loading || result.status === 'loading')
    return <p role='status'>Loading categories…</p>;
  if (result.status === 'error') return <p role='alert'>{result.message}</p>;
  if (!graphqlScope) return null;
  const categories = result.data;
  const imageAccess =
    imagePermissions.status === 'ready' ? imagePermissions.data : null;
  const activeCategory =
    canManageModule &&
    imageAccess?.manage &&
    intent &&
    intent.scopeKey === scope?.key &&
    intent.locale === locale
      ? categories.find(
          (category) =>
            category.id === intent.id && category.kind === 'structural'
        )
      : undefined;
  async function onCreateCategory(payload: CreateCatalogCategoryPayload) {
    if (!graphqlScope) throw new Error('Sign in to manage categories.');
    await createCatalogCategory(graphqlScope, payload, locale);
    reload();
  }

  return (
    <div className='space-y-6'>
      <div className='flex items-center justify-between'>
        <div>
          <h2 className='text-lg font-semibold tracking-tight'>
            Catalog Categories
          </h2>
          <p className='text-muted-foreground text-sm'>
            Manage category hierarchies and taxonomy bindings for your products.
          </p>
        </div>
        <CategoryCreateDialog
          key={JSON.stringify([scope?.key, locale])}
          categories={categories}
          onCreateCategory={onCreateCategory}
        />
      </div>

      <Card>
        <CardHeader className='pb-3'>
          <CardTitle className='text-base'>Category Tree</CardTitle>
          <CardDescription>
            Hierarchical view of all catalog categories for this tenant.
          </CardDescription>
        </CardHeader>
        <CardContent>
          <CategoriesTable
            categories={categories}
            onEditImage={
              canManageModule && imageAccess?.manage && scope
                ? (id) => setIntent({ scopeKey: scope.key, locale, id })
                : undefined
            }
          />
        </CardContent>
      </Card>
      {activeCategory && (
        <CategoryImageDialog
          key={JSON.stringify([scope?.key, locale, activeCategory.id])}
          category={activeCategory}
          opts={graphqlScope}
          locale={locale}
          canChoose={imageAccess?.choose === true && Boolean(renderImagePicker)}
          renderImagePicker={renderImagePicker}
          renderImagePreview={
            imageAccess?.preview ? renderImagePreview : undefined
          }
          onClose={() => setIntent(null)}
        />
      )}
    </div>
  );
}
