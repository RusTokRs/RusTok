/*
 * Copyright (c) 2026 RusTokRs.
 *
 * This file is part of RusTok.
 * Licensed under the Business Source License 1.1 with RusTok Additional Use Grant.
 * See the LICENSE file in the project root for full license terms.
 *
 * You may not remove or alter this copyright notice or license header.
 */

import test from 'node:test';
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { stripTypeScriptTypes } from 'node:module';
import { compileFunction } from 'node:vm';
import { canonicalizeLocale } from '@rustok/next-fluent/utils';
import { emptyRichTextDocument } from '../../../../../packages/richtext/src/document.ts';

// Helper to load TS modules cleanly
function loadTsModule(relativePath, extraImports = {}) {
  const source = readFileSync(new URL(relativePath, import.meta.url), 'utf8');
  const clean = stripTypeScriptTypes(
    source
      .replace(/import\s+[^;]+from\s+['"][^'"]+['"];?/g, '')
      .replaceAll('export ', '')
  );
  const exports = {};
  const argNames = ['exports', ...Object.keys(extraImports)];
  const argVals = [exports, ...Object.values(extraImports)];
  compileFunction(
    `${clean}\nObject.assign(exports, { ${extractExportNames(source).join(', ')} });`,
    argNames
  )(...argVals);
  return exports;
}

function extractExportNames(src) {
  const names = [];
  const matches = src.matchAll(
    /export\s+(?:async\s+)?(?:function|const|let|var)\s+([a-zA-Z0-9_]+)/g
  );
  for (const m of matches) {
    names.push(m[1]);
  }
  return names;
}

// Load core modules
const identity = loadTsModule('./core/identity.ts');
const topicFork = loadTsModule('./core/topic-fork.ts', identity);
const topicMerge = loadTsModule('./core/topic-merge.ts', identity);
const topicSlugRename = loadTsModule('./core/topic-slug-rename.ts', identity);
const topicReplyRange = loadTsModule('./core/topic-reply-range.ts', identity);
const topicSplit = loadTsModule('./core/topic-split.ts', identity);
const topicMove = loadTsModule('./core/topic-move.ts', identity);

let topicPageQueue = [];
const forumApiRequests = [];
const forumApi = loadTsModule('./api/forum.ts', {
  graphqlRequest: async (...args) => {
    forumApiRequests.push(args);
    const page = topicPageQueue.shift();
    if (page instanceof Error) throw page;
    return page;
  }
});

// Load nav.ts
const navSource = readFileSync(new URL('./nav.ts', import.meta.url), 'utf8');
const cleanNavSource = stripTypeScriptTypes(
  navSource
    .replace("import type { NavItem } from '@/shared/types';", '')
    .replaceAll('export ', '')
);
const navModule = {};
compileFunction(`${cleanNavSource}\nnavModule.forumNav = forumNav;`, [
  'navModule'
])(navModule);
const { forumNav } = navModule;

const categoryTreeAdminSource = readFileSync(
  new URL('./components/category-tree-admin.tsx', import.meta.url),
  'utf8'
);
const categoryEditorDialogSource = readFileSync(
  new URL('./components/category-editor-dialog.tsx', import.meta.url),
  'utf8'
);
const topicMoveComponentSource = readFileSync(
  new URL('./components/forum-topic-move.tsx', import.meta.url),
  'utf8'
);
const topicOperationSource = readFileSync(
  new URL('./pages/topic-operation.tsx', import.meta.url),
  'utf8'
);
const topicEditorSource = readFileSync(
  new URL('./components/forum-topic-editor.tsx', import.meta.url),
  'utf8'
);
const replyEditorSource = readFileSync(
  new URL('./components/forum-reply-editor.tsx', import.meta.url),
  'utf8'
);
const overviewSource = readFileSync(
  new URL('./pages/overview.tsx', import.meta.url),
  'utf8'
);
const forumApiSource = readFileSync(
  new URL('./api/forum.ts', import.meta.url),
  'utf8'
);
const topicComposerSource = readFileSync(
  new URL('./pages/topic-composer.tsx', import.meta.url),
  'utf8'
);
const replyComposerSource = readFileSync(
  new URL('./pages/reply-composer.tsx', import.meta.url),
  'utf8'
);
const categoriesPageSource = readFileSync(
  new URL('./pages/categories.tsx', import.meta.url),
  'utf8'
);

