'use client';

import React, { useState, useEffect, useCallback, useMemo } from 'react';
import { useAdminSubmission } from '@/shared/hooks/use-admin-submission';
import type { AdminCategoryTreeNode, GqlOpts } from '../api/forum';
import {
  fetchAdminCategoryTree,
  flattenCategoryTree,
  moveAdminCategory,
  archiveAdminCategorySubtree
} from '../api/forum';
import type { ForumVisualPickerProps } from './category-visual-editor';
import { CategoryEditorDialog } from './category-editor-dialog';

interface CategoryTreeAdminProps extends ForumVisualPickerProps {
  initialCategories: AdminCategoryTreeNode[];
  gqlOpts: GqlOpts;
  currentLocale?: string;
}

export function CategoryTreeAdmin({
  initialCategories,
  gqlOpts,
  currentLocale = 'en',
  renderImagePicker,
  renderImagePreview
}: CategoryTreeAdminProps) {
  const [categories, setCategories] =
    useState<AdminCategoryTreeNode[]>(initialCategories);
  const [loading, setLoading] = useState(false);
  const [movingCategoryId, setMovingCategoryId] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [searchQuery, setSearchQuery] = useState('');
  const { mounted, pending, submitting, submit } = useAdminSubmission();

  // Dialog State
  const [isDialogOpen, setIsDialogOpen] = useState(false);
  const [selectedCategory, setSelectedCategory] =
    useState<AdminCategoryTreeNode | null>(null);
  const [targetParent, setTargetParent] =
    useState<AdminCategoryTreeNode | null>(null);

  // Reload tree from server
  const loadTree = useCallback(async () => {
    if (!mounted.current) return;
    setLoading(true);
    setError(null);
    try {
      const data = await fetchAdminCategoryTree(gqlOpts, currentLocale);
      if (!mounted.current) return;
      setCategories(data);
    } catch (err: unknown) {
      if (!mounted.current) return;
      setError(
        err instanceof Error ? err.message : 'Failed to load category tree'
      );
    } finally {
      if (mounted.current) setLoading(false);
    }
  }, [gqlOpts, currentLocale, mounted]);

  useEffect(() => {
    setCategories(initialCategories);
  }, [initialCategories]);

  // Flat list for parent selector in dialog
  const flatCategories = useMemo(
    () => flattenCategoryTree(categories),
    [categories]
  );

  const availableParents = useMemo(
    () => flatCategories.filter((category) => !category.isArchived),
    [flatCategories]
  );
  const hasActiveFilter = searchQuery.trim().length > 0;

  // Handle Move Position Up / Down among siblings
  const handleMoveSibling = async (
    category: AdminCategoryTreeNode,
    siblings: AdminCategoryTreeNode[],
    direction: 'up' | 'down'
  ) => {
    if (pending.current || movingCategoryId !== null) return;
    const currentIndex = siblings.findIndex((s) => s.id === category.id);
    if (currentIndex === -1) return;

    const targetIndex =
      direction === 'up' ? currentIndex - 1 : currentIndex + 1;
    if (targetIndex < 0 || targetIndex >= siblings.length) return;
    setMovingCategoryId(category.id);

    try {
      await submit(async () => {
        await moveAdminCategory(
          category.id,
          {
            parentId: category.parentId,
            position: targetIndex
          },
          gqlOpts
        );
        if (!mounted.current) return;
        await loadTree();
      });
    } catch (err: unknown) {
      if (mounted.current) {
        setError(
          err instanceof Error ? err.message : 'Failed to move category'
        );
      }
    } finally {
      if (mounted.current) setMovingCategoryId(null);
    }
  };

  // Handle Archive
  const handleArchive = async (category: AdminCategoryTreeNode) => {
    if (pending.current || movingCategoryId !== null) return;
    const hasChildren = flatCategories.some(
      (item) => item.parentId === category.id
    );
    const confirmMsg = hasChildren
      ? `Archive category "${category.name}" and all its subcategories?`
      : `Archive category "${category.name}"?`;

    if (!window.confirm(confirmMsg)) return;
    setMovingCategoryId(category.id);

    try {
      await submit(async () => {
        await archiveAdminCategorySubtree(category.id, gqlOpts);
        if (!mounted.current) return;
        await loadTree();
      });
    } catch (err: unknown) {
      if (mounted.current) {
        setError(
          err instanceof Error ? err.message : 'Failed to archive category'
        );
      }
    } finally {
      if (mounted.current) setMovingCategoryId(null);
    }
  };

  // Filter tree nodes recursively based on search query
  const filteredTree = useMemo(() => {
    const q = searchQuery.trim().toLowerCase();
    if (!q) return categories;

    function filterNode(
      node: AdminCategoryTreeNode
    ): AdminCategoryTreeNode | null {
      const matchesSelf =
        node.name.toLowerCase().includes(q) ||
        node.slug.toLowerCase().includes(q) ||
        (node.description?.toLowerCase().includes(q) ?? false);

      const filteredChildren = (node.children || [])
        .map(filterNode)
        .filter((child): child is AdminCategoryTreeNode => Boolean(child));

      if (matchesSelf || filteredChildren.length > 0) {
        return {
          ...node,
          children: filteredChildren
        };
      }
      return null;
    }

    return categories
      .map(filterNode)
      .filter((node): node is AdminCategoryTreeNode => Boolean(node));
  }, [categories, searchQuery]);

  // Render a recursive node and its children
  const renderCategoryNode = (
    node: AdminCategoryTreeNode,
    siblings: AdminCategoryTreeNode[],
    index: number
  ) => {
    const isFirst = index === 0;
    const isLast = index === siblings.length - 1;
    function depthPaddingClass(depth: number): string {
      switch (depth) {
        case 0:
          return 'pl-0';
        case 1:
          return 'pl-7';
        case 2:
          return 'pl-14';
        case 3:
          return 'pl-20';
        case 4:
          return 'pl-28';
        case 5:
          return 'pl-36';
        default:
          return 'pl-40';
      }
    }

    function depthConnectorLeftClass(depth: number): string {
      switch (depth) {
        case 1:
          return 'left-3';
        case 2:
          return 'left-10';
        case 3:
          return 'left-16';
        case 4:
          return 'left-24';
        case 5:
          return 'left-32';
        default:
          return 'left-36';
      }
    }

    function colorToBgClass(color?: string | null): string {
      if (!color) return 'bg-primary';
      const hex = color.trim().toLowerCase();
      switch (hex) {
        case '#3b82f6':
          return 'bg-blue-500';
        case '#10b981':
          return 'bg-emerald-500';
        case '#f59e0b':
          return 'bg-amber-500';
        case '#ef4444':
          return 'bg-red-500';
        case '#8b5cf6':
          return 'bg-violet-500';
        case '#ec4899':
          return 'bg-pink-500';
        case '#06b6d4':
          return 'bg-cyan-500';
        case '#64748b':
          return 'bg-slate-500';
        default:
          return 'bg-primary';
      }
    }

    return (
      <div key={node.id} className='group relative'>
        <div
          className={`hover:bg-muted/30 relative transition ${depthPaddingClass(node.depth)}`}
        >
          {/* Depth connector guidelines */}
          {node.depth > 0 && (
            <span
              className={`border-border/80 absolute top-1/2 -mt-2 h-4 w-3 rounded-bl-md border-b-2 border-l-2 ${depthConnectorLeftClass(node.depth)}`}
            />
          )}

          <div className='border-border bg-card flex flex-col gap-3 rounded-2xl border p-4 shadow-2xs sm:flex-row sm:items-center sm:justify-between'>
            {/* Left Info */}
            <div className='flex min-w-0 flex-1 items-start gap-3 sm:items-center'>
              {/* Color Accent Pill */}
              <span
                className={`h-9 w-2 shrink-0 rounded-full ${colorToBgClass(node.color)}`}
              />

              <div className='min-w-0 flex-1'>
                <div className='flex flex-wrap items-center gap-2'>
                  <h4 className='text-foreground truncate text-sm font-semibold'>
                    {node.icon ? `${node.icon} ` : ''}
                    {node.name}
                  </h4>
                  <span className='border-border bg-muted/40 text-muted-foreground rounded-full border px-2 py-0.5 font-mono text-[11px]'>
                    /{node.slug}
                  </span>
                  <span className='bg-muted text-muted-foreground rounded-full px-2 py-0.5 text-[10px] font-medium tracking-wider uppercase'>
                    {node.effectiveLocale}
                  </span>
                  {node.isArchived && (
                    <span className='bg-destructive/15 text-destructive rounded-full px-2 py-0.5 text-[11px] font-medium'>
                      Archived
                    </span>
                  )}
                  {node.allowsTopics ? (
                    <span className='rounded-full bg-emerald-500/10 px-2 py-0.5 text-[10px] font-medium text-emerald-600 dark:text-emerald-400'>
                      Allows Topics
                    </span>
                  ) : (
                    <span className='rounded-full bg-amber-500/10 px-2 py-0.5 text-[10px] font-medium text-amber-600 dark:text-amber-400'>
                      Container Only
                    </span>
                  )}
                  {node.moderated && (
                    <span className='rounded-full bg-purple-500/10 px-2 py-0.5 text-[10px] font-medium text-purple-600 dark:text-purple-400'>
                      Moderated
                    </span>
                  )}
                </div>

                {node.description && (
                  <p className='text-muted-foreground mt-1 line-clamp-1 text-xs'>
                    {node.description}
                  </p>
                )}
              </div>
            </div>

            {/* Metrics & Action Controls */}
            <div className='flex shrink-0 flex-wrap items-center gap-2 sm:gap-4'>
              {/* Counts */}
              <div className='text-muted-foreground flex items-center gap-2 text-xs font-medium'>
                <span>{node.topicCount} topics</span>
                <span>·</span>
                <span>{node.replyCount} replies</span>
              </div>

              {/* Position Up / Down */}
              <div className='border-border bg-background flex items-center rounded-lg border p-0.5'>
                <button
                  type='button'
                  title={
                    hasActiveFilter ? 'Clear filter to reorder' : 'Move Up'
                  }
                  disabled={
                    loading ||
                    submitting ||
                    movingCategoryId !== null ||
                    hasActiveFilter ||
                    isFirst
                  }
                  onClick={() => handleMoveSibling(node, siblings, 'up')}
                  className='text-muted-foreground hover:bg-muted rounded px-1.5 py-0.5 text-xs transition disabled:opacity-30'
                >
                  ▲
                </button>
                <button
                  type='button'
                  title={
                    hasActiveFilter ? 'Clear filter to reorder' : 'Move Down'
                  }
                  disabled={
                    loading ||
                    submitting ||
                    movingCategoryId !== null ||
                    hasActiveFilter ||
                    isLast
                  }
                  onClick={() => handleMoveSibling(node, siblings, 'down')}
                  className='text-muted-foreground hover:bg-muted rounded px-1.5 py-0.5 text-xs transition disabled:opacity-30'
                >
                  ▼
                </button>
              </div>

              {/* Action Buttons */}
              {!node.isArchived && (
                <button
                  type='button'
                  disabled={loading || submitting || movingCategoryId !== null}
                  onClick={() => {
                    setSelectedCategory(null);
                    setTargetParent(node);
                    setIsDialogOpen(true);
                  }}
                  className='border-border bg-background text-foreground hover:border-primary hover:bg-muted rounded-lg border px-2.5 py-1 text-xs font-medium transition'
                >
                  + Subcategory
                </button>
              )}
              <button
                type='button'
                disabled={loading || submitting || movingCategoryId !== null}
                onClick={() => {
                  setSelectedCategory(node);
                  setTargetParent(null);
                  setIsDialogOpen(true);
                }}
                className='border-border bg-background text-foreground hover:border-primary hover:bg-muted rounded-lg border px-2.5 py-1 text-xs font-medium transition'
              >
                Edit
              </button>
              {!node.isArchived && (
                <button
                  type='button'
                  onClick={() => handleArchive(node)}
                  disabled={loading || submitting || movingCategoryId !== null}
                  className='border-destructive/30 bg-destructive/5 text-destructive hover:bg-destructive/15 rounded-lg border px-2.5 py-1 text-xs font-medium transition'
                >
                  Archive
                </button>
              )}
            </div>
          </div>
        </div>

        {/* Recursive Children */}
        {node.children && node.children.length > 0 && (
          <div className='mt-2 space-y-2'>
            {node.children.map((child, idx) =>
              renderCategoryNode(child, node.children, idx)
            )}
          </div>
        )}
      </div>
    );
  };

  return (
    <div className='space-y-6'>
      {/* Top Action Bar */}
      <div className='border-border bg-card flex flex-col gap-4 rounded-2xl border p-4 shadow-sm sm:flex-row sm:items-center sm:justify-between'>
        <div className='flex flex-wrap items-center gap-3'>
          <button
            type='button'
            onClick={() => {
              setSelectedCategory(null);
              setTargetParent(null);
              setIsDialogOpen(true);
            }}
            disabled={loading || submitting || movingCategoryId !== null}
            className='bg-primary text-primary-foreground rounded-full px-4 py-2 text-xs font-medium shadow-xs transition hover:opacity-95'
          >
            + New Category
          </button>
          <button
            type='button'
            onClick={loadTree}
            disabled={loading || submitting || movingCategoryId !== null}
            className='border-border text-foreground hover:bg-muted rounded-full border px-3.5 py-2 text-xs font-medium transition disabled:opacity-50'
          >
            {loading ? 'Refreshing…' : '↻ Refresh'}
          </button>
          <span className='text-muted-foreground text-xs'>
            {flatCategories.length} categories total
          </span>
        </div>

        {/* Search / Filter */}
        <div className='relative max-w-sm min-w-64'>
          <input
            type='search'
            placeholder='Filter categories by name or slug…'
            value={searchQuery}
            onChange={(e) => setSearchQuery(e.target.value)}
            className='border-border bg-background focus:border-primary w-full rounded-xl border px-3.5 py-1.5 text-xs transition outline-none'
          />
        </div>
      </div>

      {error && (
        <div className='border-destructive/30 bg-destructive/10 text-destructive rounded-xl border px-4 py-3 text-xs'>
          {error}
        </div>
      )}

      {/* Categories Tree List */}
      {filteredTree.length === 0 ? (
        <div className='border-border rounded-[1.75rem] border border-dashed p-12 text-center'>
          <p className='text-foreground text-sm font-semibold'>
            {searchQuery
              ? 'No categories matched your filter'
              : 'No categories created yet'}
          </p>
          <p className='text-muted-foreground mt-1 text-xs'>
            {searchQuery
              ? 'Try clearing the search query to see all categories.'
              : 'Click "+ New Category" above to establish your forum hierarchy.'}
          </p>
        </div>
      ) : (
        <div className='space-y-3'>
          {filteredTree.map((root, idx) =>
            renderCategoryNode(root, filteredTree, idx)
          )}
        </div>
      )}

      {/* Editor Modal */}
      <CategoryEditorDialog
        isOpen={isDialogOpen}
        onClose={() => setIsDialogOpen(false)}
        onSaved={loadTree}
        initialCategory={selectedCategory}
        parentCategory={targetParent}
        availableParents={availableParents}
        currentLocale={currentLocale}
        gqlOpts={gqlOpts}
        renderImagePicker={renderImagePicker}
        renderImagePreview={renderImagePreview}
      />
    </div>
  );
}
