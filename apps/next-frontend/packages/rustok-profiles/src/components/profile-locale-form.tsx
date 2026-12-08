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

export type ProfileLocaleActionState =
  | { kind: 'idle' }
  | { kind: 'saved'; locale: string | null }
  | { kind: 'invalid' | 'failed' };

interface ProfileLocaleFormProps {
  initial: string | null;
  action: (
    previous: ProfileLocaleActionState,
    data: FormData
  ) => Promise<ProfileLocaleActionState>;
  text: Record<'label' | 'hint' | 'save' | 'saved' | 'invalid' | 'failed', string>;
}

export function ProfileLocaleForm({ initial, action, text }: ProfileLocaleFormProps) {
  const [value, setValue] = useState(initial ?? '');
  const [state, submit, pending] = useActionState<ProfileLocaleActionState, FormData>(
    async (previous, data) => {
      try {
        const result = await action(previous, data);
        if (result.kind === 'saved') setValue(result.locale ?? '');
        return result;
      } catch {
        return { kind: 'failed' };
      }
    },
    { kind: 'idle' }
  );
  return (
    <form action={submit} className='space-y-3 rounded-xl border border-border p-4'>
      <label className='block text-sm font-medium'>
        <span className='mb-1 block'>{text.label}</span>
        <input
          type='text'
          name='preferredLocale'
          value={value}
          onChange={(event) => setValue(event.target.value)}
          maxLength={32}
          disabled={pending}
          className='w-full rounded-md border border-input bg-background px-3 py-2'
          autoComplete='off'
        />
      </label>
      <p className='text-sm text-muted-foreground'>{text.hint}</p>
      <button type='submit' disabled={pending} className='rounded-md bg-primary px-4 py-2 text-sm text-primary-foreground'>
        {text.save}
      </button>
      {state.kind !== 'idle' && (
        <p role={state.kind === 'saved' ? 'status' : 'alert'} className='text-sm'>
          {text[state.kind]}
        </p>
      )}
    </form>
  );
}
