'use client';

import { useTranslations } from '@rustok/next-fluent/client';
import { useRef, useState, useTransition } from 'react';

import {
  copyPageStarter,
  deleteStarter,
  updateStarterMetadata
} from '../api/pages';
import type { GqlOpts, PageStarterSummary } from '../api/pages';
import {
  builderUrlForStarter,
  builderUrlForStarterRecovery
} from '../api/urls';

type CatalogContext = {
  expectedSessionId: string | null | undefined;
  tenantId: string | null | undefined;
  tenantSlug: string | null | undefined;
};

type Selection = CatalogContext & { key: string; revision: string };
type CopySelection = CatalogContext & { key: string; revision: string | null };

export function StarterCatalogManager({
  starters,
  error: catalogError,
  opts,
  builderBaseUrl,
  onChanged
}: {
  starters: PageStarterSummary[];
  error: string | null;
  opts: GqlOpts;
  builderBaseUrl?: string | null;
  onChanged: () => void;
}) {
  const t = useTranslations('pages');
  const [pending, startTransition] = useTransition();
  const inFlight = useRef(false);
  const latestOpts = useRef(opts);
  latestOpts.current = opts;
  const [selection, setSelection] = useState<Selection | null>(null);
  const [copySelection, setCopySelection] = useState<CopySelection | null>(
    null
  );
  const [copyKey, setCopyKey] = useState('');
  const [copyName, setCopyName] = useState('');
  const [name, setName] = useState('');
  const [category, setCategory] = useState('');
  const [description, setDescription] = useState('');
  const [layout, setLayout] = useState('');
  const [cover, setCover] = useState('');
  const [coverEdited, setCoverEdited] = useState(false);
  const [confirming, setConfirming] = useState(false);
  const [feedback, setFeedback] = useState<{
    ok: boolean;
    message: string;
  } | null>(null);

  const matchesContext = (selected: CatalogContext) =>
    selected.expectedSessionId === latestOpts.current.expectedSessionId &&
    selected.tenantId === latestOpts.current.tenantId &&
    selected.tenantSlug === latestOpts.current.tenantSlug;

  function select(item: PageStarterSummary) {
    if (!item.revision || inFlight.current) return;
    setCopySelection(null);
    setSelection({
      key: item.key,
      revision: item.revision,
      expectedSessionId: opts.expectedSessionId,
      tenantId: opts.tenantId,
      tenantSlug: opts.tenantSlug
    });
    setName(item.name);
    setCategory(item.category);
    setDescription(item.description ?? '');
    setLayout(item.defaultTemplateKey);
    setCover(item.thumbnailUrl ?? '');
    setCoverEdited(false);
    setConfirming(false);
    setFeedback(null);
  }

  function selectCopy(item: PageStarterSummary) {
    if (inFlight.current) return;
    setSelection(null);
    setConfirming(false);
    setFeedback(null);
    setCopyKey('');
    setCopyName(item.name);
    setCopySelection({
      key: item.key,
      revision: item.revision,
      expectedSessionId: opts.expectedSessionId,
      tenantId: opts.tenantId,
      tenantSlug: opts.tenantSlug
    });
  }

  function run(
    selected: CatalogContext,
    action: () => Promise<void>,
    success: string
  ) {
    if (inFlight.current) return;
    if (!matchesContext(selected)) {
      setFeedback({ ok: false, message: t('starter.contextError') });
      return;
    }
    inFlight.current = true;
    setFeedback(null);
    startTransition(async () => {
      try {
        await action();
        if (!matchesContext(selected)) {
          setFeedback({ ok: false, message: t('starter.contextError') });
          return;
        }
        setSelection(null);
        setCopySelection(null);
        setConfirming(false);
        setFeedback({ ok: true, message: success });
        onChanged();
      } catch (cause) {
        setFeedback({
          ok: false,
          message: matchesContext(selected)
            ? `${t('starter.operationError')}: ${cause instanceof Error ? cause.message : t('starter.unavailable')}`
            : t('starter.contextError')
        });
      } finally {
        inFlight.current = false;
      }
    });
  }

  return (
    <section className='my-4 rounded-lg border p-4'>
      <h2>{t('starter.manageTitle')}</h2>
      <p>{t('starter.manageHint')}</p>
      {builderBaseUrl ? (
        <a
          className='mr-2 underline'
          href={builderUrlForStarterRecovery(builderBaseUrl)}
          target='_blank'
          rel='noopener noreferrer'
        >
          {t('starter.recoveryTitle')}
        </a>
      ) : null}
      <button
        type='button'
        disabled={pending}
        onClick={() => {
          setSelection(null);
          setCopySelection(null);
          setConfirming(false);
          setFeedback(null);
          onChanged();
        }}
      >
        {t('starter.reload')}
      </button>
      {catalogError ? (
        <p role='alert'>
          {t('starter.unavailable')}: {catalogError}
        </p>
      ) : (
        <ul>
          {starters.map((item) => (
            <li key={item.key}>
              {item.name} ({item.key}) —{' '}
              {item.revision ? t('starter.tenant') : t('starter.builtin')}{' '}
              {item.revision ? (
                <button
                  type='button'
                  disabled={pending}
                  onClick={() => select(item)}
                >
                  {t('starter.edit')}
                </button>
              ) : null}
              {item.thumbnailUrl && /^https:\/\//i.test(item.thumbnailUrl) ? (
                <a
                  className='ml-2 underline'
                  href={item.thumbnailUrl}
                  target='_blank'
                  rel='noopener noreferrer'
                >
                  {t('starter.coverOpen')}
                </a>
              ) : null}
              {item.revision && builderBaseUrl ? (
                <a
                  className='ml-2 underline'
                  href={builderUrlForStarter(
                    builderBaseUrl,
                    item.key,
                    item.revision
                  )}
                  target='_blank'
                  rel='noopener noreferrer'
                >
                  {t('starter.visualEdit')}
                </a>
              ) : null}
              <button
                type='button'
                className='ml-2'
                disabled={pending}
                onClick={() => selectCopy(item)}
              >
                {t('starter.copy')}
              </button>
            </li>
          ))}
        </ul>
      )}
      {selection && matchesContext(selection) ? (
        <form
          onSubmit={(event) => {
            event.preventDefault();
            const chosen = selection;
            run(
              chosen,
              async () => {
                await updateStarterMetadata(
                  {
                    key: chosen.key,
                    expectedRevision: chosen.revision,
                    name,
                    category,
                    description: description.trim() ? description : null,
                    defaultTemplateKey: layout,
                    ...(coverEdited
                      ? { thumbnailUrl: cover.trim() || null }
                      : {})
                  },
                  {
                    expectedSessionId: chosen.expectedSessionId,
                    tenantId: chosen.tenantId,
                    tenantSlug: chosen.tenantSlug
                  }
                );
              },
              t('starter.updated')
            );
          }}
        >
          <p>{selection.key}</p>
          <label>
            {t('starter.name')}{' '}
            <input
              required
              disabled={pending}
              value={name}
              onChange={(event) => setName(event.target.value)}
            />
          </label>{' '}
          <label>
            {t('starter.category')}{' '}
            <input
              required
              disabled={pending}
              value={category}
              onChange={(event) => setCategory(event.target.value)}
            />
          </label>{' '}
          <label>
            {t('starter.description')}{' '}
            <textarea
              disabled={pending}
              value={description}
              onChange={(event) => setDescription(event.target.value)}
            />
          </label>{' '}
          <label>
            {t('starter.layoutKey')}{' '}
            <input
              required
              disabled={pending}
              value={layout}
              onChange={(event) => setLayout(event.target.value)}
            />
          </label>{' '}
          <label>
            {t('starter.cover')}{' '}
            <input
              type='url'
              maxLength={1024}
              disabled={pending}
              value={cover}
              onChange={(event) => {
                setCover(event.target.value);
                setCoverEdited(true);
              }}
            />
          </label>{' '}
          <button
            type='button'
            disabled={pending}
            onClick={() => {
              setCover('');
              setCoverEdited(true);
            }}
          >
            {t('starter.coverClear')}
          </button>
          <p>{t('starter.coverHelp')}</p>
          <button type='submit' disabled={pending}>
            {t('starter.saveChanges')}
          </button>{' '}
          <button
            type='button'
            disabled={pending}
            onClick={() => setConfirming(true)}
          >
            {t('starter.delete')}
          </button>
          {confirming ? (
            <div role='alert'>
              <p>{t('starter.deleteWarning')}</p>
              <button
                type='button'
                disabled={pending}
                onClick={() => {
                  const chosen = selection;
                  run(
                    chosen,
                    async () => {
                      const deleted = await deleteStarter(
                        chosen.key,
                        chosen.revision,
                        {
                          expectedSessionId: chosen.expectedSessionId,
                          tenantId: chosen.tenantId,
                          tenantSlug: chosen.tenantSlug
                        }
                      );
                      if (!deleted) throw new Error(t('starter.notDeleted'));
                    },
                    t('starter.deleted')
                  );
                }}
              >
                {t('starter.confirmDelete')}
              </button>{' '}
              <button
                type='button'
                disabled={pending}
                onClick={() => setConfirming(false)}
              >
                {t('starter.cancel')}
              </button>
            </div>
          ) : null}
        </form>
      ) : null}
      {copySelection ? (
        <form
          onSubmit={(event) => {
            event.preventDefault();
            const source = copySelection;
            run(
              source,
              async () => {
                await copyPageStarter(
                  {
                    sourceKey: source.key,
                    expectedSourceRevision: source.revision,
                    key: copyKey,
                    name: copyName
                  },
                  {
                    expectedSessionId: source.expectedSessionId,
                    tenantId: source.tenantId,
                    tenantSlug: source.tenantSlug
                  }
                );
              },
              t('starter.copied')
            );
          }}
        >
          <p>{copySelection.key}</p>
          <p>{t('starter.copyHelp')}</p>
          <label>
            {t('starter.key')}{' '}
            <input
              required
              disabled={pending}
              value={copyKey}
              onChange={(event) => setCopyKey(event.target.value)}
            />
          </label>{' '}
          <label>
            {t('starter.name')}{' '}
            <input
              required
              disabled={pending}
              value={copyName}
              onChange={(event) => setCopyName(event.target.value)}
            />
          </label>{' '}
          <button type='submit' disabled={pending}>
            {t('starter.copy')}
          </button>{' '}
          <button
            type='button'
            disabled={pending}
            onClick={() => setCopySelection(null)}
          >
            {t('starter.cancel')}
          </button>
        </form>
      ) : null}
      {feedback ? (
        <p role={feedback.ok ? 'status' : 'alert'}>{feedback.message}</p>
      ) : null}
    </section>
  );
}
