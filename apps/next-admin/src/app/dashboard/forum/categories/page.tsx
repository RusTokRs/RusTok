import { PageContainer } from '@/widgets/app-shell';
import { ForumCategoriesClient } from '@/modules/forum-categories-client';

export const metadata = {
  title: 'Dashboard: Forum Category Management'
};

export default function Page() {
  return (
    <PageContainer
      scrollable
      pageTitle='Forum Categories'
      pageDescription='Organize forum taxonomy, category hierarchy, subcategory trees, and direct topic posting policies.'
    >
      <ForumCategoriesClient />
    </PageContainer>
  );
}
