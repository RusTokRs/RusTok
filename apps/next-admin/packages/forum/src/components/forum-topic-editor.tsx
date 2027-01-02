'use client';

import { Button } from '@/components/ui/button';
import { Card, CardContent, CardHeader, CardTitle } from '@/components/ui/card';
import { FormInput, FormSelect } from '@/shared/ui/forms';
import { RichTextEditor } from '@/shared/ui/rich-text-editor';
import { Form } from '@/shared/ui/shadcn/form';
import {
  getRichTextProfile,
  richTextDocumentHasText,
  validateRichTextDocument,
  type RichTextDocument
} from '@rustok/richtext';
import { zodResolver } from '@hookform/resolvers/zod';
import { useLocale } from '@rustok/next-fluent/client';
import { useRouter } from 'next/navigation';
import { useEffect, useLayoutEffect, useRef, useState } from 'react';
import { useForm, type Resolver } from 'react-hook-form';
import { toast } from '@/shared/ui/toast/store';
import { z } from '@/shared/lib/zod';
import { cn } from '@/shared/lib/utils';
import {
  closeForumTopic,
  createForumTopic,
  deleteForumTopic,
  getForumTopic,
  fetchForumHistoricalQuote,
  lockForumTopic,
  pinForumTopic,
  reopenForumTopic,
  restoreForumTopic,
  updateForumTopic,
  type ForumCategoryOption,
  type ForumTopicDetail,
  type ForumSavedQuoteReference,
  type ForumHistoricalQuote,
  type GqlOpts
} from '../api/forum';
import {
  topicContentLocale,
  topicEditorIsDirty,
  topicEditorSeed,
  topicEditorTags,
  topicEditorTagsPatch,
  toggleTopicQuoteRemoval,
  verifiedHistoricalQuote
} from '../core/topic-editor';

const formSchema = z.object({
  locale: z.string().min(2, 'Locale is required.'),
  categoryId: z.string().min(1, 'Category is required.'),
  title: z.string().min(2, 'Title must be at least 2 characters.'),
  slug: z.string().optional(),
  tags: z.string().optional()
});

type FormValues = z.infer<typeof formSchema>;

type HistoricalPreviewState =
  | { kind: 'loading' | 'unavailable' }
  | { kind: 'ready'; snapshot: ForumHistoricalQuote }
  | null;

function HistoricalQuotePreview({
  reference,
  gqlOpts
}: {
  reference: ForumSavedQuoteReference;
  gqlOpts: GqlOpts;
}) {
  const [state, setState] = useState<HistoricalPreviewState>(null);
  const generation = useRef(0);
  useEffect(() => {
    const clear = () => {
      generation.current += 1;
      setState(null);
    };
    window.addEventListener('blur', clear);
    document.addEventListener('visibilitychange', clear);
    return () => {
      generation.current += 1;
      window.removeEventListener('blur', clear);
      document.removeEventListener('visibilitychange', clear);
    };
  }, []);

  async function toggle() {
    const request = ++generation.current;
    if (state !== null) {
      setState(null);
      return;
    }
    setState({ kind: 'loading' });
    try {
      const result = await fetchForumHistoricalQuote(reference, gqlOpts);
      const snapshot = verifiedHistoricalQuote(reference, result);
      if (request === generation.current) {
        setState(
          snapshot ? { kind: 'ready', snapshot } : { kind: 'unavailable' }
        );
      }
    } catch {
      if (request === generation.current) setState({ kind: 'unavailable' });
    }
  }

  return (
    <div className='space-y-2'>
      <Button
        type='button'
        variant='outline'
        size='sm'
        aria-expanded={state !== null}
        onClick={() => void toggle()}
      >
        {state === null ? 'Open historical quote' : 'Close historical quote'}
      </Button>
      {state?.kind === 'loading' && (
        <p role='status' className='text-muted-foreground text-xs'>
          Loading historical quote…
        </p>
      )}
      {state?.kind === 'unavailable' && (
        <p role='status' className='text-muted-foreground text-xs'>
          Historical quote unavailable.
        </p>
      )}
      {state?.kind === 'ready' && (
        <div
          className='rounded-md border p-3 text-sm'
          lang={state.snapshot.locale}
          dir='auto'
        >
          {state.snapshot.title !== null && (
            <p className='font-semibold'>{state.snapshot.title}</p>
          )}
          <p className='break-words whitespace-pre-wrap'>
            {state.snapshot.contentPlainText}
          </p>
        </div>
      )}
    </div>
  );
}

