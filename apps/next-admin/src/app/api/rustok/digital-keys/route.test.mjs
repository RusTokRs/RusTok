import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { stripTypeScriptTypes } from 'node:module';
import test from 'node:test';
import { compileFunction } from 'node:vm';
import { isSameOriginRequest } from '../../../../shared/api/auth-session.ts';

const source = stripTypeScriptTypes(
  readFileSync(new URL('./route.ts', import.meta.url), 'utf8')
    .replace(/^import[\s\S]+?;\n/gm, '')
    .replace(/\bexport (?=const )/g, '')
);
const admin = 'https://admin.example.test';
const api = 'https://rustok.example.test';
const documentId = '0fd2030c-2e06-434c-abed-cee336c8cba6';

function gateway(fetch, admit = async () => ({ headers: new Headers() })) {
  return compileFunction(source + '\nreturn { GET, POST };', [
    'isSameOriginRequest',
    'markAdminSessionAdmissionFailure',
    'gatewaySessionHeaders',
    'readBoundedBytes',
    'RUSTOK_API_BASE_URL',
    'fetch'
  ])(
    isSameOriginRequest,
    (response) => response,
    admit,
    async (request) => request.bytes(),
    api,
    fetch
  );
}

function request(query, init = {}) {
  const headers = new Headers(init.headers);
  headers.set('origin', admin);
  return new Request(`${admin}/api/rustok/digital-keys?${query}`, {
    ...init,
    headers
  });
}

test('forwards stock postings in the admitted session without an amount or key payload', async () => {
  const calls = [];
  const { POST } = gateway(
    async (url, init) => {
      calls.push([
        url,
        init.method,
        init.body,
        init.headers.get('authorization')
      ]);
      return Response.json({ id: documentId });
    },
    async (_request, { requireSession }) => {
      assert.equal(requireSession, true);
      return { headers: new Headers({ authorization: 'Bearer fixture' }) };
    }
  );
  for (const operation of ['receive', 'issue']) {
    const response = await POST(
      request(`view=accounting&operation=${operation}&id=${documentId}`, {
        method: 'POST'
      })
    );
    assert.equal(response.status, 200);
    assert.deepEqual(await response.json(), { id: documentId });
  }
  assert.deepEqual(
    calls,
    ['receive', 'issue'].map((operation) => [
      `${api}/api/digital-keys/accounting/${operation}/${documentId}`,
      'POST',
      undefined,
      'Bearer fixture'
    ])
  );
});

test('rejects extra fields, a body, invalid IDs, and other posting operations', async () => {
  const { POST, GET } = gateway(() =>
    assert.fail('invalid request reached the owner')
  );
  const valid = `view=accounting&operation=issue&id=${documentId}`;
  for (const query of [
    `${valid}&operation=receive`,
    `${valid}&amount=1`,
    `${valid}&view=orders`,
    'view=accounting&operation=issue&id=bad',
    `view=accounting&operation=refund&id=${documentId}`
  ]) {
    assert.equal((await POST(request(query, { method: 'POST' }))).status, 400);
  }
  assert.equal(
    (await POST(request(valid, { method: 'POST', body: '{}' }))).status,
    400
  );
  assert.equal((await GET(request(valid))).status, 400);
});

test('a rejected dashboard session cannot post a movement', async () => {
  const { POST } = gateway(
    () => assert.fail('unauthorized request reached the owner'),
    async () => ({ error: { status: 401, code: 'UNAUTHORIZED' } })
  );
  const response = await POST(
    request(`view=accounting&operation=receive&id=${documentId}`, {
      method: 'POST'
    })
  );
  assert.equal(response.status, 401);
});

test('key reveal is a bodyless no-store POST to one stock unit', async () => {
  const calls = [];
  const { GET, POST } = gateway(async (url, init) => {
    calls.push([url, init.method, init.body]);
    return Response.json({ id: documentId, product_key: 'DEMO-KEY' });
  });
  const query = `view=reveal&id=${documentId}`;
  assert.equal((await GET(request(query))).status, 400);
  assert.equal(
    (await POST(request(`${query}&id=${documentId}`, { method: 'POST' })))
      .status,
    400
  );
  assert.equal(
    (await POST(request(query, { method: 'POST', body: '{}' }))).status,
    400
  );
  const response = await POST(request(query, { method: 'POST' }));
  assert.equal(response.status, 200);
  assert.equal(response.headers.get('cache-control'), 'no-store');
  assert.equal((await response.json()).product_key, 'DEMO-KEY');
  assert.deepEqual(calls, [
    [`${api}/api/digital-keys/units/${documentId}/reveal`, 'POST', undefined]
  ]);
});

