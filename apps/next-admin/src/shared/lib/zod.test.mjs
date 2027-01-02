import assert from 'node:assert/strict';
import test from 'node:test';
import { z } from './zod.ts';

test('admin object validation never probes or compiles dynamic JavaScript', () => {
  assert.equal(z.config().jitless, true);
  const original = globalThis.Function;
  let attempts = 0;
  const blocked = () => {
    attempts++;
    throw new EvalError('Dynamic JavaScript is forbidden by the admin policy');
  };
  globalThis.Function = new Proxy(original, { apply: blocked, construct: blocked });
  try {
    const schema = z.strictObject({
      id: z.string().min(1),
      desc: z.boolean(),
      filters: z.array(z.strictObject({ key: z.string(), value: z.string() }))
    });
    const data = { id: 'name', desc: false, filters: [{ key: 'name', value: 'brand' }] };
    assert.deepEqual(schema.parse(data), data);
    assert.equal(schema.safeParse({ ...data, desc: 'false' }).success, false);
    assert.equal(schema.safeParse({ ...data, unexpected: true }).success, false);
    assert.equal(attempts, 0);
  } finally {
    globalThis.Function = original;
  }
});
