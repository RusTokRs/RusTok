'use client';

import { useState, useTransition } from 'react';

import type { GqlOpts } from '../api/media';
import { deleteMedia } from '../api/media';

export function MediaActions({
  opts,
  mediaId,
  onChanged
}: {
  opts: GqlOpts;
  mediaId: string;
  onChanged: () => void;
}) {
  const [pending, startTransition] = useTransition();
  const [error, setError] = useState<string | null>(null);

  return (
    <span>
      <button
        type='button'
        disabled={pending}
        onClick={() => {
          if (!window.confirm('Delete this media asset permanently?')) return;
          setError(null);
          startTransition(async () => {
            try {
              if (!(await deleteMedia(mediaId, opts))) {
                throw new Error('Media deletion was not confirmed');
              }
              onChanged();
            } catch (cause) {
              setError(
                cause instanceof Error ? cause.message : 'Delete failed'
              );
            }
          });
        }}
      >
        Delete
      </button>
      {error ? <span role='alert'> {error}</span> : null}
    </span>
  );
}
