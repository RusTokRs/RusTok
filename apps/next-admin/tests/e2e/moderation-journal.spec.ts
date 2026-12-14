import { expect, test } from '@playwright/test';
import { readFileSync } from 'node:fs';
import { resolve } from 'node:path';

const source = readFileSync(
  resolve(
    __dirname,
    '../../../../crates/ui/rustok-ui/leptos/js/retained_journal.js'
  ),
  'utf8'
);
const origin = 'http://localhost:41789';

test('retained command IndexedDB adapter serializes tabs and survives a closed tab', async ({
  context
}) => {
  await context.route(`${origin}/**`, async (route) => {
    if (new URL(route.request().url()).pathname === '/journal.js') {
      await route.fulfill({ contentType: 'text/javascript', body: source });
    } else {
      await route.fulfill({
        contentType: 'text/html',
        body: '<!doctype html><title>Journal test</title>'
      });
    }
  });
  const first = await context.newPage();
  const second = await context.newPage();
  await Promise.all([first.goto(origin), second.goto(origin)]);
  const moduleUrl = `${origin}/journal.js`;
  const key = 'test:moderation:tenant:actor:post';
  const decisions = ['first-command', 'second-command'];
  const results = await Promise.all(
    [first, second].map((page, index) =>
      page.evaluate(
        async ({ moduleUrl, key, decision }) => {
          const adapter = await import(moduleUrl);
          return adapter.journalCompareExchange(key, null, decision);
        },
        { moduleUrl, key, decision: decisions[index] }
      )
    )
  );
  expect(results.filter(Boolean)).toHaveLength(1);
  const winning = decisions[results.findIndex(Boolean)];
  await first.close();
  await second.close();
  const reopened = await context.newPage();
  await reopened.goto(origin);
  const result = await reopened.evaluate(
    async ({ moduleUrl, key, winning }) => {
      const adapter = await import(moduleUrl);
      const retained = await adapter.journalRead(key);
      const removed = await adapter.journalCompareExchange(key, winning, null);
      const next = await adapter.journalCompareExchange(
        key,
        null,
        'new-command'
      );
      const stale = await adapter.journalCompareExchange(key, winning, null);
      const current = await adapter.journalRead(key);
      return { retained, removed, next, stale, current };
    },
    { moduleUrl, key, winning }
  );
  expect(result).toEqual({
    retained: winning,
    removed: true,
    next: true,
    stale: false,
    current: 'new-command'
  });
});
