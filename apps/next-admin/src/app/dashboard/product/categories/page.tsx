import { PageContainer } from '@/widgets/app-shell';
import { ProductCategoriesClient } from '@/modules/product-categories-client';

export const metadata = {
  title: 'RusTok Admin: Categories'
};

export default function Page() {
  return (
    <PageContainer
      pageTitle='Categories'
      pageDescription='Organize your catalog with hierarchical categories and attribute schemas.'
    >
      <ProductCategoriesClient />
    </PageContainer>
  );
}
