'use client';

import { CheckCircle2 } from 'lucide-react';
import { useTranslations } from '@rustok/next-fluent';

export function AcceptedAnswerBadge({ accepted }: { accepted: boolean }) {
  const forum = useTranslations('Forum');
  if (!accepted) return null;
  return (
    <div className="mt-3">
      <span className="inline-flex items-center gap-1 rounded-full bg-emerald-500/15 px-2.5 py-0.5 text-xs font-medium text-emerald-700 dark:text-emerald-300">
        <CheckCircle2 className="h-3 w-3" aria-hidden="true" />
        {forum('acceptedAnswer')}
      </span>
    </div>
  );
}
