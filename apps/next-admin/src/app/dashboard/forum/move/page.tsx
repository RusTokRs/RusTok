import { ForumTopicOperation } from '@rustok/forum-admin';
import { PageContainer } from '@/widgets/app-shell';

export const metadata = {
  title: 'Move Forum Topic | RusToK Admin'
};

export default function ForumTopicMovePage() {
  return (
    <PageContainer
      scrollable
      pageTitle='Move Forum Topic'
      pageDescription='Move a topic to another active category.'
    >
      <ForumTopicOperation operation='move' />
    </PageContainer>
  );
}
