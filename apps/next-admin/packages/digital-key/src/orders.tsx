'use client';

import { useEffect, useMemo, useState } from 'react';
import type { ColumnDef, StockFeatures } from '@tanstack/react-table';
import { useLocale, useTranslations } from '@rustok/next-fluent/client';
import type { DashboardSessionScope } from '@/shared/hooks/use-dashboard-session-scope';
import { Button } from '@/shared/ui/shadcn/button';
import { Input } from '@/shared/ui/shadcn/input';
import { DataTableCursorPagination } from '@/widgets/data-table/data-table-pagination';
import { DataTableShell } from '@/widgets/data-table/data-table-shell';
import { listOrders, type SaleOrder } from './inventory-api';

function orderStatus(order: SaleOrder) {
  if (order.rejected_at != null) return 'orderRejected';
  if (order.approved_at == null) return 'orderAwaitingIssue';
  if (order.delivered_at != null) return 'handoffConfirmed';
  if (order.delivery_started_at != null) return 'handoffFetched';
  return 'handoffWaiting';
}

export function Orders({ scope }: { scope: DashboardSessionScope }) {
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
      {opened && <OrderList scope={scope} />}
    </details>
  );
}

function OrderList({ scope }: { scope: DashboardSessionScope }) {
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
  }, [scope, filter]);

  const columns = useMemo(() => {
    const time = new Intl.DateTimeFormat(locale, {
      timeZone: 'UTC',
      dateStyle: 'short',
      timeStyle: 'short'
    });
    const definitions = [
      { accessorKey: 'invoice_number', header: t('invoiceNumber') },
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
          ? () => setFilter({ ...filter, offset: filter.offset - 100 })
          : undefined
      }
      onNext={
        orders?.length === 100 && filter.offset < 100_000
          ? () => setFilter({ ...filter, offset: filter.offset + 100 })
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
          <input
            type='checkbox'
            checked={pendingOnly}
            onChange={(event) => setPendingOnly(event.target.checked)}
          />
          {t('pendingOnly')}
        </label>
        <Button type='submit' variant='outline'>
          {t('find')}
        </Button>
      </form>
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
