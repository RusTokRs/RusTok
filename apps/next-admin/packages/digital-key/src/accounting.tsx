'use client';

import { useEffect, useRef, useState, type FormEvent } from 'react';
import { useLocale, useTranslations } from '@rustok/next-fluent/client';
import type { GqlOpts } from '@/lib/graphql';
import { useAdminSubmission } from '@/shared/hooks/use-admin-submission';
import type { DashboardSessionScope } from '@/shared/hooks/use-dashboard-session-scope';
import { Button } from '@/shared/ui/shadcn/button';
import { Checkbox } from '@/shared/ui/shadcn/checkbox';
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
  loadValues,
  makePatch,
  updateValues,
  type Field,
  type JournalPage,
  type StockJournalFocus,
  type Values
} from './accounting-api';
import { InventoryError, postMovement, type Workspace } from './inventory-api';
import { ActorDetails } from './actor';

export function PostMovement({
  scope,
  onPosted
}: {
  scope: DashboardSessionScope;
  onPosted: () => void;
}) {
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
        if (mounted.current) {
          setResult({ id: journalId });
          onPosted();
        }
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
  access,
  revision,
  focus
}: {
  scope: GqlOpts;
  access: Workspace;
  revision: number;
  focus?: StockJournalFocus;
}) {
  const locale = useLocale();
  const t = useTranslations('digital.keys');
  const [opened, setOpened] = useState(false);
  const [activated, setActivated] = useState(false);
  useEffect(() => {
    if (focus) {
      setOpened(true);
      setActivated(true);
    }
  }, [focus]);

  return (
    <details
      id='digital-key-journal'
      open={opened}
      className='rounded-lg border p-4'
      onToggle={(event) => {
        setOpened(event.currentTarget.open);
        if (event.currentTarget.open) setActivated(true);
      }}
    >
      <summary className='cursor-pointer font-medium'>{t('title')}</summary>
      {activated && (
        <AccountingWorkspace
          key={JSON.stringify([
            locale,
            access.can_read_fields,
            access.can_create_fields,
            access.can_edit_fields,
            focus
          ])}
          opts={{ ...scope, locale }}
          locale={locale}
          access={access}
          revision={revision}
          initialFilter={focus ?? emptyJournalFilter}
        />
      )}
    </details>
  );
}

