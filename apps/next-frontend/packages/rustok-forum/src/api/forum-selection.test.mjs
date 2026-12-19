import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { stripTypeScriptTypes } from 'node:module';
import { compileFunction } from 'node:vm';
import test from 'node:test';

const source = readFileSync(new URL('./forum.ts', import.meta.url), 'utf8');
function gateway(name, constant, transport) {
  const start = source.indexOf(`export async function ${name}(`);
  const end = source.indexOf('\nexport async function ', start + 1);
  const body = source
    .slice(start, end === -1 ? undefined : end)
    .replace('export async function', 'async function');
  const query = source.match(
    new RegExp(`const ${constant} = \`([^\`]+)\`;`),
  )[1];
  return compileFunction(`${stripTypeScriptTypes(body)}\nreturn ${name};`, [
    'storefrontGraphql',
    'assertGraphqlResult',
    constant,
  ])(
    transport,
    (context, result) => {
      if (result.error) throw new Error(context);
    },
    query,
  );
}

for (const [name, constant, resultKey] of [
  [
    'fetchStorefrontTopics',
    'STOREFRONT_TOPICS_QUERY',
    'forumStorefrontAudienceTopics',
  ],
  [
    'fetchStorefrontUnreadTopics',
    'STOREFRONT_UNREAD_TOPICS_QUERY',
    'forumStorefrontUnreadTopics',
  ],
]) {
  test(`${name}: every selection and cursor is forwarded to the same owner`, async () => {
    const calls = [];
    const selected = [{ id: 'old-but-selected', replyCount: 90 }];
    const load = gateway(name, constant, async (request) => {
      calls.push(request);
      return {
        data: { [resultKey]: { items: selected, nextCursor: 'second' } },
      };
    });
    const options = {
      tenantId: 'tenant',
      tenantSlug: 'shop',
      token: 'signed',
      categoryId: 'category',
      locale: 'ru',
      search: 'запрос',
      order: 'TOP',
      solvedOnly: true,
      tagId: '550e8400-e29b-41d4-a716-446655440000',
    };
    const first = await load(options);
    const second = await load({ ...options, after: first.nextCursor });
    assert.deepEqual(
      second.items,
      selected,
      'preserve owner order and contents',
    );
    for (const { query, tenant, token, variables } of calls) {
      assert.match(query, /\$order: ForumTopicListOrder/);
      for (const field of ['search', 'order', 'solvedOnly', 'tagId'])
        assert.ok(query.includes(`${field}: $${field}`));
      assert.equal(tenant, 'shop');
      assert.equal(token, 'signed');
      assert.deepEqual(
        { ...variables, after: undefined },
        {
          tenantId: 'tenant',
          categoryId: 'category',
          locale: 'ru',
          after: undefined,
          search: 'запрос',
          order: 'TOP',
          solvedOnly: true,
          tagId: '550e8400-e29b-41d4-a716-446655440000',
          [name.includes('Unread') ? 'limit' : 'perPage']: undefined,
        },
      );
    }
    assert.equal(calls[0].variables.after, undefined);
    assert.equal(calls[1].variables.after, 'second');
    if (name.includes('Unread'))
      assert.match(calls[0].query, /unreadOnly: true/);
  });
  test(`${name}: omitted selectors leave order undefined so backend applies tenant default`, async () => {
    let variables;
    const load = gateway(name, constant, async (request) => {
      variables = request.variables;
      return { data: { [resultKey]: { items: [], nextCursor: null } } };
    });
    await load({ token: 'signed' });
    assert.equal(variables.order, undefined);
    assert.equal(variables.solvedOnly, false);
    assert.equal(variables.search, undefined);
  });
  test(`${name}: owner failures stay failures rather than an empty selection`, async () => {
    const load = gateway(name, constant, async () => ({
      error: 'unavailable',
    }));
    await assert.rejects(load({ token: 'signed', search: 'needle' }), /forum/);
  });
}

test('fetchStorefrontQuoteContent pins an exact target revision and locale', async () => {
  const calls = [];
  const selected = {
    targetKind: 'reply',
    targetId: 'reply',
    revisionId: '7',
    locale: 'en',
    title: null,
    contentPlainText: 'quoted',
  };
  const load = gateway(
    'fetchStorefrontQuoteContent',
    'STOREFRONT_QUOTE_CONTENT_QUERY',
    async (request) => {
      calls.push(request);
      return { data: { forumQuoteContent: selected } };
    },
  );
  const options = {
    tenantId: 'tenant',
    tenantSlug: 'shop',
    token: 'signed',
    targetKind: 'REPLY',
    targetId: 'reply',
    revisionId: '7',
    locale: 'en',
  };
  assert.deepEqual(await load(options), selected);
  assert.equal(calls[0].tenant, 'shop');
  assert.equal(calls[0].token, 'signed');
  assert.deepEqual(calls[0].variables, {
    tenantId: 'tenant',
    targetKind: 'REPLY',
    targetId: 'reply',
    revisionId: '7',
    locale: 'en',
  });
  assert.match(calls[0].query, /forumQuoteContent\(/);
  assert.match(calls[0].query, /\$targetKind: GqlForumQuoteTargetKind!/);
  assert.match(calls[0].query, /\$revisionId: String!/);
  assert.match(calls[0].query, /revisionId: \$revisionId/);
  assert.match(calls[0].query, /locale: \$locale/);
});

test('fetchStorefrontQuoteContent preserves GraphQL failures', async () => {
  const load = gateway(
    'fetchStorefrontQuoteContent',
    'STOREFRONT_QUOTE_CONTENT_QUERY',
    async () => ({ error: 'unavailable' }),
  );
  await assert.rejects(
    load({ targetKind: 'TOPIC', targetId: 'topic', revisionId: 9, locale: 'en' }),
    /forum quote content/,
  );
});


test('the category route reads the owner decision in the current request scope', async () => {
  const calls = [];
  const canonical = { categoryId: 'category-id', locale: 'ru', slug: 'backend', path: '/ru/forum/c/backend' };
  const decision = { disposition: 'REDIRECT', canonical };
  const load = gateway('resolveStorefrontCategoryRoute', 'STOREFRONT_FORUM_CATEGORY_ROUTE_QUERY', async request => {
    calls.push(request);
    if (request.variables.slug === 'unavailable') return { error: true };
    return { data: { forumStorefrontCategoryRoute: request.variables.slug === 'old-name' ? decision : null } };
  });
  const scope = { tenantId: 'tenant', tenantSlug: 'shop', token: 'signed', locale: 'ru' };
  assert.deepEqual(await load({ ...scope, slug: 'old-name' }), decision);
  assert.equal(await load({ ...scope, slug: 'hidden' }), null);
  await assert.rejects(load({ ...scope, slug: 'unavailable' }), /forum category route/);
  assert.deepEqual(calls[0].variables, { tenantId: 'tenant', locale: 'ru', slug: 'old-name' });
  assert.equal(calls[0].token, 'signed');
  assert.equal(calls[0].tenant, 'shop');
  assert.match(calls[0].query, /forumStorefrontCategoryRoute\(tenantId: \$tenantId, locale: \$locale, slug: \$slug\)/);
});
