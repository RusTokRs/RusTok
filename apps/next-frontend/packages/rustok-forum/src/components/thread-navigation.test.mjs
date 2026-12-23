import assert from 'node:assert/strict';
import test from 'node:test';
import { readFileSync } from 'node:fs';
import {
  findThreadPostIndex,
  forumReadingLine,
  forumThreadPostSelector,
  FORUM_REPLY_POST_SELECTOR,
  loadThreadReplyPages,
  MAX_THREAD_NAVIGATION_PAGES,
  parseThreadPostNumber,
  threadJumpResult,
  threadPostTotal,
} from './thread-navigation.ts';

const reply = (id) => ({ id: String(id) });
const current = () => true;

test('end follows opaque owner cursors to exhaustion instead of guessing from a count', async () => {
  const calls = [];
  const page = await loadThreadReplyPages({
    items: [reply(1)],
    nextCursor: 'opaque-a',
    target: 'last',
    isCurrent: current,
    loadPage: async (after) => {
      calls.push(after);
      return after === 'opaque-a'
        ? { items: [reply(2)], nextCursor: 'opaque-b' }
        : { items: [reply(3)], nextCursor: null };
    },
  });
  assert.deepEqual(calls, ['opaque-a', 'opaque-b']);
  assert.deepEqual(page.items, [reply(1), reply(2), reply(3)]);
  assert.deepEqual(threadJumpResult(page, 'last'), { post: 4, complete: true });
});

test('bounded end navigation reports remaining pages and resumes from the retained cursor', async () => {
  let calls = 0;
  const loadPage = async (after) => {
    calls++;
    const n = Number(after);
    return { items: [reply(n)], nextCursor: n === 25 ? null : String(n + 1) };
  };
  const first = await loadThreadReplyPages({
    items: [],
    nextCursor: '1',
    target: 'last',
    isCurrent: current,
    loadPage,
  });
  assert.equal(calls, MAX_THREAD_NAVIGATION_PAGES);
  assert.equal(first.nextCursor, '21');
  assert.deepEqual(threadJumpResult(first, 'last'), {
    post: 21,
    complete: false,
  });
  const second = await loadThreadReplyPages({
    ...first,
    target: 'last',
    isCurrent: current,
    loadPage,
  });
  assert.equal(calls, 25);
  assert.equal(second.items.length, 25);
  assert.deepEqual(threadJumpResult(second, 'last'), {
    post: 26,
    complete: true,
  });
});

test('overlapping pages preserve unique post numbers and owner order', async () => {
  const page = await loadThreadReplyPages({
    items: [reply(1), reply(2)],
    nextCursor: 'a',
    target: 'last',
    isCurrent: current,
    loadPage: async () => ({
      items: [{ id: '2', updated: true }, reply(3)],
      nextCursor: null,
    }),
  });
  assert.deepEqual(page.items, [
    reply(1),
    { id: '2', updated: true },
    reply(3),
  ]);
  assert.equal(threadJumpResult(page, 'last').post, 4);
});

test('numbered jumps stop when the post is loaded; ordinary load-more reads exactly one page', async () => {
  for (const target of [3, undefined]) {
    let calls = 0;
    const result = await loadThreadReplyPages({
      items: [reply(1)],
      nextCursor: 'a',
      target,
      isCurrent: current,
      loadPage: async () => {
        calls++;
        return { items: [reply(2)], nextCursor: 'b' };
      },
    });
    assert.equal(calls, 1);
    assert.equal(result.nextCursor, 'b');
  }
  const result = await loadThreadReplyPages({
    items: [reply(1)],
    nextCursor: 'a',
    target: 1,
    isCurrent: current,
    loadPage: () => assert.fail('opening post is already loaded'),
  });
  assert.equal(result.items.length, 1);
});

test('a terminal cursor needs no request, including a thread with no replies', async () => {
  const result = await loadThreadReplyPages({
    items: [],
    nextCursor: null,
    target: 'last',
    isCurrent: current,
    loadPage: () => assert.fail('terminal read'),
  });
  assert.deepEqual(threadJumpResult(result, 'last'), {
    post: 1,
    complete: true,
  });
});