test('category administration archives with manage permission and excludes archived parents', () => {
  assert.ok(categoryTreeAdminSource.includes('archiveAdminCategorySubtree'));
  assert.ok(!categoryTreeAdminSource.includes('deleteAdminCategory'));
  assert.ok(categoryTreeAdminSource.includes('!category.isArchived'));
  assert.ok(categoryTreeAdminSource.includes('!node.isArchived'));
  assert.ok(
    categoryTreeAdminSource.includes(
      'flatCategories.some((item) => item.parentId === category.id)'
    )
  );
  assert.ok(categoryTreeAdminSource.includes('hasActiveFilter || isFirst'));
  assert.ok(categoryTreeAdminSource.includes('hasActiveFilter || isLast'));
  assert.ok(categoryTreeAdminSource.includes('movingCategoryId !== null'));
  assert.ok(categoryTreeAdminSource.includes('pending.current'));
  assert.ok(categoryTreeAdminSource.includes('mounted.current'));
  assert.ok(
    categoryTreeAdminSource.includes(
      'finally {\n      if (mounted.current) setMovingCategoryId(null);'
    )
  );
  assert.ok(categoryEditorDialogSource.includes('submission.pending.current'));
  assert.ok(categoryEditorDialogSource.includes('submission.mounted.current'));
  assert.ok(categoryEditorDialogSource.includes('gqlOpts.expectedSessionId'));
  assert.ok(
    categoryEditorDialogSource.includes('disabled={submission.submitting}')
  );
});

test('forumNav specifies correct plugin group and 9 sub-routes', () => {
  assert.equal(forumNav.title, 'Forum');
  assert.equal(forumNav.url, '/dashboard/forum');
  assert.equal(forumNav.group, 'modulePlugins');
  assert.equal(forumNav.moduleSlug, 'forum');
  assert.equal(forumNav.items.length, 9);

  const subroutes = forumNav.items.map((i) => ({
    title: i.title,
    url: i.url,
    permission: i.access?.permission
  }));

  assert.deepEqual(subroutes, [
    {
      title: 'Categories',
      url: '/dashboard/forum/categories',
      permission: 'forum_categories:manage'
    },
    {
      title: 'Topic Composer',
      url: '/dashboard/forum/topic',
      permission: undefined
    },
    {
      title: 'Reply Composer',
      url: '/dashboard/forum/reply',
      permission: undefined
    },
    {
      title: 'Move Topic',
      url: '/dashboard/forum/move',
      permission: 'forum_topics:manage'
    },
    {
      title: 'Rename Topic Route',
      url: '/dashboard/forum/rename-slug',
      permission: 'forum_topics:update'
    },
    {
      title: 'Merge Topics',
      url: '/dashboard/forum/merge',
      permission: 'forum_topics:manage'
    },
    {
      title: 'Fork Reply Branch',
      url: '/dashboard/forum/fork',
      permission: 'forum_topics:manage'
    },
    {
      title: 'Move Reply Range',
      url: '/dashboard/forum/reply-range',
      permission: 'forum_topics:manage'
    },
    {
      title: 'Split Topic',
      url: '/dashboard/forum/split',
      permission: 'forum_topics:manage'
    }
  ]);
});

