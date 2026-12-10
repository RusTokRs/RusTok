'use client';

import { useEffect, useState } from 'react';
import { useLocale, useTranslations } from '@rustok/next-fluent/client';
import type { DashboardSessionScope } from '@/shared/hooks/use-dashboard-session-scope';
import { Button } from '@/shared/ui/shadcn/button';
import { Input } from '@/shared/ui/shadcn/input';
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
  const time = new Intl.DateTimeFormat(locale, {
    timeZone: 'UTC',
    dateStyle: 'short',
    timeStyle: 'short'
  });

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
      {orders?.length === 0 && <p>{t('noOrders')}</p>}
      {orders && orders.length > 0 && (
        <div className='overflow-x-auto rounded-lg border'>
          <table className='w-full text-left text-sm'>
            <thead className='bg-muted text-muted-foreground'>
              <tr>
                {(
                  [
                    'invoiceNumber',
                    'saleOrder',
                    'salesChannel',
                    'orderReceived',
                    'paidAt',
                    'stockStatus'
                  ] as const
                ).map((key) => (
                  <th scope='col' className='px-3 py-2' key={key}>
                    {t(key)}
                  </th>
                ))}
              </tr>
            </thead>
            <tbody className='divide-y'>
              {orders.map((order) => (
                <tr key={order.id}>
                  <td className='px-3 py-2 font-medium'>
                    {order.invoice_number}
                  </td>
                  <td className='px-3 py-2'>{order.order_id}</td>
                  <td className='px-3 py-2'>
                    {order.sales_channel ?? t('unknownSalesChannel')}
                  </td>
                  <td className='px-3 py-2'>
                    {time.format(order.received_at)}
                  </td>
                  <td className='px-3 py-2'>
                    {order.paid_at == null ? '—' : time.format(order.paid_at)}
                  </td>
                  <td className='px-3 py-2'>{t(orderStatus(order))}</td>
                </tr>
              ))}
            </tbody>
          </table>
        </div>
      )}
      <div className='flex gap-2'>
        {filter.offset > 0 && (
          <Button
            type='button'
            variant='outline'
            onClick={() =>
              setFilter({ ...filter, offset: filter.offset - 100 })
            }
          >
            {t('previous')}
          </Button>
        )}
        {orders?.length === 100 && filter.offset < 100_000 && (
          <Button
            type='button'
            variant='outline'
            onClick={() =>
              setFilter({ ...filter, offset: filter.offset + 100 })
            }
          >
            {t('next')}
          </Button>
        )}
      </div>
    </section>
  );
}
