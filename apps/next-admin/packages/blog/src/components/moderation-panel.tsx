'use client';

import { useTranslations } from '@rustok/next-fluent/client';
import { useEffect, useRef, useState } from 'react';
import { toast } from 'sonner';
import { Button } from '@/components/ui/button';
import {
  Card,
  CardContent,
  CardDescription,
  CardHeader,
  CardTitle
} from '@/components/ui/card';
import {
  listBlogModerationComments,
  moderateBlogComment,
  type BlogModerationPage,
  type BlogModerationStatus
} from '../api/moderation';
import type { GqlOpts } from '../api/posts';

const PER_PAGE = 20;
const STATUSES = [
  { value: 'APPROVED', labelKey: 'moderation.approved' },
  { value: 'SPAM', labelKey: 'moderation.spam' },
  { value: 'TRASH', labelKey: 'moderation.trash' }
] as const satisfies ReadonlyArray<{
  value: BlogModerationStatus;
  labelKey: string;
}>;

/** The same Blog-owned moderation projection and lifecycle as the Leptos admin. */
export function BlogModerationPanel({
  postId,
  locale,
  gqlOpts
}: {
  postId: string;
  locale: string;
  gqlOpts: GqlOpts;
}) {
  const t = useTranslations('blog');
  const { expectedSessionId, tenantSlug, tenantId } = gqlOpts;
  const [page, setPage] = useState(1);
  const [revision, setRevision] = useState(0);
  const [data, setData] = useState<BlogModerationPage | null>(null);
  const [loading, setLoading] = useState(true);
  const [loadError, setLoadError] = useState<string | null>(null);
  const [pendingId, setPendingId] = useState<string | null>(null);
  const pendingIdRef = useRef<string | null>(null);

  useEffect(() => {
    let active = true;
    setLoading(true);
    setLoadError(null);
    listBlogModerationComments(postId, locale, page, PER_PAGE, {
      expectedSessionId,
      tenantSlug,
      tenantId
    })
      .then((result) => {
        if (!active) return;
        if (page > 1 && (page - 1) * PER_PAGE >= result.total) {
          setPage(Math.max(1, Math.ceil(result.total / PER_PAGE)));
          return;
        }
        setData(result);
      })
      .catch(() => {
        if (!active) return;
        setData(null);
        setLoadError('unavailable');
      })
      .finally(() => {
        if (active) setLoading(false);
      });
    return () => {
      active = false;
    };
  }, [postId, locale, page, revision, expectedSessionId, tenantSlug, tenantId]);

  const moderate = async (commentId: string, status: BlogModerationStatus) => {
    if (pendingIdRef.current !== null) return;
    pendingIdRef.current = commentId;
    setPendingId(commentId);
    try {
      await moderateBlogComment(commentId, status, locale, {
        expectedSessionId,
        tenantSlug,
        tenantId
      });
      toast.success(t('moderation.updated'));
      setRevision((value) => value + 1);
    } catch (error) {
      toast.error(
        error instanceof Error ? error.message : 'Failed to moderate comment'
      );
    } finally {
      pendingIdRef.current = null;
      setPendingId(null);
    }
  };

  const total = data?.total ?? 0;
  const totalPages = Math.max(1, Math.ceil(total / PER_PAGE));

  return (
    <Card className='mt-8'>
      <CardHeader>
        <CardTitle>{t('moderation.title')}</CardTitle>
        <CardDescription>{t('moderation.subtitle')}</CardDescription>
      </CardHeader>
      <CardContent className='space-y-4'>
        {loading && (
          <p className='text-muted-foreground text-sm'>
            {t('moderation.loading')}
          </p>
        )}
        {loadError && (
          <p role='alert' className='text-destructive text-sm'>
            {t('moderation.unavailable')}
          </p>
        )}
        {!loading && !loadError && data?.items.length === 0 && (
          <p className='text-muted-foreground text-sm'>
            {t('moderation.empty')}
          </p>
        )}
        {!loading &&
          !loadError &&
          data?.items.map((comment) => (
            <article
              key={comment.id}
              className='space-y-3 rounded-lg border p-4'
            >
              <div className='text-muted-foreground flex flex-wrap gap-3 text-xs'>
                <span className='font-semibold'>{comment.status}</span>
                <span>{comment.effectiveLocale}</span>
                <time dateTime={comment.createdAt}>
                  {new Date(comment.createdAt).toLocaleString(locale)}
                </time>
              </div>
              <p className='text-sm break-words whitespace-pre-wrap'>
                {comment.contentPreview}
              </p>
              <div className='flex flex-wrap gap-2'>
                {STATUSES.map((action) => (
                  <Button
                    key={action.value}
                    type='button'
                    variant='outline'
                    size='sm'
                    disabled={pendingId !== null}
                    onClick={() => void moderate(comment.id, action.value)}
                  >
                    {pendingId === comment.id
                      ? t('moderation.saving')
                      : t(action.labelKey)}
                  </Button>
                ))}
              </div>
            </article>
          ))}
        {!loading && !loadError && (
          <nav
            aria-label={t('moderation.pages')}
            className='flex items-center justify-end gap-3 text-sm'
          >
            <span>
              {t('moderation.pageSummary', { total, page, pages: totalPages })}
            </span>
            <Button
              type='button'
              size='sm'
              variant='outline'
              disabled={page <= 1 || pendingId !== null}
              onClick={() => setPage((value) => Math.max(1, value - 1))}
            >
              {t('pagination.previous')}
            </Button>
            <Button
              type='button'
              size='sm'
              variant='outline'
              disabled={page >= totalPages || pendingId !== null}
              onClick={() =>
                setPage((value) => Math.min(totalPages, value + 1))
              }
            >
              {t('pagination.next')}
            </Button>
          </nav>
        )}
      </CardContent>
    </Card>
  );
}
