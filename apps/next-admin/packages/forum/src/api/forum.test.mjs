import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { stripTypeScriptTypes } from 'node:module';
import { compileFunction } from 'node:vm';
import test from 'node:test';

// Execute the production transport function with only the shared gateway injected.
// No Next host or real network is needed to exercise the complete cursor loop.
const source = readFileSync(new URL('./forum.ts', import.meta.url), 'utf8');
const listSource = source
  .slice(
    source.indexOf('const ADMIN_TOPIC_PAGE_SIZE'),
    source.indexOf('/** Upper bound for admin operations')
  )
  .replace('export async function', 'async function');
const loadTopics = (gateway) =>
  compileFunction(
    `${stripTypeScriptTypes(listSource)}\nreturn listForumTopics;`,
    ['graphqlRequest']
  )(gateway);

const categorySource = source
  .slice(
    source.indexOf('const ADMIN_CATEGORY_PAGE_SIZE'),
    source.indexOf('export async function getForumTopic(')
  )
  .replace('export async function', 'async function');
const loadCategories = (gateway) =>
  compileFunction(
    `${stripTypeScriptTypes(categorySource)}\nreturn listForumCategories;`,
    ['graphqlRequest']
  )(gateway);

const categoryTreeSource = [
  'const MAX_ADMIN_FORUM_CATEGORIES = 2048;',
  source.slice(
    source.indexOf('const ADMIN_CATEGORY_TREE_MAX_DEPTH'),
    source.indexOf('export async function createAdminCategory(')
  )
]
  .join('\n')
  .replace('export async function', 'async function')
  .replace('export function', 'function');
const loadCategoryTree = (gateway) =>
  compileFunction(
    `${stripTypeScriptTypes(categoryTreeSource)}\nreturn fetchAdminCategoryTree;`,
    ['graphqlRequest']
  )(gateway);

const categoryWritesSource = source
  .slice(
    source.indexOf('export async function createAdminCategory('),
    source.indexOf('export async function moveAdminCategory(')
  )
  .replaceAll('export async function', 'async function');
const loadCategoryWrites = (gateway) =>
  compileFunction(
    `${stripTypeScriptTypes(categoryWritesSource)}\nreturn { createAdminCategory, updateAdminCategory };`,
    ['graphqlRequest']
  )(gateway);

const replySource = source
  .slice(
    source.indexOf(
      '/** Upper bound for admin operations that need a whole thread. Above it the load is refused. */'
    ),
    source.indexOf('export async function createForumReply(')
  )
  .replace('export async function', 'async function');
const loadReplies = (gateway) =>
  compileFunction(
    `${stripTypeScriptTypes(replySource)}\nreturn listForumTopicReplies;`,
    ['graphqlRequest']
  )(gateway);

test('admin selectors load all topics beyond 100 with the same tenant, auth and locale', async () => {
  const all = Array.from({ length: 237 }, (_, n) => ({ id: `topic-${n}` }));
  const calls = [];
  const list = loadTopics(async (query, variables, bearer, tenant, options) => {
    assert.match(query, /nextCursor/);
    assert.match(query, /after: \$after/);
    assert.equal(variables.tenantId, 'tenant-id');
    assert.equal(variables.locale, 'ru');
    assert.equal(variables.perPage, 100);
    assert.equal(bearer, undefined);
    assert.deepEqual(options, {
      tenantId: 'tenant-id',
      expectedSessionId: 'session-id'
    });
    assert.equal(tenant, 'tenant-slug');
    calls.push(variables.after);
    const offset = Number(variables.after ?? 0);
    return {
      forumTopics: {
        items: all.slice(offset, offset + 100),
        nextCursor: offset + 100 < all.length ? String(offset + 100) : null
      }
    };
  });
  assert.deepEqual(
    await list(
      {
        tenantId: 'tenant-id',
        expectedSessionId: 'session-id',
        tenantSlug: 'tenant-slug'
      },
      { locale: 'ru' }
    ),
    all
  );
  assert.deepEqual(calls, [null, '100', '200']);
});

