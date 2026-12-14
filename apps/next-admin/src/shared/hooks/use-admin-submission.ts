'use client';

import * as React from 'react';

/** Serialize a dialog's writes immediately, not after the next React render. */
export function useAdminSubmission() {
  const [submitting, setSubmitting] = React.useState(false);
  const pending = React.useRef(false);
  const mounted = React.useRef(true);

  React.useEffect(() => {
    mounted.current = true;
    return () => {
      mounted.current = false;
    };
  }, []);

  async function submit(write: () => Promise<void>) {
    if (!mounted.current || pending.current) return;
    pending.current = true;
    setSubmitting(true);
    try {
      await write();
    } finally {
      pending.current = false;
      if (mounted.current) setSubmitting(false);
    }
  }

  return { submitting, pending, mounted, submit };
}