test('buildForumTopicMoveCommand validates topic, destination and reason', () => {
  const topicId = '123e4567-e89b-12d3-a456-426614174101';
  const sourceCategoryId = '123e4567-e89b-12d3-a456-426614174102';
  const targetCategoryId = '123e4567-e89b-12d3-a456-426614174103';
  const operationId = '123e4567-e89b-12d3-a456-426614174104';
  const topic = { id: topicId, categoryId: sourceCategoryId };
  const targetCategory = { id: targetCategoryId };

  const command = topicMove.buildForumTopicMoveCommand({
    operationId,
    topic,
    targetCategory,
    reason: 'Move to the correct section'
  });
  assert.deepEqual(command, {
    operationId,
    topicId,
    targetCategoryId,
    reason: 'Move to the correct section'
  });

  assert.throws(
    () =>
      topicMove.buildForumTopicMoveCommand({
        operationId,
        topic,
        targetCategory: { id: sourceCategoryId },
        reason: 'Move'
      }),
    /already belongs/
  );
  assert.throws(
    () =>
      topicMove.buildForumTopicMoveCommand({
        operationId,
        topic,
        targetCategory,
        reason: '   '
      }),
    /Move reason is required/
  );
});

test('listForumTopics follows every cursor and forwards the expected session fence', async () => {
  const tenantId = '123e4567-e89b-12d3-a456-426614174111';
  const sessionId = '123e4567-e89b-12d3-a456-426614174112';
  const options = {
    tenantId,
    tenantSlug: 'forum-tenant',
    expectedSessionId: sessionId
  };
  const topic = (id) => ({ id, title: 'Topic ' + id });
  topicPageQueue = [
    { forumTopics: { items: [topic('topic-a')], nextCursor: 'cursor-a' } },
    { forumTopics: { items: [topic('topic-b')], nextCursor: null } }
  ];
  forumApiRequests.length = 0;

  const topics = await forumApi.listForumTopics(options);
  assert.deepEqual(
    topics.map((item) => item.id),
    ['topic-a', 'topic-b']
  );
  assert.equal(forumApiRequests.length, 2);
  for (const [
    ,
    variables,
    token,
    tenantSlug,
    requestOptions
  ] of forumApiRequests) {
    assert.equal(variables.tenantId, tenantId);
    assert.equal(token, undefined);
    assert.equal(tenantSlug, 'forum-tenant');
    assert.equal(requestOptions.expectedSessionId, sessionId);
  }
});

test('listForumTopics fails closed on duplicate items, cursor loops and owner-limit overflow', async () => {
  const options = {
    tenantId: '123e4567-e89b-12d3-a456-426614174121',
    tenantSlug: 'forum-tenant',
    expectedSessionId: '123e4567-e89b-12d3-a456-426614174122'
  };
  const topic = (id) => ({ id, title: 'Topic ' + id });

  topicPageQueue = [
    { forumTopics: { items: [topic('duplicate')], nextCursor: 'cursor-a' } },
    { forumTopics: { items: [topic('duplicate')], nextCursor: null } }
  ];
  await assert.rejects(forumApi.listForumTopics(options), /duplicate topic/);

  topicPageQueue = [
    { forumTopics: { items: [topic('one')], nextCursor: 'cursor-a' } },
    { forumTopics: { items: [topic('two')], nextCursor: 'cursor-a' } }
  ];
  await assert.rejects(forumApi.listForumTopics(options), /did not advance/);

  topicPageQueue = Array.from({ length: 51 }, (_, pageIndex) => ({
    forumTopics: {
      items: Array.from(
        { length: pageIndex === 50 ? 1 : 100 },
        (_, itemIndex) => topic('topic-' + pageIndex + '-' + itemIndex)
      ),
      nextCursor: pageIndex === 50 ? null : 'cursor-' + pageIndex
    }
  }));
  await assert.rejects(forumApi.listForumTopics(options), /owner limit/);
});

