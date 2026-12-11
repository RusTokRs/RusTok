import * as z from 'zod';
import type { RichTextDocument } from '@rustok/richtext';
import type { CreatePostInput, UpdatePostInput } from '../api/posts';
import type { ModerationInput } from '../api/moderation';

const id = z
  .uuid()
  .refine((value) => value !== '00000000-0000-0000-0000-000000000000');
const scopeSchema = z.strictObject({ actor_id: id, tenant_id: id });
const documentSchema = z.custom<RichTextDocument>(
  (value) =>
    typeof value === 'object' &&
    value !== null &&
    'type' in value &&
    value.type === 'doc' &&
    'content' in value &&
    Array.isArray(value.content)
);
const creationInputSchema = z.strictObject({
  commandId: id,
  locale: z.string(),
  title: z.string(),
  content: documentSchema,
  publish: z.boolean(),
  tags: z.array(z.string()),
  excerpt: z.string().optional(),
  slug: z.string().optional(),
  categoryId: z.string().optional(),
  featuredImageUrl: z.string().optional(),
  seoTitle: z.string().optional(),
  seoDescription: z.string().optional(),
  channelSlugs: z.array(z.string()).optional(),
  scheduledAt: z.string().optional()
});
const editInputSchema = z.strictObject({
  commandId: id,
  version: z.number().int().min(1).max(2147483647),
  locale: z.string().optional(),
  title: z.string().optional(),
  content: documentSchema.optional(),
  excerpt: z.string().nullable().optional(),
  slug: z.string().optional(),
  tags: z.array(z.string()).optional(),
  categoryId: z.string().nullable().optional(),
  featuredImageUrl: z.string().nullable().optional(),
  seoTitle: z.string().nullable().optional(),
  seoDescription: z.string().nullable().optional(),
  channelSlugs: z.array(z.string()).optional(),
  scheduledAt: z.string().nullable().optional()
});
const creationRecordSchema = z.strictObject({
  version: z.literal(1),
  scope: scopeSchema,
  input: creationInputSchema
});
const editRecordSchema = z.strictObject({
  version: z.literal(1),
  scope: scopeSchema,
  post_id: id,
  input: editInputSchema
});
type JournalStorage = Pick<Storage, 'getItem' | 'setItem' | 'removeItem'>;
type Scope = z.infer<typeof scopeSchema>;

export class PostJournalError extends Error {}

function ownerScope(actorId: string, tenantId: string | null | undefined): Scope {
  return scopeSchema.parse({
    actor_id: actorId.toLowerCase(),
    tenant_id: tenantId?.toLowerCase()
  });
}
function sameScope(left: Scope, right: Scope): boolean {
  return left.actor_id === right.actor_id && left.tenant_id === right.tenant_id;
}

/** Only an authoritative owner outcome can remove the exact stored predecessor. */
class RetainedPostJournal<T extends { commandId: string }> {
  private raw: string | null;
  private pending: T | undefined;
  private readonly storage: JournalStorage;
  private readonly key: string;
  private readonly inputSchema: z.ZodType<T>;
  private readonly encode: (input: T) => string;
  constructor(
    storage: JournalStorage,
    key: string,
    inputSchema: z.ZodType<T>,
    decode: (raw: string) => T,
    encode: (input: T) => string
  ) {
    this.storage = storage;
    this.key = key;
    this.inputSchema = inputSchema;
    this.encode = encode;
    this.raw = storage.getItem(key);
    if (this.raw !== null) this.pending = decode(this.raw);
  }
  get request(): T | undefined {
    return this.pending && structuredClone(this.pending);
  }
  prepare(input: Omit<T, 'commandId'>, allocate: () => string): T {
    this.verify();
    if (this.pending) return structuredClone(this.pending);
    const pending = this.inputSchema.parse({
      ...structuredClone(input),
      commandId: allocate()
    });
    const raw = this.encode(pending);
    try {
      this.storage.setItem(this.key, raw);
      if (this.storage.getItem(this.key) !== raw) {
        throw new PostJournalError('Post journal write was not retained');
      }
    } catch {
      throw new PostJournalError('Post journal write failed');
    }
    this.raw = raw;
    this.pending = pending;
    return structuredClone(pending);
  }
  clear(): void {
    this.verify();
    try {
      this.storage.removeItem(this.key);
      if (this.storage.getItem(this.key) !== null) {
        throw new PostJournalError('Post journal cleanup was not retained');
      }
    } catch {
      throw new PostJournalError('Post journal cleanup failed');
    }
    this.raw = null;
    this.pending = undefined;
  }
  private verify(): void {
    try {
      if (this.storage.getItem(this.key) === this.raw) return;
    } catch {
      throw new PostJournalError('Post journal read failed');
    }
    throw new PostJournalError('Post journal predecessor changed');
  }
}

