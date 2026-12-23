'use client';

import { useEffect, useRef, useState } from 'react';
import { useTranslations } from '@rustok/next-fluent';
import { useStorefrontAuth } from '@/shared/lib/auth-session';
import { fetchForumTopicCoverEditor, saveForumTopicCover, type ForumTopicCoverEditorState } from '../api/forum';

export function TopicCoverEditor({ topicId, locale, tenantSlug, token, onCoverChange }: {
  topicId: string; locale: string; tenantSlug?: string; token: string;
  onCoverChange: (url: string | null) => void;
}) {
  const forum = useTranslations('Forum');
  const auth = useStorefrontAuth();
  const [open, setOpen] = useState(false);
  const [reload, setReload] = useState(0);
  const [state, setState] = useState<ForumTopicCoverEditorState | null>(null);
  const [selected, setSelected] = useState('');
  const [busy, setBusy] = useState(false);
  const [issue, setIssue] = useState(false);
  const generation = useRef(0);
  useEffect(() => {
    if (!open || !auth.isCurrent()) return;
    const request = ++generation.current;
    setState(null); setIssue(false); setBusy(true);
    const current = () => generation.current === request && auth.isCurrent();
    void fetchForumTopicCoverEditor({ topicId, locale, tenantSlug, token })
      .then(editor => {
        if (!current()) return;
        setState(editor); setSelected(editor.cover.mediaId ?? '');
        onCoverChange(editor.cover.coverUrl ?? null);
      })
      .catch(() => { if (current()) setIssue(true); })
      .finally(() => { if (current()) setBusy(false); });
    return () => { generation.current++; };
  }, [open, reload, topicId, locale, tenantSlug, token, auth, onCoverChange]);

  async function save() {
    if (!state || busy || issue || !auth.isCurrent()) return;
    const request = ++generation.current;
    setBusy(true);
    const current = () => generation.current === request && auth.isCurrent();
    try {
      const cover = await saveForumTopicCover(
        { topicId, locale, tenantSlug, token }, state.cover, selected || null,
      );
      if (current()) {
        setState({ ...state, cover });
        setSelected(cover.mediaId ?? '');
        onCoverChange(cover.coverUrl ?? null);
      }
    } catch {
      if (current()) setIssue(true);
    } finally {
      if (current()) setBusy(false);
    }
  }

  return <div className="space-y-2 rounded-xl border border-border p-3">
    <button type="button" aria-expanded={open} onClick={() => setOpen(value => !value)}
      className="text-sm font-semibold hover:underline">
      {forum('editTopicCover')}
    </button>
    {open && <div className="space-y-2">
      {issue && <p role="alert" className="text-sm text-muted-foreground">{forum('topicCoverUnavailable')}</p>}
      {busy && <p role="status" className="text-sm text-muted-foreground">{forum('topicCoverLoading')}</p>}
      {state && <label className="block space-y-1 text-sm">
        <span>{forum('topicCoverImage')}</span>
        <select value={selected} disabled={busy || issue} onChange={event => setSelected(event.target.value)}
          className="block w-full rounded-lg border border-border bg-background p-2">
          <option value="">{forum('topicCoverNone')}</option>
          {state.cover.mediaId && !state.choices.some(choice => choice.id === state.cover.mediaId) &&
            <option value={state.cover.mediaId}>{forum('topicCoverCurrent')}</option>}
          {state.canChoose && state.choices.map(choice =>
            <option key={choice.id} value={choice.id}>{choice.originalName}</option>)}
        </select>
      </label>}
      {state && <button type="button" disabled={busy || issue || selected === (state.cover.mediaId ?? '')}
        onClick={() => void save()} className="rounded-lg bg-primary px-3 py-2 text-sm text-primary-foreground disabled:opacity-50">
        {forum('saveTopicCover')}
      </button>}
      {issue && <button type="button" className="text-sm underline" onClick={() => setReload(value => value + 1)}>
        {forum('reloadTopicCover')}
      </button>}
    </div>}
  </div>;
}
