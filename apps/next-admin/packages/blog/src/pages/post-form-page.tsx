'use client';

import { useCallback, useMemo } from 'react';
import { useLocale, useTranslations } from '@rustok/next-fluent/client';
import { useAdminQuery } from '@/shared/hooks/use-admin-query';
import { getPost } from '../api/posts';
import type { GqlOpts } from '../api/posts';
import PostForm from '../components/post-form';

interface PostFormPageProps {
  postId?: string;
  actorId: string;
  expectedSessionId?: string | null;
  tenantSlug?: string | null;
  tenantId?: string | null;
}

export default function PostFormPage({
  postId,
  actorId,
  expectedSessionId,
  tenantSlug,
  tenantId
}: PostFormPageProps) {
  const locale = useLocale();
  const t = useTranslations('blog');
  const opts = useMemo<GqlOpts>(
    () => ({ expectedSessionId, tenantSlug, tenantId, locale }),
    [expectedSessionId, tenantSlug, tenantId, locale]
  );
  const load = useCallback(async () => {
    if (
      !opts.expectedSessionId ||
      !opts.tenantSlug ||
      !opts.tenantId ||
      !actorId
    ) {
      throw new Error('Sign in to manage blog posts.');
    }
    return postId ? getPost(postId, opts) : null;
  }, [postId, opts, actorId]);
  const { result } = useAdminQuery(load);
  if (result.status === 'loading') return <p role='status'>Loading form…</p>;
  if (result.status === 'error') return <p role='alert'>{result.message}</p>;
  const initialData = result.data;
  if (postId && !initialData) return <p>{t('detail.notFound')}</p>;

  return (
    <PostForm
      initialData={initialData}
      actorId={actorId}
      pageTitle={initialData ? t('form.editTitle') : t('form.createTitle')}
      gqlOpts={opts}
    />
  );
}
