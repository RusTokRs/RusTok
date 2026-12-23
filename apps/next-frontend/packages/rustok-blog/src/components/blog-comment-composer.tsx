'use client';
import { Button } from '@/shared/ui/base/button';

import { CommentComposer } from '@rustok/comments-frontend';
import type { RichTextDocument } from '@rustok/richtext';
import { useTranslations } from '@rustok/next-fluent';
import { useStorefrontAuth } from '@/shared/lib/auth-session';
import { storefrontGraphql } from '@/shared/lib/graphql';
import { createBlogComment } from '../api/posts';

import { X } from 'lucide-react';

export function BlogCommentComposer({
  tenantId,
  tenantSlug,
  postId,
  contentLocale,
  parentCommentId,
  onCancelReply,
  onCommentSubmitted
}: {
  tenantId: string;
  tenantSlug: string;
  postId: string;
  contentLocale: string;
  parentCommentId?: string | null;
  onCancelReply?: () => void;
  onCommentSubmitted?: () => void;
}) {
  const t = useTranslations('Comments.composer');
  const auth = useStorefrontAuth();
  const scopedToken = auth.ready && tenantSlug === auth.tenantSlug ? auth.token : null;
  const submissionScope = `${tenantId}:${tenantSlug}:${postId}:${contentLocale}:${parentCommentId ?? 'root'}`;

  async function submit(content: RichTextDocument, commandId: string) {
    if (!scopedToken || !auth.isCurrent()) throw new Error(t('signInRequired'));
    await createBlogComment(
      storefrontGraphql,
      tenantId,
      tenantSlug,
      scopedToken,
      postId,
      contentLocale,
      content,
      commandId,
      parentCommentId
    );
    if (auth.isCurrent() && onCommentSubmitted) {
      onCommentSubmitted();
    }
  }

  return (
    <div className='space-y-3'>
      {parentCommentId && (
        <div className='flex items-center justify-between rounded-lg bg-muted/60 px-3 py-1.5 text-xs text-muted-foreground'>
          <span>Replying to comment</span>
          {onCancelReply && (
            <Button
              type='button'
              onClick={onCancelReply}
              className='inline-flex items-center gap-1 text-xs hover:text-foreground'
            >
              <X className='h-3 w-3' /> Cancel
            </Button>
          )}
        </div>
      )}
      <CommentComposer
        key={JSON.stringify([submissionScope, scopedToken])}
        contentLocale={contentLocale}
        canSubmit={Boolean(scopedToken)}
        submissionScope={submissionScope}
        onSubmit={submit}
      />
    </div>
  );
}
