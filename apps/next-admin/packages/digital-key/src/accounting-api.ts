import { graphqlRequest, type GqlOpts } from '@/lib/graphql';

export type Field = {
  fieldKey: string;
  fieldType: string;
  label: Record<string, string>;
  isActive: boolean;
  isLocalized: boolean;
  isRequired: boolean;
};

export type Values = Record<string, unknown>;

export type JournalPage = {
  entries: {
    id: string;
    transactionNumber: string;
    documentId: string | null;
    postedAt: string;
    initiatedByUserId: string | null;
    isStorno: boolean;
  }[];
  nextBeforeId: string | null;
};

function execute<T>(
  opts: GqlOpts,
  query: string,
  variables: Record<string, unknown>
) {
  return (opts.graphql ?? graphqlRequest)<Record<string, unknown>, T>(
    query,
    variables,
    opts.token,
    opts.tenantSlug,
    {
      tenantId: opts.tenantId,
      expectedSessionId: opts.expectedSessionId,
      locale: opts.locale
    }
  );
}

export type StockJournalFocus = { documentId: string; number: string };

export type StockJournalLinks = {
  documentId: string;
  entries: { id: string; transactionNumber: string; isStorno: boolean }[];
  incomplete: boolean;
};

export type StockJournalBatch = {
  receives: StockJournalLinks[];
  issues: StockJournalLinks[];
};

export async function listStockJournalLinks(
  opts: GqlOpts,
  receiveIds: string[],
  issueIds: string[]
) {
  const { accountingDigitalKeyLinks } = await execute<{
    accountingDigitalKeyLinks: StockJournalBatch;
  }>(
    opts,
    `query DigitalKeyStockJournalLinks($receiveIds:[UUID!]!,$issueIds:[UUID!]!) {
      accountingDigitalKeyLinks(receiveIds:$receiveIds,issueIds:$issueIds) {
        receives { documentId incomplete entries { id transactionNumber isStorno } }
        issues { documentId incomplete entries { id transactionNumber isStorno } }
      }
    }`,
    { receiveIds, issueIds }
  );
  return accountingDigitalKeyLinks;
}

export async function listJournal(
  opts: GqlOpts,
  before: string | null,
  filter: { number: string; documentId: string }
) {
  const data = await execute<{ accountingJournal: JournalPage }>(
    opts,
    `
    query DigitalKeyJournal($before:UUID,$number:String,$documentId:UUID) {
      accountingJournal(documentType:"digital_key", documentId:$documentId, beforeId:$before, transactionNumber:$number, limit:25) {
        entries { id transactionNumber documentId postedAt isStorno initiatedByUserId } nextBeforeId
      }
    }`,
    {
      before,
      number: filter.number.trim() || null,
      documentId: filter.documentId.trim() || null
    }
  );
  return data.accountingJournal;
}

export async function loadActorName(opts: GqlOpts, id: string, own: boolean) {
  const data = await execute<{
    actor: { id: string; name: string | null } | null;
  }>(
    opts,
    own
      ? `query DigitalKeyOwnActor { actor: me { id name } }`
      : `query DigitalKeyActor($id: UUID!) { actor: user(id: $id) { id name } }`,
    own ? {} : { id }
  );
  return data.actor?.id === id ? data.actor.name?.trim() || null : null;
}

export async function listFields(opts: GqlOpts) {
  const fields: Field[] = [];
  const seen = new Set<string>();
  for (;;) {
    const { fieldDefinitions: page } = await execute<{
      fieldDefinitions: Field[];
    }>(
      opts,
      `query DigitalKeyFields($offset:Int!) {
        fieldDefinitions(entityType:"accounting.document", pagination:{limit:100, offset:$offset}) {
          fieldKey fieldType label isActive isLocalized isRequired
        }
      }`,
      { offset: fields.length }
    );
    for (const field of page) {
      if (seen.has(field.fieldKey)) throw new Error('Inconsistent Flex page');
      seen.add(field.fieldKey);
      fields.push(field);
    }
    if (page.length < 100) return fields;
  }
}

export async function loadValues(opts: GqlOpts, id: string, locale: string) {
  const data = await execute<{
    attachedValues: { values: Values | null };
    accountingDocumentAnnotationEditor: string | null;
  }>(
    opts,
    `
    query DigitalKeyValues($id:UUID!,$locale:String!) {
      attachedValues(entityType:"accounting.document", entityId:$id, preferredLocale:$locale) { values }
      accountingDocumentAnnotationEditor(journalId:$id)
    }`,
    { id, locale }
  );
  return {
    values: data.attachedValues.values ?? {},
    editor: data.accountingDocumentAnnotationEditor
  };
}

export async function createField(
  opts: GqlOpts,
  field: {
    key: string;
    label: string;
    kind: string;
    locale: string;
    required: boolean;
    localized: boolean;
  }
) {
  const data = await execute<{ createFieldDefinition: { id: string } }>(
    opts,
    `
    mutation DigitalKeyFieldCreate($input:CreateFieldDefinitionInput!) {
      createFieldDefinition(input:$input) { id }
    }`,
    {
      input: {
        entityType: 'accounting.document',
        idempotencyKey: `flex.definition.create:accounting.document:${field.key.trim()}`,
        fieldKey: field.key.trim(),
        fieldType: field.kind,
        label: { [field.locale]: field.label.trim() },
        isLocalized: field.kind === 'text' && field.localized,
        isRequired: field.required
      }
    }
  );
  if (!data.createFieldDefinition?.id)
    throw new Error('Missing Flex field confirmation');
}

export async function updateValues(
  opts: GqlOpts,
  id: string,
  locale: string,
  patch: Values
) {
  const data = await execute<{
    updateAttachedValues: { entityId: string; values: Values | null };
  }>(
    opts,
    `
    mutation DigitalKeyValuesUpdate($input:UpdateAttachedValuesInput!) {
      updateAttachedValues(input:$input) { entityId values }
    }`,
    {
      input: {
        entityType: 'accounting.document',
        entityId: id,
        locale,
        values: patch
      }
    }
  );
  if (data.updateAttachedValues?.entityId !== id) {
    throw new Error('Wrong Accounting document in the Flex response');
  }
  return data.updateAttachedValues.values ?? {};
}

export function editable(field: Field) {
  return (
    field.isActive &&
    (!field.isLocalized || field.fieldType === 'text') &&
    ['text', 'integer', 'boolean'].includes(field.fieldType)
  );
}

export function makePatch(
  fields: Field[],
  edits: Record<string, string>
): Values | null {
  const pairs = [];
  for (const field of fields.filter(editable)) {
    if (!Object.hasOwn(edits, field.fieldKey)) continue;
    const value = edits[field.fieldKey];
    if (value === '' && field.isRequired) return null;
    if (value === '') pairs.push([field.fieldKey, null]);
    else if (field.fieldType === 'text') pairs.push([field.fieldKey, value]);
    else if (
      field.fieldType === 'integer' &&
      /^[+-]?\d+$/.test(value) &&
      Number.isSafeInteger(Number(value))
    ) {
      pairs.push([field.fieldKey, Number(value)]);
    } else if (
      field.fieldType === 'boolean' &&
      (value === 'true' || value === 'false')
    ) {
      pairs.push([field.fieldKey, value === 'true']);
    } else return null;
  }
  return Object.fromEntries(pairs);
}

export function fieldLabel(field: Field, locale: string) {
  return (
    field.label[locale] ??
    field.label[locale.split('-')[0]] ??
    field.label.en ??
    Object.values(field.label)[0] ??
    field.fieldKey
  );
}
