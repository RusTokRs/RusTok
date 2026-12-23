import assert from 'node:assert/strict';
import test from 'node:test';
import { acceptsForumCoverFile, readForumCoverUploadId, uploadForumCoverImage } from './forum-cover-upload.ts';

test('forum cover picker accepts only bounded image files', () => {
  assert.equal(acceptsForumCoverFile({ size: 2 * 1024 * 1024, type: 'image/webp' }), true);
  assert.equal(acceptsForumCoverFile({ size: 1, type: 'image/png' }), true);
  assert.equal(acceptsForumCoverFile({ size: 0, type: 'image/png' }), false);
  assert.equal(acceptsForumCoverFile({ size: 2 * 1024 * 1024 + 1, type: 'image/jpeg' }), false);
  assert.equal(acceptsForumCoverFile({ size: 1, type: 'image/svg+xml' }), false);
});

test('upload receipt must identify a human-uploaded Forum image', () => {
  const receipt = {
    id: 'a0000000-0000-0000-0000-000000000001',
    uploaded_by: 'b0000000-0000-0000-0000-000000000001',
    owner_module: 'forum',
    mime_type: 'image/png',
    public_url: 'https://ignored.example/cover.png',
  };
  assert.equal(readForumCoverUploadId(receipt), receipt.id);
  for (const altered of [
    { id: '00000000-0000-0000-0000-000000000000' },
    { uploaded_by: null }, { owner_module: 'profiles' }, { mime_type: 'application/pdf' },
  ]) assert.throws(() => readForumCoverUploadId({ ...receipt, ...altered }));
});

test('upload uses the existing Media owner with the exact tenant and bearer', async (t) => {
  const file = new File(['image'], 'cover.png', { type: 'image/png' });
  const id = 'a0000000-0000-0000-0000-000000000001';
  const mocked = t.mock.method(globalThis, 'fetch', async (url, options) => {
    assert.equal(url, '/api/media?module=forum');
    assert.equal(options.method, 'POST');
    assert.equal(options.credentials, 'omit');
    assert.equal(options.mode, 'same-origin');
    assert.equal(options.redirect, 'error');
    assert.equal(options.headers.Authorization, 'Bearer token');
    assert.equal(options.headers['X-Tenant-Slug'], 'tenant');
    assert.equal(options.body.get('file').name, 'cover.png');
    return new Response(JSON.stringify({
      id, uploaded_by: 'b0000000-0000-0000-0000-000000000001',
      owner_module: 'forum', mime_type: 'image/png'
    }), { status: 201 });
  });
  assert.equal(await uploadForumCoverImage(file, 'token', 'tenant'), id);
  assert.equal(mocked.mock.callCount(), 1);
  await assert.rejects(uploadForumCoverImage(new File([], 'empty.png', { type: 'image/png' }), 'token', 'tenant'));
  assert.equal(mocked.mock.callCount(), 1);
});
