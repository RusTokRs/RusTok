'use client';

import { useEffect, useRef, useState, type FormEvent } from 'react';
import { useLocale, useTranslations } from '@rustok/next-fluent/client';
import type { DashboardSessionScope } from '@/shared/hooks/use-dashboard-session-scope';
import { Button } from '@/shared/ui/shadcn/button';
import { Card, CardContent } from '@/shared/ui/shadcn/card';
import { Input } from '@/shared/ui/shadcn/input';
import { Textarea } from '@/shared/ui/shadcn/textarea';
import {
  InventoryError,
  listUnits,
  receive,
  type ImportMode,
  type UnitsPage
} from './inventory-api';

type Selection = {
  pool: string;
  batchId: string | null;
  cursors: (string | null)[];
};
const allUnits = { pool: '', batchId: null, cursors: [null] };

function errorKey(error: unknown) {
  if (error instanceof InventoryError) {
    switch (error.status) {
      case 400:
      case 422:
        return 'invalidImport';
      case 401:
      case 403:
        return 'denied';
      case 409:
        return 'conflict';
      case 413:
        return 'fileTooLarge';
    }
  }
  return 'requestFailed';
}

export function Inventory({ scope }: { scope: DashboardSessionScope }) {
  const t = useTranslations('digital.keys');
  const locale = useLocale();
  const [mode, setMode] = useState<ImportMode | null>(null);
  const [filter, setFilter] = useState('');
  const [selection, setSelection] = useState<Selection>(allUnits);
  const [result, setResult] = useState<{
    selection: Selection;
    page?: UnitsPage;
    error?: ReturnType<typeof errorKey>;
  }>();
  const [submitting, setSubmitting] = useState(false);
  const [feedback, setFeedback] = useState<
    'imported' | ReturnType<typeof errorKey>
  >();
  const busy = useRef(false);
  const importId = useRef<string | null>(null);
  const current = result?.selection === selection ? result : undefined;

  useEffect(() => {
    const controller = new AbortController();
    const { pool, batchId, cursors } = selection;
    listUnits(
      scope,
      pool,
      batchId,
      cursors.at(-1) ?? null,
      controller.signal
    ).then(
      (page) => {
        if (!controller.signal.aborted) setResult({ selection, page });
      },
      (error: unknown) => {
        if (!controller.signal.aborted)
          setResult({ selection, error: errorKey(error) });
      }
    );
    return () => controller.abort();
  }, [scope, selection]);

  function showForm(next: ImportMode) {
    if (busy.current) return;
    if (mode !== next) importId.current = null;
    setMode(next);
    setFeedback(undefined);
  }

  async function submit(event: FormEvent<HTMLFormElement>) {
    event.preventDefault();
    if (!mode || busy.current) return;
    busy.current = true;
    setSubmitting(true);
    setFeedback(undefined);
    importId.current ??= crypto.randomUUID();
    try {
      const { id, pool } = await receive(
        scope,
        mode,
        importId.current,
        new FormData(event.currentTarget)
      );
      importId.current = null;
      setMode(null);
      setFilter(pool);
      setSelection({ pool, batchId: id, cursors: [null] });
      setFeedback('imported');
    } catch (error) {
      setFeedback(errorKey(error));
    } finally {
      busy.current = false;
      setSubmitting(false);
    }
  }

  const columns = [
    'keyId',
    'pool',
    'stockStatus',
    'salesChannel',
    'source',
    'location',
    'receivedAt',
    'issuedAt',
    'unitCost'
  ] as const;
  return (
    <section className='space-y-4' aria-label={t('inventory')}>
      <div className='flex flex-wrap gap-2'>
        <Button
          type='button'
          onClick={() => showForm('manual')}
          disabled={submitting}
        >
          {t('addKeys')}
        </Button>
        <Button
          type='button'
          variant='outline'
          onClick={() => showForm('file')}
          disabled={submitting}
        >
          {t('importFile')}
        </Button>
      </div>
      {mode && (
        <Card>
          <CardContent>
            <form
              key={mode}
              onSubmit={submit}
              onChange={() => {
                importId.current = null;
              }}
              autoComplete='off'
            >
              <fieldset
                disabled={submitting}
                className='grid gap-3 md:grid-cols-3'
              >
                <label className='grid gap-1'>
                  {t('pool')}
                  <Input
                    name='pool'
                    required
                    maxLength={128}
                    defaultValue={selection.pool}
                  />
                </label>
                <label className='grid gap-1'>
                  {t('source')}
                  <Input name='source' required maxLength={128} />
                </label>
                <label className='grid gap-1'>
                  {t('location')}
                  <Input name='location' required maxLength={128} />
                </label>
                <label className='grid gap-1'>
                  {t('unitCost')}
                  <Input
                    name='unit_cost'
                    inputMode='decimal'
                    required
                    maxLength={32}
                    defaultValue='0'
                  />
                </label>
                <label className='grid gap-1'>
                  {t('currency')}
                  <Input
                    name='currency'
                    required
                    pattern='[A-Z]{3}'
                    maxLength={3}
                    defaultValue='USD'
                  />
                </label>
                <p className='text-muted-foreground self-end text-sm'>
                  {t('poolHint')}
                </p>
                <label className='grid gap-1 md:col-span-3'>
                  {mode === 'manual' ? t('onePerLine') : t('fileFormats')}
                  {mode === 'manual' ? (
                    <Textarea
                      name='keys'
                      required
                      spellCheck={false}
                      rows={4}
                      maxLength={2 * 1024 * 1024}
                    />
                  ) : (
                    <Input
                      name='file'
                      type='file'
                      accept='.csv,.xlsx,.xml'
                      required
                    />
                  )}
                </label>
                <div className='flex gap-2 md:col-span-3'>
                  <Button type='submit'>{t('receiveKeys')}</Button>
                  <Button
                    type='button'
                    variant='outline'
                    onClick={() => {
                      setMode(null);
                      importId.current = null;
                    }}
                  >
                    {t('cancelImport')}
                  </Button>
                </div>
              </fieldset>
            </form>
          </CardContent>
        </Card>
      )}
      {feedback && (
        <p role={feedback === 'imported' ? 'status' : 'alert'}>{t(feedback)}</p>
      )}
      <form
        className='flex flex-wrap items-end gap-2'
        onSubmit={(event) => {
          event.preventDefault();
          setSelection({ pool: filter.trim(), batchId: null, cursors: [null] });
        }}
      >
        <label className='grid gap-1'>
          {t('filterPool')}
          <Input
            value={filter}
            maxLength={128}
            onChange={(event) => setFilter(event.target.value)}
          />
        </label>
        <Button type='submit' variant='outline'>
          {t('find')}
        </Button>
        <Button
          type='button'
          variant='outline'
          onClick={() => {
            setFilter('');
            setSelection({ ...allUnits });
          }}
        >
          {t('allKeys')}
        </Button>
        {selection.batchId && (
          <span className='text-muted-foreground text-sm'>
            {t('importedBatch')}
          </span>
        )}
      </form>
      {!current && <p role='status'>{t('loadingKeys')}</p>}
      {current?.error && <p role='alert'>{t(current.error)}</p>}
      {current?.page && (
        <>
          <div className='overflow-x-auto rounded-lg border'>
            <table className='w-full text-left text-sm'>
              <thead className='bg-muted text-muted-foreground'>
                <tr>
                  {columns.map((column) => (
                    <th key={column} scope='col' className='px-3 py-2'>
                      {t(column)}
                    </th>
                  ))}
                </tr>
              </thead>
              <tbody className='divide-y'>
                {current.page.units.map((unit) => (
                  <tr key={unit.id}>
                    <td
                      className='px-3 py-2 font-mono whitespace-nowrap'
                      title={unit.id}
                    >
                      {unit.id.slice(0, 8)}
                    </td>
                    <td className='px-3 py-2 font-medium'>{unit.pool}</td>
                    <td className='px-3 py-2'>
                      {t(unit.issued_at === null ? 'available' : 'issued')}
                    </td>
                    <td className='px-3 py-2'>
                      {unit.sale ? (
                        <>
                          <span className='font-medium'>
                            {unit.sale.channel ?? t('unknownSalesChannel')}
                          </span>
                          <span className='text-muted-foreground block text-xs'>
                            {t('saleStore')} {unit.sale.store_id} ·{' '}
                            {t('saleOrder')} {unit.sale.order_id}
                          </span>
                        </>
                      ) : (
                        '—'
                      )}
                    </td>
                    <td className='px-3 py-2'>{unit.source}</td>
                    <td className='px-3 py-2'>{unit.location}</td>
                    <td className='px-3 py-2 whitespace-nowrap'>
                      {new Date(unit.received_at).toLocaleDateString(locale, {
                        timeZone: 'UTC'
                      })}
                    </td>
                    <td className='px-3 py-2 whitespace-nowrap'>
                      {unit.issued_at === null
                        ? '—'
                        : new Date(unit.issued_at).toLocaleString(locale, {
                            timeZone: 'UTC',
                            day: '2-digit',
                            month: '2-digit',
                            year: 'numeric',
                            hour: '2-digit',
                            minute: '2-digit'
                          })}
                    </td>
                    <td className='px-3 py-2 whitespace-nowrap'>
                      {unit.unit_cost} {unit.currency}
                    </td>
                  </tr>
                ))}
                {current.page.units.length === 0 && (
                  <tr>
                    <td className='px-3 py-4' colSpan={columns.length}>
                      {t('noKeys')}
                    </td>
                  </tr>
                )}
              </tbody>
            </table>
          </div>
          <div className='flex gap-2'>
            {selection.cursors.length > 1 && (
              <Button
                variant='outline'
                type='button'
                onClick={() =>
                  setSelection({
                    ...selection,
                    cursors: selection.cursors.slice(0, -1)
                  })
                }
              >
                {t('previous')}
              </Button>
            )}
            {current.page.next_before_id && (
              <Button
                variant='outline'
                type='button'
                onClick={() =>
                  setSelection({
                    ...selection,
                    cursors: [
                      ...selection.cursors,
                      current.page?.next_before_id ?? null
                    ]
                  })
                }
              >
                {t('next')}
              </Button>
            )}
          </div>
        </>
      )}
    </section>
  );
}
