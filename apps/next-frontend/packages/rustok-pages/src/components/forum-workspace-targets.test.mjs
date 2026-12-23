import test from 'node:test';
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { resolveForumWorkspaceTargets, selectForumWorkspaceTargets } from './forum-workspace-targets.ts';

class Element {
  constructor(attributes = {}, children = []) {
    this.attributes = attributes;
    this.children = [];
    this.parentElement = null;
    this.namespaceURI = 'http://www.w3.org/1999/xhtml';
    this.textContent = '';
    children.forEach(child => this.appendChild(child));
  }
  getAttribute(key) { return this.attributes[key] ?? null; }
  matches(selector) {
    return [...selector.matchAll(/\[([^=\]]+)(?:=['"]([^'"]*)['"])?\]/g)]
      .every(([, key, value]) => value === undefined
        ? this.getAttribute(key) !== null : this.getAttribute(key) === value);
  }
  closest(selector) {
    for (let node = this; node; node = node.parentElement) {
      if (node.matches(selector)) return node;
    }
    return null;
  }
  contains(node) {
    for (let cursor = node; cursor; cursor = cursor.parentElement) if (cursor === this) return true;
    return false;
  }
  querySelectorAll(selector) {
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

const slot = (marker, children = []) => new Element({ 'data-rustok-forum-workspace': marker }, children);
const body = (...children) => new Element({ 'data-fly-page-body': 'true' }, children);

test('only empty released targets are admitted, including all fourteen markers', () => {
  const workspace = slot('v1');
  const categories = slot('categories-v1');
  const topics = slot('topics-v1');
  const opening = slot('opening-v1');
  const replies = slot('replies-v1');
  const outline = slot('outline-v1');
  const tags = slot('tags-v1');
  const composer = slot('composer-v1');
  const breadcrumbs = slot('breadcrumbs-v1');
  const actions = slot('actions-v1');
  const newTopic = slot('new-topic-v1');
  const listingHeader = slot('listing-header-v1');
  const feedFilters = slot('feed-filters-v1');
  const relatedTopics = slot('related-topics-v1');
  const landing = body(workspace, categories, topics, opening, replies, outline, tags, composer, breadcrumbs, actions, newTopic, listingHeader, feedFilters, relatedTopics);
  assert.deepEqual(resolveForumWorkspaceTargets(landing), {
    workspace, categories, topics, opening, replies, outline, tags, composer, breadcrumbs, actions, newTopic, listingHeader, feedFilters, relatedTopics,
  });
  const occupied = slot('actions-v1', [new Element()]);
  const nested = new Element({ 'data-fly-page-body': 'true' }, [slot('topics-v1')]);
  const nestedLanding = new Element({ 'data-rustok-page-builder-storefront': 'true' }, [slot('tags-v1')]);
  assert.deepEqual(resolveForumWorkspaceTargets(body(occupied, nested, nestedLanding)), {});
});

test('a CSS-only revision retains exact occupied owner targets but excludes the live subtree', () => {
  const workspace = slot('v1');
  const composer = slot('composer-v1');
  const newTopic = slot('new-topic-v1');
  const listingHeader = slot('listing-header-v1');
  const feedFilters = slot('feed-filters-v1');
  const relatedTopics = slot('related-topics-v1');
  const landing = body(workspace, composer, newTopic, listingHeader, feedFilters, relatedTopics);
  const prior = resolveForumWorkspaceTargets(landing);
  const live = new Element({ 'data-rustok-forum-live-workspace': 'true' }, [slot('opening-v1')]);
  workspace.appendChild(live);
  composer.appendChild(new Element({}, [slot('actions-v1')]));
  assert.deepEqual(resolveForumWorkspaceTargets(landing, prior), { workspace, composer, newTopic, listingHeader, feedFilters, relatedTopics });
  const listing = selectForumWorkspaceTargets(landing, prior, true, false);
  assert.deepEqual(listing, { workspace, newTopic, listingHeader, feedFilters });
  const thread = selectForumWorkspaceTargets(landing, prior, false, true);
  assert.deepEqual(thread, { workspace, composer, relatedTopics });
  assert.equal(thread.composer, composer);
});

test('replacement HTML admits new exact targets and never returns detached old targets', () => {
  const workspace = slot('v1');
  const replies = slot('replies-v1');
  const landing = body(workspace, replies);
  const prior = resolveForumWorkspaceTargets(landing);
  workspace.remove();
  replies.remove();
  const newWorkspace = slot('v1');
  const newReplies = slot('replies-v1');
  landing.appendChild(newWorkspace);
  landing.appendChild(newReplies);
  assert.deepEqual(selectForumWorkspaceTargets(landing, prior, false, true), {});
  const next = resolveForumWorkspaceTargets(landing, prior);
  assert.deepEqual(next, { workspace: newWorkspace, replies: newReplies });
  assert.notEqual(next.workspace, workspace);
  assert.equal(selectForumWorkspaceTargets(landing, next, true, false).replies, undefined);
});

test('the live owner uses one persistent portal container across revision and fallback changes', () => {
  const portal = readFileSync(new URL('./published-forum-workspace-portal.tsx', import.meta.url), 'utf8');
  const section = readFileSync(new URL('./published-section-home.tsx', import.meta.url), 'utf8');
  assert.match(portal, /rootRef\.current \?\? document\.createElement\("div"\)/);
  assert.match(portal, /if \(root\.parentElement !== destination\) destination\.appendChild\(root\)/);
  assert.match(portal, /createPortal\(children, placement\.root\)/);
  assert.match(portal, /\[artifactKey, allowPlacement, allowParts, allowThreadParts\]/);
  assert.match(portal, /admission\.artifactKey !== artifactKey/);
  assert.match(section, /return workspace \? renderForum\(\) : fallback/);
  assert.match(section, /if \(workspace\) return renderForum\(content, landing\.artifactHash, placedForum\)/);
  assert.doesNotMatch(section, /key=\{[^}]*placedForum/);
  assert.match(portal, /ForumLayoutRevision.Provider value=\{placement\?\.revision/);
  const detail = readFileSync('apps/next-frontend/packages/rustok-forum/src/components/topic-detail-view.tsx', 'utf8');
  const preview = readFileSync('apps/next-frontend/packages/rustok-forum/src/components/thread-panel.tsx', 'utf8');
  assert.match(detail, /layoutKey = JSON.stringify\(\[layoutRevision, Boolean\(slots.opening\)/);
  assert.match(preview, /layoutKey = useForumLayoutRevision\(\)/);
});
