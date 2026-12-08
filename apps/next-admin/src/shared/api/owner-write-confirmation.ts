import { GraphqlError } from './graphql.ts';

/** Require an explicit positive acknowledgement from a domain owner. */
export function requireOwnerWriteConfirmation(
  value: boolean | null | undefined,
  operation: string
): true {
  if (value !== true) {
    throw new Error(`${operation} was not confirmed by the owner`);
  }
  return true;
}

/** Require a non-null owner result for a mutation that creates or updates a resource. */
export function requireOwnerResult<T>(
  value: T | null | undefined,
  operation: string
): T {
  if (value === null || value === undefined) {
    throw new Error(`${operation} did not return a result from the owner`);
  }
  return value;
}

/** Only a definitive owner rejection cancels an uncertain write attempt. */
export function isDefinitiveOwnerWriteRefusal(error: unknown): boolean {
  return (
    error instanceof GraphqlError &&
    error.retryable === false &&
    error.outcome === 'rejected'
  );
}
