import { OrdersList } from '@rustok/commerce-admin';
import { PageContainer } from '@/widgets/app-shell';

export const metadata = {
  title: 'RusTok Admin: Orders'
};

type PageProps = {
  searchParams: Promise<Record<string, string | string[] | undefined>>;
};

function pickParam(value: string | string[] | undefined): string | undefined {
  return Array.isArray(value) ? value[0] : value;
}

function toPositiveInt(value: string | undefined, fallback: number): number {
  const parsed = Number(value);
  return Number.isInteger(parsed) && parsed > 0 ? parsed : fallback;
}

export default async function OrdersPage({ searchParams }: PageProps) {
  const params = await searchParams;
  const page = toPositiveInt(pickParam(params.page), 1);
  const perPage = toPositiveInt(pickParam(params.perPage), 20);
  const status = pickParam(params.status)?.trim() || undefined;

  return (
    <PageContainer
      scrollable={false}
      pageTitle='Orders'
      pageDescription='View and manage store orders, fulfillment status, and customer purchases.'
    >
      <div className='flex flex-1 flex-col space-y-4'>
        <OrdersList page={page} perPage={perPage} status={status} />
      </div>
    </PageContainer>
  );
}
