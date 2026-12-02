import { OrderChangesClient } from '@/modules/commerce-admin-client';

export const metadata = {
  title: 'Dashboard: Order Changes'
};

export default function Page() {
  return <OrderChangesClient />;
}
