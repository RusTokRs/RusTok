import { auth } from '@/auth';
import { PageContainer } from '@/widgets/app-shell';
import { PostFormPage } from '@rustok/blog-admin';
import { Suspense } from 'react';

export const metadata = {
  title: 'Dashboard: New Post'
};

export default async function Page() {
  const session = await auth();
  const expectedSessionId = session?.user?.rustokSessionId ?? null;
  const tenantSlug = session?.user?.tenantSlug ?? null;
  const tenantId = session?.user?.tenantId ?? null;

  return (
    <PageContainer scrollable pageTitle='Create Post'>
      <Suspense fallback={<div>Loading form...</div>}>
        <PostFormPage
          actorId={session?.user?.id ?? ''}
          expectedSessionId={expectedSessionId}
          tenantSlug={tenantSlug}
          tenantId={tenantId}
        />
      </Suspense>
    </PageContainer>
  );
}
