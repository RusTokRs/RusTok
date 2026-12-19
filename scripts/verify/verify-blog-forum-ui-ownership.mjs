#!/usr/bin/env node

import fs from 'node:fs';

function read(path) {
  return fs.readFileSync(path, 'utf8').replace(/\r\n/g, '\n');
}

function fail(message) {
  console.error(`[verify-blog-forum-ui-ownership] ${message}`);
  process.exit(1);
}

function requireFile(path) {
  if (!fs.existsSync(path)) fail(`${path} is missing`);
  return read(path);
}

function requireAbsent(path) {
  if (fs.existsSync(path)) fail(`${path} must be absent from the canonical owner split`);
}

function hasAll(text, markers, label) {
  for (const marker of markers) {
    const found = marker instanceof RegExp ? marker.test(text) : text.includes(marker);
    if (!found) fail(`${label} missing ${marker}`);
  }
}

function hasNone(text, markers, label) {
  for (const marker of markers) {
    if (text.includes(marker)) fail(`${label} contains forbidden ${marker}`);
  }
}

const evidencePath =
  'crates/modules/rustok-blog/contracts/evidence/blog-forum-ui-ownership.json';
const evidence = JSON.parse(requireFile(evidencePath));
if (
  evidence.schema_version !== 1 ||
  evidence.module !== 'blog' ||
  evidence.surface !== 'next_admin_forum_ui_ownership' ||
  evidence.status !== 'verified' ||
  evidence.compile_policy !== 'next_typecheck'
) {
  fail('evidence identity/status drift');
}

const blogIndex = requireFile('apps/next-admin/packages/blog/src/index.ts');
const blogNav = requireFile('apps/next-admin/packages/blog/src/nav.ts');
const blogPostForm = requireFile(
  'apps/next-admin/packages/blog/src/components/post-form.tsx'
);
const blogApi = requireFile('apps/next-admin/packages/blog/src/api/posts.ts');
const forumIndex = requireFile('apps/next-admin/packages/forum/src/index.ts');
const forumNav = requireFile('apps/next-admin/packages/forum/src/nav.ts');
const forumApi = requireFile('apps/next-admin/packages/forum/src/api/forum.ts');
const forumEditor = requireFile(
  'apps/next-admin/packages/forum/src/components/forum-reply-editor.tsx'
);
const forumTopicEditor = requireFile(
  'apps/next-admin/packages/forum/src/components/forum-topic-editor.tsx'
);
const forumTopicEditorCore = requireFile('apps/next-admin/packages/forum/src/core/topic-editor.ts');
const sharedEditor = requireFile(
  'apps/next-admin/src/shared/ui/rich-text-editor.tsx'
);
const sharedFormInput = requireFile(
  'apps/next-admin/src/shared/ui/forms/form-input.tsx'
);
const sharedFormSelect = requireFile(
  'apps/next-admin/src/shared/ui/forms/form-select.tsx'
);
const sharedFormTypes = requireFile(
  'apps/next-admin/src/shared/types/base-form.ts'
);
const modulesIndex = requireFile('apps/next-admin/src/modules/index.ts');
const forumPage = requireFile(
  'apps/next-admin/src/app/dashboard/forum/reply/page.tsx'
);
const forumTopicPage = requireFile(
  'apps/next-admin/src/app/dashboard/forum/topic/page.tsx'
);
const forumReplyComposer = requireFile('apps/next-admin/packages/forum/src/pages/reply-composer.tsx');
const forumTopicComposer = requireFile('apps/next-admin/packages/forum/src/pages/topic-composer.tsx');

for (const path of [
  'apps/next-admin/packages/blog/src/api/forum.ts',
  'apps/next-admin/packages/blog/src/components/forum-reply-editor.tsx',
  'apps/next-admin/packages/blog/src/components/rt-json-format.ts',
  'apps/next-admin/packages/blog/src/components/rich-text-editor.tsx',
  'apps/next-admin/packages/forum/src/components/rt-json-format.ts'
]) {
  requireAbsent(path);
}

