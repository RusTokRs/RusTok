import assert from 'node:assert/strict';
import { readFile } from 'node:fs/promises';
import test from 'node:test';
import { transform } from 'esbuild';
import * as jsx from 'react/jsx-runtime';

async function loadModuleGuard(enabledModules) {
  const notFound = () => {
    throw new Error('NOT_FOUND');
  };
  const mocks = {
    '@/shared/lib/enabled-modules-context': {
      useEnabledModulesContext: () => ({ enabledModules })
    },
    'next/navigation': { notFound },
    'react/jsx-runtime': jsx
  };
  async function load(name) {
    const source = await readFile(
      new URL(`./${name}.tsx`, import.meta.url),
      'utf8'
    );
    const { code } = await transform(source, {
      loader: 'tsx',
      format: 'cjs',
      jsx: 'automatic'
    });
    const loaded = { exports: {} };
    new Function('module', 'exports', 'require', 'console', code)(
      loaded,
      loaded.exports,
      (specifier) => {
        assert.ok(
          Object.hasOwn(mocks, specifier),
          `unexpected import ${specifier}`
        );
        return mocks[specifier];
      },
      { error() {} }
    );
    return loaded.exports;
  }
  return (await load('module-guard')).ModuleGuard;
}

test('direct routes use the same owner policy snapshot as the sidebar', async () => {
  const allowed = await loadModuleGuard(['forum']);
  assert.equal(
    allowed({ slug: 'forum', children: 'private' }).props.children,
    'private'
  );
  const denied = await loadModuleGuard([]);
  assert.equal(
    denied({ slug: 'forum', children: 'private', fallback: 'unavailable' })
      .props.children,
    'unavailable'
  );
  assert.throws(
    () => denied({ slug: 'forum', children: 'private' }),
    /NOT_FOUND/
  );
});

test('dashboard module policy is loaded through cookie BFF and cannot reuse a previous observation', async () => {
  const wrapper = await readFile(
    new URL('./enabled-modules-provider.tsx', import.meta.url),
    'utf8'
  );
  const source = await readFile(
    new URL('./enabled-modules-loader.tsx', import.meta.url),
    'utf8'
  );
  assert.doesNotMatch(wrapper, /rustokToken|fetchEnabledModules/);
  assert.match(wrapper, /observationKey=\{crypto.randomUUID\(\)\}/);
  assert.match(source, /expectedSessionId: request.scope.sessionId/);
  assert.match(source, /observation\?\.request !== request/);
  assert.match(source, /subscribeAdminSessionState\(documentSessionId,/);
  assert.match(
    source,
    /previous === ADMIN_SESSION_CHANGED \? previous : state/
  );
  assert.ok(
    source.indexOf(
      'if (requiresReload) return <DashboardSignInRequired sessionChanged'
    ) < source.indexOf('observation?.request !== request')
  );
  assert.match(
    source,
    /if \(!request \|\| requiresSignIn\) return <DashboardSignInRequired/
  );
  assert.ok(
    source.indexOf(
      'if (!request || requiresSignIn) return <DashboardSignInRequired'
    ) < source.indexOf('observation?.request !== request')
  );
  assert.match(source, /error instanceof AdminSignInRequiredError/);
  assert.ok(
    source.indexOf('observation?.request !== request') <
      source.indexOf("observation.result.kind === 'sign-in-required'")
  );
  assert.match(
    source,
    /observation.result.kind !== 'ready'\)\s*\{?\s*return <ModulePolicyError/
  );
  assert.doesNotMatch(source, /initialModules=\{\[\]\}/);
});

test('a document keeps its original dashboard scope and only reload admits a new login', async () => {
  const root = await readFile(
    new URL('../../widgets/app-shell/providers.tsx', import.meta.url),
    'utf8'
  );
  const scope = await readFile(
    new URL(
      '../../shared/hooks/use-dashboard-session-scope.ts',
      import.meta.url
    ),
    'utf8'
  );
  const prompt = await readFile(
    new URL('./dashboard-sign-in-required.tsx', import.meta.url),
    'utf8'
  );
  assert.match(
    root,
    /useState\(\(\) => dashboardSessionScope\(session\?\.user\)\)/
  );
  assert.match(scope, /observed\.key !== documentScope\?\.key/);
  assert.match(scope, /!sessionChanged \? documentScope : null/);
  assert.match(
    prompt,
    /if \(sessionChanged\) \{\s*\/\/.*\n\s*window\.location\.reload\(\);/
  );
});
