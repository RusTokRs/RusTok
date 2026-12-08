'use client';

import { useEffect, useRef, useState } from 'react';
import { useTranslations } from '@rustok/next-fluent/client';
import { Button } from '@/shared/ui/shadcn/button';
import {
  accessSigningReview,
  reviewedArguments,
  type AccessSigningReview
} from './access-signing';
import type { OAuthAppSession } from './api';

type Check = { kind: 'busy' } | { kind: 'done'; args: string | null };

export function AccessSigningPanel({ session }: { session: OAuthAppSession }) {
  const t = useTranslations('signing');
  const current = useRef(0);
  const [revision, setRevision] = useState(0);
  const [status, setStatus] = useState<AccessSigningReview['accessJwtSigningStatus']>(null);
  const [selected, setSelected] = useState('');
  const [check, setCheck] = useState<Check | null>(null);

  useEffect(() => {
    const attempt = ++current.current;
    setStatus(null);
    setCheck(null);
    setSelected('');
    void accessSigningReview(session).then(
      (response) => {
        if (attempt === current.current) setStatus(response.accessJwtSigningStatus);
      },
      () => {
        // A tenant session alone has no authority to discover host key metadata.
        if (attempt === current.current) setStatus(null);
      }
    );
    return () => { current.current += 1; };
  }, [session, revision]);

  if (!status) return null;
  const { signer, generation } = status;

  const checkSelected = async () => {
    if (!selected || check?.kind === 'busy') return;
    const selection = { generation, kid: selected };
    const attempt = ++current.current;
    setCheck({ kind: 'busy' });
    try {
      const review = await accessSigningReview(session, selection);
      if (attempt === current.current) {
        setCheck({ kind: 'done', args: reviewedArguments(review, selection) });
      }
    } catch {
      if (attempt === current.current) setCheck({ kind: 'done', args: null });
    }
  };

  return (
    <section className='space-y-3 rounded-lg border p-4'>
      <div className='flex flex-wrap items-center justify-between gap-2'>
        <h3 className='font-semibold'>{t('title')}</h3>
        <Button type='button' variant='outline' onClick={() => {
          current.current += 1;
          setStatus(null);
          setCheck(null);
          setRevision((value) => value + 1);
        }}>
          {t('refresh')}
        </Button>
      </div>
      {signer ? (
        <>
          <p className='text-sm'>
            {t('active')}: <code>{signer.algorithm} · {signer.kid} · {generation}</code>
          </p>
          {signer.verificationOnly.length ? (
            <>
              <label className='block text-sm'>
                {t('candidate')}
                <select
                  className='mt-1 block w-full rounded-md border bg-background px-2 py-1'
                  value={selected}
                  onChange={(event) => {
                    current.current += 1;
                    setSelected(event.target.value);
                    setCheck(null);
                  }}
                >
                  <option value=''>{t('choose')}</option>
                  {signer.verificationOnly.map((key) => (
                    <option key={key.kid} value={key.kid}>{key.algorithm} · {key.kid}</option>
                  ))}
                </select>
              </label>
              <Button type='button' disabled={!selected || check?.kind === 'busy'} onClick={checkSelected}>
                {t('check')}
              </Button>
              {check?.kind === 'busy' ? <p role='status'>{t('checking')}</p> : null}
              {check?.kind === 'done' ? (
                check.args ? (
                  <div>
                    <p className='text-sm'>{t('arguments')}</p>
                    <code className='break-all'>{check.args}</code>
                  </div>
                ) : <p role='status'>{t('notReady')}</p>
              ) : null}
            </>
          ) : <p className='text-sm'>{t('noKeys')}</p>}
        </>
      ) : <p role='status'>{t('unavailable')}</p>}
      <a className='text-sm underline' href='https://github.com/RusTokRs/RusTok/blob/main/crates/modules/rustok-auth/docs/README.md#activating-a-prepared-access-key-on-one-development-host'>
        {t('guide')}
      </a>
    </section>
  );
}
