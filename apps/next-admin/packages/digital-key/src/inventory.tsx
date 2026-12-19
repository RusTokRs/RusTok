'use client';

import { useEffect, useMemo, useRef, useState, type FormEvent } from 'react';
import type { ColumnDef, StockFeatures } from '@tanstack/react-table';
import { useLocale, useTranslations } from '@rustok/next-fluent/client';
import type { GqlOpts } from '@/lib/graphql';
import {
  listStockJournalLinks,
  type StockJournalBatch,
  type StockJournalFocus,
  type StockJournalLinks
} from './accounting-api';
import type { DashboardSessionScope } from '@/shared/hooks/use-dashboard-session-scope';
import { Button } from '@/shared/ui/shadcn/button';
import { Card, CardContent } from '@/shared/ui/shadcn/card';
import { Input } from '@/shared/ui/shadcn/input';
import { Textarea } from '@/shared/ui/shadcn/textarea';
import { DataTableCursorPagination } from '@/widgets/data-table/data-table-pagination';
import { DataTableShell } from '@/widgets/data-table/data-table-shell';
import { ActorName } from './actor';
import { KeyCode } from './key-code';
import {
  importFormats,
  loadImportTemplate,
  InventoryError,
  listUnits,
  receive,
  type ImportMode,
  type Unit,
  type UnitFilters,
  type UnitsPage
} from './inventory-api';

type Selection = UnitFilters & {
  batchId: string | null;
  cursors: (string | null)[];
};

function InventoryTrace({ unit }: { unit: Unit }) {
  const t = useTranslations('digital.keys');
  const [opened, setOpened] = useState(false);
  return (
    <details
      className='mt-1 text-xs'
      onToggle={(event) => {
        if (event.currentTarget.open) setOpened(true);
      }}
    >
      <summary className='cursor-pointer'>{t('trace')}</summary>
      <dl className='space-y-1 break-all'>
        <dt>{t('batchId')}</dt>
        <dd className='font-mono'>{unit.batch_id}</dd>
        <dt>{t('recordedBy')}</dt>
        <dd>
          {opened ? <ActorName id={unit.recorded_by} /> : unit.recorded_by}
        </dd>
        {unit.sale && (
          <>
            <dt>{t('receiptId')}</dt>
            <dd className='font-mono'>{unit.sale.receipt_id}</dd>
            <dt>{t('externalInvoiceId')}</dt>
            <dd>{unit.sale.invoice_id}</dd>
            <dt>{t('invoiceNumber')}</dt>
            <dd>{unit.sale.invoice_number}</dd>
            <dt>{t('lineId')}</dt>
            <dd>{unit.sale.line_id}</dd>
            <dt>{t('approvedBy')}</dt>
            <dd>
              {opened ? (
                <ActorName id={unit.sale.approved_by} />
              ) : (
                unit.sale.approved_by
              )}
            </dd>
          </>
        )}
      </dl>
    </details>
  );
}
const emptyFilters = {
  pool: '',
  salesChannel: '',
  issuedFrom: '',
  issuedThrough: ''
};
const allUnits = { ...emptyFilters, batchId: null, cursors: [null] };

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

function StockJournalCell({
  source,
  links,
  state,
  onOpen
}: {
  source?: string;
  links?: StockJournalLinks;
  state?: 'error' | 'loading';
  onOpen?: (focus: StockJournalFocus) => void;
}) {
  const t = useTranslations('digital.keys');
  if (!source) return '—';
  if (state === 'loading')
    return <span aria-busy>{t('journalLinksLoading')}</span>;
  if (state === 'error' || !links) return t('journalLinksUnavailable');
  const link = (number: string, label: string) => (
    <a
      className='underline'
      href='#digital-key-journal'
      onClick={() => onOpen?.({ documentId: source, number })}
    >
      {label}
    </a>
  );
  if (!links.entries.length && !links.incomplete) return t('journalLinksEmpty');
  return (
    <ul className='space-y-1'>
      {links.entries.map((entry) => (
        <li key={entry.id}>
          {link(entry.transactionNumber, entry.transactionNumber)}
          {entry.isStorno && ` · ${t('reversal')}`}
        </li>
      ))}
      {links.incomplete && <li>{link('', t('journalLinksIncomplete'))}</li>}
    </ul>
  );
}

