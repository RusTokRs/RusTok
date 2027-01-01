'use client';

import { useLocale, useTranslations } from '@rustok/next-fluent/client';
import { useEffect, useRef, useState } from 'react';
import { Copy, ExternalLink } from 'lucide-react';
import { toast } from '@/shared/ui/toast/store';
import { Modal } from '@/shared/ui/shadcn/modal';
import { Button } from '@/components/ui/button';
import {
  Select,
  SelectContent,
  SelectItem,
  SelectTrigger,
  SelectValue
} from '@/shared/ui/shadcn/select';
import {
  createPreviewToken,
  type BlogPreviewToken,
  type GqlOpts
} from '../../api/posts';
import { buildBlogPreviewPath } from '../../model/preview-link';

/**
 * Draft preview link mint dialog.
 *
 * `createPreviewToken` returns the plaintext secret exactly once — the backend
 * stores only a SHA-256 digest — so the dialog keeps the generated result in
 * local state until it closes. The token is deliberately delivered as a URL
 * *fragment* (`#token=…`): fragments are never sent to the server, keeping the
 * secret out of request logs, proxies and referrers.
 *
 * The storefront origin is not known to this admin host in every deployment, so
 * the absolute link only appears when `NEXT_PUBLIC_STOREFRONT_URL` is configured;
 * otherwise the editor copies the path and prepends the storefront origin manually.
 */

const TTL_PRESETS = [
  { hours: 24 },
  { hours: 72 },
  { hours: 168 },
  { hours: 720 }
] as const;

interface PreviewTokenModalProps {
  isOpen: boolean;
  onClose: () => void;
  postId: string;
  postTitle?: string;
  previewLocale: string;
  opts: GqlOpts;
}

function storefrontBaseUrl(): string | null {
  // Client component: only NEXT_PUBLIC_* variables are inlined into the
  // browser bundle, so the storefront origin must come from the public
  // variable (documented in env.example.txt).
  const configured = process.env.NEXT_PUBLIC_STOREFRONT_URL?.trim();
  if (!configured) return null;
  try {
    const url = new URL(configured);
    if (
      (url.protocol !== 'https:' && url.protocol !== 'http:') ||
      url.username ||
      url.password ||
      url.search ||
      url.hash
    )
      return null;
    return url.toString().replace(/\/+$/, '');
  } catch {
    return null;
  }
}

async function copyToClipboard(
  value: string,
  successMessage: string,
  failureMessage: string
): Promise<void> {
  try {
    await navigator.clipboard.writeText(value);
    toast.success(successMessage);
  } catch {
    toast.error(failureMessage);
  }
}