test('a cursor overlap rejects an incomplete topic snapshot', async () => {
  let call = 0;
  const list = loadTopics(async () => ({
    forumTopics:
      ++call === 1
        ? { items: [{ id: 'a' }, { id: 'b' }], nextCursor: 'next' }
        : { items: [{ id: 'b' }, { id: 'c' }], nextCursor: null }
  }));
  await assert.rejects(list(), /duplicate topic/);
});

test('empty forums return an empty selector', async () => {
  const list = loadTopics(async () => ({
    forumTopics: { items: [], nextCursor: null }
  }));
  assert.deepEqual(await list(), []);
});

test('non-advancing cursors fail explicitly rather than hanging or returning partial candidates', async () => {
  for (const nextCursor of ['stuck', '', undefined]) {
    let calls = 0;
    const list = loadTopics(async () => ({
      forumTopics: { items: [{ id: `topic-${calls++}` }], nextCursor }
    }));
    await assert.rejects(list(), /pagination did not advance/);
  }
  const list = loadTopics(async () => ({
    forumTopics: { items: [], nextCursor: 'next' }
  }));
  await assert.rejects(list(), /pagination did not advance/);
});

test('a failure after the first page propagates instead of silently returning 100 topics', async () => {
  let call = 0;
  const list = loadTopics(async () => {
    if (++call === 2) throw new Error('owner unavailable');
    return { forumTopics: { items: [{ id: 'a' }], nextCursor: 'next' } };
  });
  await assert.rejects(list(), /owner unavailable/);
});

test('category selector loads every category beyond 100 with the same tenant, auth and locale', async () => {
  const all = Array.from({ length: 237 }, (_, n) => ({
    id: `category-${n}`,
    name: `Category ${n}`,
    effectiveLocale: 'ru'
  }));
  const calls = [];
  const list = loadCategories(
    async (query, variables, bearer, tenant, options) => {
      assert.match(query, /pageInfo/);
      assert.match(query, /hasNextPage/);
      assert.match(query, /endCursor/);
      assert.equal(variables.tenantId, 'tenant-id');
      assert.equal(variables.locale, 'ru');
      assert.equal(variables.pagination.first, 100);
      assert.equal(bearer, undefined);
      assert.deepEqual(options, {
        tenantId: 'tenant-id',
        expectedSessionId: 'session-id'
      });
      assert.equal(tenant, 'tenant-slug');
      calls.push(variables.pagination.after);
      const offset =
        variables.pagination.after === null
          ? 0
          : Number(variables.pagination.after.slice('cursor-'.length)) + 1;
      const pageItems = all.slice(offset, offset + variables.pagination.first);
      return {
        forumCategories: {
          items: pageItems,
          pageInfo: {
            totalCount: all.length,
            hasNextPage: offset + pageItems.length < all.length,
            endCursor: pageItems.length
              ? `cursor-${offset + pageItems.length - 1}`
              : null
          }
        }
      };
    }
  );
  assert.deepEqual(
    await list(
      {
        tenantId: 'tenant-id',
        expectedSessionId: 'session-id',
        tenantSlug: 'tenant-slug'
      },
      { locale: 'ru' }
    ),
    all
  );
  assert.deepEqual(calls, [null, 'cursor-99', 'cursor-199']);
});

test('empty category lists return an empty selector', async () => {
  const list = loadCategories(async () => ({
    forumCategories: {
      items: [],
      pageInfo: { totalCount: 0, hasNextPage: false, endCursor: null }
    }
  }));
  assert.deepEqual(await list(), []);
});

