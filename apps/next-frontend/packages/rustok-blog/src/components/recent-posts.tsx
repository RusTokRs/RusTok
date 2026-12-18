/*
 * Copyright (c) 2026 RusTokRs.
 *
 * This file is part of RusTok.
 * Licensed under the Business Source License 1.1 with RusTok Additional Use Grant.
 * See the LICENSE file in the project root for full license terms.
 *
 * You may not remove or alter this copyright notice or license header.
 */

import { getTranslations } from '@rustok/next-fluent/server';
import Link from '@/shared/locale/shopper-navigation';
import type { BlogPostSummary } from '../api/posts';

export async function RecentPosts({
  posts,
  locale,
}: {
  posts: BlogPostSummary[] | null;
  locale: string;
}) {
  const t = await getTranslations('Blog');
  return (
    <section className="space-y-2 border-t border-border pt-4">
      <h2 className="text-sm font-semibold">{t('layout.recent')}</h2>
      {posts === null ? (
        <p className="text-sm text-muted-foreground">{t('layout.recentUnavailable')}</p>
      ) : posts.length === 0 ? (
        <p className="text-sm text-muted-foreground">{t('listing.emptyTitle')}</p>
      ) : (
        <ul className="space-y-2 text-sm">
          {posts.map((post) => (
            <li key={post.id}>
              {post.slug ? (
                <Link className="hover:underline" href={`/${locale}/blog/${encodeURIComponent(post.slug)}`}>
                  {post.title}
                </Link>
              ) : post.title}
            </li>
          ))}
        </ul>
      )}
    </section>
  );
}