function AccountingWorkspace({
  opts,
  locale,
  access,
  revision,
  initialFilter
}: {
  opts: GqlOpts;
  locale: string;
  access: Workspace;
  revision: number;
  initialFilter: StockJournalFocus;
}) {
  const flexEnabled = access.can_read_fields === true;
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
  const [editor, setEditor] = useState<string | null>(null);
  const [search, setSearch] = useState(initialFilter.number);
  const [documentId, setDocumentId] = useState(initialFilter.documentId);
  const [filter, setFilter] = useState(initialFilter);
  const [fieldKey, setFieldKey] = useState('');
  const [label, setLabel] = useState('');
  const [kind, setKind] = useState('text');
  const [required, setRequired] = useState(false);
  const [localized, setLocalized] = useState(false);
  const [cursors, setCursors] = useState<string[]>([]);
  const time = new Intl.DateTimeFormat(locale, {
    timeZone: 'UTC',
    dateStyle: 'short',
    timeStyle: 'short'
  });

  useEffect(() => {
    active.current = true;
    const initial = scope.current;
    let cancelled = false;
    running.current = true;
    setBusy(true);
    Promise.allSettled([
      listJournal(initial, null, initialFilter),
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

  const seenRevision = useRef(revision);
  useEffect(() => {
    if (busy || revision === seenRevision.current) return;
    seenRevision.current = revision;
    // Preserve an annotation draft while refreshing the journal.
    void run(
      () => listJournal(scope.current, cursors.at(-1) ?? null, filter),
      setPage
    );
  }, [revision, busy, cursors, filter]);

  async function run<T>(operation: () => Promise<T>, apply: (data: T) => void) {
    if (running.current) return;
    running.current = true;
    setBusy(true);
    setFeedback(null);
    try {
      const result = await operation();
      if (active.current) apply(result);
    } catch {
      if (active.current)
        setFeedback({
          ok: false,
          text: t('error')
        });
    } finally {
      running.current = false;
      if (active.current) setBusy(false);
    }
  }

  function load(
    cursor: string | null,
    requested: typeof emptyJournalFilter,
    history: string[] = cursor ? [...cursors, cursor] : []
  ) {
    void run(
      () => listJournal(scope.current, cursor, requested),
      (data) => {
        setPage(data);
        setFilter(requested);
        setCursors(history);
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
        setEditor(data.editor);
        setDraft({});
      }
    );
  }

  function add(event: FormEvent) {
    event.preventDefault();
    void run(
      async () => {
        const opts = scope.current;
        await createField(opts, {
          key: fieldKey,
          label,
          kind,
          locale,
          localized,
          required
        });
        if (!active.current) return null;
        return listFields(opts).catch(() => null);
      },
      (definitions) => {
        setFields(definitions);
        setFieldKey('');
        setLabel('');
        setRequired(false);
        setLocalized(false);
        setFeedback({
          ok: !!definitions,
          text: t(definitions ? 'saved' : 'savedRefresh')
        });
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
        await updateValues(opts, selected, locale, patch);
        if (!active.current) return null;
        return loadValues(opts, selected, locale).catch(() => null);
      },
      (updated) => {
        if (!updated) setSelected(null);
        setValues(updated?.values ?? {});
        setEditor(updated?.editor ?? null);
        setDraft({});
        setFeedback({
          ok: !!updated,
          text: t(updated ? 'saved' : 'savedRefresh')
        });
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
                      {time.format(new Date(row.postedAt))} UTC ·{' '}
                      {row.documentId}
                    </span>
                  </>
                );
                return (
                  <li key={row.id}>
                    {flexEnabled ? (
                      <Button
                        variant='ghost'
                        type='button'
                        className='grid h-auto w-full justify-start gap-1 py-2 text-start break-all whitespace-normal'
                        disabled={busy}
                        aria-pressed={selected === row.id}
                        onClick={() => open(row.id)}
                      >
                        {summary}
                      </Button>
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
            {cursors.length > 0 && (
              <Button
                type='button'
                variant='outline'
                disabled={busy}
                onClick={() =>
                  load(cursors.at(-2) ?? null, filter, cursors.slice(0, -1))
                }
              >
                {t('previous')}
              </Button>
            )}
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
              {!fields && !busy && (
                <Button
                  variant='outline'
                  onClick={() =>
                    void run(() => listFields(scope.current), setFields)
                  }
                >
                  {t('refresh')}
                </Button>
              )}
              {access.can_create_fields && fields && (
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
                      <Select
                        value={kind}
                        onValueChange={(kind) => {
                          setKind(kind);
                          setLocalized(false);
                        }}
                        disabled={busy}
                      >
                        <SelectTrigger aria-label={t('type')}>
                          <SelectValue />
                        </SelectTrigger>
                        <SelectContent>
                          {(['text', 'integer', 'boolean'] as const).map(
                            (type) => (
                              <SelectItem key={type} value={type}>
                                {t(type)}
                              </SelectItem>
                            )
                          )}
                        </SelectContent>
                      </Select>
                    </label>
                    <label className='flex gap-2'>
                      <Checkbox
                        checked={required}
                        onCheckedChange={(v) => setRequired(v === true)}
                      />
                      {t('required')}
                    </label>
                    {kind === 'text' && (
                      <label className='flex gap-2'>
                        <Checkbox
                          checked={localized}
                          onCheckedChange={(v) => setLocalized(v === true)}
                        />
                        {t('localized')}
                      </label>
                    )}
                    <Button className='justify-self-start' disabled={busy}>
                      {t('add')}
                    </Button>
                  </fieldset>
                </form>
              )}
              {!selected && <p>{t('open')}</p>}
              {selected && fields && (
                <form onSubmit={save}>
                  <fieldset
                    className='grid gap-3'
                    disabled={busy || !access.can_edit_fields}
                  >
                    <h3 className='font-medium'>
                      {
                        page?.entries.find((row) => row.id === selected)
                          ?.transactionNumber
                      }
                    </h3>
                    <ActorDetails
                      id={editor}
                      label={t('annotationsEditedBy')}
                      unknown={t('unknownActor')}
                    />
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
                          {fieldLabel(field, locale)}{' '}
                          {field.isLocalized && (
                            <span>
                              {t('localized')} · {locale}
                            </span>
                          )}
                          {field.fieldType === 'boolean' ? (
                            <Select
                              disabled={busy || !access.can_edit_fields}
                              value={value || 'unset'}
                              onValueChange={(value) =>
                                onChange(value === 'unset' ? '' : value)
                              }
                            >
                              <SelectTrigger
                                aria-label={fieldLabel(field, locale)}
                              >
                                <SelectValue />
                              </SelectTrigger>
                              <SelectContent>
                                <SelectItem value='unset'>
                                  {t('unset')}
                                </SelectItem>
                                <SelectItem value='true'>{t('yes')}</SelectItem>
                                <SelectItem value='false'>{t('no')}</SelectItem>
                              </SelectContent>
                            </Select>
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
                    {access.can_edit_fields && (
                      <Button
                        className='justify-self-start'
                        disabled={busy || Object.keys(draft).length === 0}
                      >
                        {t('save')}
                      </Button>
                    )}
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