test('moveForumTopic forwards the idempotency command and expected session', async () => {
  const tenantId = '123e4567-e89b-12d3-a456-426614174131';
  const sessionId = '123e4567-e89b-12d3-a456-426614174132';
  const operationId = '123e4567-e89b-12d3-a456-426614174133';
  const topicId = '123e4567-e89b-12d3-a456-426614174134';
  const targetCategoryId = '123e4567-e89b-12d3-a456-426614174135';
  const command = {
    operationId,
    topicId,
    targetCategoryId,
    reason: 'Move to the correct category'
  };
  const receipt = {
    operationId,
    eventId: '123e4567-e89b-12d3-a456-426614174136',
    topicId,
    sourceCategoryId: '123e4567-e89b-12d3-a456-426614174137',
    targetCategoryId,
    actorId: '123e4567-e89b-12d3-a456-426614174138',
    reason: command.reason,
    publishedReplyCount: 7,
    movedAt: '2026-12-14T08:00:00Z'
  };
  topicPageQueue = [{ moveForumTopic: receipt }];
  forumApiRequests.length = 0;

  const result = await forumApi.moveForumTopic(command, {
    tenantId,
    tenantSlug: 'forum-tenant',
    expectedSessionId: sessionId
  });
  assert.deepEqual(result, receipt);
  assert.equal(forumApiRequests.length, 1);
  const [query, variables, token, tenantSlug, requestOptions] =
    forumApiRequests[0];
  assert.match(query, /moveForumTopic/);
  assert.equal(variables.tenantId, tenantId);
  assert.equal(variables.topicId, topicId);
  assert.deepEqual(variables.input, {
    operationId,
    targetCategoryId,
    reason: command.reason
  });
  assert.equal(token, undefined);
  assert.equal(tenantSlug, 'forum-tenant');
  assert.equal(requestOptions.expectedSessionId, sessionId);
});

test('forum admin editors fence asynchronous completions to their mounted session', () => {
  const mutationComponents = [
    'forum-topic-move.tsx',
    'forum-topic-merge.tsx',
    'forum-topic-fork.tsx',
    'forum-topic-split.tsx',
    'forum-topic-reply-range.tsx',
    'forum-topic-slug-rename.tsx'
  ];
  for (const name of mutationComponents) {
    const source = readFileSync(
      new URL('./components/' + name, import.meta.url),
      'utf8'
    );
    assert.ok(
      source.includes('useAdminSubmission'),
      name + ' must serialize submissions'
    );
    assert.ok(
      source.includes('submission.pending.current'),
      name + ' must reject duplicate submits'
    );
    assert.ok(
      source.includes('submission.mounted.current'),
      name + ' must ignore stale completions'
    );
    assert.ok(
      source.includes('disabled={submission.submitting}'),
      name + ' must freeze its form while pending'
    );
  }
  assert.ok(topicEditorSource.includes('mountedRef.current'));
  assert.ok(replyEditorSource.includes('mountedRef.current'));
  assert.ok(topicOperationSource.includes('key={scope?.key}'));
  assert.ok(topicOperationSource.includes('listForumCategories'));
  assert.ok(
    topicComposerSource.includes(
      'key={JSON.stringify([scope?.key, selectedTopic?.id])}'
    )
  );
  assert.ok(
    replyComposerSource.includes(
      'key={JSON.stringify([scope?.key, selectedTopic.id])}'
    )
  );
  assert.ok(
    categoriesPageSource.includes('CategoryTreeAdmin key={scope?.key}')
  );
  assert.ok(
    topicMoveComponentSource.includes(
      "Pick<GqlOpts, 'tenantId' | 'tenantSlug' | 'expectedSessionId'>"
    )
  );
  assert.ok(
    forumApiSource.includes('expectedSessionId: opts.expectedSessionId')
  );
  assert.ok(overviewSource.includes("href: '/dashboard/forum/move'"));
});

test('identity module generates and validates RFC-compliant UUIDs', () => {
  const uuid = identity.newForumUuid();
  assert.equal(identity.isForumUuid(uuid), true);
  assert.equal(identity.isForumUuid('invalid-uuid-string'), false);
  assert.equal(identity.isForumUuid(''), false);
  assert.equal(
    identity.isForumUuid('123e4567-e89b-12d3-a456-426614174000'),
    true
  );
});

