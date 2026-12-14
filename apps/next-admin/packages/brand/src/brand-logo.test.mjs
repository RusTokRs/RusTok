import test from 'node:test';
import assert from 'node:assert/strict';
import { brandLogoInput, parseBrandLogoMediaId } from './api/brand-logo.ts';

test('brand logo input distinguishes omission, clearing and setting an image UUID', () => {
  const id = '00000000-0000-4000-8000-0000000000ab';
  assert.deepEqual(brandLogoInput(undefined), {});
  assert.deepEqual(brandLogoInput(null), { logoMediaId: null });
  assert.deepEqual(brandLogoInput(''), { logoMediaId: null });
  assert.deepEqual(brandLogoInput(` ${id.toUpperCase()} `), {
    logoMediaId: id
  });
  assert.throws(
    () => parseBrandLogoMediaId('https://img.example/logo.png'),
    /Media image UUID/
  );
  assert.throws(
    () => brandLogoInput('00000000-0000-0000-0000-000000000000'),
    /Media image UUID/
  );
});
