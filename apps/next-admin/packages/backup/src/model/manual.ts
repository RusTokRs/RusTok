import {
  validManualId,
  type ManualRequest,
  type ManualSettings,
  type ManualState,
  type ManualStatus
} from '../api/backup';

export type ManualAction = 'load' | 'submit' | 'observe' | 'cancel';
export type ManualOperation =
  | { kind: 'load' }
  | { kind: 'submit'; request: ManualRequest; retry: boolean }
  | { kind: 'observe' | 'cancel'; id: string; vault?: string };

export interface ManualView {
  settings: ManualSettings | null;
  input: string;
  attempt: ManualRequest | null;
  known: ManualStatus | null;
  visible: boolean;
  tracked: boolean;
  error: string;
}
export const emptyManualView = (): ManualView => ({
  settings: null,
  input: '',
  attempt: null,
  known: null,
  visible: false,
  tracked: false,
  error: ''
});
const terminal = (state: ManualState) =>
  ['PUBLISHED', 'ABANDONED', 'CANCELLED', 'EXPIRED'].includes(state);
function canAdvance(old: ManualState, state: ManualState) {
  return (
    old === state ||
    old === 'PENDING' ||
    (old === 'CLAIMED' && (state === 'PUBLISHED' || state === 'ABANDONED'))
  );
}
export function manualObserved(view: ManualView): ManualStatus | null {
  return view.visible ? view.known : null;
}
export function canEditManual(view: ManualView) {
  return (
    view.attempt === null &&
    (!view.tracked || (view.known !== null && terminal(view.known.state)))
  );
}
export function editManual(view: ManualView, input: string): ManualView {
  return canEditManual(view)
    ? { ...view, input, known: null, visible: false, tracked: false, error: '' }
    : view;
}
export function manualId(view: ManualView): string | undefined {
  return validManualId(view.input) ? view.input : undefined;
}
function manualVault(view: ManualView): string | undefined {
  return view.attempt?.vaultId ?? view.known?.vaultId;
}
export function canSubmitManual(view: ManualView) {
  return (
    !!view.settings &&
    (view.attempt
      ? view.attempt.vaultId === view.settings.vaultId
      : !view.input && !view.tracked)
  );
}
export function canCancelManual(view: ManualView) {
  return manualObserved(view)?.state === 'PENDING';
}
export function beginManual(
  view: ManualView,
  action: ManualAction,
  newId: string
): { view: ManualView; operation: ManualOperation } | null {
  let next = { ...view, error: '' };
  switch (action) {
    case 'load':
      return { view: { ...next, settings: null }, operation: { kind: 'load' } };
    case 'submit': {
      if (!canSubmitManual(view) || !view.settings) return null;
      const retry = view.attempt !== null;
      if (!view.attempt && !validManualId(newId)) return null;
      const request = view.attempt ?? {
        requestId: newId,
        vaultId: view.settings.vaultId
      };
      next = {
        ...next,
        input: request.requestId,
        attempt: request,
        tracked: true,
        visible: false
      };
      return { view: next, operation: { kind: 'submit', request, retry } };
    }
    case 'observe':
    case 'cancel': {
      const id = manualId(view);
      if (!id || (action === 'cancel' && !canCancelManual(view))) return null;
      return {
        view: { ...next, visible: false },
        operation: { kind: action, id, vault: manualVault(view) }
      };
    }
  }
}
export function acceptManualStatus(
  view: ManualView,
  status: ManualStatus
): ManualView {
  const old = view.known;
  const vault = manualVault(view);
  if (
    manualId(view) !== status.requestId ||
    (vault !== undefined && vault !== status.vaultId) ||
    (old &&
      (old.acceptedEpoch !== status.acceptedEpoch ||
        old.expiresEpoch !== status.expiresEpoch ||
        !canAdvance(old.state, status.state) ||
        (old.resolvedEpoch !== null &&
          old.resolvedEpoch !== status.resolvedEpoch) ||
        (old.claimId !== null && old.claimId !== status.claimId) ||
        (old.claimedEpoch !== null &&
          old.claimedEpoch !== status.claimedEpoch) ||
        (old.archiveSha256 !== null &&
          old.archiveSha256 !== status.archiveSha256)))
  ) {
    throw new Error('unavailable');
  }
  return {
    ...view,
    known: status,
    visible: true,
    tracked: true,
    attempt: null,
    error: ''
  };
}
export function failManual(
  view: ManualView,
  operation: ManualOperation,
  error: string
): ManualView {
  const firstRefused =
    operation.kind === 'submit' && !operation.retry && error !== 'unavailable';
  return {
    ...view,
    error,
    settings: error === 'forbidden' ? null : view.settings,
    visible:
      operation.kind === 'load' && error !== 'forbidden' ? view.visible : false,
    attempt: firstRefused ? null : view.attempt,
    tracked: firstRefused ? false : view.tracked
  };
}