test('invalid post numbers cannot trigger owner reads', async () => {
  for (const target of [0, -1, 1.5, NaN, Infinity]) {
    await assert.rejects(
      loadThreadReplyPages({
        items: [],
        nextCursor: 'a',
        target,
        isCurrent: current,
        loadPage: () => assert.fail('invalid request'),
      }),
      /Invalid thread post/,
    );
  }
});

test('cursor cycles and transport errors reject instead of claiming the end was reached', async () => {
  for (const cycle of [false, true]) {
    const cursors = [];
    await assert.rejects(
      loadThreadReplyPages({
        items: [],
        nextCursor: 'a',
        target: 'last',
        isCurrent: current,
        loadPage: async (after) => {
          cursors.push(after);
          return { items: [], nextCursor: cycle && after === 'a' ? 'b' : 'a' };
        },
      }),
      /cursor did not advance/,
    );
    assert.equal(cursors.length, cycle ? 2 : 1);
  }
  await assert.rejects(
    loadThreadReplyPages({
      items: [],
      nextCursor: 'a',
      target: 'last',
      isCurrent: current,
      loadPage: async () => {
        throw new Error('offline');
      },
    }),
    /offline/,
  );
});

test('viewer changes or refresh invalidation stop the walk before the next page', async () => {
  let active = false;
  let calls = 0;
  const options = {
    items: [],
    nextCursor: 'a',
    target: 'last',
    isCurrent: () => active,
    loadPage: async () => {
      calls++;
      active = false;
      return { items: [reply(1)], nextCursor: 'b' };
    },
  };
  assert.equal(await loadThreadReplyPages(options), null);
  assert.equal(calls, 0);
  active = true;
  assert.equal(await loadThreadReplyPages(options), null);
  assert.equal(calls, 1);
});

test('visible totals become exact on cursor exhaustion and never trail the loaded prefix', () => {
  assert.equal(threadPostTotal(12, 900, false), 13);
  assert.equal(threadPostTotal(12, 0, true), 14);
  assert.equal(threadPostTotal(12, 900, true), 901);
  assert.equal(threadPostTotal(0, 0, false), 1);
});

test('reading position handles tall posts, scrolling both ways, and logarithmic DOM measurements', () => {
  const tops = [-1000, 3000, 3100, 9000];
  for (const [line, expected] of [
    [-2000, 0],
    [200, 0],
    [3000, 1],
    [4000, 2],
    [10000, 3],
  ]) {
    assert.equal(
      findThreadPostIndex(tops.length, (i) => tops[i], line),
      expected,
    );
  }
  assert.equal(
    findThreadPostIndex(0, () => assert.fail(), 200),
    -1,
  );
  let reads = 0;
  assert.equal(
    findThreadPostIndex(
      10000,
      (i) => {
        reads++;
        return i * 100;
      },
      543250,
    ),
    5432,
  );
  assert.ok(reads <= 15);
});

test('a linked reply beyond the budget continues from the retained cursor and stops at the UUID', async () => {
  const calls = [];
  const loadPage = async (after) => {
    calls.push(after);
    const n = Number(after);
    return { items: [reply(n === 23 ? 'linked' : n)], nextCursor: String(n + 1) };
  };
  const walk = { replyId: 'linked', isCurrent: current, loadPage };
  const first = await loadThreadReplyPages({ items: [], nextCursor: '1', ...walk });
  assert.equal(first.nextCursor, String(MAX_THREAD_NAVIGATION_PAGES + 1));
  assert.equal(first.items.some(({ id }) => id === 'linked'), false);
  const resumed = await loadThreadReplyPages({ ...first, ...walk });
  assert.equal(calls.length, 23);
  assert.equal(resumed.items.at(-1).id, 'linked');
  assert.equal(resumed.nextCursor, '24');
  assert.deepEqual(await loadThreadReplyPages({ ...resumed, ...walk }), resumed);
  assert.equal(calls.length, 23);
});

test('an absent linked reply exhausts only the visible cursor and does not invent a match', async () => {
  const page = await loadThreadReplyPages({
    items: [reply(1)], nextCursor: 'a', replyId: 'hidden', isCurrent: current,
    loadPage: async () => ({ items: [reply(2)], nextCursor: null }),
  });
  assert.equal(page.nextCursor, null);
  assert.deepEqual(page.items, [reply(1), reply(2)]);
});

