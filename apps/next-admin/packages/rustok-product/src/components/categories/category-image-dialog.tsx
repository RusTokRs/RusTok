'use client';

import { useCallback, useRef, useState, type ReactNode } from 'react';
import { useTranslations } from '@rustok/next-fluent/client';
import { GraphqlError } from '@/shared/api/graphql';
import { useAdminQuery } from '@/shared/hooks/use-admin-query';
import { Button } from '@/shared/ui/shadcn/button';
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogFooter,
  DialogHeader,
  DialogTitle
} from '@/shared/ui/shadcn/dialog';
import { getCategoryImage, setCategoryImage } from '../../api/category-image';
import type { CatalogCategorySummary, GqlOpts } from '../../api/types';

export type CategoryImagePickerRenderer = (
  onPick: (id: string) => void,
  disabled: boolean
) => ReactNode;

interface Props {
  category: CatalogCategorySummary;
  opts: GqlOpts;
  locale: string;
  canChoose: boolean;
  renderImagePicker?: CategoryImagePickerRenderer;
  renderImagePreview?: (id: string) => ReactNode;
  onClose: () => void;
}

export function CategoryImageDialog(props: Props) {
  const { opts, locale, category, onClose } = props;
  const t = useTranslations('product.categoryImage');
  const [pending, setPending] = useState(false);
  const load = useCallback(
    () => getCategoryImage(opts, locale, category.id),
    [opts, locale, category.id]
  );
  const { result, reload } = useAdminQuery(load, {
    retainResultOnReload: false
  });
  return (
    <Dialog
      open
      onOpenChange={(open) => {
        if (!open && !pending) onClose();
      }}
    >
      <DialogContent>
        <DialogHeader>
          <DialogTitle>{t('title')}</DialogTitle>
          <DialogDescription>{category.name}</DialogDescription>
        </DialogHeader>
        {result.status === 'loading' ? (
          <p role='status'>{t('loading')}</p>
        ) : null}
        {result.status === 'error' ? (
          <>
            <p role='alert'>{t('loadError')}</p>
            <Button type='button' variant='outline' onClick={reload}>
              {t('reload')}
            </Button>
          </>
        ) : null}
        {result.status === 'ready' ? (
          <CategoryImageFields
            {...props}
            initial={result.data}
            reload={reload}
            pending={pending}
            setPending={setPending}
          />
        ) : null}
      </DialogContent>
    </Dialog>
  );
}

function CategoryImageFields({
  category,
  opts,
  locale,
  canChoose,
  renderImagePicker,
  renderImagePreview,
  initial,
  reload,
  pending,
  setPending
}: Props & {
  initial: Awaited<ReturnType<typeof getCategoryImage>>;
  reload: () => void;
  pending: boolean;
  setPending: (pending: boolean) => void;
}) {
  const t = useTranslations('product.categoryImage');
  const [current, setCurrent] = useState(initial);
  const [selected, setSelected] = useState(initial.imageMediaId);
  const [notice, setNotice] = useState<
    'conflict' | 'saveError' | 'saved' | null
  >(null);
  const locked = useRef(false);
  const failed = notice === 'conflict' || notice === 'saveError';
  const dirty = selected !== current.imageMediaId;
  const disabled = pending || failed;

  async function save() {
    if (
      locked.current ||
      disabled ||
      !dirty ||
      (selected !== null && !canChoose)
    )
      return;
    locked.current = true;
    setPending(true);
    try {
      setCurrent(
        await setCategoryImage(
          opts,
          locale,
          category.id,
          current.revision,
          selected
        )
      );
      setNotice('saved');
    } catch (error) {
      setNotice(
        error instanceof GraphqlError && error.code === 'PRODUCT_CONFLICT'
          ? 'conflict'
          : 'saveError'
      );
    } finally {
      locked.current = false;
      setPending(false);
    }
  }

  return (
    <>
      {!failed && (
        <div className='space-y-1.5'>
          <p className='text-sm font-medium'>{t('current')}</p>
          {current.imageMediaId ? (
            (renderImagePreview?.(current.imageMediaId) ?? (
              <p className='text-muted-foreground text-sm'>
                {t('previewUnavailable')}
              </p>
            ))
          ) : (
            <p className='text-muted-foreground text-sm'>{t('none')}</p>
          )}
        </div>
      )}
      {dirty && !failed && (
        <div className='space-y-1.5'>
          <p className='text-sm font-medium'>{t('selected')}</p>
          {selected ? (
            (renderImagePreview?.(selected) ?? (
              <p className='text-muted-foreground text-sm'>
                {t('previewUnavailable')}
              </p>
            ))
          ) : (
            <p className='text-muted-foreground text-sm'>{t('none')}</p>
          )}
        </div>
      )}
      {canChoose
        ? renderImagePicker?.((id) => {
            if (!disabled) {
              setSelected(id);
              setNotice(null);
            }
          }, disabled)
        : null}
      <DialogFooter>
        <Button
          type='button'
          variant='outline'
          disabled={disabled || !selected}
          onClick={() => {
            setSelected(null);
            setNotice(null);
          }}
        >
          {t('clear')}
        </Button>
        {failed ? (
          <Button type='button' variant='outline' onClick={reload}>
            {t('reload')}
          </Button>
        ) : null}
        <Button
          type='button'
          disabled={disabled || !dirty || (selected !== null && !canChoose)}
          onClick={() => void save()}
        >
          {t('save')}
        </Button>
      </DialogFooter>
      {notice ? <p role={failed ? 'alert' : 'status'}>{t(notice)}</p> : null}
    </>
  );
}
