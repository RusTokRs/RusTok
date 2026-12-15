'use client';

import { useTranslations } from '@rustok/next-fluent';
import { useState } from 'react';
import { useStorefrontRouter as useRouter } from "@/shared/locale/shopper-navigation";
import { MessageSquare } from 'lucide-react';
import type { BlogPublicComment } from '../api/posts';
import { BlogCommentComposer } from './blog-comment-composer';
import { ThreadedCommentsList } from './threaded-comments';
import {
  canRenderBlogComments,
  canReplyToBlogComments,
} from '../utils/comments-availability';

interface BlogCommentsSectionProps {
  tenantId: string;
  tenantSlug: string;
  postId: string;
  contentLocale: string;
  comments: {
    availability: 'AVAILABLE' | 'DISABLED' | 'READ_ONLY' | 'UNAVAILABLE' | 'TIMEOUT';
    total: number;
    items: BlogPublicComment[];
  };
  degradedMessage?: string | null;
  locale?: string;
}

export function BlogCommentsSection({
  tenantId,
  tenantSlug,
  postId,
  contentLocale,
  comments,
  degradedMessage,
  locale
}: BlogCommentsSectionProps) {
  const t = useTranslations('Blog');
  const router = useRouter();
  const [replyToId, setReplyToId] = useState<string | null>(null);
  const disabled = comments.availability === 'DISABLED';
  const canShowComments = canRenderBlogComments(comments.availability);
  const canReply = canReplyToBlogComments(comments.availability);

  const handleReply = (commentId: string) => {
    setReplyToId(commentId);
    const composerElem = document.getElementById('comment-composer-box');
    if (composerElem) {
      composerElem.scrollIntoView({ behavior: 'smooth', block: 'center' });
    }
  };

  const handleCommentSubmitted = () => {
    setReplyToId(null);
    router.refresh();
  };

  // Disabled means the entire public discussion surface is absent in both storefronts.
  if (disabled) return null;

  return (
    <section id='comments' className='mt-12 border-t border-border pt-8 space-y-6'>
      <div className='flex items-center justify-between gap-3'>
        <div className='flex items-center gap-2'>
          <MessageSquare className='h-5 w-5 text-primary' />
          <h2 className='text-xl font-bold text-foreground'>
            {t('comments.title')}
          </h2>
        </div>
        {canShowComments && comments.total > 0 && (
          <span className='text-xs text-muted-foreground font-medium'>
            {comments.total}{' '}
            {t('comments.totalSuffix')}
          </span>
        )}
      </div>

      {degradedMessage && (
        <div className='rounded-xl border border-border bg-muted/40 p-4 text-sm text-muted-foreground'>
          {degradedMessage}
        </div>
      )}

      {canReply && (
        <div
          id='comment-composer-box'
          className='rounded-2xl border border-border bg-card p-5 shadow-sm'
        >
          <BlogCommentComposer
            tenantId={tenantId}
            tenantSlug={tenantSlug}
            postId={postId}
            contentLocale={contentLocale}
            parentCommentId={replyToId}
            onCancelReply={() => setReplyToId(null)}
            onCommentSubmitted={handleCommentSubmitted}
          />
        </div>
      )}

      {canShowComments && (
        <ThreadedCommentsList
          items={comments.items}
          totalItems={comments.total}
          locale={locale}
          onReply={canReply ? handleReply : undefined}
        />
      )}
    </section>
  );
}
