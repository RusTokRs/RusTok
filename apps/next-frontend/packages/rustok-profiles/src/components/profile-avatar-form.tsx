/*
 * Copyright (c) 2026 RusTokRs.
 *
 * This file is part of RusTok.
 * Licensed under the Business Source License 1.1 with RusTok Additional Use Grant.
 * See the LICENSE file in the project root for full license terms.
 *
 * You may not remove or alter this copyright notice or license header.
 */

'use client';

import { useActionState, useState } from 'react';
import type { ProfileAvatarChoice } from '../api';

export type ProfileAvatarActionState =
  | { kind: 'idle' }
  | { kind: 'saved'; avatarMediaId: string | null }
  | { kind: 'invalid' | 'failed' };

export type ProfileAvatarUploadState =
  | { kind: 'idle' }
  | { kind: 'uploaded'; item: ProfileAvatarChoice }
  | { kind: 'invalid' | 'failed' };

interface ProfileAvatarFormProps {
  initial: string | null;
  choices: ProfileAvatarChoice[] | null;
  action: (
    previous: ProfileAvatarActionState,
    data: FormData
  ) => Promise<ProfileAvatarActionState>;
  uploadAction: (
    previous: ProfileAvatarUploadState,
    data: FormData
  ) => Promise<ProfileAvatarUploadState>;
  text: Record<'label' | 'hint' | 'clear' | 'current' | 'save' | 'saved' | 'invalid' | 'failed' | 'unavailable'
    | 'upload' | 'uploadHint' | 'uploaded' | 'uploadInvalid' | 'uploadFailed', string>;
}

export function ProfileAvatarForm({ initial, choices, action, uploadAction, text }: ProfileAvatarFormProps) {
  const [value, setValue] = useState(initial ?? '');
  const [state, submit, pending] = useActionState<ProfileAvatarActionState, FormData>(
    async (previous, data) => {
      try {
        const result = await action(previous, data);
        if (result.kind === 'saved') setValue(result.avatarMediaId ?? '');
        return result;
      } catch {
        return { kind: 'failed' };
      }
    },
    { kind: 'idle' }
  );
  const [uploaded, setUploaded] = useState<ProfileAvatarChoice[]>([]);
  const [uploadState, upload, uploading] = useActionState<ProfileAvatarUploadState, FormData>(
    async (previous, data) => {
      try {
        const result = await uploadAction(previous, data);
        if (result.kind === 'uploaded') {
          setUploaded((items) => [result.item, ...items.filter((item) => item.id !== result.item.id)].slice(0, 50));
          setValue(result.item.id);
        }
        return result;
      } catch {
        return { kind: 'failed' };
      }
    },
    { kind: 'idle' }
  );
  const busy = pending || uploading;
  const confirmed = state.kind === 'saved' ? state.avatarMediaId : initial;
  const options = [...uploaded, ...(choices ?? []).filter((item) => !uploaded.some((newItem) => newItem.id === item.id))];

  return (
    <section className='space-y-4 rounded-xl border border-border p-4'>
      <form action={upload} className='space-y-3'>
        <label className='block text-sm font-medium'>
          <span className='mb-1 block'>{text.upload}</span>
          <input type='file' name='file' accept='image/png,image/jpeg,image/webp' required
            disabled={busy} className='block w-full text-sm' />
        </label>
        <p className='text-sm text-muted-foreground'>{text.uploadHint}</p>
        <button type='submit' disabled={busy} className='rounded-md border border-border px-4 py-2 text-sm'>
          {text.upload}
        </button>
        {uploadState.kind !== 'idle' && (
          uploadState.kind !== 'uploaded' || uploadState.item.id !== confirmed
        ) && (
          <p role={uploadState.kind === 'uploaded' ? 'status' : 'alert'} className='text-sm'>
            {uploadState.kind === 'uploaded' ? text.uploaded
              : uploadState.kind === 'invalid' ? text.uploadInvalid : text.uploadFailed}
          </p>
        )}
      </form>
      <form action={submit} className='space-y-3'>
        <label className='block text-sm font-medium'>
          <span className='mb-1 block'>{text.label}</span>
          <select
            name='avatarMediaId'
            value={value}
            onChange={(event) => setValue(event.target.value)}
            disabled={busy}
            className='w-full rounded-md border border-input bg-background px-3 py-2'
          >
            <option value=''>{text.clear}</option>
            {confirmed && !options.some((item) => item.id === confirmed) && (
              <option value={confirmed}>{text.current}</option>
            )}
            {options.map((item) => (
              <option key={item.id} value={item.id}>{item.originalName}</option>
            ))}
          </select>
        </label>
        <p className='text-sm text-muted-foreground'>{text.hint}</p>
        {choices === null && <p role='alert' className='text-sm'>{text.unavailable}</p>}
        <button type='submit' disabled={busy || value === (confirmed ?? '')}
          className='rounded-md bg-primary px-4 py-2 text-sm text-primary-foreground'
        >
          {text.save}
        </button>
        {state.kind !== 'idle' && (state.kind !== 'saved' || value === (confirmed ?? '')) && (
          <p role={state.kind === 'saved' ? 'status' : 'alert'} className='text-sm'>
            {text[state.kind]}
          </p>
        )}
      </form>
    </section>
  );
}
