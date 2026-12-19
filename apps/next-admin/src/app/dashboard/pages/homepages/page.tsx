import { auth } from '@/auth';
import { PageContainer } from '@/widgets/app-shell';
import { PagesHomepagesPage } from '@rustok/pages-admin';
import { getTranslations } from '@rustok/next-fluent/server';

type Query = Promise<{
  channel_id?: string | string[];
  target_id?: string | string[];
}>;

export async function generateMetadata() {
  const t = await getTranslations('pages.homepages');
  return { title: t('title') };
}

export default async function Page({ searchParams }: { searchParams: Query }) {
  const [session, t, query] = await Promise.all([
    auth(),
    getTranslations('pages.homepages'),
    searchParams
  ]);
  const expectedSessionId = session?.user?.rustokSessionId;
  const tenantSlug = session?.user?.tenantSlug;
  const tenantId = session?.user?.tenantId;

  return (
    <PageContainer
      scrollable
      pageTitle={t('title')}
      pageDescription={t('description')}
    >
      <PagesHomepagesPage
        key={JSON.stringify([expectedSessionId, tenantSlug, tenantId])}
        opts={{ expectedSessionId, tenantSlug, tenantId }}
        channelId={
          typeof query.channel_id === 'string' ? query.channel_id : undefined
        }
        targetId={
          typeof query.target_id === 'string' ? query.target_id : undefined
        }
        invalidScope={
          Array.isArray(query.channel_id) || Array.isArray(query.target_id)
        }
      />
    </PageContainer>
  );
}
