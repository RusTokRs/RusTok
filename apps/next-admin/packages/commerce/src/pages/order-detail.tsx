'use client';

import { useCallback } from 'react';
import Link from 'next/link';
import { Card, CardContent } from '@/shared/ui/shadcn/card';
import { useAdminQuery } from '@/shared/hooks/use-admin-query';
import { useDashboardSessionScope } from '@/shared/hooks/use-dashboard-session-scope';
import { getOrderDetail } from '../api';
import { OrderDetailView } from '../components/order-detail';

export function OrderDetail({ id }: { id: string }) {
  const { graphqlScope, loading } = useDashboardSessionScope();
  const load = useCallback(async () => {
    if (!graphqlScope) throw new Error('Sign in to view the order.');
    return getOrderDetail(graphqlScope, id);
  }, [graphqlScope, id]);
  const { result } = useAdminQuery(load);
  if (loading || result.status === 'loading') return <p role='status'>Loading order…</p>;
  const detail = result.status === 'ready' ? result.data : null;

  return (
      <div className='flex flex-1 flex-col space-y-4'>
        {result.status === 'error' ? (
          <Card className='border-destructive/50'>
            <CardContent className='text-destructive py-6 text-sm'>
              {result.message}
            </CardContent>
          </Card>
        ) : detail ? (
          <OrderDetailView detail={detail} />
        ) : (
          <Card>
            <CardContent className='text-muted-foreground flex flex-col gap-2 py-6 text-sm'>
              <span>Order not found. It may have been removed, or the id is invalid.</span>
              <Link
                href='/dashboard/commerce/orders'
                className='text-primary text-sm underline'
              >
                Back to orders
              </Link>
            </CardContent>
          </Card>
        )}
      </div>
  );
}