test('inventory, orders and binary imports keep their owner routes', async () => {
  const calls = [];
  const { POST, GET } = gateway(async (url, init) => {
    calls.push([
      url,
      init.method,
      init.body && new TextDecoder().decode(init.body)
    ]);
    return Response.json({});
  });
  await GET(request('pool=DEMO'));
  await GET(request('view=orders&offset=100'));
  const response = await POST(
    request('format=csv', {
      method: 'POST',
      headers: { 'content-type': 'application/octet-stream' },
      body: 'product_key\nDEMO'
    })
  );
  assert.equal(response.status, 200);
  assert.deepEqual(calls, [
    [`${api}/api/digital-keys/units?pool=DEMO`, 'GET', undefined],
    [`${api}/api/digital-keys/invoices?offset=100`, 'GET', undefined],
    [`${api}/api/digital-keys/imports?format=csv`, 'POST', 'product_key\nDEMO']
  ]);
});

test('forwards validated template downloads as attachments', async () => {
  const calls = [];
  const { GET, POST } = gateway(async (url, init) => {
    calls.push([url, init.method, init.body]);
    return new Response(new Uint8Array([255, 0, 127]), {
      headers: {
        'content-type': 'application/octet-stream',
        'content-disposition':
          'attachment; filename="digital-keys-template.xlsx"'
      }
    });
  });
  for (const query of [
    'view=template',
    'view=template&format=xls',
    'view=template&format=xml&format=xlsx',
    'view=template&format=xml&extra=1'
  ])
    assert.equal((await GET(request(query))).status, 400);
  const query = 'view=template&format=xlsx';
  assert.equal((await POST(request(query, { method: 'POST' }))).status, 400);
  const response = await GET(request(query));
  assert.equal(response.status, 200);
  assert.equal(response.headers.get('cache-control'), 'no-store');
  assert.equal(
    response.headers.get('content-disposition'),
    'attachment; filename="digital-keys-template.xlsx"'
  );
  assert.deepEqual(
    [...new Uint8Array(await response.arrayBuffer())],
    [255, 0, 127]
  );
  assert.deepEqual(calls, [
    [`${api}/api/digital-keys/imports/template/xlsx`, 'GET', undefined]
  ]);
});

test('workspace and order decisions forward only explicit operator operations', async () => {
  const calls = [];
  const { GET, POST } = gateway(async (url, init) => {
    calls.push([url, init.method]);
    return Response.json({});
  });
  const order = `view=order&id=${documentId}`;
  const post = (query, body) => POST(request(query, { method: 'POST', body }));
  assert.equal(
    (await GET(request('view=workspace'))).headers.get('cache-control'),
    'no-store'
  );
  assert.equal((await GET(request(order))).status, 200);
  for (const action of ['approve', 'reject']) {
    assert.equal((await post(`${order}&decision=${action}`)).status, 200);
  }
  assert.equal((await GET(request(`${order}&decision=approve`))).status, 400);
  assert.equal((await GET(request('view=workspace&extra=1'))).status, 400);
  assert.equal((await post(`${order}&decision=approve`, '{}')).status, 400);
  for (const query of [
    'view=workspace',
    order,
    'view=order&id=bad&decision=reject',
    `${order}&decision=disclose`,
    `${order}&decision=approve&decision=reject`
  ]) {
    assert.equal((await post(query)).status, 400);
  }
  assert.deepEqual(calls, [
    [`${api}/api/digital-keys/workspace`, 'GET'],
    [`${api}/api/digital-keys/invoices/${documentId}`, 'GET'],
    [`${api}/api/digital-keys/invoices/${documentId}/approve`, 'POST'],
    [`${api}/api/digital-keys/invoices/${documentId}/reject`, 'POST']
  ]);
});
