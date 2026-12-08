import { canonicalizeLocale } from '@rustok/next-fluent/utils';
import { emptyRichTextDocument, type RichTextDocument } from '@rustok/richtext';
import type { ForumTopicDetail } from '../api/forum';

export interface TopicEditorFields {
  locale: string;
  categoryId: string;
  title: string;
  slug?: string;
  tags?: string;
}

export interface TopicEditorSeed {
  expectedSourceRevisionId: string | null;
  fields: TopicEditorFields;
  body: RichTextDocument;
}

export function topicContentLocale(value: string): string | undefined {
  if (
    !value.trim() ||
    value.trim().startsWith('"') ||
    new TextEncoder().encode(value).byteLength > 64
  ) return undefined;
  const canonical = canonicalizeLocale(value);
  return canonical && canonical.length <= 64 ? canonical : undefined;
}

function validSourceRevision(value: unknown): value is string {
  return typeof value === 'string' && /^[1-9][0-9]{0,18}$/.test(value) &&
    (value.length < 19 || value <= '9223372036854775807');
}

export function topicEditorSeed(
  detail: ForumTopicDetail | null,
  locale: string,
  categoryId: string
): TopicEditorSeed {
  const active = topicContentLocale(locale);
  if (!active || (detail && topicContentLocale(detail.requestedLocale) !== active)) {
    throw new Error('Forum topic response does not match the requested locale');
  }
  const exact = detail && topicContentLocale(detail.effectiveLocale) === active
    ? detail
    : null;
  return {
    expectedSourceRevisionId: exact
      ? (validSourceRevision(exact.quoteRevisionId) ? exact.quoteRevisionId : null)
      : (detail ? '0' : null),
    fields: {
      locale: active,
      categoryId: detail?.categoryId ?? categoryId,
      title: exact?.title ?? '',
      slug: exact?.slug ?? '',
      tags: exact?.tags.join(', ') ?? ''
    },
    body: exact?.body.document ?? emptyRichTextDocument()
  };
}

export function topicEditorIsDirty(
  seed: TopicEditorSeed,
  fields: TopicEditorFields,
  body: RichTextDocument,
  isEditing: boolean
): boolean {
  return (
    (isEditing && fields.categoryId !== seed.fields.categoryId) ||
    fields.title !== seed.fields.title ||
    (fields.slug ?? '') !== (seed.fields.slug ?? '') ||
    (fields.tags ?? '') !== (seed.fields.tags ?? '') ||
    JSON.stringify(body) !== JSON.stringify(seed.body)
  );
}

export function topicEditorTags(raw: string | undefined): string[] {
  return (raw ?? '').split(',').map((tag) => tag.trim()).filter(Boolean);
}

export function topicEditorTagsPatch(
  seed: TopicEditorSeed,
  raw: string | undefined
): string[] | undefined {
  const tags = topicEditorTags(raw);
  if (JSON.stringify(tags) === JSON.stringify(topicEditorTags(seed.fields.tags))) {
    return undefined;
  }
  return tags;
}