export class PostCreationJournal extends RetainedPostJournal<CreatePostInput> {
  constructor(storage: JournalStorage, actorId: string, tenantId: string | null | undefined) {
    const scope = ownerScope(actorId, tenantId);
    super(
      storage,
      `rustok:blog:create:next:${scope.tenant_id}:${scope.actor_id}`,
      creationInputSchema,
      (raw) => {
        const record = creationRecordSchema.parse(JSON.parse(raw));
        if (!sameScope(record.scope, scope)) throw new PostJournalError('Creation journal scope changed');
        return record.input;
      },
      (input) => JSON.stringify({ version: 1, scope, input })
    );
  }
}

export class PostEditJournal extends RetainedPostJournal<UpdatePostInput> {
  constructor(storage: JournalStorage, actorId: string, tenantId: string | null | undefined, postId: string) {
    const scope = ownerScope(actorId, tenantId);
    const post_id = id.parse(postId.toLowerCase());
    super(
      storage,
      `rustok:blog:edit:next:${scope.tenant_id}:${scope.actor_id}:${post_id}`,
      editInputSchema,
      (raw) => {
        const record = editRecordSchema.parse(JSON.parse(raw));
        if (!sameScope(record.scope, scope) || record.post_id !== post_id) {
          throw new PostJournalError('Edit journal scope changed');
        }
        return record.input;
      },
      (input) => JSON.stringify({ version: 1, scope, post_id, input })
    );
  }
}

const moderationInputSchema = z.strictObject({
  id,
  commandId: id,
  expectedRevision: z.string().regex(/^[1-9][0-9]{0,18}$/).refine((value) => value.length < 19 || value <= '9223372036854775807'),
  status: z.enum(['APPROVED', 'SPAM', 'TRASH']),
  locale: z.string().min(1)
});
const moderationRecordSchema = z.strictObject({
  scope: scopeSchema,
  post_id: id,
  input: moderationInputSchema
});

/** One unresolved moderation command per actor, tenant and post in this tab. */
export class ModerationJournal extends RetainedPostJournal<ModerationInput> {
  acknowledgeIfCurrent(current: ModerationJournal | null): boolean {
    if (current !== this) return false;
    this.clear();
    return true;
  }

  constructor(storage: JournalStorage, actorId: string, tenantId: string | null | undefined, postId: string) {
    const scope = ownerScope(actorId, tenantId);
    const post_id = id.parse(postId.toLowerCase());
    super(
      storage,
      `rustok:blog:moderation:next:${scope.tenant_id}:${scope.actor_id}:${post_id}`,
      moderationInputSchema,
      (raw) => {
        const record = moderationRecordSchema.parse(JSON.parse(raw));
        if (!sameScope(record.scope, scope) || record.post_id !== post_id) {
          throw new PostJournalError('Moderation journal scope changed');
        }
        return record.input;
      },
      (input) => JSON.stringify({ scope, post_id, input })
    );
  }
}

export function isCreationAcknowledgement(value: unknown): value is string {
  return id.safeParse(value).success;
}

export function isDurablePostRejection(error: unknown): boolean {
  return (
    typeof error === 'object' &&
    error !== null &&
    'outcome' in error &&
    error.outcome === 'rejected'
  );
}
