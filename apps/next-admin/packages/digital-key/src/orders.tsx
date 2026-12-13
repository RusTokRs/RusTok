'use client';

import { useEffect, useMemo, useState } from 'react';
import type { ColumnDef, StockFeatures } from '@tanstack/react-table';
import { useLocale, useTranslations } from '@rustok/next-fluent/client';
import type { DashboardSessionScope } from '@/shared/hooks/use-dashboard-session-scope';
import { Button } from '@/shared/ui/shadcn/button';
import { Input } from '@/shared/ui/shadcn/input';
import { DataTableCursorPagination } from '@/widgets/data-table/data-table-pagination';
import { DataTableShell } from '@/widgets/data-table/data-table-shell';
import { Checkbox } from '@/shared/ui/shadcn/checkbox';
import { useAdminSubmission } from '@/shared/hooks/use-admin-submission';
import {
  listOrders,
  orderDetails,
  decideOrder,
  InventoryError,
  type SaleOrder,
  type Decision,
  type OrderDetails
} from './inventory-api';

type OrderProps = {
  scope: DashboardSessionScope;
  canDecide: boolean;
  onChange: () => void;
  refresh: number;
};

function orderStatus(order: SaleOrder) {
  if (order.rejected_at != null) return 'orderRejected';
  if (order.approved_at == null) return 'orderAwaitingIssue';
  if (order.delivered_at != null) return 'handoffConfirmed';
  if (order.delivery_started_at != null) return 'handoffFetched';
  return 'handoffWaiting';
}

export function Orders(props: OrderProps) {
  const t = useTranslations('digital.keys');
  const [opened, setOpened] = useState(false);
  return (
    <details
      className='rounded-lg border p-4'
      onToggle={(event) => {
        if (event.currentTarget.open) setOpened(true);
      }}
    >
      <summary className='cursor-pointer font-medium'>
        {t('orderQueue')}
      </summary>
      {opened && <OrderList {...props} />}
    </details>
  );
}

function OrderList({ scope, canDecide, onChange, refresh }: OrderProps) {
  const [selected, setSelected] = useState<string>();
  const [notice, setNotice] = useState<'issued' | 'orderRejected'>();
  function select(id?: string) {
    setSelected(id);
    setNotice(undefined);
  }
  const t = useTranslations('digital.keys');
  const locale = useLocale();
  const [channel, setChannel] = useState('');
  const [pendingOnly, setPendingOnly] = useState(true);
  const [filter, setFilter] = useState({
    channel: '',
    pendingOnly: true,
    offset: 0
  });
  const [result, setResult] = useState<{
    filter: typeof filter;
    orders: SaleOrder[] | null;
  }>();
  const orders = result?.filter === filter ? result.orders : undefined;

  useEffect(() => {
    const controller = new AbortController();
    listOrders(scope, filter, controller.signal).then(
      (orders) => {
        if (!controller.signal.aborted) setResult({ filter, orders });
      },
      () => {
        if (!controller.signal.aborted) setResult({ filter, orders: null });
      }
    );
    return () => controller.abort();
  }, [scope, filter, refresh]);

  const columns = useMemo(() => {
    const time = new Intl.DateTimeFormat(locale, {
      timeZone: 'UTC',
      dateStyle: 'short',
      timeStyle: 'short'
    });
    const definitions = [
      {
        accessorKey: 'invoice_number',
        header: t('invoiceNumber'),
        cell: ({ row: { original } }) => (
          <Button
            type='button'
            variant='outline'
            aria-label={t('review') + ' ' + original.invoice_number}
            onClick={() => select(original.id)}
          >
            {original.invoice_number}
          </Button>
        )
      },
      { accessorKey: 'order_id', header: t('saleOrder') },
      {
        id: 'salesChannel',
        accessorKey: 'sales_channel',
        header: t('salesChannel'),
        cell: ({ row: { original: order } }) =>
          order.sales_channel ?? t('unknownSalesChannel')
      },
      {
        id: 'orderReceived',
        accessorKey: 'received_at',
        header: t('orderReceived'),
        cell: ({ row: { original: order } }) => time.format(order.received_at)
      },
      {
        id: 'paidAt',
        accessorKey: 'paid_at',
        header: t('paidAt'),
        cell: ({ row: { original: order } }) =>
          order.paid_at == null ? '—' : time.format(order.paid_at)
      },
      {
        id: 'stockStatus',
        accessorFn: orderStatus,
        header: t('stockStatus'),
        cell: ({ row: { original: order } }) => t(orderStatus(order))
      }
    ] satisfies ColumnDef<StockFeatures, SaleOrder>[];
    return definitions.map((column) => ({
      ...column,
      meta: { label: column.header },
      enableColumnFilter: false,
      enableSorting: false
    }));
  }, [locale, t]);

  const pagination = (
    <DataTableCursorPagination
      onPrevious={
        filter.offset > 0
          ? () => {
              select();
              setFilter({ ...filter, offset: filter.offset - 100 });
            }
          : undefined
      }
      onNext={
        orders?.length === 100 && filter.offset < 100_000
          ? () => {
              select();
              setFilter({ ...filter, offset: filter.offset + 100 });
            }
          : undefined
      }
    />
  );

  return (
    <section className='space-y-3 pt-4'>
      <form
        className='flex flex-wrap items-end gap-2'
        onSubmit={(event) => {
          event.preventDefault();
          select();
          setFilter({ channel: channel.trim(), pendingOnly, offset: 0 });
        }}
      >
        <label className='grid gap-1'>
          {t('filterChannel')}
          <Input
            value={channel}
            maxLength={128}
            onChange={(event) => setChannel(event.target.value)}
          />
        </label>
        <label className='flex items-center gap-2'>
          <Checkbox
            checked={pendingOnly}
            onCheckedChange={(checked) => setPendingOnly(checked === true)}
          />
          {t('pendingOnly')}
        </label>
        <Button type='submit' variant='outline'>
          {t('find')}
        </Button>
      </form>
      {notice && <p role='status'>{t(notice)}</p>}
      {selected && (
        <OrderReview
          key={selected + ':' + canDecide + ':' + refresh}
          scope={scope}
          id={selected}
          canDecide={canDecide}
          close={() => select()}
          done={(decision) => {
            setSelected(undefined);
            setNotice(decision === 'approve' ? 'issued' : 'orderRejected');
            setFilter({ ...filter, offset: 0 });
            onChange();
          }}
        />
      )}
      {orders === undefined && <p role='status'>{t('loadingOrders')}</p>}
      {orders === null && <p role='alert'>{t('error')}</p>}
      {orders ? (
        <DataTableShell
          columns={columns}
          ariaLabel={t('orderQueue')}
          emptyMessage={t('noOrders')}
          data={orders}
          getRowId={(order) => order.id}
          pagination={pagination}
        />
      ) : (
        filter.offset > 0 && pagination
      )}
    </section>
  );
}

