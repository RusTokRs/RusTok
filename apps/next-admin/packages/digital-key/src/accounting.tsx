'use client';

import { useEffect, useRef, useState, type FormEvent } from 'react';
import { useLocale, useTranslations } from '@rustok/next-fluent/client';
import type { GqlOpts } from '@/lib/graphql';
import { useAdminSubmission } from '@/shared/hooks/use-admin-submission';
import type { DashboardSessionScope } from '@/shared/hooks/use-dashboard-session-scope';
import { Button } from '@/shared/ui/shadcn/button';
import { Input } from '@/shared/ui/shadcn/input';
import {
  Select,
  SelectContent,
  SelectItem,
  SelectTrigger,
  SelectValue
} from '@/shared/ui/shadcn/select';
import {
  Card,
  CardContent,
  CardHeader,
  CardTitle
} from '@/shared/ui/shadcn/card';
import {
  createField,
  editable,
  fieldLabel,
  listFields,
  listJournal,
  loadAnnotationEditor,
  loadValues,
  makePatch,
  updateValues,
  type Field,
  type JournalPage,
  type Values
} from './accounting-api';
import { InventoryError, postMovement } from './inventory-api';
import { ActorDetails } from './actor';

export function PostMovement({ scope }: { scope: DashboardSessionScope }) {
  const t = useTranslations('digital.keys');
  const [operation, setOperation] = useState<'receive' | 'issue'>('receive');
  const [result, setResult] = useState<
    | { id: string }
    | { error: 'postingDenied' | 'postingInvalid' | 'postingUnconfirmed' }
  >();
  const { submitting, mounted, submit } = useAdminSubmission();

  function post(event: FormEvent<HTMLFormElement>) {
    event.preventDefault();
    const id = String(
      new FormData(event.currentTarget).get('document_id') ?? ''
    ).trim();
    if (!id) {
      setResult({ error: 'postingInvalid' });
      return;
    }
    void submit(async () => {
      setResult(undefined);
      try {
        const journalId = await postMovement(scope, operation, id);
        if (mounted.current) setResult({ id: journalId });
      } catch (error) {
        const status = error instanceof InventoryError ? error.status : 0;
        if (mounted.current)
          setResult({
            error:
              status === 401 || status === 403
                ? 'postingDenied'
                : status === 400 || status === 404 || status === 422
                  ? 'postingInvalid'
                  : 'postingUnconfirmed'
          });
      }
    });
  }

  return (
    <details className='rounded-lg border p-4'>
      <summary className='cursor-pointer font-medium'>
        {t('postMovement')}
      </summary>
      <form className='flex flex-wrap items-end gap-2 pt-4' onSubmit={post}>
        <div className='grid gap-1'>
          <span>{t('postingOperation')}</span>
          <Select
            value={operation}
            disabled={submitting}
            onValueChange={(value) => {
              setOperation(value === 'issue' ? 'issue' : 'receive');
              setResult(undefined);
            }}
          >
            <SelectTrigger aria-label={t('postingOperation')}>
              <SelectValue />
            </SelectTrigger>
            <SelectContent>
              <SelectItem value='receive'>{t('postReceipt')}</SelectItem>
              <SelectItem value='issue'>{t('postIssue')}</SelectItem>
            </SelectContent>
          </Select>
        </div>
        <label className='grid gap-1'>
          {t(operation === 'receive' ? 'batchId' : 'receiptId')}
          <Input
            key={operation}
            name='document_id'
            required
            maxLength={36}
            disabled={submitting}
            onChange={() => setResult(undefined)}
          />
        </label>
        <Button type='submit' disabled={submitting}>
          {t('postMovement')}
        </Button>
      </form>
      {result &&
        ('id' in result ? (
          <p role='status' className='pt-2 break-all'>
            {t('postedJournalId')} <code>{result.id}</code>
          </p>
        ) : (
          <p role='alert' className='pt-2'>
            {t(result.error)}
          </p>
        ))}
    </details>
  );
}

const emptyJournalFilter = { number: '', documentId: '' };

export function AccountingSection({
  scope,
  flexEnabled
}: {
  scope: GqlOpts;
  flexEnabled: boolean;
}) {
  const locale = useLocale();
  const t = useTranslations('digital.keys');
  const [opened, setOpened] = useState(false);

  return (
    <details
      className='rounded-lg border p-4'
      onToggle={(event) => {
        if (event.currentTarget.open) setOpened(true);
      }}
    >
      <summary className='cursor-pointer font-medium'>{t('title')}</summary>
      {opened && (
        <AccountingWorkspace
          key={`${locale}:${flexEnabled}`}
          opts={{ ...scope, locale }}
          locale={locale}
          flexEnabled={flexEnabled}
        />
      )}
    </details>
  );
}