test('buildForumTopicForkCommand enforces identity, existence, and disallows self-fork', () => {
  const sourceTopicId = '123e4567-e89b-12d3-a456-426614174001';
  const targetTopicId = '123e4567-e89b-12d3-a456-426614174002';
  const rootReplyId = '123e4567-e89b-12d3-a456-426614174003';
  const operationId = '123e4567-e89b-12d3-a456-426614174004';

  const validReplies = {
    total: 1,
    items: [
      {
        id: rootReplyId,
        contentPreview: 'Starting reply',
        status: 'published',
        createdAt: '2026-10-31T00:00:00Z'
      }
    ]
  };

  // Self-fork disallowance
  assert.throws(
    () =>
      topicFork.buildForumTopicForkCommand({
        identity: { operationId, targetTopicId: sourceTopicId },
        sourceTopicId,
        replies: validReplies,
        rootReplyId,
        locale: 'en',
        title: 'New Topic',
        slug: 'new-topic',
        reason: 'Reasonable fork'
      }),
    /The new topic identity must differ from the source topic\./
  );

  // Success case
  const command = topicFork.buildForumTopicForkCommand({
    identity: { operationId, targetTopicId },
    sourceTopicId,
    replies: validReplies,
    rootReplyId,
    locale: 'en',
    title: 'New Forked Topic',
    slug: 'new-forked-topic',
    reason: 'Thread diverged'
  });

  assert.equal(command.sourceTopicId, sourceTopicId);
  assert.equal(command.targetTopicId, targetTopicId);
  assert.equal(command.rootReplyId, rootReplyId);
  assert.equal(command.title, 'New Forked Topic');
  assert.equal(command.slug, 'new-forked-topic');
  assert.equal(command.reason, 'Thread diverged');
});

test('buildForumTopicMergeCommand rejects self-merge and empty reasons', () => {
  const sourceTopicId = '123e4567-e89b-12d3-a456-426614174011';
  const targetTopicId = '123e4567-e89b-12d3-a456-426614174012';
  const operationId = '123e4567-e89b-12d3-a456-426614174013';

  const sourceCandidate = { id: sourceTopicId, title: 'Source Topic' };
  const targetCandidate = { id: targetTopicId, title: 'Target Topic' };

  assert.throws(
    () =>
      topicMerge.buildForumTopicMergeCommand({
        operationId,
        source: sourceCandidate,
        target: sourceCandidate,
        reason: 'Merge duplicates'
      }),
    /Source and retained target topics must be different\./
  );

  assert.throws(
    () =>
      topicMerge.buildForumTopicMergeCommand({
        operationId,
        source: sourceCandidate,
        target: targetCandidate,
        reason: '   '
      }),
    /Merge reason is required\./
  );

  const command = topicMerge.buildForumTopicMergeCommand({
    operationId,
    source: sourceCandidate,
    target: targetCandidate,
    reason: 'Duplicate discussion'
  });
  assert.equal(command.sourceTopicId, sourceTopicId);
  assert.equal(command.targetTopicId, targetTopicId);
  assert.equal(command.reason, 'Duplicate discussion');
});

test('buildForumTopicSlugRenameCommand normalizes and validates slugs', () => {
  const topicId = '123e4567-e89b-12d3-a456-426614174021';
  const candidate = {
    id: topicId,
    locale: 'en',
    slug: 'old-slug',
    title: 'Topic Title'
  };

  assert.throws(
    () =>
      topicSlugRename.buildForumTopicSlugRenameCommand({
        candidate,
        slug: '   '
      }),
    /New topic slug is required\./
  );

  const command = topicSlugRename.buildForumTopicSlugRenameCommand({
    candidate,
    slug: '  updated-topic-slug  '
  });
  assert.equal(command.topicId, topicId);
  assert.equal(command.slug, 'updated-topic-slug');
  assert.equal(command.locale, 'en');
});

