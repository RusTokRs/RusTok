'use client';

import { Button } from '@/components/ui/button';
import { Card, CardContent, CardHeader, CardTitle } from '@/components/ui/card';
import { useLocale } from '@rustok/next-fluent/client';
import { useMemo, useState, type FormEvent } from 'react';
import { toast } from 'sonner';
import { useAdminSubmission } from '@/shared/hooks/use-admin-submission';
import {
  moveForumTopic,
  type ForumCategoryOption,
  type ForumTopicSummary,
  type GqlOpts
} from '../api/forum';
import {
  buildForumTopicMoveCommand,
  newForumTopicMoveOperationId,
  type ForumTopicMoveReceipt
} from '../core/topic-move';

type ClientGqlOpts = Pick<
  GqlOpts,
  'tenantId' | 'tenantSlug' | 'expectedSessionId'
>;

const COPY = {
  en: {
    title: 'Move topic',
    subtitle:
      'Move a thread to another category without changing its topic or reply identities.',
    topic: 'Topic',
    chooseTopic: 'Choose a topic',
    category: 'Destination category',
    chooseCategory: 'Choose a category',
    reason: 'Reason for the move',
    success: 'Topic moved successfully.',
    submit: 'Move topic',
    pending: 'Moving…',
    retryIdentity: 'Operation identity',
    sourceCategory: 'Source category',
    targetCategory: 'Destination category',
    movedReplies: 'Published replies retained',
    warning:
      'The move changes the category only. Topic and reply identities remain unchanged.',
    noTopics: 'No topics are available to move.',
    noCategories: 'No other category is available.',
    failure: 'Unable to move the topic.'
  },
  ru: {
    title: 'Перемещение темы',
    subtitle:
      'Перенесите обсуждение в другую категорию без изменения идентификаторов темы и ответов.',
    topic: 'Тема',
    chooseTopic: 'Выберите тему',
    category: 'Целевая категория',
    chooseCategory: 'Выберите категорию',
    reason: 'Причина перемещения',
    success: 'Тема успешно перемещена.',
    submit: 'Переместить тему',
    pending: 'Перемещение…',
    retryIdentity: 'Идентификатор операции',
    sourceCategory: 'Исходная категория',
    targetCategory: 'Целевая категория',
    movedReplies: 'Сохранено опубликованных ответов',
    warning:
      'Меняется только категория. Идентификаторы темы и ответов сохраняются.',
    noTopics: 'Нет тем, доступных для перемещения.',
    noCategories: 'Нет другой категории, доступной для перемещения.',
    failure: 'Не удалось переместить тему.'
  }
} as const;

