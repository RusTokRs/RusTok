import { ForumTopicOperation } from '@rustok/forum-admin';
import { PageContainer } from '@/widgets/app-shell';

export const metadata = {
  title: 'Merge Forum Topics | RusToK Admin'
};

export default function ForumTopicMergePage() {

  return (
    <PageContainer
      scrollable
      pageTitle='Merge Forum Topics'
      pageDescription='Archive one source thread into a retained canonical target.'
    >
      <ForumTopicOperation operation='merge' />
    </PageContainer>
  );
}
