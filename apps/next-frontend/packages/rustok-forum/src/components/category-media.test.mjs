import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import test from 'node:test';

test('categories and children display admitted images and optional covers with fallbacks', () => {
  const api = readFileSync(new URL('../api/forum.ts', import.meta.url), 'utf8');
  const overview = readFileSync(new URL('./category-overview.tsx', import.meta.url), 'utf8');
  const section = readFileSync(new URL('./forum-section.tsx', import.meta.url), 'utf8');
  const media = readFileSync(new URL('./category-media.tsx', import.meta.url), 'utf8');
  assert.match(api, /icon color imageUrl coverUrl parentId/);
  assert.match(overview, /url=\{category\.imageUrl\}/);
  assert.match(overview, /url=\{category\.coverUrl\}/);
  assert.match(overview, /url=\{sub\.imageUrl\}/);
  assert.match(section, /url=\{child\.imageUrl\}/);
  assert.match(media, /fallback/);
  assert.match(media, /onError=\{\(\) => setFailed\(true\)\}/);
  assert.doesNotMatch(media, /mediaId|\/api\/media/);
});

test('topic thumbnails use the admitted owner URL on both feed variants and hide failed images', () => {
  const api = readFileSync(new URL('../api/forum.ts', import.meta.url), 'utf8');
  const feed = readFileSync(new URL('./topic-feed.tsx', import.meta.url), 'utf8');
  for (const name of ['STOREFRONT_TOPICS_QUERY', 'STOREFRONT_UNREAD_TOPICS_QUERY']) {
    const query = api.match(new RegExp('const ' + name + ' = `([^`]+)`;'))?.[1];
    assert.ok(query);
    assert.match(query, /\bcoverUrl\b/);
  }
  assert.match(feed, /topic\.coverUrl && <TopicCoverThumbnail/);
  assert.match(feed, /onError=\{\(\) => setFailed\(true\)\}/);
  assert.match(feed, /<AuthorBadge authorId=\{topic\.authorId\}/);
});

test('topic cover editor uses explicit clear and owner revision tokens', () => {
  const api = readFileSync(new URL('../api/forum.ts', import.meta.url), 'utf8');
  const detail = readFileSync(new URL('./topic-detail-view.tsx', import.meta.url), 'utf8');
  const editor = readFileSync(new URL('./topic-cover-editor.tsx', import.meta.url), 'utf8');
  assert.match(api, /expectedSourceRevision: snapshot\.sourceRevision/);
  assert.match(api, /expectedRelationRevision: snapshot\.relationRevision/);
  assert.match(detail, /token && topic\.canManageCover && <TopicCoverEditor key=\{contentKey\}/);
  assert.match(editor, /selected \|\| null/);
  assert.match(editor, /auth\.isCurrent\(\)/);
});

