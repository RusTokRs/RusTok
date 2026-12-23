'use client';

import { useCallback, useState, type ReactNode } from 'react';
import { useAdminQuery } from '@/shared/hooks/use-admin-query';
import { useAdminSubmission } from '@/shared/hooks/use-admin-submission';
import {
  readForumCategoryVisuals,
  saveForumCategoryVisuals,
  type ForumCategoryVisuals,
  type GqlOpts
} from '../api/forum';

export interface ForumVisualPickerProps {
  renderImagePicker?: (
    onPick: (id: string) => void,
    disabled: boolean
  ) => ReactNode;
  renderImagePreview?: (id: string) => ReactNode;
}

interface Props extends ForumVisualPickerProps {
  categoryId: string;
  opts: GqlOpts;
  disabled?: boolean;
}

export function CategoryVisualEditor(props: Props) {
  const load = useCallback(
    () => readForumCategoryVisuals(props.categoryId, props.opts),
    [props.categoryId, props.opts]
  );
  const { result, reload } = useAdminQuery(load, {
    retainResultOnReload: false
  });
  return (
    <section className='border-border space-y-3 rounded-xl border p-3'>
      <h4 className='text-sm font-semibold'>Category images</h4>
      {result.status === 'loading' && <p role='status'>Loading images…</p>}
      {result.status === 'error' && (
        <>
          <p role='alert' className='text-muted-foreground text-xs'>
            {result.message}
          </p>
          <button type='button' className='text-xs underline' onClick={reload}>
            Reload
          </button>
        </>
      )}
      {result.status === 'ready' && (
        <VisualFields
          key={result.data.revision}
          {...props}
          initial={result.data}
          reload={reload}
        />
      )}
    </section>
  );
}

function VisualFields({
  categoryId,
  opts,
  initial,
  reload,
  renderImagePicker,
  renderImagePreview,
  disabled
}: Props & { initial: ForumCategoryVisuals; reload: () => void }) {
  const [current, setCurrent] = useState(initial);
  const [image, setImage] = useState(initial.imageMediaId);
  const [cover, setCover] = useState(initial.coverMediaId);
  const [notice, setNotice] = useState<'saved' | 'error' | null>(null);
  const submission = useAdminSubmission();
  const locked = Boolean(
    disabled || submission.submitting || notice === 'error' || !current.canEdit
  );
  const dirty =
    image !== current.imageMediaId || cover !== current.coverMediaId;
  async function save() {
    if (locked || !dirty || submission.pending.current) return;
    await submission.submit(async () => {
      setNotice(null);
      try {
        const saved = await saveForumCategoryVisuals(
          categoryId,
          current,
          image,
          cover,
          opts
        );
        if (submission.mounted.current) {
          setCurrent(saved);
          setNotice('saved');
        }
      } catch {
        if (submission.mounted.current) setNotice('error');
      }
    });
  }
  return (
    <>
      {(
        [
          ['Icon image', image, setImage],
          ['Category cover', cover, setCover]
        ] as const
      ).map(([label, value, setValue]) => (
        <div key={label} className='space-y-2'>
          <p className='text-xs font-medium'>{label}</p>
          {value && current.canPreview && renderImagePreview ? (
            renderImagePreview(value)
          ) : (
            <p className='text-muted-foreground text-xs'>
              {value ? 'Image selected' : 'No image'}
            </p>
          )}
          <div className='flex flex-wrap items-center gap-2'>
            {current.canChoose &&
              renderImagePicker?.((id) => {
                if (!locked && !submission.pending.current) {
                  setValue(id);
                  setNotice(null);
                }
              }, locked)}
            <button
              type='button'
              disabled={locked || value === null}
              onClick={() => {
                setValue(null);
                setNotice(null);
              }}
              className='border-border rounded border px-2 py-1 text-xs disabled:opacity-50'
            >
              Remove
            </button>
          </div>
        </div>
      ))}
      <button
        type='button'
        disabled={locked || !dirty}
        onClick={() => void save()}
        className='bg-primary text-primary-foreground rounded px-3 py-1.5 text-xs disabled:opacity-50'
      >
        Save images
      </button>
      {notice === 'saved' && (
        <p role='status' className='text-muted-foreground text-xs'>
          Images saved.
        </p>
      )}
      {notice === 'error' && (
        <>
          <p role='alert' className='text-destructive text-xs'>
            Could not confirm the change. Reload before retrying.
          </p>
          <button type='button' className='text-xs underline' onClick={reload}>
            Reload
          </button>
        </>
      )}
    </>
  );
}
