import { ForumTopicOperation } from '@rustok/forum-admin';
import { PageContainer } from '@/widgets/app-shell';

export const metadata = {
  title: 'Fork Forum Topic | RusToK Admin'
};

export default function ForumTopicForkPage() {

  return (
    <PageContainer
      scrollable
      pageTitle='Fork Forum Topic'
      pageDescription='Copy one reply branch into a new topic while preserving the source thread.'
    >
      <ForumTopicOperation operation='fork' />
    </PageContainer>
  );
}
