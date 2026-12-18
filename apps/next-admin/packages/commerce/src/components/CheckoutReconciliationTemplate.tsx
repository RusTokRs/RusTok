'use client';

import { useTranslations } from '@rustok/next-fluent/client';
import { useRef, useState, type FormEvent } from 'react';
import { Button } from '@/shared/ui/shadcn/button';
import { Input } from '@/shared/ui/shadcn/input';
import { PageContainer } from '@/widgets/app-shell';
import { listCheckoutReconciliation, type GqlOpts } from '../api';
import type { CheckoutReconciliationEntry } from '../types';

type Lookup =
  | { state: 'idle' | 'loading' | 'invalid' | 'unavailable' }
  | { state: 'loaded'; entries: CheckoutReconciliationEntry[] };

export function CheckoutReconciliationTemplate({ opts }: { opts: GqlOpts }) {
  const t = useTranslations('commerce.reconciliation');
  const [input, setInput] = useState('');
  const [lookup, setLookup] = useState<Lookup>({ state: 'idle' });
  const pending = useRef(false);

  async function submit(event: FormEvent<HTMLFormElement>) {
    event.preventDefault();
    if (pending.current) return;
    const id = input.trim();
    if (
      !/^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/i.test(
        id
      ) ||
      id === '00000000-0000-0000-0000-000000000000'
    ) {
      setLookup({ state: 'invalid' });
      return;
    }
    pending.current = true;
    setLookup({ state: 'loading' });
    try {
      const entries = await listCheckoutReconciliation(opts, id);
      setLookup({ state: 'loaded', entries });
    } catch {
      setLookup({ state: 'unavailable' });
    } finally {
      pending.current = false;
    }
  }

  const busy = lookup.state === 'loading';
  return (
    <PageContainer pageTitle={t('title')} pageDescription={t('hint')}>
      <section aria-label={t('title')} className='space-y-4'>
        <form className='space-y-2' onSubmit={submit}>
          <label
            className='block text-sm font-medium'
            htmlFor='checkout-operation-id'
          >
            {t('operation')}
          </label>
          <div className='flex flex-wrap gap-2'>
            <Input
              id='checkout-operation-id'
              className='min-w-56 flex-1'
              required
              autoComplete='off'
              disabled={busy}
              value={input}
              onChange={(event) => {
                setInput(event.target.value);
                setLookup({ state: 'idle' });
              }}
            />
            <Button disabled={busy} type='submit'>
              {t('load')}
            </Button>
          </div>
        </form>
        {busy && <p role='status'>{t('loading')}</p>}
        {(lookup.state === 'invalid' || lookup.state === 'unavailable') && (
          <p role='alert' className='text-destructive'>
            {t(lookup.state)}
          </p>
        )}
        {lookup.state === 'loaded' &&
          (lookup.entries.length ? (
            <ul className='space-y-3'>
              {lookup.entries.map((entry) => (
                <JournalEntry key={entry.id} entry={entry} />
              ))}
            </ul>
          ) : (
            <p role='status'>{t('empty')}</p>
          ))}
      </section>
    </PageContainer>
  );
}

function JournalEntry({ entry }: { entry: CheckoutReconciliationEntry }) {
  const t = useTranslations('commerce.reconciliation');
  const fields = [
    [t('decision'), entry.id],
    [t('operator'), entry.operatorId],
    [t('approver'), entry.approverId],
    [
      t('amount'),
      entry.amount == null
        ? null
        : [entry.amount, entry.currencyCode].filter(Boolean).join(' ')
    ],
    [t('refund'), entry.refundId],
    [t('refundStatus'), entry.refundStatus],
    [t('evidence'), entry.evidenceRef]
  ];

  return (
    <li className='border-border space-y-2 rounded-xl border p-4'>
      <p className='font-medium'>
        <code>{entry.action}</code> · <code>{entry.resultStatus}</code>
      </p>
      <time
        className='text-muted-foreground text-sm'
        dateTime={entry.createdAt}
      >
        {entry.createdAt}
      </time>
      <p className='break-words whitespace-pre-wrap'>{entry.reason}</p>
      {entry.writeOffActionable != null && (
        <p className='text-sm font-medium'>
          {t(
            entry.writeOffActionable ? 'approvalCurrent' : 'approvalUnavailable'
          )}
        </p>
      )}
      <dl className='grid gap-3 text-sm md:grid-cols-2'>
        {fields.map(([label, value]) =>
          value == null ? null : (
            <div key={label} className='min-w-0'>
              <dt className='text-muted-foreground'>{label}</dt>
              <dd className='break-words whitespace-pre-wrap'>{value}</dd>
            </div>
          )
        )}
      </dl>
    </li>
  );
}
