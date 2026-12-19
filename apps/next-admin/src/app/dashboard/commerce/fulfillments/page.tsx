import { FulfillmentsList } from '@rustok/commerce-admin';
import { PageContainer } from '@/widgets/app-shell';

export const metadata = {
  title: 'RusTok Admin: Fulfillments'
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

export default async function FulfillmentsPage({ searchParams }: PageProps) {
  const params = await searchParams;
  const page = toPositiveInt(pickParam(params.page), 1);
  const perPage = toPositiveInt(pickParam(params.perPage), 20);
  const status = pickParam(params.status)?.trim() || undefined;
  const orderId = pickParam(params.orderId)?.trim() || undefined;

  return (
    <PageContainer
      scrollable={false}
      pageTitle='Fulfillments'
      pageDescription='Shipment fulfillments with carrier tracking and delivery progress.'
    >
      <div className='flex flex-1 flex-col space-y-4'>
        <FulfillmentsList
          page={page}
          perPage={perPage}
          status={status}
          orderId={orderId}
        />
      </div>
    </PageContainer>
  );
}
