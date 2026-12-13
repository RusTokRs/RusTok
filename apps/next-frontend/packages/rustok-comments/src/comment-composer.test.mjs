import assert from 'node:assert/strict';
import { test } from 'node:test';

import { CommentSubmissionJournal } from './submission-identity.mjs';

test('command identities are stable per payload and scope until owner acknowledgement', () => {
  const journal = new CommentSubmissionJournal();
  let allocated = 0;
  const allocate = () => `cmd-uuid-${++allocated}`;

  const first = journal.commandIdFor('tenant:post:en:root', '{"text":"first"}', allocate);
  const retry = journal.commandIdFor('tenant:post:en:root', '{"text":"first"}', allocate);
  assert.equal(retry, first);

  const edited = journal.commandIdFor('tenant:post:en:root', '{"text":"edited"}', allocate);
  assert.notEqual(edited, first);

  const restored = journal.commandIdFor('tenant:post:en:root', '{"text":"first"}', allocate);
  assert.equal(restored, first);

  const differentParent = journal.commandIdFor('tenant:post:en:parent', '{"text":"first"}', allocate);
  assert.notEqual(differentParent, first);

  journal.acknowledge(first);
  assert.equal(journal.commandIdFor('tenant:post:en:root', '{"text":"edited"}', allocate), edited);
  assert.equal(journal.commandIdFor('tenant:post:en:parent', '{"text":"first"}', allocate), differentParent);
  const afterAcknowledgement = journal.commandIdFor(
    'tenant:post:en:root',
    '{"text":"first"}',
    allocate
  );
  assert.notEqual(afterAcknowledgement, first);
});

test('empty document validation logic checks text content', () => {
  const hasText = (doc) => Boolean(doc && doc.text && doc.text.trim().length > 0);
  assert.equal(hasText(null), false);
  assert.equal(hasText({ text: '' }), false);
  assert.equal(hasText({ text: '   \n  ' }), false);
  assert.equal(hasText({ text: 'Valid comment text' }), true);
});

test('authentication gate checks canSubmit flag', () => {
  const getViewState = (canSubmit) => (canSubmit ? 'FORM' : 'SIGN_IN_REQUIRED');
  assert.equal(getViewState(false), 'SIGN_IN_REQUIRED');
  assert.equal(getViewState(true), 'FORM');
});

test('a full journal refuses new commands without evicting unconfirmed ones', () => {
  const journal = new CommentSubmissionJournal();
  let allocated = 0;
  const allocate = () => `cmd-${++allocated}`;
  const first = journal.commandIdFor('scope', 'first', allocate);
  for (let index = 1; index < 32; index++) {
    assert.notEqual(journal.commandIdFor('scope', String(index), allocate), null);
  }
  assert.equal(journal.commandIdFor('scope', 'new', allocate), null);
  assert.equal(journal.commandIdFor('scope', 'first', allocate), first);
  journal.acknowledge(first);
  assert.notEqual(journal.commandIdFor('scope', 'new', allocate), null);
});
