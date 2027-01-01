'use client';

import { useTranslations } from '@rustok/next-fluent/client';
import { useEffect, useLayoutEffect, useRef, useState } from 'react';
import { toast } from '@/shared/ui/toast/store';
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
  type BlogModerationStatus,
  type ModerationInput
} from '../api/moderation';
import type { GqlOpts } from '../api/posts';
import {
  indexedDbModerationStorage,
  ModerationJournal
} from '../model/creation-journal';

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
  actorId,
  locale,
  gqlOpts
}: {
  postId: string;
  actorId: string;
  locale: string;
  gqlOpts: GqlOpts;
}) {
  const t = useTranslations('blog');
  const { expectedSessionId, tenantSlug, tenantId } = gqlOpts;
  const [page, setPage] = useState(1);
  const [revision, setRevision] = useState(0);
  const [data, setData] = useState<BlogModerationPage | null>(null);
  const queueRef = useRef<BlogModerationPage | null>(null);
  const [loading, setLoading] = useState(true);
  const [loadError, setLoadError] = useState<string | null>(null);
  const [pendingId, setPendingId] = useState<string | null>(null);
  const pendingIdRef = useRef<string | null>(null);
  const journalRef = useRef<ModerationJournal | null>(null);
  const [pending, setPending] = useState<ModerationInput>();
  const [journalReady, setJournalReady] = useState(false);
  const [journalFailed, setJournalFailed] = useState(false);

  useLayoutEffect(() => {
    pendingIdRef.current = null;
    setPendingId(null);
    setPending(undefined);
    setJournalReady(false);
    let active = true;
    journalRef.current = null;
    setJournalFailed(false);
    // The old tab journal is only a migration source, not a fallback.
    void (async () => {
      try {
        const journal = await ModerationJournal.open(
          indexedDbModerationStorage,
          window.sessionStorage,
          actorId,
          tenantId,
          postId
        );
        if (!active) return;
        journalRef.current = journal;
        setPending(journal.request);
        setJournalReady(true);
      } catch {
        if (!active) return;
        setJournalFailed(true);
      }
    })();
    return () => {
      active = false;
      journalRef.current = null;
      queueRef.current = null;
    };
  }, [actorId, tenantId, postId, expectedSessionId]);

  useEffect(() => {
    let active = true;
    queueRef.current = null;
    setLoading(true);
    setData(null);
    setLoadError(null);
    listBlogModerationComments(postId, locale, page, PER_PAGE, {
      expectedSessionId,
      tenantSlug,
      tenantId,
      locale
    })
      .then((result) => {
        if (!active) return;
        if (page > 1 && (page - 1) * PER_PAGE >= result.total) {
          setPage(Math.max(1, Math.ceil(result.total / PER_PAGE)));
          return;
        }
        queueRef.current = result;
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

  const moderate = async (input?: Omit<ModerationInput, 'commandId'>) => {
    const journal = journalRef.current;
    if (
      pendingIdRef.current !== null ||
      !journal ||
      journalFailed ||
      !expectedSessionId ||
      !tenantSlug ||
      !tenantId
    )
      return;
    const retained = journal.request;
    // A different decision must never replace an unresolved command.
    if ((retained && input) || (!retained && !input)) return;
    if (
      input &&
      (loading ||
        loadError ||
        !data ||
        queueRef.current !== data ||
        !data.items.some(
          (comment) =>
            comment.id === input.id &&
            comment.revision === input.expectedRevision
        ))
    )
      return;
    const candidate = retained ?? input;
    if (!candidate) return;
    // Fence clicks synchronously before IndexedDB yields to another task.
    pendingIdRef.current = candidate.id;
    setPendingId(candidate.id);
    try {
      let request: ModerationInput;
      try {
        request = await journal.prepare(candidate, () => crypto.randomUUID());
      } catch {
        if (journalRef.current === journal) setJournalFailed(true);
        return;
      }
      if (journalRef.current !== journal) return;
      setPending(request);
      const outcome = await moderateBlogComment(request, {
        expectedSessionId,
        tenantSlug,
        tenantId,
        locale: request.locale
      });
      // A retired screen must not clear the journal of a reopened screen,
      // even when both instances retained the same logical command.
      try {
        if (
          !(await journal.acknowledgeIfCurrent(journalRef.current)) ||
          journalRef.current !== journal
        )
          return;
      } catch {
        if (journalRef.current === journal) setJournalFailed(true);
        return;
      }
      queueRef.current = null;
      setData(null);
      setPending(undefined);
      if (outcome === 'stale_revision')
        toast.error(t('moderation.staleRevision'));
      else if (outcome === 'rejected') toast.error(t('moderation.rejected'));
      else toast.success(t('moderation.updated'));
      setLoading(true);
      setRevision((value) => value + 1);
    } catch {
      if (journalRef.current === journal)
        toast.error(t('moderation.outcomeUnknown'));
    } finally {
      if (journalRef.current === journal) {
        pendingIdRef.current = null;
        setPendingId(null);
      }
    }
  };

  const actionsDisabled =
    !journalReady ||
    journalFailed ||
    pending !== undefined ||
    pendingId !== null;
  const total = data?.total ?? 0;
  const totalPages = Math.max(1, Math.ceil(total / PER_PAGE));

  return (
    <Card className='mt-8'>
      <CardHeader>
        <CardTitle>{t('moderation.title')}</CardTitle>
        <CardDescription>{t('moderation.subtitle')}</CardDescription>
      </CardHeader>
      <CardContent className='space-y-4'>
        {journalFailed && (
          <p role='alert' className='text-destructive text-sm'>
            {t('moderation.journalError')}
          </p>
        )}
        {pending && !journalFailed && (
          <div role='status' className='space-y-2'>
            <p className='text-sm'>{t('moderation.outcomeUnknown')}</p>
            <Button
              type='button'
              variant='outline'
              disabled={pendingId !== null || !journalReady}
              onClick={() => void moderate()}
            >
              {t('moderation.retry')}
            </Button>
          </div>
        )}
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
                    disabled={actionsDisabled}
                    onClick={() =>
                      void moderate({
                        id: comment.id,
                        expectedRevision: comment.revision,
                        status: action.value,
                        locale
                      })
                    }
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
              disabled={page <= 1 || actionsDisabled}
              onClick={() => {
                queueRef.current = null;
                setLoading(true);
                setData(null);
                setPage((value) => Math.max(1, value - 1));
              }}
            >
              {t('pagination.previous')}
            </Button>
            <Button
              type='button'
              size='sm'
              variant='outline'
              disabled={page >= totalPages || actionsDisabled}
              onClick={() => {
                queueRef.current = null;
                setLoading(true);
                setData(null);
                setPage((value) => Math.min(totalPages, value + 1));
              }}
            >
              {t('pagination.next')}
            </Button>
          </nav>
        )}
      </CardContent>
    </Card>
  );
}