export function ForumTopicMove({
  topics,
  categories,
  gqlOpts = {},
  onChanged
}: {
  topics: ForumTopicSummary[];
  categories: ForumCategoryOption[];
  gqlOpts?: ClientGqlOpts;
  onChanged: () => void;
}) {
  const activeLocale = useLocale();
  const copy = activeLocale.toLowerCase().startsWith('ru') ? COPY.ru : COPY.en;
  const [topicId, setTopicId] = useState('');
  const [targetCategoryId, setTargetCategoryId] = useState('');
  const [reason, setReason] = useState('');
  const [operationId, setOperationId] = useState(newForumTopicMoveOperationId);
  const [receipt, setReceipt] = useState<ForumTopicMoveReceipt | null>(null);
  const submission = useAdminSubmission();

  const selectedTopic = useMemo(
    () => topics.find((topic) => topic.id === topicId),
    [topicId, topics]
  );
  const availableCategories = useMemo(
    () =>
      categories.filter(
        (category) => category.id !== selectedTopic?.categoryId
      ),
    [categories, selectedTopic?.categoryId]
  );
  const selectedCategory = useMemo(
    () =>
      availableCategories.find((category) => category.id === targetCategoryId),
    [availableCategories, targetCategoryId]
  );

  function commandShapeChanged() {
    if (submission.pending.current) return;
    setOperationId(newForumTopicMoveOperationId());
    setReceipt(null);
  }

  async function submit(event: FormEvent<HTMLFormElement>) {
    event.preventDefault();
    if (submission.pending.current) return;
    if (!selectedTopic) {
      toast.error(copy.chooseTopic);
      return;
    }
    if (!selectedCategory) {
      toast.error(copy.chooseCategory);
      return;
    }

    try {
      await submission.submit(async () => {
        const command = buildForumTopicMoveCommand({
          operationId,
          topic: selectedTopic,
          targetCategory: selectedCategory,
          reason
        });
        const result = await moveForumTopic(command, gqlOpts);
        if (!submission.mounted.current) return;
        setReceipt(result);
        toast.success(copy.success);
        setTopicId('');
        setTargetCategoryId('');
        setReason('');
        setOperationId(newForumTopicMoveOperationId());
        onChanged();
      });
    } catch (error) {
      if (submission.mounted.current) {
        toast.error(error instanceof Error ? error.message : copy.failure);
      }
    }
  }

  return (
    <div className='space-y-6'>
      <Card>
        <CardHeader>
          <CardTitle>{copy.title}</CardTitle>
          <p className='text-muted-foreground text-sm'>{copy.subtitle}</p>
        </CardHeader>
        <CardContent>
          <form
            className='grid gap-6 xl:grid-cols-[minmax(0,1fr)_22rem]'
            onSubmit={submit}
          >
            <fieldset disabled={submission.submitting} className='contents'>
              <div className='space-y-5'>
                <label className='block space-y-2 text-sm font-medium'>
                  <span className='block'>{copy.topic}</span>
                  <select
                    className='bg-background w-full rounded-md border px-3 py-2'
                    value={topicId}
                    onChange={(event) => {
                      setTopicId(event.target.value);
                      setTargetCategoryId('');
                      commandShapeChanged();
                    }}
                  >
                    <option value=''>{copy.chooseTopic}</option>
                    {topics.map((topic) => (
                      <option key={topic.id} value={topic.id}>
                        {topic.title} · {topic.replyCount} replies
                      </option>
                    ))}
                  </select>
                </label>

                <label className='block space-y-2 text-sm font-medium'>
                  <span className='block'>{copy.category}</span>
                  <select
                    className='bg-background w-full rounded-md border px-3 py-2'
                    value={targetCategoryId}
                    onChange={(event) => {
                      setTargetCategoryId(event.target.value);
                      commandShapeChanged();
                    }}
                    disabled={
                      !selectedTopic || availableCategories.length === 0
                    }
                  >
                    <option value=''>{copy.chooseCategory}</option>
                    {availableCategories.map((category) => (
                      <option key={category.id} value={category.id}>
                        {category.name} · {category.effectiveLocale}
                      </option>
                    ))}
                  </select>
                </label>

                <label className='block space-y-2 text-sm font-medium'>
                  <span className='block'>{copy.reason}</span>
                  <textarea
                    className='bg-background min-h-28 w-full rounded-md border px-3 py-2'
                    maxLength={500}
                    value={reason}
                    onChange={(event) => {
                      setReason(event.target.value);
                      commandShapeChanged();
                    }}
                  />
                </label>
                <p className='text-muted-foreground rounded-lg border px-4 py-3 text-sm'>
                  {copy.warning}
                </p>
                {topics.length === 0 ? (
                  <p className='text-muted-foreground text-sm'>
                    {copy.noTopics}
                  </p>
                ) : null}
                {availableCategories.length === 0 ? (
                  <p className='text-muted-foreground text-sm'>
                    {copy.noCategories}
                  </p>
                ) : null}
              </div>

              <aside className='bg-muted/20 rounded-xl border p-5 xl:sticky xl:top-6 xl:self-start'>
                <p className='text-muted-foreground text-xs font-semibold tracking-wider uppercase'>
                  {copy.retryIdentity}
                </p>
                <p className='mt-3 font-mono text-xs break-all'>
                  {operationId}
                </p>
                {selectedTopic ? (
                  <>
                    <p className='text-muted-foreground mt-5 text-xs font-semibold tracking-wider uppercase'>
                      {copy.sourceCategory}
                    </p>
                    <p className='mt-2 font-mono text-xs break-all'>
                      {selectedTopic.categoryId}
                    </p>
                  </>
                ) : null}
                {selectedCategory ? (
                  <>
                    <p className='text-muted-foreground mt-4 text-xs font-semibold tracking-wider uppercase'>
                      {copy.targetCategory}
                    </p>
                    <p className='mt-2 font-mono text-xs break-all'>
                      {selectedCategory.id}
                    </p>
                  </>
                ) : null}
                <Button
                  className='mt-6 w-full'
                  type='submit'
                  disabled={
                    submission.submitting ||
                    !selectedTopic ||
                    !selectedCategory ||
                    !reason.trim()
                  }
                >
                  {submission.submitting ? copy.pending : copy.submit}
                </Button>
              </aside>
            </fieldset>
          </form>
        </CardContent>
      </Card>

      {receipt ? (
        <Card className='border-emerald-500/30 bg-emerald-500/5'>
          <CardHeader>
            <CardTitle>{copy.success}</CardTitle>
          </CardHeader>
          <CardContent className='grid gap-3 text-sm sm:grid-cols-2'>
            <div>
              <p className='font-medium'>Operation</p>
              <p className='text-muted-foreground font-mono text-xs break-all'>
                {receipt.operationId}
              </p>
            </div>
            <div>
              <p className='font-medium'>{copy.movedReplies}</p>
              <p>{receipt.publishedReplyCount}</p>
            </div>
            <div>
              <p className='font-medium'>{copy.sourceCategory}</p>
              <p className='text-muted-foreground font-mono text-xs break-all'>
                {receipt.sourceCategoryId}
              </p>
            </div>
            <div>
              <p className='font-medium'>{copy.targetCategory}</p>
              <p className='text-muted-foreground font-mono text-xs break-all'>
                {receipt.targetCategoryId}
              </p>
            </div>
          </CardContent>
        </Card>
      ) : null}
    </div>
  );
}
