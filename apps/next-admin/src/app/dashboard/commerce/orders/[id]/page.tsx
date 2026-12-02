import { OrderDetail } from '@rustok/commerce-admin';
import { PageContainer } from '@/widgets/app-shell';
export const metadata = {
  title: 'RusTok Admin: Order Detail'
};

type PageProps = {
  params: Promise<{ id: string }>;
};

export default async function OrderDetailPage({ params }: PageProps) {
  const { id } = await params;

  return (
    <PageContainer
      scrollable
      pageTitle='Order Detail'
      pageDescription='Order summary, line items, payment collection, and fulfillment snapshot.'
    >
      <OrderDetail id={id} />
    </PageContainer>
  );
}
