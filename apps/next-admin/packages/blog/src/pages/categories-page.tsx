'use client';

import { useCallback, useState, useMemo } from 'react';
import { useLocale, useTranslations } from '@rustok/next-fluent/client';
import { toast } from '@/shared/ui/toast/store';
import { Plus, Search, Folder } from 'lucide-react';

import { Button } from '@/components/ui/button';
import { Input } from '@/shared/ui/shadcn/input';
import { DataTableShell } from '@/widgets/data-table/data-table-shell';
import type { ColumnDef, StockFeatures } from '@tanstack/react-table';
import {
  Card,
  CardContent,
  CardHeader,
  CardTitle,
  CardDescription
} from '@/components/ui/card';
import {
  AlertDialog,
  AlertDialogCancel,
  AlertDialogContent,
  AlertDialogDescription,
  AlertDialogFooter,
  AlertDialogHeader,
  AlertDialogTitle
} from '@/shared/ui/shadcn/alert-dialog';

import type { BlogCategory, GqlOpts } from '../api/categories';
import { listAllBlogCategories, deleteBlogCategory } from '../api/categories';
import { useAdminQuery } from '@/shared/hooks/use-admin-query';
import { useAdminSubmission } from '@/shared/hooks/use-admin-submission';
import { CategoryModal } from '../components/category-modal';

interface CategoriesPageProps {
  expectedSessionId?: string | null;
  tenantSlug?: string | null;
  tenantId?: string | null;
}

