import Link from '@/shared/locale/shopper-navigation';
import { ArrowLeft } from 'lucide-react';
import type { ForumBreadcrumbItem } from './category-route';

export function ForumBreadcrumbs({ items, label, back }: {
  items: ForumBreadcrumbItem[];
  label: string;
  back?: { href: string; label: string };
}) {
  return (
    <nav aria-label={label} className="flex min-w-0 flex-wrap items-center gap-2 text-sm text-muted-foreground">
      {back && (
        <Link href={back.href} className="inline-flex items-center gap-1.5 font-medium hover:text-foreground">
          <ArrowLeft aria-hidden="true" className="h-3.5 w-3.5" />
          {back.label}
        </Link>
      )}
      <ol className="flex min-w-0 flex-wrap items-center gap-2">
        {items.map((item, index) => (
          <li key={item.id} className="flex min-w-0 items-baseline gap-2">
            {(back || index > 0) && <span aria-hidden="true">/</span>}
            {item.href ? (
              <Link href={item.href} className="min-w-0 hover:underline">
                <bdi lang={item.lang} dir="auto" className="[overflow-wrap:anywhere]">{item.label}</bdi>
              </Link>
            ) : (
              <bdi lang={item.lang} dir="auto" aria-current={item.current ? 'page' : undefined}
                className="min-w-0 font-semibold text-foreground [overflow-wrap:anywhere]">{item.label}</bdi>
            )}
          </li>
        ))}
      </ol>
    </nav>
  );
}
