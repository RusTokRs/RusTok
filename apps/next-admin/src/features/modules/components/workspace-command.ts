/** A mounted workspace admits exactly one write and its reconciliation. */
export interface WorkspaceCommand<Scope extends object> {
  readonly scope: Scope;
}

export function createWorkspaceCommandGate<Scope extends object>() {
  let current: WorkspaceCommand<Scope> | null = null;
  return {
    acquire(scope: Scope, activeScope: Scope | null) {
      if (scope !== activeScope || current) return null;
      current = { scope };
      return current;
    },
    isBusy() {
      return current !== null;
    },
    owns(lease: WorkspaceCommand<Scope>, activeScope: Scope | null) {
      return current === lease && lease.scope === activeScope;
    },
    release(lease: WorkspaceCommand<Scope>) {
      if (current !== lease) return false;
      current = null;
      return true;
    },
    reset() {
      current = null;
    }
  };
}

export interface WorkspaceWriteLease {
  /** Keep an exact mounted-scope command key until a valid receipt. */
  keyFor(identity: string): string;
  confirmKey(identity: string): void;
  acknowledge(moduleSlug: string, revision: number): void;
  /** Reconcile the owner even on an uncertain result or child unmount. */
  finish(): Promise<void>;
}

export type BeginWorkspaceWrite = () => WorkspaceWriteLease | null;

export interface PendingRecoveryCommand {
  revision: number;
  key: string;
}