test('buildForumReplyRangeMoveCommand validates bounds and disallows self-move', () => {
  const sourceTopicId = '123e4567-e89b-12d3-a456-426614174031';
  const targetTopicId = '123e4567-e89b-12d3-a456-426614174032';
  const operationId = '123e4567-e89b-12d3-a456-426614174033';

  assert.throws(
    () =>
      topicReplyRange.buildForumReplyRangeMoveCommand({
        identity: { operationId },
        sourceTopicId,
        targetTopicId: sourceTopicId,
        startPosition: 5,
        endPosition: 10,
        reason: 'Move replies'
      }),
    /Source and target topics must differ\./
  );

  assert.throws(
    () =>
      topicReplyRange.buildForumReplyRangeMoveCommand({
        identity: { operationId },
        sourceTopicId,
        targetTopicId,
        startPosition: 10,
        endPosition: 5,
        reason: 'Move replies'
      }),
    /Start position must not exceed end position\./
  );

  const command = topicReplyRange.buildForumReplyRangeMoveCommand({
    identity: { operationId },
    sourceTopicId,
    targetTopicId,
    startPosition: 5,
    endPosition: 10,
    reason: 'Relocating off-topic replies'
  });
  assert.equal(command.startPosition, 5);
  assert.equal(command.endPosition, 10);
  assert.equal(command.reason, 'Relocating off-topic replies');
});

test('buildForumTopicSplitCommand validates split boundary and replies', () => {
  const sourceTopicId = '123e4567-e89b-12d3-a456-426614174041';
  const targetTopicId = '123e4567-e89b-12d3-a456-426614174042';
  const operationId = '123e4567-e89b-12d3-a456-426614174043';
  const replyId1 = '123e4567-e89b-12d3-a456-426614174044';
  const replyId2 = '123e4567-e89b-12d3-a456-426614174045';

  const loadedReplies = {
    total: 2,
    items: [
      {
        id: replyId1,
        contentPreview: 'Reply 1',
        status: 'published',
        createdAt: '2026-10-31T00:00:00Z'
      },
      {
        id: replyId2,
        contentPreview: 'Reply 2',
        status: 'published',
        createdAt: '2026-10-31T00:01:00Z'
      }
    ]
  };

  // Must retain at least one reply
  assert.throws(
    () =>
      topicSplit.buildForumTopicSplitCommand({
        identity: { operationId, targetTopicId },
        sourceTopicId,
        replies: loadedReplies,
        selectedReplyIds: [replyId1, replyId2],
        locale: 'en',
        title: 'Split Topic Title',
        slug: 'split-topic-title',
        reason: 'Splitting all replies'
      }),
    /The source topic must retain at least one reply\./
  );

  // Success case
  const command = topicSplit.buildForumTopicSplitCommand({
    identity: { operationId, targetTopicId },
    sourceTopicId,
    replies: loadedReplies,
    selectedReplyIds: [replyId1],
    locale: 'en',
    title: 'Split Topic Title',
    slug: 'split-topic-title',
    reason: 'Splitting off-topic branch'
  });

  assert.equal(command.sourceTopicId, sourceTopicId);
  assert.equal(command.targetTopicId, targetTopicId);
  assert.deepEqual(command.replyIds, [replyId1]);
  assert.equal(command.title, 'Split Topic Title');
});

const topicEditor = loadTsModule('./core/topic-editor.ts', {
  canonicalizeLocale,
  emptyRichTextDocument
});

