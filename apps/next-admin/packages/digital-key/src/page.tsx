'use client';

import { useEffect, useRef, useState, type FormEvent } from 'react';
import { useLocale, useTranslations } from '@rustok/next-fluent/client';
import type { GqlOpts } from '@/lib/graphql';
import { useDashboardSessionScope } from '@/shared/hooks/use-dashboard-session-scope';
import { useEnabledModulesContext } from '@/shared/lib/enabled-modules-context';
import { Button } from '@/shared/ui/shadcn/button';
import { Input } from '@/shared/ui/shadcn/input';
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
  type Values
} from './api';
import { Inventory } from './inventory';

export function DigitalKeyPage() {
  const { enabledModules } = useEnabledModulesContext();
  const { scope, graphqlScope, loading } = useDashboardSessionScope();
  const locale = useLocale();
  const t = useTranslations('digital.keys');
  if (loading)
    return (
      <p role='status' aria-busy='true'>
        …
      </p>
    );
  if (!scope || !graphqlScope || !enabledModules.includes('digital_key')) {
    return <p role='alert'>{t('unavailable')}</p>;
  }
  return (
    <div key={scope.key} className='space-y-6 p-4 md:p-6'>
      <h1 className='text-2xl font-semibold'>{t('inventory')}</h1>
      <Inventory scope={scope} />
      {['accounting', 'flex'].every((module) => enabledModules.includes(module)) && (
        <details className='rounded-lg border p-4'>
          <summary className='cursor-pointer font-medium'>{t('title')}</summary>
          <Workspace key={locale} opts={{ ...graphqlScope, locale }} locale={locale} />
        </details>
      )}
    </div>
  );
}

function Workspace({ opts, locale }: { opts: GqlOpts; locale: string }) {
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
  const [search, setSearch] = useState('');
  const [filter, setFilter] = useState('');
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
      listJournal(initial, null, ''),
      listFields(initial)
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
  }, [loadError]);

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

  function load(cursor: string | null, number: string) {
    void run(
      () => listJournal(scope.current, cursor, number),
      (data) => {
        setPage(data);
        setFilter(number);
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
        setValues(data);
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
      () => updateValues(scope.current, selected, locale, patch),
      (saved) => {
        setValues(saved);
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
      <div className='grid gap-6 lg:grid-cols-2'>
        <Card>
          <CardHeader>
            <CardTitle>{t('journal')}</CardTitle>
          </CardHeader>
          <CardContent className='space-y-4'>
            <form
              className='flex flex-wrap items-end gap-2'
              onSubmit={(event) => {
                event.preventDefault();
                load(null, search);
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
              <Button disabled={busy}>{t('find')}</Button>
              <Button
                type='button'
                variant='outline'
                disabled={busy}
                onClick={() => {
                  setSearch('');
                  load(null, '');
                }}
              >
                {t('recent')}
              </Button>
            </form>
            {page?.entries.length === 0 && <p>{t('empty')}</p>}
            <ul className='divide-y'>
              {page?.entries.map((row) => (
                <li key={row.id}>
                  <button
                    type='button'
                    className='hover:bg-muted grid w-full gap-1 py-2 text-start'
                    disabled={busy}
                    aria-pressed={selected === row.id}
                    onClick={() => open(row.id)}
                  >
                    <span className='font-medium'>
                      {row.transactionNumber}
                      {row.isStorno && ` · ${t('reversal')}`}
                    </span>
                    <span className='text-muted-foreground text-xs'>
                      {row.postedAt} {row.documentId}
                    </span>
                  </button>
                </li>
              ))}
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
        <Card>
          <CardHeader>
            <CardTitle>{t('fields')}</CardTitle>
          </CardHeader>
          <CardContent className='space-y-4'>
            <p className='text-muted-foreground text-sm'>{t('help')}</p>
            {fields && (
              <form onSubmit={add}>
                <fieldset className='grid gap-2 border-b pb-4' disabled={busy}>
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
                              field.fieldType === 'integer' ? 'numeric' : 'text'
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
      </div>
    </section>
  );
}
