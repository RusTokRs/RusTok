'use client';

import { useCallback } from 'react';
import {
  useFormatter,
  useLocale,
  useTranslations
} from '@rustok/next-fluent/client';
import { useAdminQuery } from '@/shared/hooks/use-admin-query';
import { getPost } from '../api/posts';
import { Badge } from '@/components/ui/badge';
import { Card, CardContent, CardHeader, CardTitle } from '@/components/ui/card';
import { RichTextHtml } from '@rustok/richtext/view';
import { postStatusPresentation } from '../model/presentation';

interface PostDetailPageProps {
  postId: string;
  expectedSessionId?: string | null;
  tenantSlug?: string | null;
  tenantId?: string | null;
}

export default function PostDetailPage({
  postId,
  expectedSessionId,
  tenantSlug,
  tenantId
}: PostDetailPageProps) {
  const locale = useLocale();
  const t = useTranslations('blog');
  const formatter = useFormatter();
  const load = useCallback(async () => {
    if (!expectedSessionId || !tenantSlug || !tenantId) {
      throw new Error('Sign in to view blog posts.');
    }
    return getPost(postId, { expectedSessionId, tenantSlug, tenantId, locale });
  }, [postId, expectedSessionId, tenantSlug, tenantId, locale]);
  const { result } = useAdminQuery(load);
  if (result.status === 'loading') return <p role='status'>Loading post…</p>;
  if (result.status === 'error') return <p role='alert'>{result.message}</p>;
  const post = result.data;

  if (!post) {
    return <p>{t('detail.notFound')}</p>;
  }

  const status = postStatusPresentation(post.status);

  return (
    <Card>
      <CardHeader>
        <div className='flex items-center gap-3'>
          <CardTitle className='text-2xl'>{post.title}</CardTitle>
          <Badge variant={status.variant}>{t(status.labelKey)}</Badge>
        </div>
        <p className='text-muted-foreground text-sm'>
          {post.slug}
          {post.publishedAt && (
            <>
              {' '}
              &middot;{' '}
              {t('detail.publishedAt', {
                date: formatter.dateTime(post.publishedAt, {
                  dateStyle: 'medium'
                })
              })}
            </>
          )}
        </p>
      </CardHeader>
      <CardContent className='space-y-4'>
        {post.excerpt && (
          <p className='text-muted-foreground italic'>{post.excerpt}</p>
        )}
        {post.content?.html && (
          <RichTextHtml
            view={post.content}
            contentLocale={post.effectiveLocale}
            className='prose max-w-none'
          />
        )}
        {post.tags.length > 0 && (
          <div className='flex flex-wrap gap-2'>
            {post.tags.map((tag) => (
              <Badge key={tag} variant='outline'>
                {tag}
              </Badge>
            ))}
          </div>
        )}
      </CardContent>
    </Card>
  );
}
