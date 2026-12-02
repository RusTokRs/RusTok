import { PageContainer } from '@/widgets/app-shell';
import { CategoriesPage } from '@rustok/product-admin';

export const metadata = {
  title: 'RusTok Admin: Categories'
};

export default function Page() {
  return (
    <PageContainer
      pageTitle='Categories'
      pageDescription='Organize your catalog with hierarchical categories and attribute schemas.'
    >
      <CategoriesPage />
    </PageContainer>
  );
}
