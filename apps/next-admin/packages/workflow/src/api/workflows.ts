import { graphqlRequest, type GqlOpts } from '@/lib/graphql';
export type { GqlOpts };

// ---------- Types ----------

type WorkflowStatus = 'DRAFT' | 'ACTIVE' | 'PAUSED' | 'ARCHIVED';
type StepType =
  | 'ACTIVITY'
  | 'WAIT_FOR_SIGNAL'
  | 'ACTION'
  | 'CONDITION'
  | 'DELAY'
  | 'ALLOY_SCRIPT'
  | 'EMIT_EVENT'
  | 'HTTP'
  | 'NOTIFY'
  | 'TRANSFORM';
type OnError = 'STOP' | 'SKIP' | 'RETRY';
type ExecutionStatus =
  | 'RUNNING'
  | 'COMPLETED'
  | 'FAILED'
  | 'TIMED_OUT'
  | 'RECONCILIATION_REQUIRED'
  | 'CANCELLED';
type StepExecutionStatus =
  | 'PENDING'
  | 'RUNNING'
  | 'COMPLETED'
  | 'FAILED'
  | 'SKIPPED'
  | 'RECONCILIATION_REQUIRED';

export interface WorkflowSummary {
  id: string;
  tenantId: string;
  name: string;
  status: WorkflowStatus;
  webhookSlug: string | null;
  failureCount: number;
  createdAt: string;
  updatedAt: string;
}

export interface WorkflowStep {
  id: string;
  workflowId: string;
  position: number;
  stepType: StepType;
  onError: OnError;
  timeoutMs: number | null;
}

export interface WorkflowResponse {
  id: string;
  tenantId: string;
  name: string;
  description: string | null;
  status: WorkflowStatus;
  triggerConfig: Record<string, unknown>;
  webhookSlug: string | null;
  createdBy: string | null;
  createdAt: string;
  updatedAt: string;
  failureCount: number;
  autoDisabledAt: string | null;
  steps: WorkflowStep[];
}

interface StepExecution {
  id: string;
  stepId: string;
  status: StepExecutionStatus;
  error: string | null;
  startedAt: string;
  completedAt: string | null;
}

export interface WorkflowExecution {
  id: string;
  workflowId: string;
  tenantId: string;
  status: ExecutionStatus;
  error: string | null;
  startedAt: string;
  completedAt: string | null;
  stepExecutions: StepExecution[];
}

export interface WorkflowVersionSummary {
  version: number;
  createdAt: string;
  createdBy: string | null;
}

// ---------- GraphQL operations (tenantId resolved server-side from headers) ----------

export const WORKFLOWS_QUERY = `
query Workflows {
  workflows {
    id
    tenantId
    name
    status
    webhookSlug
    failureCount
    createdAt
    updatedAt
  }
}`;

export const WORKFLOW_QUERY = `
query Workflow($id: UUID!) {
  workflow(id: $id) {
    id
    tenantId
    name
    description
    status
    triggerConfig
    webhookSlug
    createdBy
    createdAt
    updatedAt
    failureCount
    autoDisabledAt
    steps {
      id
      workflowId
      position
      stepType
      onError
      timeoutMs
    }
  }
}`;

export const WORKFLOW_EXECUTIONS_QUERY = `
query WorkflowExecutions($workflowId: UUID!) {
  workflowExecutions(workflowId: $workflowId) {
    id
    workflowId
    tenantId
    status
    error
    startedAt
    completedAt
    stepExecutions {
      id
      stepId
      status
      error
      startedAt
      completedAt
    }
  }
}`;

// ---------- API functions ----------

export async function listWorkflows(
  opts: GqlOpts = {}
): Promise<WorkflowSummary[]> {
  const data = await graphqlRequest<
    Record<string, never>,
    { workflows: WorkflowSummary[] }
  >(WORKFLOWS_QUERY, {}, undefined, opts.tenantSlug, {
    tenantId: opts.tenantId,
    expectedSessionId: opts.expectedSessionId
  });
  return data.workflows;
}

export async function getWorkflow(
  id: string,
  opts: GqlOpts = {}
): Promise<WorkflowResponse | null> {
  const cleanId = id?.trim();
  if (!cleanId) {
    throw new Error('Workflow ID is required');
  }
  const data = await graphqlRequest<
    { id: string },
    { workflow: WorkflowResponse | null }
  >(WORKFLOW_QUERY, { id: cleanId }, undefined, opts.tenantSlug, {
    tenantId: opts.tenantId,
    expectedSessionId: opts.expectedSessionId
  });
  return data.workflow;
}