function OrderReview({
  scope,
  id,
  canDecide,
  done,
  close
}: {
  scope: DashboardSessionScope;
  id: string;
  canDecide: boolean;
  done: (decision: Decision) => void;
  close: () => void;
}) {
  const t = useTranslations('digital.keys');
  const { mounted, submit, submitting } = useAdminSubmission();
  const [detail, setDetail] = useState<OrderDetails | null>();
  const [decision, setDecision] = useState<Decision>();
  const [error, setError] = useState<
    'insufficient' | 'denied' | 'decisionFailed'
  >();
  const [reload, setReload] = useState(0);
  useEffect(() => {
    const controller = new AbortController();
    orderDetails(scope, id, controller.signal).then(
      (data) => {
        if (!controller.signal.aborted) setDetail(data);
      },
      () => {
        if (!controller.signal.aborted) setDetail(null);
      }
    );
    return () => controller.abort();
  }, [id, scope, reload]);

  function confirm(choice: Decision) {
    if (!canDecide || !detail || orderStatus(detail) !== 'orderAwaitingIssue')
      return;
    void submit(async () => {
      setError(undefined);
      try {
        await decideOrder(scope, id, choice);
        if (mounted.current) done(choice);
      } catch (failure) {
        if (!mounted.current) return;
        setDecision(undefined);
        setError(
          failure instanceof InventoryError && failure.insufficient
            ? 'insufficient'
            : failure instanceof InventoryError &&
                [401, 403].includes(failure.status)
              ? 'denied'
              : 'decisionFailed'
        );
        setDetail(undefined);
        setReload((n) => n + 1);
      }
    });
  }
  return (
    <section
      className='grid gap-3 rounded-lg border p-4'
      aria-busy={submitting}
    >
      <h3 className='font-medium'>
        {t('receiptId')} · {id}
      </h3>
      {error && <p role='alert'>{t(error)}</p>}
      {detail === undefined && <p role='status'>{t('loadingOrders')}</p>}
      {detail === null && <p role='alert'>{t('error')}</p>}
      {detail && (
        <>
          <p>
            {t('saleStore')} {detail.store_id} · {t('saleOrder')}{' '}
            {detail.order_id} · {t('invoiceNumber')} {detail.invoice_number} ·{' '}
            {t(orderStatus(detail))}
          </p>
          <ul>
            {detail.lines.map((line) => (
              <li key={line.line_id}>
                {t('lineId')} {line.line_id} · {line.pool} × {line.quantity}
              </li>
            ))}
          </ul>
          {canDecide &&
            orderStatus(detail) === 'orderAwaitingIssue' &&
            (decision ? (
              <div className='grid gap-2'>
                <p>
                  {t(
                    decision === 'approve' ? 'confirmApprove' : 'confirmReject'
                  )}
                </p>
                <div className='flex gap-2'>
                  <Button
                    disabled={submitting}
                    onClick={() => confirm(decision)}
                  >
                    {t('confirm')}
                  </Button>
                  <Button
                    disabled={submitting}
                    variant='outline'
                    onClick={() => setDecision(undefined)}
                  >
                    {t('cancelImport')}
                  </Button>
                </div>
              </div>
            ) : (
              <div className='flex gap-2'>
                <Button onClick={() => setDecision('approve')}>
                  {t('approve')}
                </Button>
                <Button variant='outline' onClick={() => setDecision('reject')}>
                  {t('reject')}
                </Button>
              </div>
            ))}
        </>
      )}
      <Button
        className='justify-self-start'
        variant='outline'
        disabled={submitting}
        onClick={close}
      >
        {t('close')}
      </Button>
    </section>
  );
}
