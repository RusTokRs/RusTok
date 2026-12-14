'use client';

export function MediaActions({
  disabled,
  pending,
  onDelete
}: {
  disabled: boolean;
  pending: boolean;
  onDelete: () => void;
}) {
  return (
    <button
      type='button'
      disabled={disabled}
      aria-busy={pending}
      onClick={() => {
        if (disabled || !window.confirm('Delete this media asset permanently?'))
          return;
        onDelete();
      }}
    >
      Delete
    </button>
  );
}
