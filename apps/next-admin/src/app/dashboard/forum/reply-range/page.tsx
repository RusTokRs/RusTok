import { ForumTopicOperation } from '@rustok/forum-admin';
import { PageContainer } from '@/widgets/app-shell';

export const metadata = {
  title: 'Move Forum Reply Range | RusToK Admin'
};

export default function ForumTopicReplyRangePage() {

  return (
    <PageContainer
      scrollable
      pageTitle='Move Forum Reply Range'
      pageDescription='Move an exact owner-position range into an existing topic without transport-local movement policy.'
    >
      <ForumTopicOperation operation='reply-range' />
    </PageContainer>
  );
}
