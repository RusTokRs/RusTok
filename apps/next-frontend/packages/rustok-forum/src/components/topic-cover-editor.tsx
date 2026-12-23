'use client';

import { useEffect, useRef, useState } from 'react';
import { useTranslations } from '@rustok/next-fluent';
import { useStorefrontAuth } from '@/shared/lib/auth-session';
import { acceptsForumCoverFile, uploadForumCoverImage } from '../api/forum-cover-upload';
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
  const [uploadStatus, setUploadStatus] = useState<'invalid' | 'uploaded' | 'pending' | 'failed' | null>(null);
  const generation = useRef(0);
  const uploadScope = JSON.stringify([topicId, locale, tenantSlug ?? auth.tenantSlug, token]);
  const pendingUpload = useRef<{ scope: string; id: string } | null>(null);
  useEffect(() => {
    if (!open || !auth.isCurrent()) return;
    if (pendingUpload.current?.scope !== uploadScope) pendingUpload.current = null;
    const request = ++generation.current;
    setState(null); setIssue(false); setUploadStatus(null); setBusy(true);
    const current = () => generation.current === request && auth.isCurrent();
    void fetchForumTopicCoverEditor({ topicId, locale, tenantSlug, token })
      .then(editor => {
        if (!current()) return;
        const pendingId = pendingUpload.current?.scope === uploadScope ? pendingUpload.current.id : null;
        const eligible = pendingId !== null && editor.canChoose && editor.choices.some(choice => choice.id === pendingId);
        setState(editor);
        setSelected(eligible && pendingId !== null ? pendingId : editor.cover.mediaId ?? '');
        if (pendingId !== null) setUploadStatus(eligible ? 'uploaded' : 'pending');
        onCoverChange(editor.cover.coverUrl ?? null);
      })
      .catch(() => { if (current()) setIssue(true); })
      .finally(() => { if (current()) setBusy(false); });
    return () => { generation.current++; };
  }, [open, reload, topicId, locale, tenantSlug, token, auth, onCoverChange, uploadScope]);

  async function upload(file: File) {
    if (!state?.canChoose || busy || issue || !auth.isCurrent()) return;
    if (!acceptsForumCoverFile(file)) { setUploadStatus('invalid'); return; }
    const tenant = auth.tenantSlug;
    if (!tenant || (tenantSlug && tenantSlug !== tenant) || auth.token !== token) {
      setUploadStatus('failed');
      return;
    }
    const request = ++generation.current;
    const current = () => generation.current === request && auth.isCurrent();
    pendingUpload.current = null;
    setBusy(true); setUploadStatus(null);
    try {
      const uploadedId = await uploadForumCoverImage(file, token, tenant);
      if (!current()) return;
      pendingUpload.current = { scope: uploadScope, id: uploadedId };
      const editor = await fetchForumTopicCoverEditor({ topicId, locale, tenantSlug: tenant, token });
      if (!current()) return;
      const eligible = editor.canChoose && editor.choices.some(choice => choice.id === uploadedId);
      setState(editor);
      setSelected(eligible ? uploadedId : editor.cover.mediaId ?? '');
      onCoverChange(editor.cover.coverUrl ?? null);
      setUploadStatus(eligible ? 'uploaded' : 'pending');
    } catch {
      if (current()) setUploadStatus(pendingUpload.current?.scope === uploadScope ? 'pending' : 'failed');
    } finally {
      if (current()) setBusy(false);
    }
  }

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
        pendingUpload.current = null;
        setUploadStatus(null);
        onCoverChange(cover.coverUrl ?? null);
      }
    } catch {
      if (current()) setIssue(true);
    } finally {
      if (current()) setBusy(false);
    }
  }

  return <div className="space-y-2 rounded-xl border border-border p-3">
    <button type="button" aria-expanded={open} disabled={busy}
      onClick={() => { if (!busy) setOpen(value => !value); }}
      className="text-sm font-semibold hover:underline disabled:opacity-50">
      {forum('editTopicCover')}
    </button>
    {open && <div className="space-y-2">
      {issue && <p role="alert" className="text-sm text-muted-foreground">{forum('topicCoverUnavailable')}</p>}
      {busy && <p role="status" className="text-sm text-muted-foreground">{forum('topicCoverLoading')}</p>}
      {state?.canChoose && <label className="block space-y-1 text-sm">
        <span>{forum('topicCoverUpload')}</span>
        <input type="file" accept="image/png,image/jpeg,image/webp" disabled={busy || issue}
          className="block w-full text-sm" onChange={event => {
            const file = event.currentTarget.files?.[0];
            event.currentTarget.value = '';
            if (file) void upload(file);
          }} />
        <span className="block text-xs text-muted-foreground">{forum('topicCoverUploadHint')}</span>
      </label>}
      {uploadStatus && <p role={uploadStatus === 'uploaded' ? 'status' : 'alert'} className="text-sm text-muted-foreground">
        {uploadStatus === 'uploaded' ? forum('topicCoverUploaded') :
          uploadStatus === 'pending' ? forum('topicCoverUploadPending') :
          uploadStatus === 'invalid' ? forum('topicCoverUploadHint') : forum('topicCoverUploadFailed')}
      </p>}
      {state && <label className="block space-y-1 text-sm">
        <span>{forum('topicCoverImage')}</span>
        <select value={selected} disabled={busy || issue} onChange={event => {
          pendingUpload.current = null;
          setUploadStatus(null);
          setSelected(event.target.value);
        }}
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
      {(issue || uploadStatus === 'pending' || uploadStatus === 'failed') && <button type="button" disabled={busy} className="text-sm underline disabled:opacity-50"
        onClick={() => { if (!busy) setReload(value => value + 1); }}>
        {forum('reloadTopicCover')}
      </button>}
    </div>}
  </div>;
}
