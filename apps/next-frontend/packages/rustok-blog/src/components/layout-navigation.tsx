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
import type { BlogArticleLayout, BlogListingLayout } from '../utils/layout';

export async function LayoutNavigation<T extends BlogArticleLayout | BlogListingLayout>({
  options,
  current,
  href,
}: {
  options: readonly T[];
  current: T;
  href: (layout: T) => string;
}) {
  const t = await getTranslations('Blog');
  const labels = {
    grid: t('layout.grid'),
    compact: t('layout.compact'),
    'sidebar-left': t('layout.sidebar.left'),
    'sidebar-right': t('layout.sidebar.right'),
    article: t('layout.article'),
    feature: t('layout.feature'),
    sidebar: t('layout.sidebar'),
  };
  return (
    <nav aria-label={t('layout.label')} className="flex flex-wrap gap-2">
      {options.map((option) => (
        <Link
          key={option}
          href={href(option)}
          aria-current={option === current ? 'true' : undefined}
          className={option === current
            ? 'rounded-full bg-primary px-3 py-1 text-xs font-medium text-primary-foreground'
            : 'rounded-full border border-border px-3 py-1 text-xs font-medium hover:bg-muted'}
        >
          {labels[option]}
        </Link>
      ))}
    </nav>
  );
}
