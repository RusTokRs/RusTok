import { ForumTopicOperation } from '@rustok/forum-admin';
import { PageContainer } from '@/widgets/app-shell';

export const metadata = {
  title: 'Rename Forum Topic Route | RusToK Admin'
};

export default function ForumTopicSlugRenamePage() {

  return (
    <PageContainer
      scrollable
      pageTitle='Rename Forum Topic Route'
      pageDescription='Preserve an existing localized route as an immutable redirect while changing its canonical slug.'
    >
      <ForumTopicOperation operation='rename-slug' />
    </PageContainer>
  );
}
