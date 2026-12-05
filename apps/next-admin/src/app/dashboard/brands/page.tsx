import { PageContainer } from '@/widgets/app-shell';
import { BrandsClient } from '@/modules/brands-client';

export const metadata = {
  title: 'RusTok Admin: Brands'
};

export default function Page() {
  return (
    <PageContainer
      pageTitle='Brands'
      pageDescription='Manage brand directory, manufacturers, and category-scoped brand catalogs.'
    >
      <BrandsClient />
    </PageContainer>
  );
}