test('category pagination rejects incomplete, changing, duplicated and oversized pages', async () => {
  const incomplete = loadCategories(async () => ({
    forumCategories: {
      items: Array.from({ length: 99 }, (_, n) => ({ id: String(n) })),
      pageInfo: { totalCount: 101, hasNextPage: true, endCursor: 'cursor-98' }
    }
  }));
  await assert.rejects(incomplete(), /page is incomplete/);

  let changedPage = 0;
  const changing = loadCategories(async () => {
    const first = changedPage++ === 0;
    return {
      forumCategories: {
        items: Array.from({ length: first ? 100 : 2 }, (_, n) => ({
          id: String(n)
        })),
        pageInfo: {
          totalCount: first ? 101 : 102,
          hasNextPage: true,
          endCursor: `cursor-${changedPage}`
        }
      }
    };
  });
  await assert.rejects(changing(), /total changed/);

  let duplicatePage = 0;
  const duplicate = loadCategories(async () => {
    const first = duplicatePage++ === 0;
    return {
      forumCategories: {
        items: first
          ? Array.from({ length: 100 }, (_, n) => ({ id: String(n) }))
          : [{ id: '99' }],
        pageInfo: {
          totalCount: 101,
          hasNextPage: first,
          endCursor: first ? 'cursor-99' : null
        }
      }
    };
  });
  await assert.rejects(duplicate(), /duplicate category/);

  const oversized = loadCategories(async () => ({
    forumCategories: {
      items: [],
      pageInfo: { totalCount: 2049, hasNextPage: false, endCursor: null }
    }
  }));
  await assert.rejects(oversized(), /exceeds the owner limit/);
});

test('admin fork and split selectors load all replies beyond 100 with a stable cursor', async () => {
  const all = Array.from({ length: 237 }, (_, n) => ({
    id: `reply-${n}`,
    contentPreview: `Reply ${n}`,
    status: 'approved',
    parentReplyId: null,
    createdAt: '2026-12-05T00:00:00Z'
  }));
  const calls = [];
  const list = loadReplies(
    async (query, variables, bearer, tenant, options) => {
      assert.match(query, /forumReplies/);
      assert.equal(variables.tenantId, 'tenant-id');
      assert.equal(variables.topicId, 'topic-id');
      assert.equal(variables.locale, 'ru');
      assert.equal(variables.perPage, 100);
      assert.equal(bearer, undefined);
      assert.deepEqual(options, {
        tenantId: 'tenant-id',
        expectedSessionId: 'session-id'
      });
      assert.equal(tenant, 'tenant-slug');
      calls.push(variables.after);
      const offset = Number(variables.after ?? 0);
      return {
        forumReplies: {
          items: all.slice(offset, offset + 100),
          nextCursor: offset + 100 < all.length ? String(offset + 100) : null
        }
      };
    }
  );
  assert.deepEqual(
    await list(
      'topic-id',
      {
        tenantId: 'tenant-id',
        expectedSessionId: 'session-id',
        tenantSlug: 'tenant-slug'
      },
      { locale: 'ru' }
    ),
    { items: all }
  );
  assert.deepEqual(calls, [null, '100', '200']);
});

test('reply pagination rejects empty, missing and repeated cursors instead of hanging', async () => {
  for (const nextCursor of ['', undefined]) {
    const list = loadReplies(async () => ({
      forumReplies: { items: [{ id: 'reply-a' }], nextCursor }
    }));
    await assert.rejects(list('topic-id'), /pagination did not advance/);
  }
  const emptyIntermediate = loadReplies(async () => ({
    forumReplies: { items: [], nextCursor: 'next' }
  }));
  await assert.rejects(
    emptyIntermediate('topic-id'),
    /pagination did not advance/
  );

  let calls = 0;
  const repeated = loadReplies(async () => ({
    forumReplies: {
      items: [{ id: `reply-${calls++}` }],
      nextCursor: 'same-cursor'
    }
  }));
  await assert.rejects(repeated('topic-id'), /pagination did not advance/);
});

test('reply pagination rejects duplicate identities and propagates later-page failures', async () => {
  let duplicatePage = 0;
  const duplicate = loadReplies(async () => ({
    forumReplies:
      duplicatePage++ === 0
        ? { items: [{ id: 'reply-a' }], nextCursor: 'next' }
        : { items: [{ id: 'reply-a' }], nextCursor: null }
  }));
  await assert.rejects(duplicate('topic-id'), /duplicate reply/);

  let call = 0;
  const failed = loadReplies(async () => {
    if (++call === 2) throw new Error('owner unavailable');
    return { forumReplies: { items: [{ id: 'reply-a' }], nextCursor: 'next' } };
  });
  await assert.rejects(failed('topic-id'), /owner unavailable/);
});

