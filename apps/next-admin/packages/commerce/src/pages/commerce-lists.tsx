'use client';

import { useCallback, type ComponentType } from 'react';
import { useAdminQuery } from '@/shared/hooks/use-admin-query';
import { useDashboardSessionScope } from '@/shared/hooks/use-dashboard-session-scope';
import { Card, CardContent } from '@/shared/ui/shadcn/card';
import { listFulfillments, listOrders, listPaymentCollections, listRefunds, type GqlOpts } from '../api';
import { FulfillmentsTable } from '../components/fulfillments-table';
import { OrdersTable } from '../components/orders-table';
import { PaymentsTable } from '../components/payments-table';
import { RefundsTable } from '../components/refunds-table';

interface ListFilter {
  page: number;
  perPage: number;
  status?: string;
  orderId?: string;
}

function CommerceList<T>({
  page, perPage, status, orderId, list, Table
}: ListFilter & {
  list: (opts: GqlOpts, filter: ListFilter) => Promise<{ items: T[]; total: number }>;
  Table: ComponentType<{ data: T[]; totalItems: number }>;
}) {
  const { graphqlScope, loading } = useDashboardSessionScope();
  const load = useCallback(async () => {
    if (!graphqlScope) throw new Error('Sign in to view this workspace.');
    return list(graphqlScope, { page, perPage, status, orderId });
  }, [graphqlScope, list, page, perPage, status, orderId]);
  const { result } = useAdminQuery(load);
  if (loading || result.status === 'loading') return <p role='status'>Loading…</p>;
  if (result.status === 'error') {
    return (
      <Card className='border-destructive/50'>
        <CardContent className='text-destructive py-6 text-sm' role='alert'>
          {result.message}
        </CardContent>
      </Card>
    );
  }
  return <Table data={result.data.items} totalItems={result.data.total} />;
}

export function OrdersList(props: ListFilter) {
  return <CommerceList {...props} list={listOrders} Table={OrdersTable} />;
}

export function FulfillmentsList(props: ListFilter) {
  return <CommerceList {...props} list={listFulfillments} Table={FulfillmentsTable} />;
}

export function PaymentsList(props: ListFilter) {
  return <CommerceList {...props} list={listPaymentCollections} Table={PaymentsTable} />;
}

export function RefundsList(props: ListFilter) {
  return <CommerceList {...props} list={listRefunds} Table={RefundsTable} />;
}
