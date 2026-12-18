/*
 * Copyright (c) 2026 RusTokRs.
 *
 * This file is part of RusTok.
 * Licensed under the Business Source License 1.1 with RusTok Additional Use Grant.
 * See the LICENSE file in the project root for full license terms.
 *
 * You may not remove or alter this copyright notice or license header.
 */

import React from 'react';
import Link from '@/shared/locale/shopper-navigation';
import type { BlogPostAuthorProfile } from '../api/posts';

export function getAuthorInitials(name: string, handle: string): string {
  const parts = name.trim().split(/\s+/).filter(Boolean);
  const initials = parts
    .slice(0, 2)
    .map((p) => p[0])
    .join('')
    .toUpperCase();
  if (initials) return initials;
  return handle ? handle[0].toUpperCase() : '?';
}

export function AuthorMiniBadge({
  author,
  locale = 'en',
}: {
  author: BlogPostAuthorProfile;
  locale?: string;
}): React.JSX.Element {
  const initials = getAuthorInitials(author.displayName, author.handle);

  return (
    <Link
      href={`/${locale}/profiles/${encodeURIComponent(author.handle)}`}
      className="inline-flex items-center gap-2 group transition-opacity hover:opacity-85"
    >
      <div className="flex h-6 w-6 shrink-0 items-center justify-center rounded-full bg-primary/10 text-primary text-[11px] font-bold ring-1 ring-border group-hover:ring-primary/40">
        {initials}
      </div>
      <span className="text-xs font-medium text-foreground group-hover:text-primary transition-colors">
        {author.displayName}
      </span>
    </Link>
  );
}
