import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { runInNewContext } from 'node:vm';
import test from 'node:test';
import { transformSync } from 'next/dist/build/swc/index.js';
import { mcpAdminCapability } from './nav.ts';

const workspace = transformSync(
  readFileSync(new URL('./workspace.tsx', import.meta.url), 'utf8'),
  {
    filename: 'workspace.tsx',
    jsc: {
      parser: { syntax: 'typescript', tsx: true },
      transform: { react: { runtime: 'automatic' } }
    },
    module: { type: 'commonjs' }
  }
).code;

const McpAdminPage = () => {};
const ModuleUnavailable = () => {};
const graphqlRequest = () => {};
const scope = { key: 'current-scope' };
const graphqlScope = {
  tenantId: 'tenant',
  tenantSlug: 'store',
  expectedSessionId: 'session'
};

function render(decision, session = { scope, graphqlScope }) {
  const jsx = (type, props, key) => ({ type, props, key });
  const deps = new Map([
    ['react/jsx-runtime', { jsx, jsxs: jsx }],
    ['./index', { McpAdminPage }],
    ['./nav', { mcpAdminCapability }],
    ['@/shared/api/graphql', { graphqlRequest }],
    [
      '@/shared/hooks/use-dashboard-session-scope',
      { useDashboardSessionScope: () => session }
    ],
    [
      '@/shared/lib/admin-capability-access',
      {
        useAdminCapabilityDecisions: () =>
          new Map([[mcpAdminCapability, decision]])
      }
    ],
    ['@/shared/ui/module-unavailable', { ModuleUnavailable }]
  ]);
  const exports = {};
  runInNewContext(workspace, {
    exports,
    require: (id) => {
      assert.ok(deps.has(id), id);
      return deps.get(id);
    }
  });
  return exports.McpWorkspace();
}

test('direct MCP route mounts the workspace only after access and session are verified', () => {
  for (const decision of [
    undefined,
    { status: 'pending' },
    { status: 'denied' },
    { status: 'unavailable' }
  ]) {
    assert.notEqual(render(decision).type, McpAdminPage);
  }
  assert.equal(
    render({ status: 'allowed' }, { scope: null, graphqlScope: null }).type,
    ModuleUnavailable
  );
  const admitted = render({ status: 'allowed' });
  assert.equal(admitted.type, McpAdminPage);
  assert.equal(admitted.key, scope.key);
  assert.equal(
    admitted.props.expectedSessionId,
    graphqlScope.expectedSessionId
  );
  assert.equal(admitted.props.graphql, graphqlRequest);
});