export default function CategoriesPage({
  expectedSessionId,
  tenantSlug,
  tenantId
}: CategoriesPageProps) {
  const t = useTranslations('blog');
  const hostLocale = useLocale();
  const gqlOpts: GqlOpts = useMemo(
    () => ({ expectedSessionId, tenantSlug, tenantId }),
    [expectedSessionId, tenantSlug, tenantId]
  );

  const [searchQuery, setSearchQuery] = useState('');
  const [modalOpen, setModalOpen] = useState(false);
  const [editingCategory, setEditingCategory] = useState<BlogCategory | null>(
    null
  );
  const [deletingCategory, setDeletingCategory] = useState<BlogCategory | null>(
    null
  );

  const { mounted, pending, submitting, submit } = useAdminSubmission();

  const fetchCategories = useCallback(async () => {
    if (!expectedSessionId || !tenantSlug || !tenantId) {
      throw new Error('Sign in to manage blog categories.');
    }
    return listAllBlogCategories({ locale: hostLocale }, gqlOpts);
  }, [expectedSessionId, tenantSlug, tenantId, hostLocale, gqlOpts]);
  const { result, reload } = useAdminQuery(fetchCategories, {
    retainResultOnReload: false
  });

  const filteredCategories = useMemo(() => {
    if (result.status !== 'ready') return [];
    const categories = result.data;
    if (!searchQuery.trim()) return categories;
    const q = searchQuery.toLowerCase();
    return categories.filter(
      (cat) =>
        cat.name.toLowerCase().includes(q) ||
        cat.slug.toLowerCase().includes(q) ||
        (cat.description && cat.description.toLowerCase().includes(q))
    );
  }, [result, searchQuery]);

  const handleCreate = () => {
    setEditingCategory(null);
    setModalOpen(true);
  };

  const handleEdit = useCallback((category: BlogCategory) => {
    setEditingCategory(category);
    setModalOpen(true);
  }, []);

  const handleDeleteConfirm = async () => {
    if (!deletingCategory) return;
    const id = deletingCategory.id;
    await submit(async () => {
      let confirmed = false;
      try {
        await deleteBlogCategory(id, gqlOpts);
        confirmed = true;
      } catch {
        // A missing or rejected receipt is not evidence of successful deletion.
      }
      if (!mounted.current) return;
      setDeletingCategory(null);
      reload();
      if (confirmed) toast.success(t('categories.deleted'));
      else toast.error(t('categories.deleteError'));
    });
  };

  // Keep the row controls mounted while the native confirmation owns focus.
  const columns = useMemo<ColumnDef<StockFeatures, BlogCategory, any>[]>(() => [
    {
      id: 'name',
      accessorKey: 'name',
      header: t('categories.name'),
      enableSorting: false,
      cell: ({ row }) => (
        <div>
          <strong>{row.original.name}</strong>
          <p>{row.original.description}</p>
        </div>
      )
    },
    {
      id: 'slug',
      accessorKey: 'slug',
      header: t('categories.slug'),
      enableSorting: false
    },
    {
      id: 'position',
      accessorKey: 'position',
      header: t('categories.position'),
      enableSorting: false
    },
    {
      id: 'actions',
      header: t('table.actions'),
      enableSorting: false,
      cell: ({ row }) => (
        <div className='flex gap-2'>
          <Button
            variant='outline'
            size='sm'
            onClick={() => handleEdit(row.original)}
          >
            {t('table.edit')}
          </Button>
          <Button
            variant='destructive'
            size='sm'
            onClick={() => setDeletingCategory(row.original)}
          >
            {t('table.delete')}
          </Button>
        </div>
      )
    }
  ], [t, handleEdit]);

  return (
    <div className='flex flex-1 flex-col space-y-4'>
      <div className='flex flex-col gap-4 sm:flex-row sm:items-center sm:justify-between'>
        <div className='relative max-w-sm flex-1'>
          <Search className='text-muted-foreground absolute top-2.5 left-2.5 h-4 w-4' />
          <Input
            type='text'
            placeholder={t('categories.search')}
            value={searchQuery}
            onChange={(e) => setSearchQuery(e.target.value)}
            className='border-input placeholder:text-muted-foreground focus-visible:ring-ring flex h-9 w-full rounded-md border bg-transparent px-3 py-1 pl-9 text-sm shadow-sm transition-colors focus-visible:ring-1 focus-visible:outline-none'
          />
        </div>
        <Button onClick={handleCreate} disabled={result.status !== 'ready'}>
          <Plus className='mr-2 h-4 w-4' />
          {t('categories.create')}
        </Button>
      </div>

      <Card>
        <CardHeader className='pb-3'>
          <CardTitle>{t('categories.title')}</CardTitle>
          <CardDescription>{t('categories.subtitle')}</CardDescription>
        </CardHeader>
        <CardContent className='p-0'>
          {result.status === 'loading' ? (
            <div className='text-muted-foreground flex h-48 items-center justify-center text-sm'>
              {t('categories.loading')}
            </div>
          ) : result.status === 'error' ? (
            <p role='alert' className='p-4'>
              {result.message}
            </p>
          ) : filteredCategories.length === 0 ? (
            <div className='flex h-48 flex-col items-center justify-center gap-2 text-center'>
              <Folder className='text-muted-foreground h-8 w-8' />
              <p className='text-muted-foreground text-sm'>
                {searchQuery
                  ? t('categories.searchEmpty')
                  : t('categories.empty')}
              </p>
              {!searchQuery && (
                <Button variant='outline' size='sm' onClick={handleCreate}>
                  <Plus className='mr-2 h-4 w-4' />
                  {t('categories.add')}
                </Button>
              )}
            </div>
          ) : (
            <DataTableShell
              data={filteredCategories}
              columns={columns}
              clientPagination
              getRowId={(category) => category.id}
            />
          )}
        </CardContent>
      </Card>

      <CategoryModal
        open={modalOpen}
        onOpenChange={setModalOpen}
        category={editingCategory}
        categories={result.status === 'ready' ? result.data : []}
        locale={hostLocale}
        gqlOpts={gqlOpts}
        onSuccess={reload}
      />

      <AlertDialog
        open={Boolean(deletingCategory)}
        onOpenChange={(open) => {
          if (!open && !pending.current) setDeletingCategory(null);
        }}
      >
        <AlertDialogContent>
          <AlertDialogHeader>
            <AlertDialogTitle>{t('categories.deleteTitle')}</AlertDialogTitle>
            <AlertDialogDescription>
              {t('categories.deleteConfirm', {
                name: deletingCategory?.name ?? ''
              })}
            </AlertDialogDescription>
          </AlertDialogHeader>
          <AlertDialogFooter>
            <AlertDialogCancel disabled={submitting}>
              {t('categories.cancel')}
            </AlertDialogCancel>
            <Button
              type='button'
              variant='destructive'
              disabled={submitting}
              onClick={handleDeleteConfirm}
            >
              {t('table.delete')}
            </Button>
          </AlertDialogFooter>
        </AlertDialogContent>
      </AlertDialog>
    </div>
  );
}
