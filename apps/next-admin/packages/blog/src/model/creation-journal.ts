import { z } from '@/shared/lib/zod';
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

function ownerScope(
  actorId: string,
  tenantId: string | null | undefined
): Scope {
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
  constructor(
    storage: JournalStorage,
    actorId: string,
    tenantId: string | null | undefined
  ) {
    const scope = ownerScope(actorId, tenantId);
    super(
      storage,
      `rustok:blog:create:next:${scope.tenant_id}:${scope.actor_id}`,
      creationInputSchema,
      (raw) => {
        const record = creationRecordSchema.parse(JSON.parse(raw));
        if (!sameScope(record.scope, scope))
          throw new PostJournalError('Creation journal scope changed');
        return record.input;
      },
      (input) => JSON.stringify({ version: 1, scope, input })
    );
  }
}

export class PostEditJournal extends RetainedPostJournal<UpdatePostInput> {
  constructor(
    storage: JournalStorage,
    actorId: string,
    tenantId: string | null | undefined,
    postId: string
  ) {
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
  expectedRevision: z
    .string()
    .regex(/^[1-9][0-9]{0,18}$/)
    .refine((value) => value.length < 19 || value <= '9223372036854775807'),
  status: z.enum(['APPROVED', 'SPAM', 'TRASH']),
  locale: z.string().min(1)
});
const moderationRecordSchema = z.strictObject({
  scope: scopeSchema,
  post_id: id,
  input: moderationInputSchema
});

/** Durable storage must serialize comparison and mutation in one transaction. */
export interface ModerationStorage {
  read(key: string): Promise<string | null>;
  compareExchange(
    key: string,
    expected: string | null,
    replacement: string | null
  ): Promise<boolean>;
}

const moderationDatabase = 'rustok-retained-commands';
const moderationStore = 'commands';

function openModerationDatabase(): Promise<IDBDatabase> {
  return new Promise((resolve, reject) => {
    const request = indexedDB.open(moderationDatabase, 1);
    let blocked = false;
    request.onupgradeneeded = () => {
      const db = request.result;
      if (!db.objectStoreNames.contains(moderationStore))
        db.createObjectStore(moderationStore);
    };
    request.onblocked = () => {
      blocked = true;
      reject(new PostJournalError('Moderation database upgrade blocked'));
    };
    request.onerror = () => reject(request.error);
    request.onsuccess = () => {
      const db = request.result;
      if (blocked) {
        db.close();
        return;
      }
      db.onversionchange = () => db.close();
      resolve(db);
    };
  });
}

async function moderationTransaction(
  key: string,
  operation: { expected: string | null; replacement: string | null } | null
): Promise<string | null | boolean> {
  const db = await openModerationDatabase();
  try {
    return await new Promise<string | null | boolean>((resolve, reject) => {
      const tx = operation
        ? db.transaction(moderationStore, 'readwrite', { durability: 'strict' })
        : db.transaction(moderationStore, 'readonly');
      const store = tx.objectStore(moderationStore);
      let result: string | null | boolean = null;
      tx.oncomplete = () => resolve(result);
      tx.onabort = () =>
        reject(
          tx.error ?? new PostJournalError('Moderation transaction aborted')
        );
      tx.onerror = () =>
        reject(
          tx.error ?? new PostJournalError('Moderation transaction failed')
        );
      const request = store.get(key);
      request.onsuccess = () => {
        try {
          const current: unknown =
            request.result === undefined ? null : request.result;
          if (current !== null && typeof current !== 'string') {
            tx.abort();
            return;
          }
          if (!operation) {
            result = current;
            return;
          }
          result = current === operation.expected;
          if (!result) return;
          if (operation.replacement === null) store.delete(key);
          else store.put(operation.replacement, key);
        } catch (error) {
          try {
            tx.abort();
          } finally {
            reject(error);
          }
        }
      };
    });
  } finally {
    db.close();
  }
}

