'use client';

import { useEffect, useRef, useState } from 'react';
import { RichTextHtml } from '@rustok/richtext/view';
import { useTranslations } from '@rustok/next-fluent';
import { getClientAuth } from '@/shared/lib/auth';
import { fetchSavedForumQuote, type ForumSavedQuoteReference } from '../api/forum';

interface Viewer {
  tenantId?: string | null;
  tenantSlug?: string | null;
  ready: boolean;
  token: string;
}

type Preview = NonNullable<Awaited<ReturnType<typeof fetchSavedForumQuote>>>;
type State = { kind: 'loading' | 'unavailable' } | { kind: 'ready'; preview: Preview } | null;

function SavedForumQuote({ reference, tenantId, tenantSlug, ready, token }: Viewer & {
  reference: ForumSavedQuoteReference;
}) {
  const forum = useTranslations('Forum');
  const [state, setState] = useState<State>(null);
  const requestGeneration = useRef(0);
  useEffect(() => () => { requestGeneration.current += 1; }, []);

  async function toggle() {
    const request = ++requestGeneration.current;
    if (state !== null) {
      setState(null);
      return;
    }
    if (!ready) return;
    const viewer = getClientAuth();
    const effectiveToken = !tenantSlug || viewer.tenant === tenantSlug ? viewer.token : '';
    if (effectiveToken !== token) return;
    const isCurrent = () => {
      const current = getClientAuth();
      return requestGeneration.current === request &&
        current.token === viewer.token && current.tenant === viewer.tenant;
    };
    setState({ kind: 'loading' });
    try {
      const preview = await fetchSavedForumQuote(reference, {
        tenantId: tenantId ?? undefined,
        tenantSlug: tenantSlug ?? undefined,
        token: token || undefined,
      });
      if (isCurrent()) setState(preview ? { kind: 'ready', preview } : { kind: 'unavailable' });
      else if (requestGeneration.current === request) setState(null);
    } catch {
      if (isCurrent()) setState({ kind: 'unavailable' });
      else if (requestGeneration.current === request) setState(null);
    }
  }

  return (
    <div className="rounded-lg border border-border p-3">
      <button type="button" className="text-xs font-medium text-primary hover:underline"
        disabled={!ready} aria-expanded={state !== null} onClick={() => void toggle()}>
        {forum(state === null ? 'openHistoricalQuote' : 'closeHistoricalQuote')}
      </button>
      {state?.kind === 'loading' && <p role="status" className="mt-2 text-xs text-muted-foreground">{forum('loadingHistoricalQuote')}</p>}
      {state?.kind === 'unavailable' && <p role="status" className="mt-2 text-xs text-muted-foreground">{forum('historicalQuoteUnavailable')}</p>}
      {state?.kind === 'ready' && (
        <div className="mt-2 space-y-2" lang={state.preview.locale} dir="auto">
          {state.preview.title !== null && <p className="font-semibold">{state.preview.title}</p>}
          <RichTextHtml view={state.preview.view} contentLocale={state.preview.locale} className="richtext text-sm leading-6 text-foreground" />
        </div>
      )}
    </div>
  );
}

/** Source revision and viewer keys belong to the parent thread; closing a card discards its snapshot. */
export function SavedForumQuotes({ references, ...viewer }: Viewer & { references: ForumSavedQuoteReference[] }) {
  if (!references.length) return null;
  return (
    <div className="mt-3 space-y-2">
      {references.map(reference => (
        <SavedForumQuote key={JSON.stringify([reference.targetKind, reference.targetId, reference.revisionId, reference.locale])}
          reference={reference} {...viewer} />
      ))}
    </div>
  );
}
