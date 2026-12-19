'use client';

import { Button } from '@/components/ui/button';
import { Card, CardContent, CardHeader, CardTitle } from '@/components/ui/card';
import { useLocale } from '@rustok/next-fluent/client';
import { useMemo, useState, type FormEvent } from 'react';
import { useAdminSubmission } from '@/shared/hooks/use-admin-submission';
import { toast } from 'sonner';
import {
  renameForumTopicSlug,
  type GqlOpts,
  type ForumTopicSummary
} from '../api/forum';
import {
  buildForumTopicSlugRenameCommand,
  forumTopicSlugRenameCandidateLabel,
  type ForumTopicSlugRenameReceipt
} from '../core/topic-slug-rename';
import ar from '../locales/ar.json';
import en from '../locales/en.json';
import ru from '../locales/ru.json';

type ClientGqlOpts = Pick<
  GqlOpts,
  'tenantId' | 'tenantSlug' | 'expectedSessionId'
>;

function forumTopicSlugRenameCopy(locale: string) {
  const normalizedLocale = locale.toLowerCase();
  if (normalizedLocale.startsWith('ar')) return ar;
  if (normalizedLocale.startsWith('ru')) return ru;
  return en;
}

export function ForumTopicSlugRename({
  topics,
  gqlOpts = {},
  onChanged
}: {
  topics: ForumTopicSummary[];
  gqlOpts?: ClientGqlOpts;
  onChanged: () => void;
}) {
  const locale = useLocale();
  const copy = forumTopicSlugRenameCopy(locale);
  const [topicId, setTopicId] = useState('');
  const [slug, setSlug] = useState('');
  const submission = useAdminSubmission();
  const [receipt, setReceipt] = useState<ForumTopicSlugRenameReceipt | null>(
    null
  );

  const candidate = useMemo(
    () => topics.find((topic) => topic.id === topicId),
    [topicId, topics]
  );

  async function submit(event: FormEvent<HTMLFormElement>) {
    event.preventDefault();
    if (submission.pending.current) return;
    if (!candidate) {
      toast.error(copy.renameErrorTopic);
      return;
    }

    try {
      await submission.submit(async () => {
        const command = buildForumTopicSlugRenameCommand({ candidate, slug });
        const result = await renameForumTopicSlug(command, gqlOpts);
        if (!submission.mounted.current) return;
        setReceipt(result);
        setSlug(result.slug);
        toast.success(result.changed ? copy.renameSuccess : copy.renameReplay);
        onChanged();
      });
    } catch (error) {
      if (submission.mounted.current) {
        toast.error(
          error instanceof Error ? error.message : copy.renameFailure
        );
      }
    }
  }

  return (
    <div className='space-y-6'>
      <Card>
        <CardHeader>
          <CardTitle>{copy.renameTitle}</CardTitle>
          <p className='text-muted-foreground text-sm'>{copy.renameSubtitle}</p>
        </CardHeader>
        <CardContent>
          <form
            className='grid gap-6 xl:grid-cols-[minmax(0,1fr)_22rem]'
            onSubmit={submit}
          >
            <fieldset disabled={submission.submitting} className='contents'>
              <div className='space-y-5'>
                <label className='space-y-2 text-sm font-medium'>
                  <span className='block'>{copy.renameTopic}</span>
                  <select
                    className='bg-background w-full rounded-md border px-3 py-2'
                    value={topicId}
                    onChange={(event) => {
                      const selected = topics.find(
                        (topic) => topic.id === event.target.value
                      );
                      setTopicId(event.target.value);
                      setSlug(selected?.slug ?? '');
                      setReceipt(null);
                    }}
                  >
                    <option value=''>{copy.renameChoose}</option>
                    {topics.map((topic) => (
                      <option key={topic.id} value={topic.id}>
                        {forumTopicSlugRenameCandidateLabel(topic)}
                      </option>
                    ))}
                  </select>
                </label>

                <label className='block space-y-2 text-sm font-medium'>
                  <span className='block'>{copy.renameSlug}</span>
                  <input
                    data-forum-route-identifier=''
                    className='bg-background w-full rounded-md border px-3 py-2'
                    maxLength={255}
                    dir='ltr'
                    spellCheck={false}
                    value={slug}
                    onChange={(event) => {
                      setSlug(event.target.value);
                      setReceipt(null);
                    }}
                  />
                  <span className='text-muted-foreground block text-xs leading-5 font-normal'>
                    {copy.renameSlugHint}
                  </span>
                </label>
              </div>

              <aside className='bg-muted/20 rounded-xl border p-5 xl:sticky xl:top-6 xl:self-start'>
                <p className='text-muted-foreground text-xs leading-5'>
                  {copy.renameWarning}
                </p>
                <Button
                  className='mt-6 w-full'
                  type='submit'
                  disabled={submission.submitting}
                >
                  {submission.submitting
                    ? copy.renamePending
                    : copy.renameSubmit}
                </Button>
              </aside>
            </fieldset>
          </form>
        </CardContent>
      </Card>

      {receipt ? (
        <Card className='border-emerald-500/30 bg-emerald-500/5'>
          <CardHeader>
            <CardTitle>
              {receipt.changed ? copy.renameSuccess : copy.renameReplay}
            </CardTitle>
          </CardHeader>
          <CardContent className='grid gap-3 text-sm sm:grid-cols-2'>
            <div>
              <p className='font-medium'>{copy.renamePreviousPath}</p>
              <p
                dir='ltr'
                className='text-muted-foreground font-mono text-xs break-all'
              >
                {receipt.previousPath}
              </p>
            </div>
            <div>
              <p className='font-medium'>{copy.renameCanonicalPath}</p>
              <p
                dir='ltr'
                className='text-muted-foreground font-mono text-xs break-all'
              >
                {receipt.canonical.path}
              </p>
            </div>
            <div>
              <p className='font-medium'>{copy.renameLocale}</p>
              <p dir='ltr'>{receipt.locale}</p>
            </div>
            <div>
              <p className='font-medium'>{copy.renameAlias}</p>
              <p
                dir='ltr'
                className='text-muted-foreground font-mono text-xs break-all'
              >
                {receipt.aliasId ?? '—'}
              </p>
            </div>
          </CardContent>
        </Card>
      ) : null}
    </div>
  );
}