test('admin category tree reads all 16 supported levels and rejects incomplete hierarchies', async () => {
  const makeNode = (depth) => ({
    id: `category-${depth}`,
    parentId: depth === 0 ? null : `category-${depth - 1}`,
    depth,
    children: depth < 16 ? [makeNode(depth + 1)] : []
  });
  let capturedQuery = '';
  const fetchTree = loadCategoryTree(async (query, variables) => {
    capturedQuery = query;
    assert.equal(variables.locale, 'ru');
    return {
      forumCategoryTree: {
        roots: [makeNode(0)],
        totalNodes: 17,
        maxDepth: 16
      }
    };
  });
  const roots = await fetchTree(
    {
      tenantId: 'tenant-id',
      expectedSessionId: 'session-id',
      tenantSlug: 'tenant-slug'
    },
    'ru'
  );
  assert.equal((capturedQuery.match(/children\s*\{/g) ?? []).length, 16);
  let deepest = roots[0];
  for (let depth = 1; depth <= 16; depth += 1) {
    deepest = deepest.children[0];
  }
  assert.equal(deepest.depth, 16);

  const truncated = loadCategoryTree(async () => ({
    forumCategoryTree: {
      roots: [{ id: 'root', depth: 0, children: [] }],
      totalNodes: 17,
      maxDepth: 16
    }
  }));
  await assert.rejects(truncated(), /category tree is incomplete/);
});

test('category create and update send topic policy in the same GraphQL mutation', async () => {
  const calls = [];
  const writes = loadCategoryWrites(async (query, variables) => {
    calls.push({ query, variables });
    if (query.includes('CreateForumCategory')) {
      return {
        createForumCategory: {
          id: 'category-id',
          name: 'New category',
          effectiveLocale: 'en'
        }
      };
    }
    return {
      updateForumCategory: {
        id: 'category-id',
        name: 'Updated category',
        effectiveLocale: 'en'
      }
    };
  });
  const opts = {
    tenantId: 'tenant-id',
    expectedSessionId: 'session-id',
    tenantSlug: 'tenant-slug'
  };

  await writes.createAdminCategory(
    {
      locale: 'en',
      name: 'New category',
      slug: 'new-category',
      moderated: false,
      allowsTopics: false
    },
    opts
  );
  assert.equal(calls.length, 1);
  assert.match(calls[0].query, /CreateForumCategory/);
  assert.equal(calls[0].variables.input.allowsTopics, false);

  await writes.updateAdminCategory(
    'category-id',
    {
      locale: 'en',
      name: 'Updated category',
      allowsTopics: true
    },
    opts
  );
  assert.equal(calls.length, 2);
  assert.match(calls[1].query, /UpdateForumCategory/);
  assert.equal(calls[1].variables.input.allowsTopics, true);
});

test('reply pagination accepts 5000 replies and refuses overflow without returning a partial thread', async () => {
  const run = (count) =>
    loadReplies(async (_query, { after, perPage }) => {
      assert.equal(perPage, 100);
      const offset = Number(after ?? 0);
      const end = Math.min(offset + perPage, count);
      return {
        forumReplies: {
          items: Array.from({ length: end - offset }, (_, n) => ({
            id: `reply-${offset + n}`
          })),
          nextCursor: end < count ? String(end) : null
        }
      };
    })('topic-id');

  assert.equal((await run(5000)).items.length, 5000);
  await assert.rejects(run(5001), /more than 5000 replies/);
  const oversizedPage = loadReplies(async () => ({
    forumReplies: {
      items: Array.from({ length: 101 }, (_, n) => ({ id: `reply-${n}` })),
      nextCursor: null
    }
  }));
  await assert.rejects(oversizedPage('topic-id'), /exceeded the owner limit/);
});
