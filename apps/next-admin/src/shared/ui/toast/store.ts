export type ToastKind = 'success' | 'error' | 'warning' | 'loading';

export interface ToastEntry {
  readonly id: number;
  readonly kind: ToastKind;
  readonly message: string;
  readonly durationMs: number | null;
}

const EMPTY: readonly ToastEntry[] = [];
const MAX_ENTRIES = 32;

function duration(kind: ToastKind): number | null {
  switch (kind) {
    case 'loading': return null;
    case 'success': return 4000;
    case 'warning':
    case 'error': return 6000;
  }
}

export function createToastStore() {
  let entries = EMPTY;
  let nextId = 0;
  const listeners = new Set<() => void>();

  function publish(next: readonly ToastEntry[]) {
    entries = next;
    for (const listener of listeners) listener();
  }

  function notify(kind: ToastKind, message: string): number {
    const entry: ToastEntry = {
      id: ++nextId,
      kind,
      message,
      durationMs: duration(kind)
    };
    // New notices are immediately visible; old ephemeral notices are bounded.
    publish([entry, ...entries].slice(0, MAX_ENTRIES));
    return entry.id;
  }

  function settle(id: number, kind: 'success' | 'error', message: string) {
    // A dismissed/evicted notice cannot be resurrected by a late operation.
    const current = entries.find(entry => entry.id === id);
    if (!current || current.kind !== 'loading') return;
    const updated = { id, kind, message, durationMs: duration(kind) };
    publish([updated, ...entries.filter(entry => entry.id !== id)]);
  }

  return {
    getSnapshot: () => entries,
    getServerSnapshot: () => EMPTY,
    subscribe(listener: () => void) {
      listeners.add(listener);
      return () => { listeners.delete(listener); };
    },
    dismiss(id: number) {
      if (entries.some(entry => entry.id === id)) {
        publish(entries.filter(entry => entry.id !== id));
      }
    },
    success: (message: string) => notify('success', message),
    error: (message: string) => notify('error', message),
    warning: (message: string) => notify('warning', message),
    promise<T>(operation: Promise<T>, messages: {
      loading: string;
      success: string;
      error: string;
    }) {
      const id = notify('loading', messages.loading);
      // Both outcomes update the same notice; rejection is handled explicitly.
      return operation.then(
        () => settle(id, 'success', messages.success),
        () => settle(id, 'error', messages.error)
      );
    }
  };
}

/** One ephemeral notification authority for the mounted admin document. */
export const toastStore = createToastStore();
export const toast = {
  success: toastStore.success,
  error: toastStore.error,
  warning: toastStore.warning,
  promise: toastStore.promise
};
