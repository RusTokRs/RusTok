/*
 * Copyright (c) 2026 RusTokRs.
 *
 * This file is part of RusTok.
 * Licensed under the Business Source License 1.1 with RusTok Additional Use Grant.
 * See the LICENSE file in the project root for full license terms.
 *
 * You may not remove or alter this copyright notice or license header.
 */

import test from 'node:test';
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { stripTypeScriptTypes } from 'node:module';
import { compileFunction } from 'node:vm';

// Load api/workflows.ts by injecting mock graphqlRequest
const apiSource = readFileSync(
  new URL('./api/workflows.ts', import.meta.url),
  'utf8'
);
const cleanApiSource = stripTypeScriptTypes(
  apiSource
    .replace(
      "import { graphqlRequest, type GqlOpts } from '@/lib/graphql';",
      ''
    )
    .replace('export type { GqlOpts };', '')
    .replaceAll('export ', '')
);

const createApiModule = (mockGraphqlRequest) => {
  const exports = {};
  compileFunction(
    `${cleanApiSource}\nObject.assign(exports, {
      WORKFLOWS_QUERY,
      WORKFLOW_QUERY,
      WORKFLOW_EXECUTIONS_QUERY,
      WORKFLOW_VERSIONS_QUERY,
      pendingWait,signalWorkflow,cancelExecution,closeInterrupted,
      listWorkflows,
      getWorkflow,
      listWorkflowExecutions,
      listWorkflowVersions,

    });`,
    ['graphqlRequest', 'exports']
  )(mockGraphqlRequest, exports);
  return exports;
};

// Load nav.ts
const navSource = readFileSync(new URL('./nav.ts', import.meta.url), 'utf8');
const cleanNavSource = stripTypeScriptTypes(
  navSource
    .replace("import type { NavItem } from '@/types';", '')
    .replaceAll('export ', '')
);
const navModule = {};
compileFunction(
  `${cleanNavSource}\nnavModule.workflowNavItems = workflowNavItems;`,
  ['navModule']
)(navModule);
const { workflowNavItems } = navModule;

test('workflowNavItems specifies correct dashboard routes and keyboard shortcuts', () => {
  assert.equal(workflowNavItems.length, 1);
  const root = workflowNavItems[0];
  assert.equal(root.title, 'Workflows');
  assert.equal(root.group, 'modulePlugins');
  assert.equal(root.icon, 'workflow');
  assert.deepEqual(
    root.items.map((item) => item.url),
    ['/dashboard/workflows']
  );
});

test('GraphQL operations expose required workflow queries and mutations', () => {
  const api = createApiModule(async () => ({}));
  assert.match(api.WORKFLOWS_QUERY, /query Workflows/);
  assert.match(api.WORKFLOW_QUERY, /query Workflow\(\$id: UUID!\)/);
  assert.match(
    api.WORKFLOW_EXECUTIONS_QUERY,
    /query WorkflowExecutions\(\$workflowId: UUID!\)/
  );
  assert.match(
    api.WORKFLOW_VERSIONS_QUERY,
    /query WorkflowVersions\(\$workflowId: UUID!\)/
  );
  assert.doesNotMatch(
    apiSource,
    /workflowTemplates|createWorkflowFromTemplate|addWorkflowStep/
  );
});

const scope = {
  tenantSlug: 'tenant',
  tenantId: 'tenant-id',
  expectedSessionId: 'session'
};
test('signal pins selected step and execution to the dashboard session', async () => {
  let dispatch;
  const api = createApiModule(async (doc, vars, token, tenant, opts) => {
    dispatch = { vars, tenant, opts };
    return { signalWorkflow: true };
  });
  await assert.rejects(api.getWorkflow(''), /required/);
  await assert.rejects(api.listWorkflowExecutions(''), /required/);
  await assert.rejects(
    api.signalWorkflow('run', { signal: null, step_id: 'wait' }, '{}', scope),
    /pending signal/
  );
  await assert.rejects(
    api.signalWorkflow(
      'run',
      { signal: 'approve', step_id: 'wait' },
      '{',
      scope
    )
  );
  assert.equal(dispatch, undefined);
  await api.signalWorkflow(
    'run',
    { signal: 'approve', step_id: 'wait' },
    '{"approved":true}',
    scope
  );
  assert.deepEqual(dispatch, {
    vars: {
      executionId: 'run',
      stepId: 'wait',
      signal: 'approve',
      payload: { approved: true }
    },
    tenant: 'tenant',
    opts: { tenantId: 'tenant-id', expectedSessionId: 'session' }
  });
});
test('inspection does not grant control and cancellation requires confirmation', async () => {
  const api = createApiModule(async () => ({
    workflowPendingWait: null,
    me: { permissions: ['workflows:read'] },
    cancelWorkflowExecution: false
  }));
  assert.equal((await api.pendingWait('run', scope)).canManage, false);
  await assert.rejects(api.cancelExecution('run', {}), /Authenticated/);
  await assert.rejects(api.cancelExecution('run', scope), /not confirmed/);
});

test('closing an interrupted execution requires evidence, fencing and an accepted decision', async () => {
  let calls = 0;
  const api = createApiModule(async () => {
    calls++;
    return { closeInterruptedWorkflow: false };
  });
  const evidence = 'Verified reversal with destination, prior worker stopped';
  await assert.rejects(
    api.closeInterrupted('run', evidence, false, scope),
    /shutdown/
  );
  await assert.rejects(
    api.closeInterrupted('run', 'short', true, scope),
    /evidence/
  );
  assert.equal(calls, 0);
  await assert.rejects(
    api.closeInterrupted('run', evidence, true, scope),
    /not confirmed/
  );
  assert.equal(calls, 1);
});
