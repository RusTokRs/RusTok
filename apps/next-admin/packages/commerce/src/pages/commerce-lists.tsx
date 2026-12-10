'use client';

import { useCallback, type ComponentType } from 'react';
import type { PaginationState } from '@tanstack/react-table';
import { useAdminQuery } from '@/shared/hooks/use-admin-query';
import { useDashboardSessionScope } from '@/shared/hooks/use-dashboard-session-scope';
import { Card, CardContent } from '@/shared/ui/shadcn/card';
import {
  listFulfillments,
  listOrders,
  listPaymentCollections,
  listRefunds,
  type GqlOpts
} from '../api';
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
  page,
  perPage,
  status,
  orderId,
  list,
  TableComponent
}: ListFilter & {
  list: (
    opts: GqlOpts,
    filter: ListFilter
  ) => Promise<{ items: T[]; total: number; page: number; perPage: number }>;
  TableComponent: ComponentType<{
    data: T[];
    totalItems: number;
    serverPagination: PaginationState;
  }>;
}) {
  const { graphqlScope, loading } = useDashboardSessionScope();
  const load = useCallback(async () => {
    if (!graphqlScope) throw new Error('Sign in to view this workspace.');
    return list(graphqlScope, { page, perPage, status, orderId });
  }, [graphqlScope, list, page, perPage, status, orderId]);
  const { result } = useAdminQuery(load);
  if (loading || result.status === 'loading')
    return <p role='status'>Loading…</p>;
  if (result.status === 'error') {
    return (
      <Card className='border-destructive/50'>
        <CardContent className='text-destructive py-6 text-sm' role='alert'>
          {result.message}
        </CardContent>
      </Card>
    );
  }
  const {
    items,
    total,
    page: resultPage,
    perPage: resultPageSize
  } = result.data;
  return (
    <TableComponent
      data={items}
      totalItems={total}
      serverPagination={{ pageIndex: resultPage - 1, pageSize: resultPageSize }}
    />
  );
}

export function OrdersList(props: ListFilter) {
  return (
    <CommerceList {...props} list={listOrders} TableComponent={OrdersTable} />
  );
}

export function FulfillmentsList(props: ListFilter) {
  return (
    <CommerceList
      {...props}
      list={listFulfillments}
      TableComponent={FulfillmentsTable}
    />
  );
}

export function PaymentsList(props: ListFilter) {
  return (
    <CommerceList
      {...props}
      list={listPaymentCollections}
      TableComponent={PaymentsTable}
    />
  );
}

export function RefundsList(props: ListFilter) {
  return (
    <CommerceList {...props} list={listRefunds} TableComponent={RefundsTable} />
  );
}
