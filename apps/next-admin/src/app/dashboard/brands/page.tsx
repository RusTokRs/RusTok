import { PageContainer } from '@/widgets/app-shell';
import { BrandsPage } from '@rustok/product-admin';

export const metadata = {
  title: 'RusTok Admin: Brands'
};

export default function Page() {
  return (
    <PageContainer
      pageTitle='Brands'
      pageDescription='Manage brand directory, manufacturers, and category-scoped brand catalogs.'
    >
      <BrandsPage />
    </PageContainer>
  );
}