test('the timeline accepts positive decimal post numbers, not exponent notation or oversized values', () => {
  for (const invalid of ['', '0', '-1', '+2', '1.5', '2e3', '2 3', '4294967296']) {
    assert.equal(parseThreadPostNumber(invalid), undefined, invalid);
  }
  assert.equal(parseThreadPostNumber('1'), 1);
  assert.equal(parseThreadPostNumber(' 032 '), 32);
  assert.equal(parseThreadPostNumber('4294967295'), 4294967295);
  for (const localized of ['٣٢', '۳۲', '３２', ' ٣2 ', '۰３۲']) {
    assert.equal(parseThreadPostNumber(localized), 32, localized);
  }
  assert.equal(parseThreadPostNumber('٤٢٩٤٩٦٧٢٩٥'), 4294967295);
  for (const invalid of ['٠', '٤٢٩٤٩٦٧٢٩٦', '١٫٥', '١٬٢٣٤', '١\u200f٢', '②', '2e٣']) {
    assert.equal(parseThreadPostNumber(invalid), undefined, invalid);
  }
});

test('both timeline forms use the checked post number instead of an ASCII-only input pattern', () => {
  const next = readFileSync(new URL('./timeline-scroller.tsx', import.meta.url), 'utf8');
  const leptos = readFileSync(new URL('../../../../../../crates/modules/rustok-forum/storefront/src/ui/timeline.rs', import.meta.url), 'utf8');
  assert.match(next, /const target = parseThreadPostNumber\(input\)/);
  assert.match(next, /disabled=\{disabled \|\| target === undefined\}/);
  assert.match(leptos, /let target = Memo::new\(move \|_\| thread_post_number\(&input.get\(\)\)\)/);
  assert.match(leptos, /let Some\(post\) = target.get_untracked\(\)/);
  assert.match(leptos, /type="submit" disabled=move \|\| paging_busy.get\(\) \|\| target.get\(\).is_none\(\)/);
  assert.doesNotMatch(next, /pattern="\[0-9\]\+"/);
  assert.doesNotMatch(leptos, /pattern="\[0-9\]\+"/);
});