hasAll(blogIndex, ["id: 'blog'", "export { blogNavItems } from './nav'"], 'Blog index');
hasNone(
  blogIndex,
  ["name: 'Forum'", 'forumNav', 'ForumReplyEditor', "./api/forum", 'RichTextEditor'],
  'Blog index'
);
hasNone(blogNav, ['forumNavItems', "title: 'Forum'", '/dashboard/forum'], 'Blog navigation');
hasAll(
  blogPostForm,
  [
    "@/shared/ui/rich-text-editor",
    "profile='article'",
    'initialData?.requestedLocale',
    'targetPostCopy(initialData)',
    'contentLocale={contentLocale}'
  ],
  'Blog post form'
);
if (!/<Button\s+type=['"]submit['"]\s+disabled=\{\s*form\.formState\.isSubmitting\s*\|\|\s*writeAcknowledged\s*\|\|\s*journalBlocked\s*\}/.test(blogPostForm)) {
  fail('Blog post submit must stay disabled while submitting, after acknowledgement, or when the edit journal is blocked');
}
hasNone(blogPostForm, ["./rich-text-editor"], 'Blog post form');
hasAll(
  blogApi,
  ['requestedLocale: string;', 'effectiveLocale: string;'],
  'Blog GraphQL adapter'
);

hasAll(
  forumIndex,
  ["id: 'forum'", 'registerAdminModule', 'navItems: [forumNav]', 'forumNav', 'ForumReplyEditor', 'ForumTopicEditor', "export { ForumReplyComposer } from './pages/reply-composer'", "export { ForumTopicComposer } from './pages/topic-composer'", "export * from './api/forum'"],
  'Forum index'
);
hasAll(
  forumNav,
  ["title: 'Forum'", '/dashboard/forum/topic', '/dashboard/forum/reply'],
  'Forum navigation'
);
hasAll(
  forumApi,
  [
    'export interface GqlOpts',
    'listForumCategories',
    'listForumTopics',
    'getForumTopic',
    'createForumTopic',
    'updateForumTopic',
    'body: RichTextDocument;',
    'createForumReply',
    'content: RichTextDocument;',
    'effectiveLocale: string;',
    'export interface ForumTopicSummary extends ForumTopicMergeCandidate {',
    'locale: string;\n  effectiveLocale: string;\n  slug: string;'
  ],
  'Forum GraphQL adapter'
);
const topicSelectorFields = /query\s+AdminForumTopics\s*\([^)]*\)\s*\{\s*forumTopics\s*\([^)]*\)\s*\{\s*items\s*\{([^{}]+)\}/.exec(forumApi)?.[1]?.trim().split(/\s+/) ?? [];
for (const field of ['id', 'locale', 'effectiveLocale', 'title']) {
  if (!topicSelectorFields.includes(field)) fail(`Forum GraphQL adapter missing ${field} in the admin topic selector`);
}
hasNone(
  forumApi,
  ['contentFormat', 'contentJson', 'bodyFormat', 'rt_json', 'markdown'],
  'Forum GraphQL adapter'
);
hasAll(
  forumEditor,
  [
    "@/shared/ui/rich-text-editor",
    "profile='discussion'",
    "from '../api/forum'",
    'initialContentLocale: string;',
    'defaultValues: { locale: initialContentLocale }',
    'validateRichTextDocument',
    'richTextDocumentHasText',
    'contentLocale={contentLocale}',
    'disabled={form.formState.isSubmitting}',
    'const submittedDocument = documentRef.current;',
    'content: submittedDocument',
    "dir='ltr'"
  ],
  'Forum reply editor'
);
hasAll(
  forumTopicEditor,
  [
    "@/shared/ui/rich-text-editor",
    "profile='discussion'",
    "from '../api/forum'",
    'initialData?.requestedLocale',
    /topicEditorSeed\(\s*initialData,\s*initialData\?\.requestedLocale\s*\?\?\s*hostLocale\s*,/,
    "from '../core/topic-editor'",
    'validateRichTextDocument',
    'richTextDocumentHasText',
    'contentLocale={contentLocale}',
    /const editorBusy\s*=\s*switchingLocale\s*\|\|\s*moderationBusy\s*\|\|\s*form\.formState\.isSubmitting\s*;/,
    'disabled={editorBusy}',
    'createForumTopic',
    'updateForumTopic',
    'lang={contentLocale}',
    "dir='auto'",
    "dir='ltr'",
    'lang: category.effectiveLocale',
    "dir: 'auto' as const"
  ],
  'Forum topic editor'
);
hasAll(
  forumTopicEditorCore,
  [
    'export function topicEditorSeed(',
    'topicContentLocale(detail.requestedLocale) !== active',
    'topicContentLocale(detail.effectiveLocale) === active',
    "title: exact?.title ?? ''",
    'body: exact?.body.document ?? emptyRichTextDocument()'
  ],
  'Forum topic editor locale policy'
);
hasNone(
  forumTopicEditor,
  [
    'packages/blog',
    '../api/posts',
    './rich-text-editor',
    './rt-json-format',
    'rt_json_v1',
    'markdown'
  ],
  'Forum topic editor'
);
hasNone(
  forumEditor,
  [
    'packages/blog',
    "../api/posts",
    "./rich-text-editor",
    "./rt-json-format",
    'normalizeRtJsonPayload',
    'stringifyRtDoc',
    'rt_json_v1',
    'useLocale',
    'hostLocale'
  ],
  'Forum reply editor'
);
hasAll(
  sharedEditor,
  [
    "from '@rustok/richtext/react'",
    'profile: RichTextProfileId;',
    'contentLocale: string;',
    'disabled?: boolean;',
    'contentLocale={contentLocale}',
    "frameUrl='/richtext/frame'"
  ],
  'Shared richtext adapter'
);
hasAll(
  sharedFormTypes,
  ['lang?: string;', "dir?: 'auto' | 'ltr' | 'rtl';"],
  'Shared form option type'
);
hasAll(
  sharedFormInput,
  [
    'lang?: string;',
    "dir?: 'auto' | 'ltr' | 'rtl';",
    'lang={lang}',
    'dir={dir}'
  ],
  'Shared form input bidi boundary'
);
hasAll(
  sharedFormSelect,
  ['<span lang={option.lang} dir={option.dir}>'],
  'Shared form select bidi boundary'
);
hasAll(modulesIndex, ["import '@rustok/blog-admin';", "import '@rustok/forum-admin';"], 'Host module registration');
for (const [route, composer, label] of [
  [forumPage, 'ForumReplyComposer', 'Forum route'],
  [forumTopicPage, 'ForumTopicComposer', 'Forum topic route'],
]) {
  hasAll(route, [`import { ${composer} } from '@rustok/forum-admin'`, `<${composer}`, "readRouteSelection(params, 'topic_id')"], label);
  hasNone(route, ['packages/blog/src', 'selectedTopic.title'], label);
}
hasAll(
  forumReplyComposer,
  [
    'ForumReplyEditor',
    'listForumTopics',
    'getForumTopic',
    'selectedTopicSummary.locale',
    'initialContentLocale={selectedTopic.effectiveLocale}',
    'lang={topic.effectiveLocale}',
    "dir='auto'"
  ],
  'Forum route'
);
hasNone(forumReplyComposer, ['packages/blog/src', 'selectedTopic.title'], 'Forum reply composer');
hasAll(
  forumTopicComposer,
  [
    'ForumTopicEditor',
    'listForumCategories',
    'listForumTopics',
    'getForumTopic',
    'selectedTopicSummary.locale',
    'lang={topic.effectiveLocale}',
    "dir='auto'",
    'Edit the selected forum topic translation.'
  ],
  'Forum topic route'
);
hasNone(forumTopicComposer, ['packages/blog/src', 'selectedTopic.title'], 'Forum topic composer');

if (
  evidence.owner_package !== 'apps/next-admin/packages/forum/src' ||
  evidence.former_owner_package !== 'apps/next-admin/packages/blog/src' ||
  evidence.shared_richtext_adapter !==
    'apps/next-admin/src/shared/ui/rich-text-editor.tsx' ||
  evidence.topic_route !==
    'apps/next-admin/src/app/dashboard/forum/topic/page.tsx' ||
  evidence.verifier !== 'scripts/verify/verify-blog-forum-ui-ownership.mjs'
) {
  fail('evidence path drift');
}

const packageJson = JSON.parse(requireFile('package.json'));
if (
  packageJson.scripts?.['verify:blog:forum-ui-ownership'] !==
  'node scripts/verify/verify-blog-forum-ui-ownership.mjs'
) {
  fail('package verifier command drift');
}
if (
  packageJson.scripts?.['test:verify:blog:forum-ui-ownership'] !==
  'node scripts/verify/verify-blog-forum-ui-ownership.test.mjs'
) {
  fail('package self-test command drift');
}
if (!packageJson.scripts?.['verify:blog:fba']?.includes('verify:blog:forum-ui-ownership')) {
  fail('Blog FBA aggregate does not include Forum ownership verifier');
}
if (!packageJson.scripts?.['test:verify:blog:fba']?.includes('test:verify:blog:forum-ui-ownership')) {
  fail('Blog FBA self-test aggregate does not include Forum ownership fixture');
}
requireFile('scripts/verify/verify-blog-forum-ui-ownership.test.mjs');

console.log(
  '[verify-blog-forum-ui-ownership] Forum owns its Next admin navigation, API, canonical richtext editors, plain-text content-locale bidi boundary, and locale-aware topic selectors; Blog and Forum share only approved UI primitives'
);