export function PreviewTokenModal({
  isOpen,
  onClose,
  postId,
  postTitle,
  previewLocale,
  opts
}: PreviewTokenModalProps) {
  const t = useTranslations('blog');
  const hostLocale = useLocale();
  const [ttlHours, setTtlHours] = useState<string>('168');
  const [loading, setLoading] = useState(false);
  const [token, setToken] = useState<BlogPreviewToken | null>(null);
  const requestGeneration = useRef(0);
  const activeRequestGeneration = useRef<number | null>(null);
  const previousPostId = useRef(postId);

  const clearPendingPreview = () => {
    requestGeneration.current += 1;
    activeRequestGeneration.current = null;
    setToken(null);
    setTtlHours('168');
    setLoading(false);
  };

  const handleClose = () => {
    clearPendingPreview();
    onClose();
  };

  useEffect(() => {
    const postChanged = previousPostId.current !== postId;
    previousPostId.current = postId;
    if (!isOpen || postChanged) {
      // Invalidate an in-flight mint as well as clearing an already-issued
      // secret. A late response must never repopulate a closed dialog or a
      // dialog that has been rebound to another post.
      requestGeneration.current += 1;
      activeRequestGeneration.current = null;
      setToken(null);
      setTtlHours('168');
      setLoading(false);
    }
  }, [isOpen, postId]);

  useEffect(
    () => () => {
      requestGeneration.current += 1;
      activeRequestGeneration.current = null;
    },
    []
  );

  const onGenerate = async () => {
    if (activeRequestGeneration.current !== null) return;
    const generation = ++requestGeneration.current;
    activeRequestGeneration.current = generation;
    setLoading(true);
    try {
      const hours = Number.parseInt(ttlHours, 10);
      const minted = await createPreviewToken(
        { postId, ttlHours: Number.isFinite(hours) ? hours : undefined },
        opts
      );
      if (requestGeneration.current === generation) setToken(minted);
    } catch {
      if (requestGeneration.current === generation) {
        toast.error(t('preview.mintError'));
      }
    } finally {
      if (activeRequestGeneration.current === generation) {
        activeRequestGeneration.current = null;
      }
      if (requestGeneration.current === generation) setLoading(false);
    }
  };

  const previewPath = token
    ? buildBlogPreviewPath(previewLocale || hostLocale, token.token)
    : null;
  const baseUrl = storefrontBaseUrl();
  const absoluteUrl =
    previewPath && baseUrl ? `${baseUrl}${previewPath}` : null;
  const expiresLabel = token
    ? new Date(token.expiresAt).toLocaleString(hostLocale, {
        dateStyle: 'medium',
        timeStyle: 'short'
      })
    : null;

  return (
    <Modal
      title={t('preview.title')}
      description={
        token ? t('preview.descriptionReady') : t('preview.description')
      }
      isOpen={isOpen}
      onClose={handleClose}
    >
      {!token ? (
        <div className='space-y-4 pt-2'>
          {postTitle ? (
            <p className='text-muted-foreground text-sm'>
              {t('preview.post')}
              <span className='text-foreground font-medium'>{postTitle}</span>
            </p>
          ) : null}
          <div className='space-y-2'>
            <label className='text-sm font-medium' htmlFor='preview-token-ttl'>
              {t('preview.lifetime')}
            </label>
            <Select value={ttlHours} onValueChange={setTtlHours}>
              <SelectTrigger id='preview-token-ttl' className='w-full'>
                <SelectValue placeholder={t('preview.lifetime')} />
              </SelectTrigger>
              <SelectContent>
                {TTL_PRESETS.map((preset) => (
                  <SelectItem key={preset.hours} value={String(preset.hours)}>
                    {t('preview.lifetimeHours', { hours: preset.hours })}
                  </SelectItem>
                ))}
              </SelectContent>
            </Select>
          </div>
          <div className='flex items-center justify-end space-x-2 pt-2'>
            <Button disabled={loading} variant='outline' onClick={handleClose}>
              {t('categories.cancel')}
            </Button>
            <Button disabled={loading} onClick={onGenerate}>
              {loading ? t('preview.generating') : t('preview.generateLink')}
            </Button>
          </div>
        </div>
      ) : (
        <div className='space-y-4 pt-2'>
          <div className='space-y-1'>
            <p className='text-sm font-medium'>{t('preview.title')}</p>
            <code className='bg-muted block max-w-full overflow-x-auto rounded px-2 py-1.5 text-xs'>
              {absoluteUrl ?? previewPath}
            </code>
            <p className='text-muted-foreground text-xs'>
              {absoluteUrl ? t('preview.linkHint') : t('preview.pathHint')}
            </p>
          </div>
          <div className='flex flex-wrap items-center gap-2'>
            <Button
              size='sm'
              variant='outline'
              onClick={() =>
                previewPath &&
                copyToClipboard(
                  absoluteUrl ?? previewPath,
                  t('preview.linkCopied'),
                  t('preview.copyError')
                )
              }
            >
              <Copy className='mr-2 h-4 w-4' />
              {t('preview.copyLink')}
            </Button>
            {absoluteUrl ? (
              <Button size='sm' variant='outline' asChild>
                <a href={absoluteUrl} target='_blank' rel='noopener noreferrer'>
                  <ExternalLink className='mr-2 h-4 w-4' />
                  {t('preview.open')}
                </a>
              </Button>
            ) : null}
            <Button
              size='sm'
              variant='ghost'
              onClick={() =>
                copyToClipboard(
                  token.token,
                  t('preview.tokenCopied'),
                  t('preview.copyError')
                )
              }
            >
              <Copy className='mr-2 h-4 w-4' />
              {t('preview.copyToken')}
            </Button>
          </div>
          <p className='text-muted-foreground text-xs'>
            {t('preview.expires', { at: expiresLabel ?? '' })}
          </p>
          <div className='flex items-center justify-end'>
            <Button variant='outline' onClick={handleClose}>
              {t('preview.done')}
            </Button>
          </div>
        </div>
      )}
    </Modal>
  );
}