test('the reading rail tracks actual visible post roots and separates loaded counts', () => {
  const next = readFileSync(new URL('./timeline-scroller.tsx', import.meta.url), 'utf8');
  const leptos = readFileSync(new URL('../../../../../../crates/modules/rustok-forum/storefront/src/ui/timeline.rs', import.meta.url), 'utf8');
  const host = readFileSync(new URL('../../../../../../crates/modules/rustok-forum/storefront/src/ui/leptos.rs', import.meta.url), 'utf8');
  assert.match(next, /aria-label=\{forum\('postNumber'\)\} aria-valuemin=\{1\}/);
  assert.match(leptos, /current_post.get\(\).clamp\(1, loaded_posts.max\(1\)\)/);
  assert.match(leptos, /aria-valuenow=move \|\| position\(\).to_string\(\)/);
  assert.match(leptos, /window_event_listener\(ev::scroll/);
  assert.match(leptos, /scroll.remove\(\);\s+resize.remove\(\);/);
  assert.ok(leptos.includes(':scope > [data-forum-thread-replies] > [data-forum-reply-list] > article'));
  assert.match(host, /let current_post =\s*thread_reading_position\(\s*posts_root,\s*opening_root,\s*replies_root,\s*replies,?\s*\)/);
  assert.match(host, /node_ref=thread_start data-thread-post-number="1"/);
  assert.match(host, /node_ref=node data-thread-post-number=post_number.to_string\(\)/);
});

test('compact full-topic timelines keep navigation controls and number input in separate rows', () => {
  const next = readFileSync(new URL('./timeline-scroller.tsx', import.meta.url), 'utf8');
  const native = readFileSync(new URL('../../../../../../crates/modules/rustok-forum/storefront/src/ui/timeline.rs', import.meta.url), 'utf8');
  const host = readFileSync(new URL('../../../../../../crates/modules/rustok-forum/storefront/src/ui/leptos.rs', import.meta.url), 'utf8');
  for (const source of [next, native]) {
    assert.match(source, /flex-wrap/);
    assert.match(source, /grid w-full min-w-0 basis-full grid-cols-\[minmax\(0,1fr\)_minmax\(0,1fr\)\]/);
    assert.match(source, /\[overflow-wrap:anywhere\]/);
    assert.match(source, /sr-only/);
  }
  assert.match(host, /<TimelineScroller current_post[^>]*compact=true/);
  assert.match(native, /aria-busy=move \|\| paging_busy.get\(\).to_string\(\)/);
});

test('thread navigation precedes the reading column without squeezing preview posts', () => {
  const preview = readFileSync(new URL('./thread-panel.tsx', import.meta.url), 'utf8');
  const detail = readFileSync(new URL('./topic-detail-view.tsx', import.meta.url), 'utf8');
  const host = readFileSync(new URL('../../../../../../crates/modules/rustok-forum/storefront/src/ui/leptos.rs', import.meta.url), 'utf8');
  const panel = host.slice(host.indexOf('fn ForumThreadPanel('), host.indexOf('fn ReplyCard('));
  for (const source of [preview, panel]) {
    assert.ok(source.includes('grid min-w-0 content-start gap-3 xl:self-start'));
    assert.ok(source.includes('bg-card p-4'));
    assert.doesNotMatch(source, /relative flex gap-3 xl:sticky/);
  }
  assert.match(preview, /<TimelineScroller[\s\S]*?\n\s+compact\n\s+\/>/);
  assert.ok(preview.indexOf('<TimelineScroller') < preview.indexOf('ref={navigation.postsRef}'));
  assert.ok(detail.indexOf('<TableOfContents') < detail.indexOf('lg:col-start-1 lg:row-start-1'));
  assert.ok(panel.indexOf('<TimelineScroller') < panel.indexOf('<aside node_ref=posts_root'));
  assert.match(preview, /onClick=\{\(\) => navigation.jumpToPost\(1\)\}/);
  assert.match(panel, /full_topic \|\| replies_total > 0/);
});

test('interactive end and numbered walks retain confirmed pages when a later fetch fails', async () => {
  for (const target of ['last', 4]) {
    const calls = [];
    const errors = [];
    const first = await loadThreadReplyPages({
      items: [reply('original')], nextCursor: 'a', target, isCurrent: current,
      onError: (error) => errors.push(error.message),
      loadPage: async (after) => {
        calls.push(after);
        if (after === 'b') throw new Error('offline');
        return { items: [reply('second')], nextCursor: 'b' };
      },
    });
    assert.deepEqual(calls, ['a', 'b']);
    assert.deepEqual(errors, ['offline']);
    assert.deepEqual(first, { items: [reply('original'), reply('second')], nextCursor: 'b' });
    assert.deepEqual(threadJumpResult(first, target, true), { post: 3, complete: false, failed: true });
    const resumed = await loadThreadReplyPages({
      ...first, target, isCurrent: current,
      loadPage: async (after) => {
        calls.push(after);
        return { items: [reply('third')], nextCursor: null };
      },
    });
    assert.deepEqual(calls, ['a', 'b', 'b']);
    assert.deepEqual(threadJumpResult(resumed, target), { post: 4, complete: true });
  }
});

test('both reading panes offer end continuation and preserve position after a failed jump', () => {
  for (const name of ['thread-panel.tsx', 'topic-detail-view.tsx']) {
    const source = readFileSync(new URL('./' + name, import.meta.url), 'utf8');
    assert.match(source, /navigation\.navigationIncomplete && \(\s*<ThreadEndContinuation/);
    assert.match(source, /onResume=\{\(\) => void navigation\.jumpToPost\('last'\)\}/);
  }
  for (const name of ['forum-section.tsx', 'topic-detail-view.tsx']) {
    const source = readFileSync(new URL('./' + name, import.meta.url), 'utf8');
    assert.match(source, /onError: replyId \|\| target !== undefined \?/);
    assert.match(source, /threadJumpResult\(\w+, target, pageFailed\)/);
  }
  const hook = readFileSync(new URL('./use-thread-navigation.ts', import.meta.url), 'utf8');
  assert.match(hook, /if \(!result.complete\) setIncomplete[^;]+;\s*\/\/[^\n]+\s*if \(result.failed\) return;/);
  const host = readFileSync(new URL('../../../../../../crates/modules/rustok-forum/storefront/src/ui/leptos.rs', import.meta.url), 'utf8');
  assert.match(host, /else if target == ForumReplyNavigation::End \{\s*set_jump_incomplete.set\(cursor.is_some\(\)\);\s*if !succeeded \{\s*return;/);
});

test('post selection only addresses owner-rendered opening and direct reply roots', () => {
  const opening = ':scope > [data-thread-post-number="1"]';
  const replies = ':scope > [data-forum-thread-replies] > [data-forum-reply-list] > article[data-thread-post-number]';
  assert.equal(FORUM_REPLY_POST_SELECTOR, replies);
  assert.equal(forumThreadPostSelector(), opening + ', ' + replies);
  assert.equal(forumThreadPostSelector(1), opening);
  assert.equal(forumThreadPostSelector(7), replies + '[data-thread-post-number="7"]');
  for (const component of ['thread-panel.tsx', 'topic-detail-view.tsx']) {
    const source = readFileSync(new URL('./' + component, import.meta.url), 'utf8');
    assert.match(source, /<div[^>]+data-thread-post-number=\{1\} tabIndex=\{-1\}/);
    assert.match(source, /<div data-forum-thread-replies=""/);
    assert.match(source, /<div data-forum-reply-list=""/);
    assert.doesNotMatch(source, /data-forum-post\s+data-thread-post-number=\{1\}/);
  }
  const hook = readFileSync(new URL('./use-thread-navigation.ts', import.meta.url), 'utf8');
  assert.match(hook, /querySelectorAll<HTMLElement>\(\s*forumThreadPostSelector\(\)/);
  assert.match(hook, /querySelector<HTMLElement>\(\s*forumThreadPostSelector\(jump.post\)/);
  assert.match(hook, /revealForumPostStart\(target\)/);
  const deepLink = readFileSync(new URL('./reply-anchor.ts', import.meta.url), 'utf8');
  assert.ok(deepLink.includes(replies + '[data-forum-post]'));
});

test('native reader observes its own reading column and parent layout with explicit cleanup', () => {
  const native = readFileSync(new URL('../../../../../../crates/modules/rustok-forum/storefront/src/ui/timeline.rs', import.meta.url), 'utf8');
  const cargo = readFileSync(new URL('../../../../../../crates/modules/rustok-forum/storefront/Cargo.toml', import.meta.url), 'utf8');
  assert.match(cargo, /"ResizeObserver"/);
  assert.match(native, /web_sys::ResizeObserver::new/);
  assert.match(native, /observer.observe\(element\)/);
  assert.match(native, /element.parent_element\(\)/);
  assert.match(native, /observer.observe\(&parent\)/);
  assert.match(native, /impl Drop for LayoutObservation[\s\S]+self.observer.disconnect\(\)/);
  assert.match(native, /observation.try_set_value\(None\)/);
});

test('reading position follows the anchor inset rather than skipping to a short later reply', () => {
  assert.equal(forumReadingLine(800, 96), 97);
  assert.equal(forumReadingLine(800, NaN), 200);
  assert.equal(forumReadingLine(75, 96), 74);
  assert.equal(forumReadingLine(0, 96), undefined);
  assert.equal(findThreadPostIndex(3, (i) => [96, 170, 250][i], 97), 0);
  const anchor = readFileSync(new URL('./reply-anchor.ts', import.meta.url), 'utf8');
  assert.match(anchor, /target.focus\(\{ preventScroll: true \}\);\s*target.scrollIntoView/);
  assert.match(anchor, /reducedMotion \? 'instant' : 'smooth', block: 'start'/);
  assert.match(anchor, /revealForumPostStart\(target\);/);
  const native = readFileSync(new URL('../../../../../../crates/modules/rustok-forum/storefront/src/ui/timeline.rs', import.meta.url), 'utf8');
  assert.match(native, /get_property_value\("scroll-margin-top"\)/);
  assert.match(native, /thread_reading_line\(height, margin\)/);
});
