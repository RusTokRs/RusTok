import { randomUUID } from 'node:crypto';
import { expect, test, type APIRequestContext } from '@playwright/test';

const document = (text: string) => ({
  type: 'doc',
  content: [{ type: 'paragraph', content: [{ type: 'text', text }] }]
});

async function graphql<T>(
  request: APIRequestContext,
  query: string,
  variables: Record<string, unknown> = {},
  token?: string
): Promise<T> {
  const headers: Record<string, string> = { 'accept-language': 'en' };
  if (token) headers.authorization = `Bearer ${token}`;
  const response = await request.post('/api/graphql', {
    headers,
    data: { query, variables }
  });
  expect(response.status(), 'Forum GraphQL HTTP status').toBe(200);
  const payload = (await response.json()) as {
    data?: T;
    errors?: { message: string }[];
  };
  expect(payload.errors ?? [], 'Forum GraphQL errors').toEqual([]);
  expect(payload.data).toBeDefined();
  return payload.data!;
}

test('Forum mobile category navigation opens a real thread and follows its reply anchors', async ({
  request,
  page,
  baseURL
}) => {
  test.skip(
    process.env.RUSTOK_BROWSER_MUTATIONS !== '1',
    'Requires the explicitly opted-in, disposable Rust browser database.'
  );
  test.setTimeout(180_000);
  expect(baseURL && new URL(baseURL).hostname).toBe('127.0.0.1');
  expect(process.env.RUSTOK_BROWSER_TENANT_SLUG ?? 'default').toBe('default');
  const email = process.env.SUPERADMIN_EMAIL;
  const password = process.env.SUPERADMIN_PASSWORD;
  if (!email?.endsWith('@example.invalid') || !password)
    throw new Error('Dedicated fixture credentials are required');
  const login = await request.post('/api/auth/login', {
    data: { email, password }
  });
  expect(login.status()).toBe(200);
  const { access_token: token } = (await login.json()) as {
    access_token: string;
  };
  expect(Boolean(token)).toBe(true);
  const { currentTenant } = await graphql<{ currentTenant: { name: string } }>(
    request,
    '{ currentTenant { name } }',
    {},
    token
  );
  expect(
    currentTenant.name,
    'Only mutate the workflow-owned fixture tenant'
  ).toBe('Browser Smoke');

  const { enabledModules } = await graphql<{ enabledModules: string[] }>(
    request,
    '{ enabledModules(limit:100) }',
    {},
    token
  );
  for (const slug of ['content', 'events', 'taxonomy', 'media', 'forum'].filter(
    (slug) => !enabledModules.includes(slug)
  )) {
    const { toggleModule } = await graphql<{
      toggleModule: { enabled: boolean };
    }>(
      request,
      'mutation($slug:String!,$key:UUID!) { toggleModule(moduleSlug:$slug,enabled:true,expectedRevision:0,idempotencyKey:$key) { enabled } }',
      { slug, key: randomUUID() },
      token
    );
    expect(toggleModule.enabled, `Enable fixture module ${slug}`).toBe(true);
  }

  const unique = randomUUID().slice(0, 8);
  const rootSlug = `forum-smoke-${unique}`;
  const childSlug = `forum-child-${unique}`;
  const rootName = `Forum${unique}${'LongCategory'.repeat(4)}`;
  const childName = `Forum child ${unique}`;
  const topicTitle = `Forum navigation topic ${unique}`;
  const opening = `Opening post for browser navigation ${unique}`;
  const firstText = `First answer from the browser fixture ${unique}`;
  const secondText = `Follow-up answer from the browser fixture ${unique}`;

  const { root, child, topic, first, second } =
    await test.step('Create an isolated public category tree and a topic with nested replies', async () => {
      async function category(name: string, slug: string, parentId?: string) {
        const { createForumCategory } = await graphql<{
          createForumCategory: { id: string };
        }>(
          request,
          'mutation($input:CreateForumCategoryInput!) { createForumCategory(input:$input) { id } }',
          {
            input: {
              locale: 'en',
              name,
              slug,
              parentId,
              moderated: false,
              allowsTopics: true,
              icon: 'F',
              color: '#3b82f6'
            }
          },
          token
        );
        return createForumCategory;
      }
      const root = await category(rootName, rootSlug);
      const child = await category(childName, childSlug, root.id);
      const { createForumTopic: topic } = await graphql<{
        createForumTopic: { id: string; status: string };
      }>(
        request,
        'mutation($input:CreateForumTopicInput!) { createForumTopic(input:$input) { id status } }',
        {
          input: {
            locale: 'en',
            categoryId: child.id,
            title: topicTitle,
            slug: `forum-topic-${unique}`,
            body: document(opening),
            tags: []
          }
        },
        token
      );
      expect(topic.status.toLowerCase()).toBe('open');
      async function reply(text: string, parentReplyId?: string) {
        const { createForumReply } = await graphql<{
          createForumReply: { id: string; status: string };
        }>(
          request,
          'mutation($topicId:UUID!,$input:CreateForumReplyInput!) { createForumReply(topicId:$topicId,input:$input) { id status } }',
          {
            topicId: topic.id,
            input: { locale: 'en', content: document(text), parentReplyId }
          },
          token
        );
        expect(createForumReply.status.toLowerCase()).toBe('approved');
        return createForumReply;
      }
      const first = await reply(firstText);
      const second = await reply(secondText, first.id);
      return { root, child, topic, first, second };
    });
  expect(root.id).not.toBe(child.id);
  const publicTopic = await graphql<{
    forumStorefrontAudienceTopic: { id: string; replyCount: number } | null;
  }>(
    request,
    'query($id:UUID!,$locale:String!) { forumStorefrontAudienceTopic(id:$id,locale:$locale) { id replyCount } }',
    { id: topic.id, locale: 'en' }
  );
  expect(publicTopic.forumStorefrontAudienceTopic).toMatchObject({
    id: topic.id,
    replyCount: 2
  });

  await page.setViewportSize({ width: 390, height: 844 });
  await test.step('Browse and filter the category matrix at a mobile viewport', async () => {
    const response = await page.goto('/en/modules/forum');
    expect(response?.status()).toBe(200);
    await page.getByRole('button', { name: /Categories$/ }).click();
    const filter = page.getByRole('searchbox', {
      name: 'Filter categories or subcategories…'
    });
    const rootLink = page.getByRole('link', { name: rootName, exact: true });
    await expect(rootLink).toBeVisible();
    // A long unbroken name must wrap within its own card instead of clipping.
    await expect
      .poll(() =>
        rootLink.evaluate((link) => {
          const card = link.closest('div.group');
          if (!card) return false;
          const bounds = card.getBoundingClientRect();
          const fragments = Array.from(link.getClientRects());
          return (
            fragments.length > 0 &&
            fragments.every(
              (fragment) =>
                fragment.left >= bounds.left - 1 &&
                fragment.right <= bounds.right + 1
            )
          );
        })
      )
      .toBe(true);
    await filter.fill(`missing-${unique}`);
    await expect(
      page.getByText('No matching categories found', { exact: true })
    ).toBeVisible();
    await expect(rootLink).toHaveCount(0);
    await page.getByRole('button', { name: 'Clear', exact: true }).click();
    await expect(filter).toHaveValue('');
    await expect(rootLink).toBeVisible();
    await rootLink.click();
    await page.waitForURL((url) =>
      url.pathname.endsWith(`/forum/c/${rootSlug}`)
    );
    await expect(
      page.getByRole('heading', { name: rootName, level: 1 })
    ).toBeVisible();
    const childSection = page.locator(
      'section[aria-labelledby="forum-subcategories"]'
    );
    await childSection
      .getByRole('link', { name: childName, exact: true })
      .click();
    await page.waitForURL((url) =>
      url.pathname.endsWith(`/forum/c/${childSlug}`)
    );
    await expect(
      page.getByRole('heading', { name: childName, level: 1 })
    ).toBeVisible();
    await page.getByRole('link', { name: topicTitle, exact: true }).click();
    await page.waitForURL((url) => url.pathname.includes('/forum/t/'));
  });

  await test.step('Return to the originating subcategory and reopen the topic', async () => {
    await expect(
      page.getByRole('heading', { name: topicTitle, level: 1 })
    ).toBeVisible();
    await page
      .getByRole('link', { name: 'Back to discussions', exact: true })
      .click();
    await page.waitForURL((url) =>
      url.pathname.endsWith(`/forum/c/${childSlug}`)
    );
    await page.getByRole('link', { name: topicTitle, exact: true }).click();
    await page.waitForURL((url) => url.pathname.includes('/forum/t/'));
  });

  await test.step('Navigate by contents, parent link, post number and permalink', async () => {
    await expect(
      page.getByRole('heading', { name: topicTitle, level: 1 })
    ).toBeVisible();
    await expect(page.getByText(opening, { exact: true })).toBeVisible();
    const firstAnchor = `forum-reply-${first.id}`;
    const secondAnchor = `forum-reply-${second.id}`;
    const firstReply = page.locator(`article[id="${firstAnchor}"]`);
    const secondReply = page.locator(`article[id="${secondAnchor}"]`);
    await expect(
      firstReply.getByText(firstText, { exact: true })
    ).toBeVisible();
    await expect(
      secondReply.getByText(secondText, { exact: true })
    ).toBeVisible();

    const contents = page.getByRole('navigation', {
      name: 'In this discussion'
    });
    await contents.getByRole('link', { name: '#3', exact: true }).click();
    await expect.poll(() => new URL(page.url()).hash).toBe(`#${secondAnchor}`);
    await expect(secondReply).toBeInViewport();
    await secondReply.locator(`a[href="#${firstAnchor}"]`).click();
    await expect.poll(() => new URL(page.url()).hash).toBe(`#${firstAnchor}`);
    await expect(firstReply).toBeInViewport();

    await page.getByRole('textbox', { name: 'Post number' }).fill('3');
    await page.getByRole('button', { name: 'Go to post', exact: true }).click();
    await expect(secondReply).toBeFocused();
    await expect(secondReply).toBeInViewport();

    const permalink = secondReply.getByRole('link', {
      name: '#3',
      exact: true
    });
    await permalink.click();
    await expect
      .poll(() => new URL(page.url()).searchParams.get('reply'))
      .toBe(second.id);
    await expect(secondReply).toBeFocused();
    await page.getByRole('link', { name: 'Jump to end', exact: true }).click();
    await expect.poll(() => new URL(page.url()).hash).toBe('#forum-thread-end');
    await page
      .getByRole('link', { name: 'Jump to the first post', exact: true })
      .click();
    await expect.poll(() => new URL(page.url()).hash).toBe('#forum-thread-top');
    await expect(page.locator('#forum-thread-top')).toBeInViewport();
  });
});
