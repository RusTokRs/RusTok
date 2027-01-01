import assert from 'node:assert/strict';
import test from 'node:test';
import { createToastStore } from './store.ts';

const labels = { loading: 'Working', success: 'Done', error: 'Failed' };
function deferred() {
  let resolve, reject;
  const promise = new Promise((yes, no) => { resolve = yes; reject = no; });
  return { promise, resolve, reject };
}

test('snapshots are stable, server is empty, and dismissal notifies only on change', () => {
  const store = createToastStore();
  const empty = store.getSnapshot();
  assert.equal(store.getSnapshot(), empty);
  let updates = 0;
  const unsubscribe = store.subscribe(() => updates++);
  const id = store.success('Saved');
  assert.deepEqual(store.getSnapshot(), [{ id, kind: 'success', message: 'Saved', durationMs: 4000 }]);
  assert.deepEqual(store.getServerSnapshot(), []);
  store.dismiss(-1);
  assert.equal(updates, 1);
  store.dismiss(id);
  assert.deepEqual(store.getSnapshot(), []);
  assert.equal(updates, 2);
  unsubscribe();
  store.warning('Warning');
  assert.equal(updates, 2);
});

test('latest notices are visible first and the ephemeral queue is bounded', () => {
  const store = createToastStore();
  for (let i = 0; i < 40; i++) store.error(String(i));
  assert.equal(store.getSnapshot().length, 32);
  assert.deepEqual(store.getSnapshot().slice(0, 3).map(entry => entry.message), ['39', '38', '37']);
  assert.equal(store.getSnapshot()[0].durationMs, 6000);
});

test('pending work settles to one success with a new lifetime', async () => {
  const store = createToastStore(), work = deferred();
  const completion = store.promise(work.promise, labels);
  const [pending] = store.getSnapshot();
  assert.equal(pending.kind, 'loading');
  assert.equal(pending.durationMs, null);
  work.resolve();
  await completion;
  assert.deepEqual(store.getSnapshot(), [{ id: pending.id, kind: 'success', message: 'Done', durationMs: 4000 }]);
});

test('concurrent pending work rejects or succeeds against its own notice', async () => {
  const store = createToastStore(), a = deferred(), b = deferred();
  const aDone = store.promise(a.promise, labels);
  const [aNotice] = store.getSnapshot();
  const bDone = store.promise(b.promise, { ...labels, error: 'Second failed' });
  const [bNotice] = store.getSnapshot();
  b.reject(new Error('rejected'));
  await bDone;
  a.resolve();
  await aDone;
  assert.deepEqual(store.getSnapshot(), [
    { id: aNotice.id, kind: 'success', message: 'Done', durationMs: 4000 },
    { id: bNotice.id, kind: 'error', message: 'Second failed', durationMs: 6000 }
  ]);
});

test('dismissed work cannot be resurrected by a late response', async () => {
  const store = createToastStore(), work = deferred();
  const completion = store.promise(work.promise, labels);
  store.dismiss(store.getSnapshot()[0].id);
  work.reject(new Error('late'));
  await completion;
  assert.deepEqual(store.getSnapshot(), []);
});