export function ForumTopicEditor({
  initialData,
  categories,
  gqlOpts = {},
  onChanged
}: {
  initialData: ForumTopicDetail | null;
  categories: ForumCategoryOption[];
  gqlOpts?: GqlOpts;
  onChanged: () => void;
}) {
  const router = useRouter();
  const hostLocale = useLocale();
  const [seed, setSeed] = useState(() =>
    topicEditorSeed(
      initialData,
      initialData?.requestedLocale ?? hostLocale,
      categories[0]?.id ?? ''
    )
  );
  const [body, setBody] = useState<RichTextDocument>(seed.body);
  const [removedQuoteIds, setRemovedQuoteIds] = useState<string[]>([]);
  const documentRef = useRef(body);
  const operationRef = useRef(false);
  const mountedRef = useRef(true);
  const frameEpochRef = useRef(0);
  const [frameEpoch, setFrameEpoch] = useState(0);
  const [switchingLocale, setSwitchingLocale] = useState(false);
  useLayoutEffect(() => {
    mountedRef.current = true;
    return () => {
      mountedRef.current = false;
    };
  }, []);

  function updateBody(document: RichTextDocument) {
    documentRef.current = document;
    setBody(document);
  }

  function replaceBody(document: RichTextDocument) {
    const epoch = ++frameEpochRef.current;
    updateBody(document);
    setFrameEpoch(epoch);
  }

  function onFrameChange(document: RichTextDocument) {
    if (!mountedRef.current || frameEpochRef.current !== frameEpoch) return;
    updateBody(document);
  }
  const [isPinned, setIsPinned] = useState(initialData?.isPinned ?? false);
  const [isLocked, setIsLocked] = useState(initialData?.isLocked ?? false);
  const [topicStatus, setTopicStatus] = useState(initialData?.status ?? 'open');
  const [isDeleted, setIsDeleted] = useState(initialData?.isDeleted ?? false);
  const [moderationBusy, setModerationBusy] = useState(false);

  const form = useForm<FormValues>({
    resolver: zodResolver(formSchema) as Resolver<FormValues>,
    defaultValues: seed.fields
  });
  const localeCandidate = form.watch('locale');
  const contentLocale = seed.fields.locale;
  const isEditing = initialData !== null;
  const pendingLocale = topicContentLocale(localeCandidate) !== contentLocale;
  const editorBusy =
    switchingLocale || moderationBusy || form.formState.isSubmitting;

  async function switchContentLocale() {
    if (operationRef.current || editorBusy || !mountedRef.current) return;
    const requested = topicContentLocale(form.getValues('locale'));
    if (!requested) {
      form.setValue('locale', contentLocale);
      toast.error('Content locale is invalid.');
      return;
    }
    if (requested === contentLocale) {
      form.setValue('locale', contentLocale);
      return;
    }
    const dirty = () =>
      topicEditorIsDirty(
        seed,
        form.getValues(),
        documentRef.current,
        isEditing,
        removedQuoteIds
      );
    if (dirty()) {
      form.setValue('locale', contentLocale);
      toast.error(
        'Save or reset unsaved changes before switching content locale.'
      );
      return;
    }
    operationRef.current = true;
    setSwitchingLocale(true);
    try {
      const detail = initialData
        ? await getForumTopic(initialData.id, gqlOpts, requested)
        : null;
      if (!mountedRef.current) return;
      if (initialData && (!detail || detail.id !== initialData.id)) {
        throw new Error('Forum topic is unavailable.');
      }
      // A late rich-text frame change must not be discarded by the read.
      if (dirty())
        throw new Error(
          'Save or reset unsaved changes before switching content locale.'
        );
      const next = topicEditorSeed(
        detail,
        requested,
        form.getValues('categoryId')
      );
      setSeed(next);
      setRemovedQuoteIds([]);
      form.reset(next.fields);
      replaceBody(next.body);
    } catch (error) {
      if (!mountedRef.current) return;
      form.setValue('locale', contentLocale);
      toast.error(
        error instanceof Error
          ? error.message
          : 'Failed to switch content locale.'
      );
    } finally {
      operationRef.current = false;
      if (mountedRef.current) setSwitchingLocale(false);
    }
  }

  async function handleTogglePin() {
    if (
      !initialData ||
      operationRef.current ||
      editorBusy ||
      !mountedRef.current
    )
      return;
    operationRef.current = true;
    setModerationBusy(true);
    try {
      const nextPinned = !isPinned;
      await pinForumTopic(initialData.id, nextPinned, gqlOpts);
      if (!mountedRef.current) return;
      setIsPinned(nextPinned);
      toast.success(nextPinned ? 'Topic pinned' : 'Topic unpinned');
      onChanged();
    } catch {
      if (mountedRef.current) toast.error('Failed to update pin status');
    } finally {
      operationRef.current = false;
      if (mountedRef.current) setModerationBusy(false);
    }
  }

  async function handleToggleLock() {
    if (
      !initialData ||
      operationRef.current ||
      editorBusy ||
      !mountedRef.current
    )
      return;
    operationRef.current = true;
    setModerationBusy(true);
    try {
      const nextLocked = !isLocked;
      await lockForumTopic(initialData.id, nextLocked, gqlOpts);
      if (!mountedRef.current) return;
      setIsLocked(nextLocked);
      toast.success(nextLocked ? 'Topic locked' : 'Topic unlocked');
      onChanged();
    } catch {
      if (mountedRef.current) toast.error('Failed to update lock status');
    } finally {
      operationRef.current = false;
      if (mountedRef.current) setModerationBusy(false);
    }
  }

  async function handleApproveTopic() {
    if (
      !initialData ||
      operationRef.current ||
      editorBusy ||
      !mountedRef.current
    )
      return;
    operationRef.current = true;
    setModerationBusy(true);
    try {
      await reopenForumTopic(initialData.id, gqlOpts);
      if (!mountedRef.current) return;
      setTopicStatus('open');
      toast.success('Topic approved');
      onChanged();
    } catch {
      if (mountedRef.current) toast.error('Failed to approve topic');
    } finally {
      operationRef.current = false;
      if (mountedRef.current) setModerationBusy(false);
    }
  }

  async function handleToggleClose() {
    if (
      !initialData ||
      operationRef.current ||
      editorBusy ||
      !mountedRef.current
    )
      return;
    operationRef.current = true;
    setModerationBusy(true);
    try {
      if (topicStatus === 'closed') {
        await reopenForumTopic(initialData.id, gqlOpts);
        if (!mountedRef.current) return;
        setTopicStatus('open');
        toast.success('Topic reopened');
      } else {
        await closeForumTopic(initialData.id, gqlOpts);
        if (!mountedRef.current) return;
        setTopicStatus('closed');
        toast.success('Topic closed');
      }
      onChanged();
    } catch {
      if (mountedRef.current) toast.error('Failed to update topic status');
    } finally {
      operationRef.current = false;
      if (mountedRef.current) setModerationBusy(false);
    }
  }

  async function handleToggleDelete() {
    if (
      !initialData ||
      operationRef.current ||
      editorBusy ||
      !mountedRef.current
    )
      return;
    operationRef.current = true;
    setModerationBusy(true);
    try {
      if (isDeleted) {
        await restoreForumTopic(initialData.id, gqlOpts);
        if (!mountedRef.current) return;
        setIsDeleted(false);
        setTopicStatus('open');
        toast.success('Topic restored');
      } else {
        await deleteForumTopic(initialData.id, gqlOpts);
        if (!mountedRef.current) return;
        setIsDeleted(true);
        toast.success('Topic deleted');
      }
      onChanged();
    } catch {
      if (mountedRef.current) toast.error('Failed to update topic lifecycle');
    } finally {
      operationRef.current = false;
      if (mountedRef.current) setModerationBusy(false);
    }
  }

  async function submit(values: FormValues) {
    if (operationRef.current || moderationBusy || !mountedRef.current) return;
    if (topicContentLocale(values.locale) !== contentLocale) {
      toast.error('Apply or reset the pending content locale before saving.');
      return;
    }
    const expectedSourceRevisionId = seed.expectedSourceRevisionId;
    if (initialData && expectedSourceRevisionId === null) {
      toast.error(
        'The source revision is unavailable. Reopen the topic before saving.'
      );
      return;
    }
    const submittedBody = documentRef.current;
    const validation = validateRichTextDocument(
      submittedBody,
      getRichTextProfile('discussion')
    );
    if (!validation.valid || !richTextDocumentHasText(submittedBody)) {
      toast.error(validation.error ?? 'Topic body is required.');
      return;
    }

    const tags = topicEditorTags(values.tags);
    operationRef.current = true;
    try {
      const topic =
        initialData && expectedSourceRevisionId !== null
          ? await updateForumTopic(
              initialData.id,
              {
                locale: contentLocale,
                expectedSourceRevisionId,
                removeQuoteRevisionIds: removedQuoteIds.length
                  ? removedQuoteIds
                  : undefined,
                title: values.title,
                body: submittedBody,
                tags: topicEditorTagsPatch(seed, values.tags)
              },
              gqlOpts
            )
          : await createForumTopic(
              {
                locale: contentLocale,
                categoryId: values.categoryId,
                title: values.title,
                slug: values.slug || undefined,
                body: submittedBody,
                tags
              },
              gqlOpts
            );

      if (!mountedRef.current) return;
      if (initialData) {
        const next = topicEditorSeed(topic, contentLocale, values.categoryId);
        setSeed(next);
        setRemovedQuoteIds([]);
        form.reset(next.fields);
        replaceBody(
          JSON.stringify(documentRef.current) === JSON.stringify(submittedBody)
            ? next.body
            : documentRef.current
        );
      } else {
        router.push(`/dashboard/forum/topic?topic_id=${topic.id}`);
      }
      toast.success(initialData ? 'Topic updated' : 'Topic created');
      onChanged();
    } catch {
      if (mountedRef.current) toast.error('Failed to save topic');
    } finally {
      operationRef.current = false;
    }
  }

  return (
    <Card className='mx-auto w-full'>
      <CardHeader className='space-y-4'>
        <div className='flex flex-wrap items-center justify-between gap-3'>
          <CardTitle>
            {isEditing ? 'Edit forum topic' : 'Create forum topic'}
          </CardTitle>
          {isEditing && (
            <div className='flex flex-wrap items-center gap-2'>
              <span
                className={cn(
                  'rounded-full px-2.5 py-0.5 text-xs font-medium',
                  isPinned
                    ? 'bg-amber-500/15 text-amber-700 dark:text-amber-300'
                    : 'text-muted-foreground border'
                )}
              >
                {isPinned ? 'Pinned' : 'Normal'}
              </span>
              <span
                className={cn(
                  'rounded-full px-2.5 py-0.5 text-xs font-medium',
                  isLocked
                    ? 'bg-destructive/15 text-destructive'
                    : 'text-muted-foreground border'
                )}
              >
                {isLocked ? 'Locked' : 'Unlocked'}
              </span>
              <span
                className={cn(
                  'rounded-full px-2.5 py-0.5 text-xs font-medium',
                  isDeleted
                    ? 'bg-destructive/15 text-destructive'
                    : topicStatus === 'open'
                      ? 'bg-emerald-500/15 text-emerald-700 dark:text-emerald-300'
                      : topicStatus === 'closed'
                        ? 'bg-muted text-muted-foreground'
                        : 'bg-destructive/15 text-destructive'
                )}
              >
                {isDeleted ? 'DELETED' : topicStatus.toUpperCase()}
              </span>
            </div>
          )}
        </div>

        {isEditing && (
          <div className='bg-muted/40 flex flex-wrap items-center justify-between gap-3 rounded-lg border p-3'>
            <span className='text-muted-foreground text-xs font-medium tracking-wider uppercase'>
              Moderator Actions
            </span>
            <div className='flex flex-wrap items-center gap-2'>
              <Button
                type='button'
                variant='outline'
                size='sm'
                disabled={editorBusy}
                onClick={handleTogglePin}
              >
                {isPinned ? 'Unpin topic' : 'Pin topic'}
              </Button>
              <Button
                type='button'
                variant='outline'
                size='sm'
                disabled={editorBusy}
                onClick={handleToggleLock}
              >
                {isLocked ? 'Unlock topic' : 'Lock topic'}
              </Button>
              {topicStatus === 'pending' ? (
                <Button
                  type='button'
                  variant='default'
                  size='sm'
                  disabled={editorBusy}
                  onClick={handleApproveTopic}
                >
                  Approve topic
                </Button>
              ) : (
                <Button
                  type='button'
                  variant='outline'
                  size='sm'
                  disabled={editorBusy}
                  onClick={handleToggleClose}
                >
                  {topicStatus === 'closed' ? 'Reopen topic' : 'Close topic'}
                </Button>
              )}
              <Button
                type='button'
                variant={isDeleted ? 'outline' : 'destructive'}
                size='sm'
                disabled={editorBusy}
                onClick={handleToggleDelete}
              >
                {isDeleted ? 'Restore topic' : 'Delete topic'}
              </Button>
            </div>
          </div>
        )}
      </CardHeader>
      <CardContent>
        <Form
          form={form}
          onSubmit={form.handleSubmit(submit)}
          className='space-y-6'
        >
          <div className='grid grid-cols-1 gap-6 md:grid-cols-2'>
            <div className='space-y-2'>
              <FormInput
                control={form.control}
                name='locale'
                label='Content locale'
                dir='ltr'
                required
                disabled={editorBusy}
              />
              <Button
                type='button'
                variant='outline'
                disabled={editorBusy || !pendingLocale}
                onClick={switchContentLocale}
              >
                Switch content locale
              </Button>
              <p className='text-muted-foreground text-sm' role='status'>
                Active content locale: {contentLocale}
              </p>
            </div>
            <FormSelect
              control={form.control}
              name='categoryId'
              label='Category'
              required
              disabled={isEditing || editorBusy}
              options={categories.map((category) => ({
                value: category.id,
                label: category.name,
                lang: category.effectiveLocale,
                dir: 'auto' as const
              }))}
              placeholder='Select a category'
              description={
                isEditing
                  ? 'Move operations are separate from translation editing.'
                  : undefined
              }
            />
          </div>

          <div className='grid grid-cols-1 gap-6 md:grid-cols-2'>
            <FormInput
              control={form.control}
              name='title'
              disabled={editorBusy}
              label='Title'
              lang={contentLocale}
              dir='auto'
              required
            />
            <FormInput
              control={form.control}
              name='slug'
              label='Slug'
              dir='ltr'
              placeholder='Generated from the title when empty'
              disabled={isEditing || editorBusy}
              description={
                isEditing
                  ? 'Use the dedicated topic route rename operation.'
                  : undefined
              }
            />
          </div>

          <FormInput
            control={form.control}
            name='tags'
            disabled={editorBusy}
            label='Tags'
            lang={contentLocale}
            dir='auto'
            placeholder='rust, help, discussion'
          />

          <RichTextEditor
            key={frameEpoch}
            label='Topic body'
            profile='discussion'
            value={body}
            contentLocale={contentLocale}
            disabled={editorBusy}
            onChange={onFrameChange}
          />

          {seed.savedQuotes.length > 0 && (
            <fieldset
              className='space-y-2 rounded-lg border p-3'
              disabled={
                editorBusy ||
                !seed.expectedSourceRevisionId ||
                seed.expectedSourceRevisionId === '0'
              }
            >
              <legend className='px-1 text-sm font-medium'>Saved quotes</legend>
              <p className='text-muted-foreground text-xs'>
                Select references to remove when you save. Historical revisions
                are not deleted.
              </p>
              {seed.savedQuotes.map((quote) => (
                <div key={quote.revisionId} className='space-y-2'>
                  <label className='flex items-start gap-2 text-sm'>
                    <input
                      type='checkbox'
                      className='mt-1'
                      checked={removedQuoteIds.includes(quote.revisionId)}
                      onChange={() => {
                        if (!operationRef.current)
                          setRemovedQuoteIds((ids) =>
                            toggleTopicQuoteRemoval(seed, ids, quote.revisionId)
                          );
                      }}
                    />
                    <span className='min-w-0 break-all' dir='auto'>
                      {quote.targetKind} · {quote.locale} · #{quote.revisionId}
                    </span>
                  </label>
                  {!editorBusy &&
                    !removedQuoteIds.includes(quote.revisionId) && (
                      <HistoricalQuotePreview
                        key={JSON.stringify([
                          gqlOpts.tenantId,
                          gqlOpts.tenantSlug,
                          gqlOpts.expectedSessionId,
                          initialData?.id,
                          contentLocale,
                          seed.expectedSourceRevisionId,
                          quote.targetKind,
                          quote.targetId,
                          quote.revisionId,
                          quote.locale
                        ])}
                        reference={quote}
                        gqlOpts={gqlOpts}
                      />
                    )}
                </div>
              ))}
            </fieldset>
          )}

          <Button
            type='submit'
            disabled={
              editorBusy ||
              pendingLocale ||
              (!isEditing && categories.length === 0)
            }
          >
            {isEditing ? 'Update topic' : 'Create topic'}
          </Button>
        </Form>
      </CardContent>
    </Card>
  );
}
