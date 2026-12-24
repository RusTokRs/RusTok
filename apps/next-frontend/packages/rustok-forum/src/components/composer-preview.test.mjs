import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import test from 'node:test';

const composer = readFileSync(
  new URL('./composer.tsx', import.meta.url),
  'utf8',
);

test('preview passes the complete controlled document to the canonical discussion frame', () => {
  assert.equal(composer.match(/<RichTextEditor\s/g)?.length, 1);
  assert.match(
    composer,
    /import \{ RichTextEditor \} from '@rustok\/richtext\/react'/,
  );
  assert.match(
    composer,
    /<RichTextEditor[\s\S]*?frameUrl="\/richtext\/frame"[\s\S]*?profile="discussion"[\s\S]*?value=\{state\.document\}/,
  );
  assert.doesNotMatch(composer, /state\.document\.content\.map/);
  assert.doesNotMatch(composer, /dangerouslySetInnerHTML/);
});

test('preview is the existing frame made read-only, not a second lossy renderer or duplicate quotes', () => {
  assert.match(
    composer,
    /disabled=\{state\.isSubmitting \|\| activeTab === 'preview'\}/,
  );
  assert.match(composer, /contentLocale=\{locale\}/);
  assert.match(composer, /messages=\{richTextMessages\}/);
  assert.doesNotMatch(composer, /<blockquote/);
  assert.match(composer, /forum\('livePreview'\)/);
  assert.match(
    composer,
    /label=\{activeTab === 'preview' \? forum\('preview'\)/,
  );
});

async function submitHarness(mode, transport) {
  const { stripTypeScriptTypes } = await import('node:module');
  const { compileFunction } = await import('node:vm');
  const start = composer.indexOf('  async function handleSubmit(');
  const end = composer.indexOf('\n\n  return (', start);
  // The submit handler now uses the production tag parser. Load that exact
  // function rather than stubbing it or importing Next-only package aliases.
  const draftStorage = readFileSync(new URL('../context/draft-storage.ts', import.meta.url), 'utf8');
  const parserStart = draftStorage.indexOf('export function parseComposerTags(');
  const parserEnd = draftStorage.indexOf('\n}', parserStart);
  assert.ok(parserStart >= 0 && parserEnd > parserStart);
  const parseComposerTags = compileFunction(
    `${stripTypeScriptTypes(draftStorage.slice(parserStart, parserEnd + 2).replace(/^export /, ''))}\nreturn parseComposerTags;`,
  )();
  const posts = [],
    resets = [],
    errors = [];
  const bindings = {
    sessionCurrent: true,
    isEditingSession: () => bindings.sessionCurrent,
    state: {
      mode,
      isSubmitting: false,
      title: 'Title',
      tagText: mode === 'topic' ? 'Rust, release notes، مراجعة , ' : '',
      document: { type: 'doc', content: [] },
      topicId: 'topic',
      parentReplyId: null,
      quotes: [],
    },
    submittingRef: { current: false },
    richTextDocumentHasText: () => true,
    parseComposerTags,
    isCurrentViewer: () => true,
    getClientAuth: () => ({ token: 'signed', tenant: 'shop' }),
    tenantId: 'tenant',
    tenantSlug: 'shop',
    locale: 'en',
    selectedCategoryId: 'category',
    setSubmitting: () => {},
    setError: (value) => errors.push(value),
    forum: (id) => id,
    reset: () => {
      resets.push('reset');
      bindings.sessionCurrent = false;
    },
    onSubmitted: () => {},
    createForumReply: (options) => {
      posts.push(options);
      return transport();
    },
    createForumTopic: (options) => {
      posts.push(options);
      return transport();
    },
  };
  const submit = compileFunction(
    `${stripTypeScriptTypes(composer.slice(start, end))}\nreturn handleSubmit;`,
    Object.keys(bindings),
  )(...Object.values(bindings));
  return {
    submit: () => submit({ preventDefault() {} }),
    bindings,
    posts,
    resets,
    errors,
  };
}

for (const mode of ['reply', 'topic']) {
  test(`${mode}: concurrent submits before the next render create only one write`, async () => {
    let resolve;
    const gate = new Promise((yes) => {
      resolve = yes;
    });
    const h = await submitHarness(mode, () => gate);
    const first = h.submit(),
      second = h.submit();
    resolve({ id: 'created' });
    await Promise.all([first, second]);
    assert.equal(h.posts.length, 1);
    assert.equal(h.resets.length, 1);
    assert.deepEqual(h.errors, [null]);
    if (mode === 'topic') {
      assert.deepEqual(h.posts[0].input.tags, ['Rust', 'release notes', 'مراجعة']);
      assert.equal(h.posts[0].input.categoryId, 'category');
    } else {
      assert.equal(h.posts[0].topicId, 'topic');
      assert.equal(Object.hasOwn(h.posts[0].input, 'tags'), false);
    }
    assert.equal(h.bindings.submittingRef.current, false);
  });
}

test('a failed write releases the synchronous lock and retains the editor for retry', async () => {
  let attempts = 0;
  const h = await submitHarness('reply', async () => {
    if (++attempts === 1) throw new Error('offline');
    return { id: 'created' };
  });
  await h.submit();
  assert.equal(h.bindings.submittingRef.current, false);
  assert.equal(h.resets.length, 0);
  assert.equal(h.errors.at(-1), 'offline');
  await h.submit();
  assert.equal(h.posts.length, 2);
  assert.equal(h.resets.length, 1);
});

test('a failed topic write retains the exact title, document and normalized tag payload for retry', async () => {
  let attempts = 0;
  const h = await submitHarness('topic', async () => {
    if (++attempts === 1) throw new Error('offline');
    return { id: 'created' };
  });
  await h.submit();
  assert.equal(h.resets.length, 0);
  assert.equal(h.errors.at(-1), 'offline');
  assert.equal(h.bindings.sessionCurrent, true);
  assert.equal(h.bindings.submittingRef.current, false);
  await h.submit();
  assert.equal(h.resets.length, 1);
  assert.equal(h.posts.length, 2);
  assert.deepEqual(h.posts[0].input, h.posts[1].input);
  assert.deepEqual(h.posts[1].input.tags, ['Rust', 'release notes', 'مراجعة']);
  assert.equal(h.bindings.sessionCurrent, false);
});

test('the composer cannot be closed or minimized while a post receipt is pending', () => {
  const closeControls = composer.match(/<button[^>]*onClick=\{close\}[^>]*>/gs) ?? [];
  assert.ok(closeControls.length >= 3);
  for (const control of closeControls) assert.match(control, /disabled=\{state\.isSubmitting\}/);
  assert.match(composer, /onClick=\{minimize\}\s+disabled=\{state\.isSubmitting\}/);
  const native = readFileSync(new URL('../../../../../../crates/modules/rustok-forum/storefront/src/ui/composer.rs', import.meta.url), 'utf8');
  assert.match(native, /disabled=move \|\| composer.get\(\).is_submitting\s+title=minimize_label/);
  assert.match(native, /disabled=move \|\| composer.get\(\).is_submitting\s+title=close_label/);
});

test('pending writes freeze title and quote changes, not only the richtext frame/category', () => {
  const titleInput = composer
    .match(/<input[\s\S]*?\/>/g)
    ?.find((tag) => tag.includes('value={state.title}'));
  assert.ok(titleInput);
  assert.match(titleInput, /disabled=\{state.isSubmitting\}/);
  assert.match(
    composer,
    /onClick=\{\(\) => removeQuote\(idx\)\}\s*disabled=\{state.isSubmitting\}/,
  );
});

async function documentChangeHarness() {
  const { stripTypeScriptTypes } = await import('node:module');
  const { compileFunction } = await import('node:vm');
  const frame = composer.match(/<RichTextEditor\s[\s\S]*?\/>/)[0];
  const callbackName = frame.match(/onChange=\{(\w+)\}/)[1];
  const documents = [];
  let generation = 0;
  const bindings = {
    setDocument: (document) => documents.push(document),
    captureEditorSession: () => {
      const captured = generation;
      return () => captured === generation;
    },
  };
  let change = bindings[callbackName];
  if (!change) {
    const start = composer.indexOf(
      '  const isEditingSession = captureEditorSession();',
    );
    const end = composer.indexOf('  function handleCategoryChange', start);
    assert.ok(start >= 0 && end > start);
    change = compileFunction(
      `${stripTypeScriptTypes(composer.slice(start, end))}\nreturn ${callbackName};`,
      Object.keys(bindings),
    )(...Object.values(bindings));
  }
  return {
    change,
    documents,
    replace: () => {
      generation++;
    },
  };
}

test('a delayed frame change cannot overwrite the document after a target/session replacement', async () => {
  const h = await documentChangeHarness();
  h.replace();
  h.change({
    type: 'doc',
    content: [
      { type: 'paragraph', content: [{ type: 'text', text: 'old editor' }] },
    ],
  });
  assert.deepEqual(h.documents, []);
});

test('each editor lifetime owns a distinct richtext frame, not just a new controlled value', () => {
  const frame = composer.match(/<RichTextEditor\s[\s\S]*?\/>/)[0];
  assert.match(frame, /key=\{state.editorSession\}/);
});

test('ordinary changes from the current frame still update its controlled document', async () => {
  const h = await documentChangeHarness();
  const document = { type: 'doc', content: [{ type: 'paragraph' }] };
  h.change(document);
  assert.deepEqual(h.documents, [document]);
});

for (const mode of ['reply', 'topic']) {
  test(`${mode}: a submit callback captured by a replaced/closed editor cannot create a write`, async () => {
    const h = await submitHarness(mode, async () => ({ id: 'created' }));
    h.bindings.sessionCurrent = false;
    await h.submit();
    assert.deepEqual(
      h.posts,
      [],
      'the old render must not post its captured draft/target',
    );
    assert.deepEqual(h.resets, []);
    assert.deepEqual(h.errors, []);
    assert.equal(h.bindings.submittingRef.current, false);
  });
}

test('composer headings and quote label are catalog-owned, including the reply topic fallback', () => {
  assert.doesNotMatch(composer, /Replying to:|Create New Topic|> Quotes:/);
  assert.match(
    composer,
    /forum\('replyingTo', \{ title: state.topicTitle \?\? forum\('topic'\) \}\)/,
  );
  assert.match(composer, /forum\('quotes'\)/);
});

for (const mode of ['reply', 'topic']) {
  test(`${mode}: successful cleanup invalidates the captured form before another submission`, async () => {
    const h = await submitHarness(mode, async () => ({ id: 'created' }));
    await h.submit();
    assert.equal(h.bindings.sessionCurrent, false);
    await h.submit();
    assert.equal(
      h.posts.length,
      1,
      'the completed render cannot publish the same captured document again',
    );
    assert.equal(h.resets.length, 1);
  });
}

test('a placed reply composer uses the existing editor, session and submission owner', () => {
  const detail = readFileSync(new URL('./topic-detail-view.tsx', import.meta.url), 'utf8');
  assert.equal(detail.match(/<Composer\s/g)?.length, 1);
  assert.match(detail, /slots\.composer \? createPortal\(<div lang=\{locale\}>\{replyComposer\}<\/div>, slots\.composer\) : replyComposer/);
  assert.match(detail, /inlineReplyTopic=\{slots\.composer \? \(canReply && token/);
  assert.match(composer, /const inline = inlineReplyTopic !== undefined/);
  assert.match(composer, /inlineReplyTopic && \(/);
  assert.match(composer, /inlineEditor\.current\?\.scrollIntoView/);
  assert.match(composer, /embedded \? "min-w-0 scroll-mt-24" : "fixed inset-x-0 bottom-0/);
  assert.equal(composer.match(/<RichTextEditor\s/g)?.length, 1);
});

test('native builder moves only an admitted single forum part source', async () => {
  const { runInNewContext } = await import('node:vm');
  const bridge = readFileSync(new URL('../../../../../../crates/modules/rustok-page-builder/storefront/assets/fly-storefront-bridge.js', import.meta.url), 'utf8');
  const native = readFileSync(new URL('../../../../../../crates/modules/rustok-forum/storefront/src/ui/leptos.rs', import.meta.url), 'utf8');
  assert.match(native, /<\/Suspense>[\s\S]*?data-rustok-forum-part-source="composer-v1"[\s\S]*?<ForumComposer inline_reply_target/);
  assert.match(native, /\(!block_layout\.composer && !block_layout\.new_topic\)\.then\(\|\| view!/);
  const start = bridge.indexOf('  function placeForumWorkspace(script, previous) {');
  const end = bridge.indexOf('\n  function cartAvailable', start);
  assert.ok(start >= 0 && end > start);

  function scenario(kind, enabled, occupied, duplicate, modules = ['pages', 'forum']) {
    const grid = {
      matches: () => kind === 'topics',
      getAttribute: () => null,
      classList: { remove() {}, add() {} },
    };
    const sourceRoot = { parentElement: grid };
    const controls = { parentElement: grid };
    const body = {};
    const host = {
      matches: () => true,
      querySelectorAll(selector) {
        if (selector.includes('data-fly-page-body')) return [body];
        return kind === 'workspace' && duplicate ? [source, {}] : [source];
      },
    };
    const slot = {
      children: occupied ? [{}] : [],
      textContent: '',
      namespaceURI: 'http://www.w3.org/1999/xhtml',
      closest: () => host,
      appendChild(node) { this.children.push(node); node.parentElement = this; },
    };
    const marker = kind === 'workspace' ? 'v1' : `${kind}-v1`;
    body.querySelectorAll = (selector) => selector.includes(`'${marker}'`) ? [slot] : [];
    const source = {
      getAttribute: (name) => enabled && name === `data-rustok-forum-${kind}-enabled` ? 'true' : null,
      querySelectorAll: (selector) => kind === 'topics' && selector.includes('data-rustok-forum-feed-controls-source')
        ? [controls]
        : selector.includes(`'${marker}'`) ? (duplicate ? [sourceRoot, {}] : [sourceRoot]) : [],
    };
    const script = { nonce: 'test', matches: () => true, parentElement: host };
    const admittedOwners = new Set();
    runInNewContext(bridge.slice(start, end) + '\nplaceForumWorkspace(script);', {
      script, enabledModules: () => new Set(modules), landingRoot: () => body,
      markOwnerSurface: node => admittedOwners.add(node),
    });
    if (kind === 'workspace') {
      assert.equal(admittedOwners.has(source), slot.children.includes(source));
      return slot.children.includes(source);
    }
    assert.equal(admittedOwners.has(sourceRoot), slot.children.includes(sourceRoot));
    return slot.children.includes(sourceRoot) && (kind !== 'topics' || slot.children.includes(controls));
  }
  for (const kind of ['categories', 'topics', 'opening', 'replies', 'outline', 'tags', 'composer', 'breadcrumbs', 'actions', 'new-topic', 'listing-header', 'feed-filters', 'related-topics']) {
    assert.equal(scenario(kind, true, false, false), true, kind);
    assert.equal(scenario(kind, false, false, false), false, kind);
    assert.equal(scenario(kind, true, true, false), false, kind);
    assert.equal(scenario(kind, true, false, true), false, kind);
    assert.equal(scenario(kind, true, false, false, ['pages']), false, kind);
  }
  assert.equal(scenario('workspace', true, false, false), true);
  assert.equal(scenario('workspace', true, true, false), false);
  assert.equal(scenario('workspace', true, false, true), false);
  assert.equal(scenario('workspace', true, false, false, ['pages']), false);
});

test('topic action block reuses route-owned handlers and gates', () => {
  const detail = readFileSync(new URL('./topic-detail-view.tsx', import.meta.url), 'utf8');
  const native = readFileSync(new URL('../../../../../../crates/modules/rustok-forum/storefront/src/ui/leptos.rs', import.meta.url), 'utf8');
  assert.equal(detail.match(/onClick=\{handleShare\}/g)?.length, 1);
  assert.match(detail, /slots\.actions \? createPortal\(<div lang=\{locale\}>\{topicActions\}<\/div>, slots\.actions\) : topicActions/);
  assert.match(detail, /navigator\.clipboard\.writeText\(forumTopicShareHref\(window\.location\.href\)\)/);
  assert.match(native, /<\/Suspense>[\s\S]*?data-rustok-forum-part-source="actions-v1"/);
  assert.match(native, /\(!block_layout\.actions\)\.then\(\|\| view!/);
  assert.equal(native.match(/<ReportControl is_topic=true/g)?.length, 1);
  assert.match(native, /\(read_state_available && scope\.can_write\(\)\)\.then/);
  assert.match(native, /\(can_reply && scope\.can_write\(\)\)\.then/);
  assert.match(native, /share_href: full_topic[\s\S]*?topic_href\(&topic\.id, &topic\.effective_locale, &topic\.slug\)/);
  assert.match(native, /clipboard\.write_text\(&url\)/);
});

test('native placement refreshes only the authoritative resources and retains stable controls', async () => {
  const { runInNewContext } = await import('node:vm');
  const bridge = readFileSync(new URL('../../../../../../crates/modules/rustok-page-builder/storefront/assets/fly-storefront-bridge.js', import.meta.url), 'utf8');
  const start = bridge.indexOf('  function placeForumWorkspace(script, previous) {');
  const end = bridge.indexOf('\n  function cartAvailable', start);
  assert.ok(start >= 0 && end > start);

  class Element {
    constructor(attributes = {}, children = [], tag = 'div') {
      this.attributes = attributes;
      this.children = [];
      this.parentElement = null;
      this.tag = tag;
      this.nodeType = 1;
      this.namespaceURI = 'http://www.w3.org/1999/xhtml';
      this.classList = { remove() {}, add() {} };
      children.forEach(child => this.appendChild(child));
    }
    get childNodes() { return this.children; }
    get textContent() { return this.children.map(child => child.textContent).join(''); }
    getAttribute(key) { return this.attributes[key] ?? null; }
    matches(selector) {
      return selector.split(',').some(part => {
        const head = part.split('[')[0].trim();
        if (head && head !== this.tag) return false;
        return [...part.matchAll(/\[([^=\]]+)(?:='([^']*)')?\]/g)].every(([, key, value]) =>
          value === undefined ? this.getAttribute(key) !== null : this.getAttribute(key) === value);
      });
    }
    closest(selector) {
      for (let node = this; node; node = node.parentElement) if (node.matches(selector)) return node;
      return null;
    }
    contains(node) {
      for (let candidate = node; candidate; candidate = candidate.parentElement) if (candidate === this) return true;
      return false;
    }
    querySelectorAll(selector) {
      if (selector.startsWith(':scope > ')) return this.children.filter(node => node.matches(selector.slice(9)));
      const descendants = node => node.children.flatMap(child => [child, ...descendants(child)]);
      return descendants(this).filter(node => node.matches(selector));
    }
    appendChild(node) {
      node.remove();
      this.children.push(node);
      node.parentElement = this;
    }
    remove() {
      if (this.parentElement) {
        this.parentElement.children = this.parentElement.children.filter(node => node !== this);
        this.parentElement = null;
      }
    }
  }

  const admittedOwners = new WeakSet();
  const mount = runInNewContext(bridge.slice(start, end) + '\nplaceForumWorkspace;', {
    enabledModules: () => new Set(['pages', 'forum']),
    landingRoot: element => element.closest('[data-fly-page-body]'),
    markOwnerSurface: node => admittedOwners.add(node),
  });
  const el = (attrs = {}, children = []) => new Element(attrs, children);
  const part = kind => el({ 'data-rustok-forum-part-source': kind + '-v1' });
  const fixture = (kinds, scope) => {
    const slots = Object.fromEntries(['v1', ...kinds.map(kind => kind + '-v1')].map(marker =>
      [marker, el({ 'data-rustok-forum-workspace': marker })]));
    const body = el({ 'data-fly-page-body': 'true' }, Object.values(slots));
    const source = el({
      'data-rustok-forum-workspace-source': 'true',
      ...Object.fromEntries(kinds.map(kind => ['data-rustok-forum-' + kind + '-enabled', 'true'])),
    }, [scope]);
    const host = el({
      'data-rustok-page-builder-storefront': 'true', 'data-page-builder-body': 'artifact',
      'data-rustok-published-forum': 'true',
    }, [body, source]);
    const script = new Element({ 'data-fly-storefront-bridge': 'true' }, [], 'script');
    script.nonce = 'verified';
    host.appendChild(script);
    return { slots, body, source, host, script };
  };

  const makeThread = () => {
    const tags = part('tags');
    const opening = part('opening');
    opening.appendChild(tags);
    const replies = part('replies');
    const outline = part('outline');
    const related = part('related-topics');
    const result = el({ 'data-rustok-forum-result-root': 'true' }, [opening, replies, outline, related]);
    return { tags, opening, replies, outline, related, result };
  };
  const makeScope = () => {
    const thread = makeThread();
    const composer = part('composer');
    const breadcrumbs = part('breadcrumbs');
    const actions = part('actions');
    const scope = el({ 'data-rustok-forum-scope-root': 'true' }, [thread.result, composer, breadcrumbs, actions]);
    return { thread, composer, breadcrumbs, actions, scope };
  };
  const initial = makeScope();
  const topic = fixture(['opening', 'tags', 'replies', 'outline', 'composer', 'breadcrumbs', 'actions', 'related-topics'], initial.scope);
  const state = mount(topic.script);
  assert.equal(topic.slots['v1'].children[0], topic.source);
  assert.equal(admittedOwners.has(topic.source), true);
  assert.equal(admittedOwners.has(initial.thread.replies), true);
  assert.equal(topic.slots['replies-v1'].children[0], initial.thread.replies);
  assert.equal(topic.slots['composer-v1'].children[0], initial.composer);
  assert.equal(topic.slots['related-topics-v1'].children[0], initial.thread.related);
  const updated = makeThread();
  initial.thread.result.remove();
  initial.scope.appendChild(updated.result);
  assert.equal(mount(topic.script, state), state);
  for (const key of ['tags', 'opening', 'replies', 'outline']) {
    assert.deepEqual(topic.slots[key + '-v1'].children, [updated[key]], key);
    assert.equal(initial.thread[key].parentElement, null, key);
  }
  assert.deepEqual(topic.slots['related-topics-v1'].children, [updated.related]);
  assert.equal(admittedOwners.has(updated.replies), true);
  assert.equal(initial.thread.related.parentElement, null);
  assert.equal(topic.slots['composer-v1'].children[0], initial.composer);
  assert.equal(topic.slots['breadcrumbs-v1'].children[0], initial.breadcrumbs);
  assert.equal(topic.slots['actions-v1'].children[0], initial.actions);

  // Error/empty response removes the obsolete owner nodes, but not the draft.
  updated.result.remove();
  mount(topic.script, state);
  assert.deepEqual(topic.slots['replies-v1'].children, []);
  assert.equal(topic.slots['composer-v1'].children[0], initial.composer);
  // An authored/foreign node is not erased to make room for a new live result.
  const foreign = el();
  topic.slots['replies-v1'].appendChild(foreign);
  const recovered = makeThread();
  initial.scope.appendChild(recovered.result);
  mount(topic.script, state);
  assert.deepEqual(topic.slots['replies-v1'].children, [foreign]);
  assert.equal(recovered.replies.parentElement, recovered.result);
  foreign.remove();

  const replacement = makeScope();
  initial.scope.remove();
  topic.source.appendChild(replacement.scope);
  mount(topic.script, state);
  assert.deepEqual(topic.slots['composer-v1'].children, [replacement.composer]);
  assert.equal(initial.composer.parentElement, null);
  assert.deepEqual(topic.slots['replies-v1'].children, [replacement.thread.replies]);

  // A marker inserted by live content after admission is never a new target.
  const noSlot = makeScope();
  const frozen = fixture(['actions'], noSlot.scope);
  frozen.slots['actions-v1'].remove();
  const frozenState = mount(frozen.script);
  const injected = el({ 'data-rustok-forum-workspace': 'actions-v1' });
  noSlot.scope.appendChild(injected);
  mount(frozen.script, frozenState);
  assert.deepEqual(injected.children, []);
  assert.equal(noSlot.actions.parentElement, noSlot.scope);

  const makeFeed = () => {
    const feed = part('topics');
    const categories = part('categories');
    const header = part('listing-header');
    const grid = el({ 'data-rustok-forum-feed-grid': 'true' }, [feed]);
    return { feed, categories, header, result: el({ 'data-rustok-forum-result-root': 'true' }, [header, grid, categories]) };
  };
  const oldFeed = makeFeed();
  const controls = el({ 'data-rustok-forum-feed-controls-source': 'true' });
  const scope = el({ 'data-rustok-forum-scope-root': 'true' }, [controls, oldFeed.result]);
  const listing = fixture(['categories', 'topics', 'listing-header'], scope);
  const feedState = mount(listing.script);
  const newFeed = makeFeed();
  oldFeed.result.remove();
  scope.appendChild(newFeed.result);
  mount(listing.script, feedState);
  assert.deepEqual(listing.slots['topics-v1'].children, [controls, newFeed.feed]);
  assert.deepEqual(listing.slots['categories-v1'].children, [newFeed.categories]);
  assert.equal(oldFeed.feed.parentElement, null);
  assert.deepEqual(listing.slots['listing-header-v1'].children, [newFeed.header]);
  assert.equal(oldFeed.header.parentElement, null);

  // A placed filter block receives the single stable control; the topics
  // block must move without trying to consume that same element.
  const separateFeed = makeFeed();
  const separateControls = part('feed-filters');
  const separateScope = el({ 'data-rustok-forum-scope-root': 'true' }, [separateControls, separateFeed.result]);
  const separate = fixture(['topics', 'feed-filters'], separateScope);
  const separateState = mount(separate.script);
  assert.deepEqual(separate.slots['topics-v1'].children, [separateFeed.feed]);
  assert.deepEqual(separate.slots['feed-filters-v1'].children, [separateControls]);
  const refreshedFeed = makeFeed();
  separateFeed.result.remove();
  separateScope.appendChild(refreshedFeed.result);
  mount(separate.script, separateState);
  assert.deepEqual(separate.slots['topics-v1'].children, [refreshedFeed.feed]);
  assert.deepEqual(separate.slots['feed-filters-v1'].children, [separateControls]);

  assert.match(bridge, /changedForumHosts\.add\(forumHost\)/);
  assert.match(bridge, /placeForumWorkspace\(placement\.script, placement\)/);
});

test('listing composer is placed once and uses the visible category without a second draft owner', () => {
  const listing = readFileSync(new URL('./forum-section.tsx', import.meta.url), 'utf8');
  const feed = readFileSync(new URL('./topic-feed.tsx', import.meta.url), 'utf8');
  const native = readFileSync(new URL('../../../../../../crates/modules/rustok-forum/storefront/src/ui/leptos.rs', import.meta.url), 'utf8');
  const nativeComposer = readFileSync(new URL('../../../../../../crates/modules/rustok-forum/storefront/src/ui/composer.rs', import.meta.url), 'utf8');
  assert.equal(listing.match(/<Composer\s/g)?.length, 1);
  assert.match(listing, /inlineNewTopic=\{slots.newTopic \? \(token \? forumNewTopicTarget\(categories, selectedCategoryId\)/);
  assert.match(listing, /slots\.newTopic \? createPortal\(<div lang=\{locale\}>\{listingComposer\}<\/div>, slots\.newTopic\) : listingComposer/);
  assert.match(listing, /hideNewTopic=\{Boolean\(slots.newTopic\)\}/);
  assert.equal(feed.match(/!hideNewTopic &&/g)?.length, 2);
  assert.match(composer, /openNewTopic\(\{ categoryId: inlineNewTopic.categoryId \}\)/);
  assert.match(composer, /embedded = state.mode === 'topic' \? inlineNewTopic !== undefined : inlineReplyTopic !== undefined/);
  assert.match(native, /<\/Suspense>[\s\S]*?data-rustok-forum-part-source="new-topic-v1"[\s\S]*?<ForumComposer inline_topic_target/);
  assert.match(native, /hide_new_topic=block_layout.new_topic/);
  assert.match(native, /inline_topic_page.with\(\|page\|[\s\S]*?filter\(\|\(key, _\)\| key == &current\)/);
  assert.match(native, /ForumNewTopicTarget::from_listing\(\s*page_key.0.as_deref\(\),\s*&data.categories.items/);
  assert.match(nativeComposer, /current.is_some_and\(\|target\| target.category_id == category_id\)[\s\S]*?state.open_topic\(category_id.clone\(\)\)/);
  assert.match(nativeComposer, /is_topic && selected_category.get_untracked\(\).is_empty\(\)/);
});

test('listing header moves the existing category presentation without duplicating it', () => {
  const listing = readFileSync(new URL('./forum-section.tsx', import.meta.url), 'utf8');
  const native = readFileSync(new URL('../../../../../../crates/modules/rustok-forum/storefront/src/ui/leptos.rs', import.meta.url), 'utf8');
  assert.equal(listing.match(/<ForumCategoryCover\s/g)?.length, 1);
  assert.match(listing, /slots\.listingHeader \? createPortal\(<div lang=\{locale\} className="min-w-0">\{listingHeader\}<\/div>, slots\.listingHeader\) : listingHeader/);
  assert.match(listing, /const listingHeader = \([\s\S]*?children.map\(child =>/);
  assert.equal(native.match(/<ForumCategoryContext\s/g)?.length, 1);
  assert.match(native, /!full_topic && !block_layout.listing_header/);
  assert.match(native, /data-rustok-forum-part-source=block_layout.listing_header.then_some\("listing-header-v1"\)/);
  assert.match(native, /placed_index = block_layout.listing_header && page_key.0.is_none\(\)/);
  assert.match(native, /block_layout.listing_header = false;/);
});

test('placed feed filters share the existing selection and are not duplicated', () => {
  const listing = readFileSync(new URL('./forum-section.tsx', import.meta.url), 'utf8');
  const feed = readFileSync(new URL('./topic-feed.tsx', import.meta.url), 'utf8');
  const native = readFileSync(new URL('../../../../../../crates/modules/rustok-forum/storefront/src/ui/leptos.rs', import.meta.url), 'utf8');
  assert.match(listing, /hideFilters=\{Boolean\(slots.feedFilters\)\}/);
  assert.match(listing, /slots.feedFilters && createPortal\(<div lang=\{locale\} className="min-w-0 space-y-3">\{feedControls\}<\/div>, slots.feedFilters\)/);
  assert.match(listing, /const feedControls = \([\s\S]*?setActiveView\('topics'\); setSearchQuery\(query\);[\s\S]*?setActiveView\('topics'\); setActiveTab\(tab\);/);
  assert.match(feed, /!hideFilters && <TopicFeedControls/);
  assert.equal(feed.match(/type="search"/g)?.length, 1);
  assert.equal(native.match(/<ForumFeedControls\s/g)?.length, 1);
  assert.match(native, /data-rustok-forum-feed-controls-source=\(block_layout.topics && !block_layout.feed_filters\)/);
  assert.match(native, /data-rustok-forum-part-source=block_layout.feed_filters.then_some\("feed-filters-v1"\)/);
  assert.match(native, /block_layout.feed_filters = false;/);
});

test('related discussions use the full-topic owner and do not leak an earlier viewer page', () => {
  const detail = readFileSync(new URL('./topic-detail-view.tsx', import.meta.url), 'utf8');
  const native = readFileSync(new URL('../../../../../../crates/modules/rustok-forum/storefront/src/ui/leptos.rs', import.meta.url), 'utf8');
  assert.match(detail, /relatedKey = auth && confirmedTopic \? JSON.stringify\(\[contentKey, confirmedTopic.categoryId\]\)/);
  assert.match(detail, /fetchStorefrontTopics\(\{[\s\S]*?categoryId: confirmedTopic.categoryId/);
  assert.match(detail, /!cancelled && relatedKeyRef.current === relatedKey/);
  assert.match(detail, /relatedPage\?\.key === relatedKey \? relatedPage.items : \[\]/);
  assert.match(detail, /slots.relatedTopics \? createPortal\(<div lang=\{locale\}>\{relatedBlock\}<\/div>, slots.relatedTopics\) : relatedBlock/);
  assert.match(native, /forum_related_topic_rows\(&topics.items, &topic.id, &topic.category_id\)/);
  assert.match(native, /full_topic && !related_rows.is_empty\(\)/);
  assert.match(native, /block_layout.related_topics = false;/);
});
