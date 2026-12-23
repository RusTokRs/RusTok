'use client';

/*
 * Copyright (c) 2026 RusTokRs.
 *
 * This file is part of RusTok.
 * Licensed under the Business Source License 1.1 with RusTok Additional Use Grant.
 * See the LICENSE file in the project root for full license terms.
 *
 * You may not remove or alter this copyright notice or license header.
 */

import React, { useEffect, useRef, useState } from 'react';
import { AlignLeft } from 'lucide-react';
import { tocScrollDelta } from './table-of-contents-scroll';

export interface TocItem {
  id: string;
  text: string;
  level: number;
}

const DEFAULT_LEVELS = ['h2', 'h3'] as const;

export interface TableOfContentsProps {
  /** Explicit sections for surfaces whose navigation targets are not HTML headings. */
  items?: readonly TocItem[];
  /** Optional owner-controlled active section (for example, the forum timeline). */
  activeItemId?: string;
  /** Collapse the list below the large breakpoint; keep desktop navigation visible. */
  collapseOnMobile?: boolean;
  /**
   * CSS selector for the content container containing headings.
   * Defaults to targeting rich text containers and standard content ids
   * across blog, forum, product description, and documentation.
   */
  contentSelector?: string;
  /**
   * Current locale ('ru', 'en', etc.) used for default labels.
   */
  locale?: string;
  /**
   * Minimum number of headings required to render the table of contents.
   * If fewer headings are detected, the component returns null.
   * Defaults to 2.
   */
  minHeadings?: number;
  /**
   * Heading tag levels to include in the table of contents.
   * Defaults to ['h2', 'h3'].
   */
  levels?: readonly ('h2' | 'h3' | 'h4')[];
  /**
   * Whether to apply sticky positioning.
   * Defaults to true.
   */
  sticky?: boolean;
  /**
   * Custom title override for the table of contents.
   * If omitted, localized string is used based on `locale`.
   */
  title?: string;
  /**
   * Optional custom CSS class name for the root nav element.
   */
  className?: string;
}

function generateSlug(text: string, index: number): string {
  const clean = text
    .toLowerCase()
    .replace(/[^\p{L}\p{N}]+/gu, '-')
    .replace(/^-+|-+$/g, '');
  return clean ? clean : `section-${index + 1}`;
}

/**
 * Universal, accessible Table of Contents component.
 *
 * Canonical shared component for long-form content across RusToK storefront:
 * - Blog articles (`/blog/[slug]`)
 * - Forum topics and threads (`/forum/[slug]`)
 * - Long product descriptions (`/products/[slug]`)
 * - Documentation and knowledge base pages
 *
 * Automatically inspects rich-text and article containers, attaches deterministic
 * anchors if missing, tracks the active section via IntersectionObserver, and provides
 * smooth scrolling with hash persistence.
 */
