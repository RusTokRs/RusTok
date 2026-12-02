import { ForumTopicOperation } from '@rustok/forum-admin';
import { PageContainer } from '@/widgets/app-shell';

export const metadata = {
  title: 'Split Forum Topic | RusToK Admin'
};

export default function ForumTopicSplitPage() {

  return (
    <PageContainer
      scrollable
      pageTitle='Split Forum Topic'
      pageDescription='Move one parent-closed reply set into a new topic without changing reply identity.'
    >
      <ForumTopicOperation operation='split' />
    </PageContainer>
  );
}