export async function listWorkflowExecutions(
  workflowId: string,
  opts: GqlOpts = {}
): Promise<WorkflowExecution[]> {
  const cleanId = workflowId?.trim();
  if (!cleanId) {
    throw new Error('Workflow ID is required');
  }
  const data = await graphqlRequest<
    { workflowId: string },
    { workflowExecutions: WorkflowExecution[] }
  >(
    WORKFLOW_EXECUTIONS_QUERY,
    { workflowId: cleanId },
    undefined,
    opts.tenantSlug,
    { tenantId: opts.tenantId, expectedSessionId: opts.expectedSessionId }
  );
  return data.workflowExecutions;
}

export const WORKFLOW_VERSIONS_QUERY = `
query WorkflowVersions($workflowId: UUID!) {
  workflowVersions(workflowId: $workflowId) {
    version
    createdAt
    createdBy
  }
}`;

export async function listWorkflowVersions(
  workflowId: string,
  opts: GqlOpts = {}
): Promise<WorkflowVersionSummary[]> {
  const cleanId = workflowId?.trim();
  if (!cleanId) {
    throw new Error('Workflow ID is required');
  }
  const data = await graphqlRequest<
    { workflowId: string },
    { workflowVersions: WorkflowVersionSummary[] }
  >(
    WORKFLOW_VERSIONS_QUERY,
    { workflowId: cleanId },
    undefined,
    opts.tenantSlug,
    { tenantId: opts.tenantId, expectedSessionId: opts.expectedSessionId }
  );
  return data.workflowVersions;
}

export type PendingWait = {
  step_id: string;
  signal: string | null;
  wake_at: string | null;
};

function controlRequest<T>(
  opts: GqlOpts,
  document: string,
  variables: Record<string, unknown>
) {
  if (!opts.expectedSessionId || !opts.tenantSlug || !opts.tenantId)
    throw new Error('Authenticated workflow scope required.');
  return graphqlRequest<Record<string, unknown>, T>(
    document,
    variables,
    undefined,
    opts.tenantSlug,
    { tenantId: opts.tenantId, expectedSessionId: opts.expectedSessionId }
  );
}

export async function pendingWait(executionId: string, opts: GqlOpts) {
  const data = await controlRequest<{
    workflowPendingWait: PendingWait | null;
    workflowExecutionReview: {
      pending: boolean;
      actor_id?: string;
      closed_at?: string;
    } | null;
    me: { permissions: string[] };
  }>(
    opts,
    'query WorkflowWait($executionId: UUID!) { me { permissions } workflowPendingWait(executionId: $executionId) workflowExecutionReview(executionId:$executionId) }',
    { executionId }
  );
  return {
    wait: data.workflowPendingWait,
    review: data.workflowExecutionReview,
    canManage: data.me.permissions.some((p) =>
      ['*', '*:*', 'workflows:*', 'workflows:manage'].includes(p)
    )
  };
}

export async function signalWorkflow(
  executionId: string,
  wait: PendingWait,
  text: string,
  opts: GqlOpts
) {
  if (!wait.signal || !wait.step_id)
    throw new Error('A pending signal is required.');
  const result = await controlRequest<{ signalWorkflow: boolean }>(
    opts,
    'mutation SignalWorkflow($executionId: UUID!, $stepId: UUID!, $signal: String!, $payload: JSON!) { signalWorkflow(executionId:$executionId, stepId:$stepId, signal:$signal, payload:$payload) }',
    {
      executionId,
      stepId: wait.step_id,
      signal: wait.signal,
      payload: JSON.parse(text)
    }
  );
  if (result.signalWorkflow !== true)
    throw new Error('Signal was not accepted.');
}

export async function cancelExecution(executionId: string, opts: GqlOpts) {
  const result = await controlRequest<{ cancelWorkflowExecution: boolean }>(
    opts,
    'mutation CancelWorkflowExecution($executionId: UUID!) { cancelWorkflowExecution(executionId:$executionId) }',
    { executionId }
  );
  if (result.cancelWorkflowExecution !== true)
    throw new Error('Cancellation was not confirmed.');
}

export async function closeInterrupted(
  executionId: string,
  evidence: string,
  priorWorkerFenced: boolean,
  opts: GqlOpts
) {
  const size = new TextEncoder().encode(evidence.trim()).length;
  if (!priorWorkerFenced || size < 32 || size > 2048)
    throw new Error('Review requires evidence and worker shutdown.');
  const result = await controlRequest<{ closeInterruptedWorkflow: boolean }>(
    opts,
    'mutation CloseInterrupted($executionId: UUID!, $evidence: String!, $priorWorkerFenced: Boolean!) { closeInterruptedWorkflow(executionId:$executionId,evidence:$evidence,priorWorkerFenced:$priorWorkerFenced) }',
    { executionId, evidence, priorWorkerFenced }
  );
  if (result.closeInterruptedWorkflow !== true)
    throw new Error('Closure was not confirmed.');
}
