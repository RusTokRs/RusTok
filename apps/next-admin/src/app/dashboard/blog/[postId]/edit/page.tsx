import { auth } from '@/auth';
import { PageContainer } from '@/widgets/app-shell';
import { PostFormPage } from '@rustok/blog-admin';
import { Suspense } from 'react';

export const metadata = {
  title: 'Dashboard: Edit Post'
};

type PageProps = {
  params: Promise<{ postId: string }>;
};

export default async function Page(props: PageProps) {
  const { postId } = await props.params;
  const session = await auth();
  const expectedSessionId = session?.user?.rustokSessionId ?? null;
  const tenantSlug = session?.user?.tenantSlug ?? null;
  const tenantId = session?.user?.tenantId ?? null;

  return (
    <PageContainer scrollable pageTitle='Edit Post'>
      <Suspense fallback={<div>Loading form...</div>}>
        <PostFormPage
          actorId={session?.user?.id ?? ''}
          postId={postId}
          expectedSessionId={expectedSessionId}
          tenantSlug={tenantSlug}
          tenantId={tenantId}
        />
      </Suspense>
    </PageContainer>
  );
}