export function Inventory({
  scope,
  canReceive,
  revealAllowed,
  revision,
  journalScope,
  journalRevision = 0,
  onOpenJournal
}: {
  scope: DashboardSessionScope;
  canReceive: boolean;
  revealAllowed: boolean;
  revision: number;
  journalScope?: GqlOpts;
  journalRevision?: number;
  onOpenJournal?: (focus: StockJournalFocus) => void;
}) {
  const t = useTranslations('digital.keys');
  const locale = useLocale();
  const [mode, setMode] = useState<ImportMode | null>(null);
  const [filters, setFilters] = useState<UnitFilters>(emptyFilters);
  const [selection, setSelection] = useState<Selection>(allUnits);
  const [result, setResult] = useState<{
    selection: Selection;
    page?: UnitsPage;
    error?: ReturnType<typeof errorKey>;
  }>();
  const [submitting, setSubmitting] = useState(false);
  const [templateError, setTemplateError] = useState(false);
  const [feedback, setFeedback] = useState<
    'imported' | ReturnType<typeof errorKey>
  >();
  const busy = useRef(false);
  const importId = useRef<string | null>(null);
  const current = result?.selection === selection ? result : undefined;
  const page = current?.page;
  const [journalResult, setJournalResult] = useState<{
    page: UnitsPage;
    scope: GqlOpts;
    revision: number;
    data?: StockJournalBatch;
  }>();
  useEffect(() => {
    setJournalResult(undefined);
    if (!page?.units.length || !journalScope) return;
    let cancelled = false;
    const receives = [...new Set(page.units.map((unit) => unit.batch_id))];
    const issues = [
      ...new Set(
        page.units.flatMap((unit) => (unit.sale ? [unit.sale.receipt_id] : []))
      )
    ];
    const stamp = { page, scope: journalScope, revision: journalRevision };
    listStockJournalLinks(journalScope, receives, issues).then(
      (data) => {
        if (!cancelled) setJournalResult({ ...stamp, data });
      },
      () => {
        if (!cancelled) setJournalResult(stamp);
      }
    );
    return () => {
      cancelled = true;
    };
  }, [page, journalScope, journalRevision]);
  const journal =
    journalResult?.page === page &&
    journalResult?.scope === journalScope &&
    journalResult?.revision === journalRevision
      ? journalResult
      : undefined;
  const journalIndexes = useMemo(
    () => ({
      receives: new Map(
        journal?.data?.receives.map((source) => [source.documentId, source])
      ),
      issues: new Map(
        journal?.data?.issues.map((source) => [source.documentId, source])
      )
    }),
    [journal]
  );

  const canReveal = revealAllowed && current?.page?.can_reveal === true;
  const activeMode =
    !canReceive || (mode === 'manual' && !canReveal) ? null : mode;

  useEffect(() => {
    const controller = new AbortController();
    const { batchId, cursors } = selection;
    listUnits(
      scope,
      selection,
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
  }, [scope, selection, revision]);

  function showForm(next: ImportMode) {
    if (!canReceive || busy.current || (next === 'manual' && !canReveal))
      return;
    if (mode !== next) importId.current = null;
    setMode(next);
    setFeedback(undefined);
    setTemplateError(false);
  }

  async function downloadTemplate(format: (typeof importFormats)[number]) {
    setTemplateError(false);
    try {
      const file = await loadImportTemplate(scope, format);
      const url = URL.createObjectURL(file);
      const link = document.createElement('a');
      link.href = url;
      link.download = `digital-keys-template.${format}`;
      link.click();
      window.setTimeout(() => URL.revokeObjectURL(url), 1000);
    } catch {
      setTemplateError(true);
    }
  }

  async function submit(event: FormEvent<HTMLFormElement>) {
    event.preventDefault();
    if (!activeMode || busy.current) return;
    busy.current = true;
    setSubmitting(true);
    setFeedback(undefined);
    importId.current ??= crypto.randomUUID();
    try {
      const { id, pool } = await receive(
        scope,
        activeMode,
        importId.current,
        new FormData(event.currentTarget)
      );
      importId.current = null;
      setMode(null);
      setFilters({ ...emptyFilters, pool });
      setSelection({ ...allUnits, pool, batchId: id });
      setFeedback('imported');
    } catch (error) {
      setFeedback(errorKey(error));
    } finally {
      busy.current = false;
      setSubmitting(false);
    }
  }

  const columns = useMemo(() => {
    const time = new Intl.DateTimeFormat(locale, {
      timeZone: 'UTC',
      day: '2-digit',
      month: '2-digit',
      year: 'numeric',
      hour: '2-digit',
      minute: '2-digit'
    });
    const decimal = new Intl.NumberFormat(locale);
    const separator =
      decimal.formatToParts(1.1).find((part) => part.type === 'decimal')
        ?.value ?? '.';
    function cost(value: string) {
      const [whole, fraction] = value.split('.');
      return (
        decimal.format(BigInt(whole)) + (fraction ? separator + fraction : '')
      );
    }
    const definitions = [
      {
        id: 'keyCode',
        header: t('keyCode'),
        cell: ({ row: { original: unit } }) => (
          <KeyCode id={unit.id} allowed={canReveal} scope={scope} />
        )
      },
      {
        id: 'keyId',
        accessorKey: 'id',
        header: t('keyId'),
        cell: ({ row: { original: unit } }) => (
          <span className='font-mono' title={unit.id}>
            {unit.id.slice(0, 8)}
          </span>
        )
      },
      { accessorKey: 'pool', header: t('pool') },
      {
        id: 'stockStatus',
        accessorKey: 'issued_at',
        header: t('stockStatus'),
        cell: ({ row: { original: unit } }) =>
          t(unit.issued_at === null ? 'available' : 'issued')
      },
      {
        id: 'salesChannel',
        accessorFn: (unit) => unit.sale?.channel,
        header: t('salesChannel'),
        cell: ({
          row: {
            original: { sale }
          }
        }) =>
          sale ? (
            <>
              <span className='font-medium'>
                {sale.channel ?? t('unknownSalesChannel')}
              </span>
              <span className='text-muted-foreground block text-xs'>
                {t('saleStore')} {sale.store_id} · {t('saleOrder')}{' '}
                {sale.order_id}
              </span>
            </>
          ) : (
            '—'
          )
      },
      {
        id: 'paidAt',
        accessorFn: (unit) => unit.sale?.paid_at,
        header: t('paidAt'),
        cell: ({
          row: {
            original: { sale }
          }
        }) => (sale?.paid_at != null ? time.format(sale.paid_at) : '—')
      },
      {
        id: 'handoff',
        accessorFn: (unit) => unit.sale?.delivered_at,
        header: t('handoff'),
        cell: ({
          row: {
            original: { sale }
          }
        }) => {
          if (!sale) return '—';
          if (sale.delivered_at != null)
            return (
              <>
                {t('handoffConfirmed')}
                <div className='text-xs'>{time.format(sale.delivered_at)}</div>
              </>
            );
          if (sale.delivery_started_at != null)
            return (
              <>
                {t('handoffFetched')}
                <div className='text-xs'>
                  {time.format(sale.delivery_started_at)}
                </div>
              </>
            );
          return t('handoffWaiting');
        }
      },
      {
        id: 'source',
        accessorKey: 'source',
        header: t('source'),
        cell: ({ row: { original: unit } }) => (
          <>
            {unit.source}
            <InventoryTrace unit={unit} />
          </>
        )
      },
      { accessorKey: 'location', header: t('location') },
      {
        id: 'receivedAt',
        accessorKey: 'received_at',
        header: t('receivedAt'),
        cell: ({ row: { original: unit } }) => time.format(unit.received_at)
      },
      {
        id: 'issuedAt',
        accessorKey: 'issued_at',
        header: t('issuedAt'),
        cell: ({ row: { original: unit } }) =>
          unit.issued_at === null ? '—' : time.format(unit.issued_at)
      },
      {
        id: 'unitCost',
        accessorKey: 'unit_cost',
        header: t('unitCost'),
        cell: ({ row: { original: unit } }) =>
          `${cost(unit.unit_cost)} ${unit.currency}`
      }
    ] satisfies ColumnDef<StockFeatures, Unit>[];
    if (journalScope) {
      const state = !journal ? 'loading' : journal.data ? undefined : 'error';
      for (const [kind, title] of [
        ['receives', 'journalReceiptColumn'],
        ['issues', 'journalIssueColumn']
      ] as const) {
        definitions.push({
          id: kind === 'receives' ? 'receiptJournal' : 'issueJournal',
          header: t(title),
          cell: ({ row: { original: unit } }) => {
            const source =
              kind === 'receives' ? unit.batch_id : unit.sale?.receipt_id;
            return (
              <StockJournalCell
                source={source}
                state={state}
                links={source ? journalIndexes[kind].get(source) : undefined}
                onOpen={onOpenJournal}
              />
            );
          }
        });
      }
    }
    return definitions.map((column) => ({
      ...column,
      meta: { label: column.header },
      enableColumnFilter: false,
      enableSorting: false
    }));
  }, [
    canReveal,
    locale,
    scope,
    t,
    journalScope,
    journal,
    journalIndexes,
    onOpenJournal
  ]);
  const nextCursor = current?.page?.next_before_id;
  return (
    <section className='space-y-4' aria-label={t('inventory')}>
      {canReceive && (
        <div className='flex flex-wrap gap-2'>
          {canReveal && (
            <Button
              type='button'
              onClick={() => showForm('manual')}
              disabled={submitting}
            >
              {t('addKeys')}
            </Button>
          )}
          <Button
            type='button'
            variant='outline'
            onClick={() => showForm('file')}
            disabled={submitting}
          >
            {t('importFile')}
          </Button>
        </div>
      )}
      {activeMode && (
        <Card>
          <CardContent>
            <form
              key={activeMode}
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
                  {activeMode === 'manual' ? t('onePerLine') : t('fileFormats')}
                  {activeMode === 'manual' ? (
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
                      accept={importFormats
                        .map((format) => `.${format}`)
                        .join(',')}
                      required
                    />
                  )}
                </label>
                {activeMode === 'file' && (
                  <div className='grid gap-2 md:col-span-3'>
                    <div
                      className='flex flex-wrap items-center gap-2'
                      role='group'
                      aria-label={t('downloadTemplate')}
                    >
                      <span className='text-sm'>{t('downloadTemplate')}</span>
                      {importFormats.map((format) => (
                        <Button
                          key={format}
                          type='button'
                          variant='outline'
                          size='sm'
                          onClick={() => void downloadTemplate(format)}
                        >
                          {format.toUpperCase()}
                        </Button>
                      ))}
                    </div>
                    <p className='text-muted-foreground text-sm'>
                      {t('templateHint')}
                    </p>
                    {templateError && <p role='alert'>{t('templateFailed')}</p>}
                  </div>
                )}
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
          setSelection({
            ...allUnits,
            ...filters,
            pool: filters.pool.trim(),
            salesChannel: filters.salesChannel.trim()
          });
        }}
      >
        <label className='grid gap-1'>
          {t('filterPool')}
          <Input
            value={filters.pool}
            maxLength={128}
            onChange={(event) =>
              setFilters({ ...filters, pool: event.target.value })
            }
          />
        </label>
        <label className='grid gap-1'>
          {t('filterChannel')}
          <Input
            value={filters.salesChannel}
            maxLength={128}
            onChange={(event) =>
              setFilters({ ...filters, salesChannel: event.target.value })
            }
          />
        </label>
        <label className='grid gap-1'>
          {t('issuedFrom')}
          <Input
            type='date'
            value={filters.issuedFrom}
            max={filters.issuedThrough || undefined}
            onChange={(event) =>
              setFilters({ ...filters, issuedFrom: event.target.value })
            }
          />
        </label>
        <label className='grid gap-1'>
          {t('issuedThrough')}
          <Input
            type='date'
            value={filters.issuedThrough}
            min={filters.issuedFrom || undefined}
            onChange={(event) =>
              setFilters({ ...filters, issuedThrough: event.target.value })
            }
          />
        </label>
        <Button type='submit' variant='outline'>
          {t('find')}
        </Button>
        <Button
          type='button'
          variant='outline'
          onClick={() => {
            setFilters(emptyFilters);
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
        <DataTableShell
          columns={columns}
          ariaLabel={t('inventory')}
          emptyMessage={t('noKeys')}
          data={current.page.units}
          getRowId={(unit) => unit.id}
          pagination={
            <DataTableCursorPagination
              onPrevious={
                selection.cursors.length > 1
                  ? () =>
                      setSelection({
                        ...selection,
                        cursors: selection.cursors.slice(0, -1)
                      })
                  : undefined
              }
              onNext={
                nextCursor
                  ? () =>
                      setSelection({
                        ...selection,
                        cursors: [...selection.cursors, nextCursor]
                      })
                  : undefined
              }
            />
          }
        />
      )}
    </section>
  );
}