test('topic editor never seeds a missing translation from fallback content or tags', () => {
  const body = {
    type: 'doc',
    content: [
      { type: 'paragraph', content: [{ type: 'text', text: 'English' }] }
    ]
  };
  const detail = {
    requestedLocale: 'ru',
    effectiveLocale: 'en',
    categoryId: 'category-a',
    quoteRevisionId: '9223372036854775807',
    savedQuotes: [
      {
        targetKind: 'topic',
        targetId: 'target',
        revisionId: '42',
        locale: 'en'
      }
    ],
    title: 'English',
    slug: 'english',
    tags: ['english-tag'],
    body: { document: body }
  };
  const fallback = topicEditor.topicEditorSeed(detail, 'ru', 'other');
  assert.deepEqual(fallback.fields, {
    locale: 'ru',
    categoryId: 'category-a',
    title: '',
    slug: '',
    tags: ''
  });
  assert.deepEqual(fallback.body, emptyRichTextDocument());
  assert.equal(fallback.expectedSourceRevisionId, '0');
  assert.deepEqual(fallback.savedQuotes, []);
  assert.equal(topicEditor.topicEditorTagsPatch(fallback, ''), undefined);
  assert.throws(
    () => topicEditor.topicEditorSeed(detail, 'de', 'other'),
    /requested locale/
  );
  const exact = topicEditor.topicEditorSeed(
    { ...detail, effectiveLocale: 'ru' },
    'ru',
    'other'
  );
  assert.equal(exact.body, body);
  assert.equal(exact.expectedSourceRevisionId, '9223372036854775807');
  assert.deepEqual(exact.savedQuotes, detail.savedQuotes);
  assert.deepEqual(topicEditor.toggleTopicQuoteRemoval(exact, [], '42'), [
    '42'
  ]);
  assert.deepEqual(
    topicEditor.toggleTopicQuoteRemoval(exact, ['42'], '42'),
    []
  );
  assert.deepEqual(topicEditor.toggleTopicQuoteRemoval(exact, [], '43'), []);
  assert.deepEqual(topicEditor.toggleTopicQuoteRemoval(fallback, [], '42'), []);
  assert.equal(
    topicEditor.topicEditorIsDirty(exact, exact.fields, exact.body, true, [
      '42'
    ]),
    true
  );
  for (const quoteRevisionId of [
    null,
    undefined,
    '0',
    '01',
    '9223372036854775808',
    42
  ]) {
    assert.equal(
      topicEditor.topicEditorSeed(
        { ...detail, effectiveLocale: 'ru', quoteRevisionId },
        'ru',
        'other'
      ).expectedSourceRevisionId,
      null
    );
  }
  assert.equal(exact.fields.title, 'English');
  assert.equal(
    topicEditor.topicEditorTagsPatch(exact, ' english-tag '),
    undefined
  );
  assert.deepEqual(topicEditor.topicEditorTagsPatch(exact, ''), []);
});

test('candidate locale alone is not dirty but any localized draft blocks switching', () => {
  const seed = topicEditor.topicEditorSeed(null, 'en', 'category-a');
  assert.equal(
    topicEditor.topicEditorIsDirty(
      seed,
      { ...seed.fields, locale: 'ru', categoryId: 'category-b' },
      seed.body,
      false
    ),
    false
  );
  assert.equal(
    topicEditor.topicEditorIsDirty(
      seed,
      { ...seed.fields, title: 'draft' },
      seed.body,
      false
    ),
    true
  );
  assert.equal(
    topicEditor.topicEditorIsDirty(
      seed,
      { ...seed.fields, tags: 'draft' },
      seed.body,
      false
    ),
    true
  );
  const changedBody = {
    type: 'doc',
    content: [{ type: 'paragraph', content: [{ type: 'text', text: 'Draft' }] }]
  };
  assert.equal(
    topicEditor.topicEditorIsDirty(seed, seed.fields, changedBody, false),
    true
  );
  assert.equal(topicEditor.topicContentLocale(''), undefined);
  assert.equal(topicEditor.topicContentLocale('a'.repeat(65)), undefined);
});

test('historical preview rejects another target, locale or revision without a numeric conversion', () => {
  const reference = {
    targetKind: 'reply',
    targetId: 'target',
    revisionId: '9223372036854775807',
    locale: 'ru'
  };
  const exact = {
    ...reference,
    title: null,
    contentPlainText: 'Historical body'
  };
  assert.equal(topicEditor.verifiedHistoricalQuote(reference, exact), exact);
  for (const patch of [
    { targetId: 'other' },
    { targetKind: 'topic' },
    { locale: 'en' },
    { revisionId: '9223372036854775806' },
    { title: 'Unexpected title' },
    { contentPlainText: null }
  ]) {
    assert.equal(
      topicEditor.verifiedHistoricalQuote(reference, { ...exact, ...patch }),
      null
    );
  }
  assert.equal(topicEditor.verifiedHistoricalQuote(reference, null), null);
});