export function TableOfContents({
  items,
  activeItemId,
  collapseOnMobile = false,
  contentSelector = '[data-richtext], #article-body, #product-description, #forum-post, main article',
  locale = 'en',
  minHeadings = 2,
  levels = DEFAULT_LEVELS,
  sticky = true,
  title,
  className = '',
}: TableOfContentsProps): React.JSX.Element | null {
  const [scannedHeadings, setScannedHeadings] = useState<TocItem[]>([]);
  const headings = items ?? scannedHeadings;
  const [observedId, setObservedId] = useState<string>('');
  const activeId = activeItemId ?? observedId;
  const listRef = useRef<HTMLUListElement>(null);
  const [mobileOpen, setMobileOpen] = useState(false);

  useEffect(() => {
    if (items) return;
    // Try to find the container matching contentSelector
    const selectors = contentSelector.split(',').map((s) => s.trim());
    let container: Element | null = null;
    for (const sel of selectors) {
      const match = document.querySelector(sel);
      if (match) {
        container = match;
        break;
      }
    }

    if (!container) {
      setScannedHeadings([]);
      return;
    }

    const queryTags = levels.join(', ');
    const elements = container.querySelectorAll<HTMLHeadingElement>(queryTags);
    const itemsFound: TocItem[] = [];

    elements.forEach((el, index) => {
      const text = el.textContent?.trim() || '';
      if (!text) return;

      let id = el.id;
      if (!id) {
        id = generateSlug(text, index);
        // Ensure uniqueness if same heading text repeats
        if (itemsFound.some((item) => item.id === id)) {
          id = `${id}-${index + 1}`;
        }
        el.id = id;
      }

      const tagName = el.tagName.toLowerCase();
      const level = tagName === 'h4' ? 4 : tagName === 'h3' ? 3 : 2;
      itemsFound.push({ id, text, level });
    });

    setScannedHeadings(itemsFound);
  }, [contentSelector, levels, items]);

  useEffect(() => {
    if (activeItemId !== undefined || headings.length < minHeadings || typeof IntersectionObserver === 'undefined') return;

    // IntersectionObserver to dynamically highlight current heading
    const observer = new IntersectionObserver(
      (entries) => {
        entries.forEach((entry) => {
          if (entry.isIntersecting) {
            setObservedId(entry.target.id);
          }
        });
      },
      {
        rootMargin: '0px 0px -70% 0px',
        threshold: 0.1,
      }
    );

    for (const { id } of headings) {
      const target = document.getElementById(id);
      if (target) observer.observe(target);
    }

    return () => {
      observer.disconnect();
    };
  }, [headings, minHeadings, activeItemId]);

  useEffect(() => {
    // Only the controlled reader rail follows the current position. Moving
    // the list itself must never scroll the page or steal keyboard focus.
    if (activeItemId === undefined || headings.length < minHeadings) return;
    const list = listRef.current;
    if (!list) return;
    const revealCurrent = () => {
      const item = list.querySelector<HTMLAnchorElement>(':scope > li > a[aria-current="location"]');
      if (!item || list.clientHeight === 0 || list.scrollHeight <= list.clientHeight) return;
      const top = list.getBoundingClientRect().top + list.clientTop;
      const rect = item.getBoundingClientRect();
      const delta = tocScrollDelta(top, top + list.clientHeight, rect.top, rect.bottom);
      if (delta !== 0) list.scrollTop += delta;
    };
    revealCurrent();
    // Reopening on mobile or crossing the breakpoint makes the list measurable again.
    if (typeof ResizeObserver === 'undefined') return;
    const resize = new ResizeObserver(revealCurrent);
    resize.observe(list);
    return () => resize.disconnect();
  }, [activeItemId, headings.length, minHeadings, mobileOpen]);

  if (headings.length < minHeadings) {
    return null;
  }

  const effectiveTitle =
    title ?? (locale === 'ru' ? 'Содержание' : 'Table of Contents');

  const handleClick = (e: React.MouseEvent<HTMLAnchorElement>, id: string) => {
    e.preventDefault();
    const target = document.getElementById(id);
    if (target) {
      const reducedMotion = window.matchMedia('(prefers-reduced-motion: reduce)').matches;
      target.scrollIntoView({ behavior: reducedMotion ? 'instant' : 'smooth', block: 'start' });
      if (target.hasAttribute('tabindex')) target.focus({ preventScroll: true });
      if (activeItemId === undefined) setObservedId(id);
      const hash = `#${encodeURIComponent(id)}`;
      if (window.location.hash !== hash) window.history.pushState(null, '', hash);
    }
  };

  const stickyClasses = sticky ? 'sticky top-24' : '';

  return (
    <nav
      aria-label={effectiveTitle}
      className={`${stickyClasses} rounded-2xl border border-border bg-card p-5 shadow-sm space-y-3 ${className}`.trim()}
    >
      {collapseOnMobile && (
        <button type="button" aria-expanded={mobileOpen}
          onClick={() => setMobileOpen((open) => !open)}
          className="flex w-full min-w-0 items-center justify-between gap-2 text-start text-xs font-semibold uppercase tracking-wider text-muted-foreground lg:hidden">
          <span>{effectiveTitle}</span>
          <span aria-hidden="true" className="text-base leading-none">{mobileOpen ? '−' : '+'}</span>
        </button>
      )}
      <div className={`${collapseOnMobile ? 'hidden lg:flex' : 'flex'} items-center gap-2 text-xs font-semibold uppercase tracking-wider text-muted-foreground border-b border-border pb-3`}>
        <AlignLeft className="h-4 w-4 text-primary" />
        <span>{effectiveTitle}</span>
      </div>
      <ul
        ref={listRef}
        role="list"
        className={`space-y-1.5 text-sm max-h-[calc(100vh-12rem)] overflow-y-auto pr-1 ${collapseOnMobile && !mobileOpen ? "hidden lg:block" : ""}`}
      >
        {headings.map((item) => {
          const isActive = activeId === item.id;
          const paddingClass =
            item.level === 4 ? 'pl-6' : item.level === 3 ? 'pl-3' : '';

          return (
            <li key={item.id} className={paddingClass}>
              <a
                href={`#${encodeURIComponent(item.id)}`}
                onClick={(e) => handleClick(e, item.id)}
                aria-current={isActive ? 'location' : undefined}
                className={`block py-1 text-xs transition-colors rounded-md px-2 ${
                  isActive
                    ? 'bg-primary/10 font-semibold text-primary border-l-2 border-primary'
                    : 'text-muted-foreground hover:bg-muted hover:text-foreground'
                }`}
              >
                {item.text}
              </a>
            </li>
          );
        })}
      </ul>
    </nav>
  );
}

export default TableOfContents;