function AccountingWorkspace({
  opts,
  locale,
  flexEnabled
}: {
  opts: GqlOpts;
  locale: string;
  flexEnabled: boolean;
}) {
  const t = useTranslations('digital.keys');
  const loadError = t('error');
  const scope = useRef(opts);
  useEffect(() => {
    scope.current = opts;
  }, [opts]);
  const active = useRef(false);
  const [busy, setBusy] = useState(false);
  const running = useRef(false);
  const [feedback, setFeedback] = useState<{
    ok: boolean;
    text: string;
  } | null>(null);
  const [page, setPage] = useState<JournalPage | null>(null);
  const [fields, setFields] = useState<Field[] | null>(null);
  const [values, setValues] = useState<Values>({});
  const [draft, setDraft] = useState<Record<string, string>>({});
  const [selected, setSelected] = useState<string | null>(null);
  const [editor, setEditor] = useState<
    { id: string | null } | { unavailable: true }
  >({ id: null });
  const [search, setSearch] = useState('');
  const [documentId, setDocumentId] = useState('');
  const [filter, setFilter] = useState(emptyJournalFilter);
  const [fieldKey, setFieldKey] = useState('');
  const [label, setLabel] = useState('');
  const [kind, setKind] = useState('text');
  const [required, setRequired] = useState(false);

  useEffect(() => {
    active.current = true;
    const initial = scope.current;
    let cancelled = false;
    running.current = true;
    setBusy(true);
    Promise.allSettled([
      listJournal(initial, null, emptyJournalFilter),
      flexEnabled ? listFields(initial) : null
    ]).then(([journal, definitions]) => {
      if (cancelled) return;
      if (journal.status === 'fulfilled') setPage(journal.value);
      if (definitions.status === 'fulfilled') setFields(definitions.value);
      if (journal.status === 'rejected' || definitions.status === 'rejected') {
        setFeedback({ ok: false, text: loadError });
      }
      running.current = false;
      setBusy(false);
    });
    return () => {
      cancelled = true;
      active.current = false;
    };
  }, [loadError, flexEnabled]);

  async function run<T>(operation: () => Promise<T>, apply: (data: T) => void) {
    if (running.current) return;
    running.current = true;
    setBusy(true);
    setFeedback(null);
    try {
      const result = await operation();
      if (active.current) apply(result);
    } catch (error) {
      if (active.current)
        setFeedback({
          ok: false,
          text: error instanceof Error ? error.message : t('error')
        });
    } finally {
      running.current = false;
      if (active.current) setBusy(false);
    }
  }

  function load(cursor: string | null, requested: typeof emptyJournalFilter) {
    void run(
      () => listJournal(scope.current, cursor, requested),
      (data) => {
        setPage(data);
        setFilter(requested);
        setSelected(null);
        setValues({});
        setDraft({});
      }
    );
  }

  function open(id: string) {
    void run(
      () => loadValues(scope.current, id, locale),
      (data) => {
        setSelected(id);
        setValues(data.values);
        setEditor({ id: data.editor });
        setDraft({});
      }
    );
  }

  function add(event: FormEvent) {
    event.preventDefault();
    void run(
      async () => {
        await createField(scope.current, {
          key: fieldKey,
          label,
          kind,
          locale,
          required
        });
        return listFields(scope.current);
      },
      (definitions) => {
        setFields(definitions);
        setFieldKey('');
        setLabel('');
        setRequired(false);
        setFeedback({ ok: true, text: t('saved') });
      }
    );
  }

  function save(event: FormEvent) {
    event.preventDefault();
    if (!selected || !fields) return;
    const patch = makePatch(fields, draft);
    if (!patch) {
      setFeedback({ ok: false, text: t('invalid') });
      return;
    }
    void run(
      async () => {
        const opts = scope.current;
        const saved = await updateValues(opts, selected, locale, patch);
        const author = await loadAnnotationEditor(opts, selected).then(
          (id) => ({ id }),
          () => ({ unavailable: true as const })
        );
        return { saved, author };
      },
      ({ saved, author }) => {
        setValues(saved);
        setEditor(author);
        setDraft({});
        setFeedback({ ok: true, text: t('saved') });
      }
    );
  }

  return (
    <section className='space-y-6 pt-4' aria-busy={busy}>
      {feedback && (
        <p role={feedback.ok ? 'status' : 'alert'}>{feedback.text}</p>
      )}
      <div className={flexEnabled ? 'grid gap-6 lg:grid-cols-2' : 'grid gap-6'}>
        <Card>
          <CardHeader>
            <CardTitle>{t('journal')}</CardTitle>
          </CardHeader>
          <CardContent className='space-y-4'>
            <form
              className='flex flex-wrap items-end gap-2'
              onSubmit={(event) => {
                event.preventDefault();
                load(null, { number: search, documentId });
              }}
            >
              <label className='grid gap-1'>
                {t('search')}
                <Input
                  value={search}
                  maxLength={64}
                  onChange={(event) => setSearch(event.target.value)}
                />
              </label>
              <label className='grid gap-1'>
                {t('postingDocumentId')}
                <Input
                  value={documentId}
                  maxLength={36}
                  onChange={(event) => setDocumentId(event.target.value)}
                />
              </label>
              <Button disabled={busy}>{t('find')}</Button>
              <Button
                type='button'
                variant='outline'
                disabled={busy}
                onClick={() => {
                  setSearch('');
                  setDocumentId('');
                  load(null, emptyJournalFilter);
                }}
              >
                {t('recent')}
              </Button>
            </form>
            {page?.entries.length === 0 && <p>{t('empty')}</p>}
            <ul className='divide-y'>
              {page?.entries.map((row) => {
                const summary = (
                  <>
                    <span className='font-medium'>
                      {row.transactionNumber}
                      {row.isStorno && ` · ${t('reversal')}`}
                    </span>
                    <span className='text-muted-foreground text-xs'>
                      {row.postedAt} {row.documentId}
                    </span>
                  </>
                );
                return (
                  <li key={row.id}>
                    {flexEnabled ? (
                      <button
                        type='button'
                        className='hover:bg-muted grid w-full gap-1 py-2 text-start'
                        disabled={busy}
                        aria-pressed={selected === row.id}
                        onClick={() => open(row.id)}
                      >
                        {summary}
                      </button>
                    ) : (
                      <div className='grid gap-1 py-2'>{summary}</div>
                    )}
                    <div className='pb-2 text-xs'>
                      <ActorDetails
                        id={row.initiatedByUserId}
                        label={t('postedBy')}
                        unknown={t('unknownActor')}
                      />
                    </div>
                  </li>
                );
              })}
            </ul>
            {page?.nextBeforeId && (
              <Button
                type='button'
                variant='outline'
                disabled={busy}
                onClick={() => load(page.nextBeforeId, filter)}
              >
                {t('next')}
              </Button>
            )}
          </CardContent>
        </Card>
        {flexEnabled && (
          <Card>
            <CardHeader>
              <CardTitle>{t('fields')}</CardTitle>
            </CardHeader>
            <CardContent className='space-y-4'>
              <p className='text-muted-foreground text-sm'>{t('help')}</p>
              {fields && (
                <form onSubmit={add}>
                  <fieldset
                    className='grid gap-2 border-b pb-4'
                    disabled={busy}
                  >
                    <label className='grid gap-1'>
                      {t('key')}
                      <Input
                        required
                        maxLength={64}
                        placeholder='supplier_reference'
                        value={fieldKey}
                        onChange={(event) => setFieldKey(event.target.value)}
                      />
                    </label>
                    <label className='grid gap-1'>
                      {t('label')}
                      <Input
                        required
                        maxLength={128}
                        value={label}
                        onChange={(event) => setLabel(event.target.value)}
                      />
                    </label>
                    <label className='grid gap-1'>
                      {t('type')}
                      <select
                        className='bg-background rounded border p-2'
                        value={kind}
                        onChange={(event) => setKind(event.target.value)}
                      >
                        <option value='text'>{t('text')}</option>
                        <option value='integer'>{t('integer')}</option>
                        <option value='boolean'>{t('boolean')}</option>
                      </select>
                    </label>
                    <label className='flex gap-2'>
                      <input
                        type='checkbox'
                        checked={required}
                        onChange={(event) => setRequired(event.target.checked)}
                      />
                      {t('required')}
                    </label>
                    <Button className='justify-self-start' disabled={busy}>
                      {t('add')}
                    </Button>
                  </fieldset>
                </form>
              )}
              {!selected && <p>{t('open')}</p>}
              {selected && fields && (
                <form onSubmit={save}>
                  <fieldset className='grid gap-3' disabled={busy}>
                    <h3 className='font-medium'>
                      {
                        page?.entries.find((row) => row.id === selected)
                          ?.transactionNumber
                      }
                    </h3>
                    {'id' in editor ? (
                      <ActorDetails
                        id={editor.id}
                        label={t('annotationsEditedBy')}
                        unknown={t('unknownActor')}
                      />
                    ) : (
                      <p>{t('annotationActorUnavailable')}</p>
                    )}
                    {fields.filter(editable).map((field) => {
                      const value =
                        draft[field.fieldKey] ??
                        String(values[field.fieldKey] ?? '');
                      const onChange = (updated: string) =>
                        setDraft((previous) => ({
                          ...previous,
                          [field.fieldKey]: updated
                        }));
                      return (
                        <label className='grid gap-1' key={field.fieldKey}>
                          {fieldLabel(field, locale)}
                          {field.fieldType === 'boolean' ? (
                            <select
                              className='bg-background rounded border p-2'
                              value={value}
                              required={field.isRequired}
                              onChange={(event) => onChange(event.target.value)}
                            >
                              <option value=''>{t('unset')}</option>
                              <option value='true'>{t('yes')}</option>
                              <option value='false'>{t('no')}</option>
                            </select>
                          ) : (
                            <Input
                              value={value}
                              required={field.isRequired}
                              inputMode={
                                field.fieldType === 'integer'
                                  ? 'numeric'
                                  : 'text'
                              }
                              onChange={(event) => onChange(event.target.value)}
                            />
                          )}
                        </label>
                      );
                    })}
                    <p className='text-muted-foreground text-sm'>
                      {t('unsupported')}
                    </p>
                    <Button
                      className='justify-self-start'
                      disabled={busy || Object.keys(draft).length === 0}
                    >
                      {t('save')}
                    </Button>
                  </fieldset>
                </form>
              )}
            </CardContent>
          </Card>
        )}
      </div>
    </section>
  );
}
