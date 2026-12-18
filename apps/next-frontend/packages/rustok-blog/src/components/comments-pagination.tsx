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
import { ChevronLeft, ChevronRight } from 'lucide-react';
import { blogLayoutHref } from '../utils/layout';
import { commentsPageNavigation } from '../utils/comments-pagination';

export async function CommentsPagination({
  currentPage,
  totalItems,
  pageSize = 20,
  baseUrl,
  locale = 'en',
  layout,
}: {
  currentPage: number;
  totalItems: number;
  pageSize?: number;
  baseUrl: string;
  locale?: string;
  layout?: string;
}): Promise<React.JSX.Element | null> {
  const t = await getTranslations('Blog');
  const { page, totalPages, previousPage, nextPage } = commentsPageNavigation(currentPage, totalItems, pageSize);
  if (previousPage === null && nextPage === null) {
    return null;
  }

  function makeUrl(page: number): string {
    return blogLayoutHref(baseUrl, { layout, commentsPage: page > 1 ? page : undefined }) + "#comments";
  }

  return (
    <nav
      aria-label={t('pagination.comments')}
      className="flex items-center justify-between border-t border-border pt-4 text-xs"
    >
      <div>
        {previousPage !== null ? (
          <Link
            href={makeUrl(previousPage)}
            className="inline-flex items-center gap-1 rounded-lg border border-border px-3 py-1.5 font-medium text-foreground hover:bg-muted transition"
          >
            <ChevronLeft className="h-3.5 w-3.5" />
            <span>{t('pagination.previous')}</span>
          </Link>
        ) : (
          <span className="inline-flex items-center gap-1 rounded-lg border border-border/40 px-3 py-1.5 font-medium text-muted-foreground/50 cursor-not-allowed">
            <ChevronLeft className="h-3.5 w-3.5" />
            <span>{t('pagination.previous')}</span>
          </span>
        )}
      </div>

      <div className="text-muted-foreground font-medium">
        {t('pagination.position', { currentPage: page, totalPages: totalPages })}
      </div>

      <div>
        {nextPage !== null ? (
          <Link
            href={makeUrl(nextPage)}
            className="inline-flex items-center gap-1 rounded-lg border border-border px-3 py-1.5 font-medium text-foreground hover:bg-muted transition"
          >
            <span>{t('pagination.next')}</span>
            <ChevronRight className="h-3.5 w-3.5" />
          </Link>
        ) : (
          <span className="inline-flex items-center gap-1 rounded-lg border border-border/40 px-3 py-1.5 font-medium text-muted-foreground/50 cursor-not-allowed">
            <span>{t('pagination.next')}</span>
            <ChevronRight className="h-3.5 w-3.5" />
          </span>
        )}
      </div>
    </nav>
  );
}
