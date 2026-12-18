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
import React from 'react';
import Link from '@/shared/locale/shopper-navigation';
import { getAuthorInitials } from './author-mini-badge';
import type { BlogPostAuthorProfile } from '../api/posts';

export async function AuthorBioCard({
  author,
  locale = 'en',
}: {
  author: BlogPostAuthorProfile;
  locale?: string;
}): Promise<React.JSX.Element> {
  const t = await getTranslations('Blog');
  const initials = getAuthorInitials(author.displayName, author.handle);

  return (
    <section className="rounded-2xl border border-border bg-card p-6 shadow-sm">
      <div className="flex items-start gap-4">
        <div className="flex h-14 w-14 shrink-0 items-center justify-center rounded-2xl bg-primary text-xl font-bold text-primary-foreground shadow-sm">
          {initials}
        </div>
        <div className="space-y-1.5 flex-1 min-w-0">
          <div className="flex flex-wrap items-center justify-between gap-2">
            <div>
              <h3 className="text-base font-bold text-foreground">
                {author.displayName}
              </h3>
              <p className="text-xs text-muted-foreground">
                @{author.handle}
              </p>
            </div>
            <Link
              href={`/${locale}/profiles/${encodeURIComponent(author.handle)}`}
              className="rounded-full border border-border bg-background px-3 py-1 text-xs font-medium text-foreground hover:bg-accent transition"
            >
              {t('author.profile')}
            </Link>
          </div>
          {author.tags && author.tags.length > 0 && (
            <div className="flex flex-wrap gap-1 pt-1">
              {author.tags.map((tag) => (
                <span
                  key={tag}
                  className="rounded-md bg-muted px-2 py-0.5 text-[10px] font-medium text-muted-foreground"
                >
                  {tag}
                </span>
              ))}
            </div>
          )}
        </div>
      </div>
    </section>
  );
}