export const indexedDbModerationStorage: ModerationStorage = {
  async read(key) {
    const value = await moderationTransaction(key, null);
    if (value === null || typeof value === 'string') return value;
    throw new PostJournalError('Invalid moderation journal read result');
  },
  async compareExchange(key, expected, replacement) {
    const value = await moderationTransaction(key, { expected, replacement });
    if (typeof value === 'boolean') return value;
    throw new PostJournalError('Invalid moderation journal transaction result');
  }
};

/** One unresolved moderation command per actor, tenant and post across tabs. */
export class ModerationJournal {
  private readonly storage: ModerationStorage;
  private readonly key: string;
  private readonly scope: Scope;
  private readonly postId: string;
  private raw: string | null = null;
  private pending: ModerationInput | undefined;

  private constructor(
    storage: ModerationStorage,
    key: string,
    scope: Scope,
    postId: string
  ) {
    this.storage = storage;
    this.key = key;
    this.scope = scope;
    this.postId = postId;
  }

  static async open(
    storage: ModerationStorage,
    legacyStorage: JournalStorage,
    actorId: string,
    tenantId: string | null | undefined,
    postId: string
  ): Promise<ModerationJournal> {
    const scope = ownerScope(actorId, tenantId);
    const post = id.parse(postId.toLowerCase());
    const key = `rustok:blog:moderation:next:${scope.tenant_id}:${scope.actor_id}:${post}`;
    const journal = new ModerationJournal(storage, key, scope, post);
    const legacy = legacyStorage.getItem(key);
    let raw = await storage.read(key);
    if (raw !== null) journal.decode(raw);
    if (legacy !== null) {
      journal.decode(legacy);
      if (raw === null) {
        if (
          !(await storage.compareExchange(key, null, legacy)) &&
          (await storage.read(key)) !== legacy
        ) {
          throw new PostJournalError('Moderation journal predecessor changed');
        }
        raw = legacy;
      }
      const source = legacyStorage.getItem(key);
      if (raw !== legacy || (source !== null && source !== legacy)) {
        throw new PostJournalError('Conflicting retained moderation commands');
      }
      // A parallel hydration attempt can already have removed this exact source.
      if (source !== null) legacyStorage.removeItem(key);
      if (legacyStorage.getItem(key) !== null)
        throw new PostJournalError('Moderation migration cleanup failed');
      raw = await storage.read(key);
    }
    journal.raw = raw;
    journal.pending = raw === null ? undefined : journal.decode(raw);
    return journal;
  }

  get request(): ModerationInput | undefined {
    return this.pending && structuredClone(this.pending);
  }

  async prepare(
    input: Omit<ModerationInput, 'commandId'>,
    allocate: () => string
  ): Promise<ModerationInput> {
    if (this.pending) {
      // Recheck the durable predecessor, including an acknowledgement by another tab.
      if ((await this.storage.read(this.key)) !== this.raw)
        throw new PostJournalError('Moderation journal predecessor changed');
      return structuredClone(this.pending);
    }
    const pending = moderationInputSchema.parse({
      ...structuredClone(input),
      commandId: allocate()
    });
    const raw = JSON.stringify({
      scope: this.scope,
      post_id: this.postId,
      input: pending
    });
    if (!(await this.storage.compareExchange(this.key, null, raw))) {
      throw new PostJournalError('Moderation journal predecessor changed');
    }
    this.raw = raw;
    this.pending = pending;
    return structuredClone(pending);
  }

  async clear(): Promise<void> {
    if (
      this.raw === null ||
      !(await this.storage.compareExchange(this.key, this.raw, null))
    ) {
      throw new PostJournalError('Moderation journal predecessor changed');
    }
    this.raw = null;
    this.pending = undefined;
  }

  async acknowledgeIfCurrent(
    current: ModerationJournal | null
  ): Promise<boolean> {
    if (current !== this) return false;
    await this.clear();
    return true;
  }

  private decode(raw: string): ModerationInput {
    const record = moderationRecordSchema.parse(JSON.parse(raw));
    if (
      !sameScope(record.scope, this.scope) ||
      record.post_id !== this.postId
    ) {
      throw new PostJournalError('Moderation journal scope changed');
    }
    return record.input;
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