test('full discussion and preview show the admitted cover and update it only after a receipt', () => {
  const api = readFileSync(new URL('../api/forum.ts', import.meta.url), 'utf8');
  const detail = readFileSync(new URL('./topic-detail-view.tsx', import.meta.url), 'utf8');
  const preview = readFileSync(new URL('./thread-panel.tsx', import.meta.url), 'utf8');
  const editor = readFileSync(new URL('./topic-cover-editor.tsx', import.meta.url), 'utf8');
  assert.match(api, /canManageCover coverUrl/);
  assert.match(api, /mediaId coverUrl sourceRevision relationRevision/);
  assert.match(detail, /<ForumTopicCoverBanner url=\{coverOverride\?\.key === contentKey/);
  assert.match(preview, /<ForumTopicCoverBanner url=\{topic\.coverUrl\}/);
  assert.match(editor, /onCoverChange\(cover\.coverUrl \?\? null\)/);
});

test('topic card images and status badges remain distinct on both storefronts', () => {
  const next = readFileSync(new URL('./topic-feed.tsx', import.meta.url), 'utf8');
  const leptos = readFileSync(new URL('../../../../../../crates/modules/rustok-forum/storefront/src/ui/topic_feed.rs', import.meta.url), 'utf8');
  for (const source of [next, leptos]) {
    assert.match(source, /min-w-0 grow basis-48/);
    assert.match(source, /ms-auto flex max-w-full shrink-0 flex-wrap/);
    assert.match(source, /aria-hidden="true" class(?:Name)?="h-1.5 w-1.5 shrink-0 rounded-full bg-current"/);
  }
  assert.match(next, /<Pin [^>]*aria-hidden="true"/);
  assert.match(next, /<Lock [^>]*aria-hidden="true"/);
  assert.match(leptos, /<Icon name=IconName::Pin size=12/);
  assert.match(leptos, /<Icon name=IconName::Lock size=12/);
});

test('upload selects only an image re-admitted by the author editor and never saves a cover automatically', () => {
  const next = readFileSync(new URL('./topic-cover-editor.tsx', import.meta.url), 'utf8');
  const leptos = readFileSync(new URL('../../../../../../crates/modules/rustok-forum/storefront/src/ui/topic_cover.rs', import.meta.url), 'utf8');
  const nextUpload = next.slice(next.indexOf('async function upload('), next.indexOf('async function save('));
  const leptosUpload = leptos.slice(leptos.indexOf('let on_upload = move'), leptos.indexOf('let on_upload = |_'));
  assert.match(nextUpload, /uploadForumCoverImage[\s\S]*fetchForumTopicCoverEditor[\s\S]*choices\.some\(choice => choice\.id === uploadedId\)/);
  assert.doesNotMatch(nextUpload, /saveForumTopicCover/);
  assert.match(leptosUpload, /upload_cover_image[\s\S]*load_cover_editor[\s\S]*choices\.iter\(\)\.any\(\|choice\| choice\.id == uploaded_id\)/);
  assert.doesNotMatch(leptosUpload, /save_cover\(/);
});

test('pending uploaded cover is selected only after a later admitted read', () => {
  const next = readFileSync(new URL('./topic-cover-editor.tsx', import.meta.url), 'utf8');
  const leptos = readFileSync(new URL('../../../../../../crates/modules/rustok-forum/storefront/src/ui/topic_cover.rs', import.meta.url), 'utf8');
  assert.match(next, /pendingUpload\.current = \{ scope: uploadScope, id: uploadedId \}/);
  assert.match(next, /pendingId !== null && editor\.canChoose && editor\.choices\.some/);
  assert.match(leptos, /pending_upload\.try_set\(Some\(uploaded_id\.clone\(\)\)\)/);
  assert.match(leptos, /pending_id\.as_ref\(\)\.is_some_and[\s\S]*editor\.can_choose && editor\.choices\.iter\(\)\.any/);
});

test('cover editor cannot discard an in-flight upload or save by closing or reloading', () => {
  const next = readFileSync(new URL('./topic-cover-editor.tsx', import.meta.url), 'utf8');
  const leptos = readFileSync(new URL('../../../../../../crates/modules/rustok-forum/storefront/src/ui/topic_cover.rs', import.meta.url), 'utf8');
  assert.match(next, /aria-expanded=\{open\} disabled=\{busy\}\s+onClick=\{\(\) => \{ if \(!busy\) setOpen/);
  assert.match(next, /disabled=\{busy\} className="text-sm underline disabled:opacity-50"\s+onClick=\{\(\) => \{ if \(!busy\) setReload/);
  assert.match(leptos, /aria-expanded=move \|\| open\.get\(\)\s+disabled=move \|\| busy\.get\(\)[\s\S]*?on:click=move \|_\| \{\s+if busy\.get_untracked\(\) \{\s+return;/);
  assert.match(leptos, /disabled=move \|\| busy\.get\(\)\s+class="text-sm underline disabled:opacity-50" on:click=move \|_\| load\.run\(\(\)\)/);
});

test('category cards keep their image, long labels and counters within narrow layouts', () => {
  const next = readFileSync(new URL('./category-overview.tsx', import.meta.url), 'utf8');
  const leptos = readFileSync(new URL('../../../../../../crates/modules/rustok-forum/storefront/src/ui/category_overview.rs', import.meta.url), 'utf8');
  for (const source of [next, leptos]) {
    assert.match(source, /relative w-full min-w-0 max-w-sm sm:flex-1 sm:basis-48/);
    assert.match(source, /flex min-w-0 grow basis-40 items-start gap-3/);
    assert.match(source, /ms-auto max-w-full rounded-full/);
    assert.match(source, /group\/sub inline-flex min-w-0 max-w-full/);
    assert.match(source, /min-w-0 \[overflow-wrap:anywhere\]/);
    assert.match(source, /flex flex-wrap items-center justify-between gap-2 border-t/);
  }
  const rail = readFileSync(new URL('./category-rail.tsx', import.meta.url), 'utf8');
  const section = readFileSync(new URL('./forum-section.tsx', import.meta.url), 'utf8');
  const rustSection = readFileSync(new URL('../../../../../../crates/modules/rustok-forum/storefront/src/ui/leptos.rs', import.meta.url), 'utf8');
  assert.match(rail, /min-w-0 \[overflow-wrap:anywhere\][^>]*>\{category.name\}/);
  assert.match(rail, /max-w-full rounded-full border border-border px-2[^"]*\[overflow-wrap:anywhere\]/);
  assert.match(rail, /\{topicCountLabel\}/);
  assert.match(section, /min-w-0 \[overflow-wrap:anywhere\][^>]*>\{child.name\}/);
  assert.match(rustSection, /min-w-0 \[overflow-wrap:anywhere\][^>]*>\{card.name\}/);
  assert.match(rustSection, /min-w-0 \[overflow-wrap:anywhere\][^>]*>\{category.name\}/);
});

test('overview text isolates authored languages without assigning fallback text the content locale', () => {
  const next = readFileSync(new URL('./category-overview.tsx', import.meta.url), 'utf8');
  const leptos = readFileSync(new URL('../../../../../../crates/modules/rustok-forum/storefront/src/ui/category_overview.rs', import.meta.url), 'utf8');
  assert.match(next, /<bdi lang=\{category.effectiveLocale\} dir="auto">\{category.name\}/);
  assert.match(next, /lang=\{description \? category.effectiveLocale : undefined\} dir=\{description \? "auto" : undefined\}/);
  assert.match(next, /description \?\? forum\('noSectionDescription'\)/);
  assert.match(next, /<bdi lang=\{segment.effectiveLocale\} dir="auto">\{segment.name\}/);
  assert.match(leptos, /<bdi lang=title_lang dir="auto">\{category.name.clone\(\)\}/);
  assert.match(leptos, /description.as_ref\(\).map\(\|_\| content_lang.clone\(\)\)/);
  assert.match(leptos, /<p lang=description_lang dir=description_dir/);
  assert.match(leptos, /<bdi lang=segment.effective_locale dir="auto">\{segment.name\}/);
  for (const source of [next, leptos]) {
    assert.match(source, /<bdi dir="ltr" class(?:Name)?="font-mono/);
    assert.match(source, /inset-y-0 start-0/);
    assert.match(source, /rtl:rotate-180/);
  }
});

test('category overview counts use the interface locale in both storefronts', () => {
  const next = readFileSync(new URL('./category-overview.tsx', import.meta.url), 'utf8');
  const leptos = readFileSync(new URL('../../../../../../crates/modules/rustok-forum/storefront/src/ui/category_overview.rs', import.meta.url), 'utf8');
  const host = readFileSync(new URL('../../../../../../crates/modules/rustok-forum/storefront/src/ui/leptos.rs', import.meta.url), 'utf8');
  assert.match(host, /locale=overview_locale.get_value\(\)/);
  const assertCountMessage = (catalog, key, locale) => {
    const message = catalog.match(new RegExp('^' + key + ' =([^\\r\\n]*(?:\\r?\\n[ \\t]+[^\\r\\n]*)*)', 'm'))?.[1];
    assert.ok(message, key + ' missing in ' + locale);
    assert.match(message, /\{ \$count \}/);
    if (locale === 'en') {
      assert.match(message, /\{ \$count ->/);
      assert.match(message, /\[one\][^\r\n]*\{ \$count \}/);
      assert.match(message, /\*\[other\][^\r\n]*\{ \$count \}/);
    }
  };
  for (const key of ['RootCount', 'TotalCount', 'SubcategoryCount', 'TopicCount', 'ReplyCount']) {
    assert.ok(next.includes("forum('category" + key + "', { count:"));
    assert.ok(leptos.includes('"forum.categories.overview' + key + '"'));
    for (const locale of ['en', 'ru', 'fr']) {
      const catalog = readFileSync(new URL('../../../../messages/' + locale + '.ftl', import.meta.url), 'utf8');
      assertCountMessage(catalog, 'Forum-category' + key, locale);
    }
    for (const locale of ['en', 'ru', 'ar']) {
      const catalog = readFileSync(new URL('../../../../../../crates/modules/rustok-forum/storefront/locales/' + locale + '.ftl', import.meta.url), 'utf8');
      assertCountMessage(catalog, 'forum-categories-overview' + key, locale);
    }
  }
  assert.match(next, /forum\('categoryTotalsHint'\)/);
  assert.match(leptos, /forum.categories.overviewTotalsHint/);
});
