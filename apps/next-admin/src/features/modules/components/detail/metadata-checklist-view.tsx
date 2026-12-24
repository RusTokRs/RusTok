'use client';

import { useMemo } from 'react';
import { Badge } from '@/shared/ui/shadcn/badge';
import type { MarketplaceModule } from '@/shared/api/modules';

interface MetadataItem {
  label: string;
  state: 'ready' | 'warn' | 'info';
  priority: 'required' | 'recommended' | 'optional';
  summary: string;
  detail: string;
}

interface MetadataChecklistViewProps {
  module: MarketplaceModule;
}

export function MetadataChecklistView({ module }: MetadataChecklistViewProps) {
  const checklist = useMemo<MetadataItem[]>(() => {
    const items: MetadataItem[] = [];

    // Description
    const descLen = Array.from(module.description?.trim() ?? '').length;
    if (descLen >= 20) {
      items.push({
        label: 'Description',
        state: 'ready',
        priority: 'required',
        summary: 'Ready',
        detail: `${descLen} characters available for catalog detail.`
      });
    } else {
      items.push({
        label: 'Description',
        state: 'warn',
        priority: 'required',
        summary: 'Required Gap',
        detail: 'Needs at least 20 characters to satisfy manifest validation.'
      });
    }

    // Publisher
    if (module.publisher?.trim()) {
      items.push({
        label: 'Publisher Identity',
        state: 'ready',
        priority: 'required',
        summary: 'Ready',
        detail: `Published by ${module.publisher.trim()}`
      });
    } else {
      items.push({
        label: 'Publisher Identity',
        state: 'warn',
        priority: 'required',
        summary: 'Required Gap',
        detail: 'Missing publisher identity in module descriptor.'
      });
    }

    // Cryptographic Signature & Checksum
    if (module.signaturePresent && module.checksumSha256) {
      items.push({
        label: 'Integrity & Signature',
        state: 'info',
        priority: 'required',
        summary: 'Evidence reported',
        detail:
          'The catalog reports a checksum and signature. Cryptographic verification is an owner operation.'
      });
    } else if (module.checksumSha256) {
      items.push({
        label: 'Integrity & Signature',
        state: 'warn',
        priority: 'recommended',
        summary: 'Unsigned',
        detail:
          'Checksum is present, but package is not cryptographically signed.'
      });
    } else {
      items.push({
        label: 'Integrity & Signature',
        state: 'warn',
        priority: 'required',
        summary: 'Missing Checksum',
        detail: 'No content-addressed checksum available.'
      });
    }

    // Platform Compatibility Range
    const hasMin = Boolean(module.rustokMinVersion);
    const hasMax = Boolean(module.rustokMaxVersion);
    if (hasMin || hasMax) {
      items.push({
        label: 'Platform Compatibility',
        state: 'ready',
        priority: 'recommended',
        summary: 'Specified',
        detail: `Compatible range: ${module.rustokMinVersion ?? '0.1.0'} - ${module.rustokMaxVersion ?? 'unbounded'}`
      });
    } else {
      items.push({
        label: 'Platform Compatibility',
        state: 'warn',
        priority: 'recommended',
        summary: 'Unbounded',
        detail: 'No minimum or maximum RusTok platform versions defined.'
      });
    }

    // Release Trail
    const versionsCount = module.versions?.length ?? 0;
    const yankedCount = module.versions?.filter((v) => v.yanked).length ?? 0;
    if (versionsCount > 0) {
      items.push({
        label: 'Release History',
        state: 'ready',
        priority: 'optional',
        summary: `${versionsCount} version(s)`,
        detail:
          yankedCount > 0
            ? `${yankedCount} yanked version(s) recorded in immutable history.`
            : 'No yank is reported in the returned version history.'
      });
    } else {
      items.push({
        label: 'Release History',
        state: 'info',
        priority: 'optional',
        summary: 'Draft',
        detail: 'No published releases recorded in the registry.'
      });
    }

    return items;
  }, [module]);

  const requiredGaps = checklist.filter(
    (item) => item.priority === 'required' && item.state === 'warn'
  ).length;
  const recommendedGaps = checklist.filter(
    (item) => item.priority === 'recommended' && item.state === 'warn'
  ).length;
  const readySignals = checklist.filter(
    (item) => item.state === 'ready'
  ).length;

  return (
    <div className='bg-background/80 space-y-3 rounded-lg border p-4'>
      <div className='flex flex-wrap items-center gap-2'>
        <p className='text-muted-foreground text-xs font-semibold tracking-wider uppercase'>
          Catalog metadata checklist
        </p>
        <Badge
          variant={requiredGaps > 0 ? 'destructive' : 'default'}
          className='text-xs'
        >
          {requiredGaps > 0
            ? `${requiredGaps} required issue(s)`
            : 'No required metadata gaps'}
        </Badge>
        {recommendedGaps > 0 && (
          <Badge
            variant='outline'
            className='border-amber-500/40 text-xs text-amber-600'
          >
            {recommendedGaps} recommended gap(s)
          </Badge>
        )}
        <Badge variant='secondary' className='text-xs'>
          {readySignals} metadata signal(s)
        </Badge>
      </div>

      <p className='text-muted-foreground text-xs'>
        Metadata hints only. Owner validation and governance determine release
        eligibility.
      </p>
      <div className='grid gap-3 sm:grid-cols-2 lg:grid-cols-3'>
        {checklist.map((item) => {
          const badgeVariant =
            item.state === 'ready'
              ? 'default'
              : item.state === 'warn'
                ? 'destructive'
                : 'secondary';
          const panelBorder =
            item.state === 'ready'
              ? 'border-emerald-500/30 bg-emerald-500/5'
              : item.state === 'warn'
                ? 'border-amber-500/30 bg-amber-500/5'
                : 'border-border bg-background';

          return (
            <div
              key={item.label}
              className={`rounded-lg border p-3 text-xs ${panelBorder}`}
            >
              <div className='mb-1 flex items-center justify-between gap-2'>
                <p className='text-foreground font-semibold'>{item.label}</p>
                <Badge variant={badgeVariant} className='text-[10px]'>
                  {item.summary}
                </Badge>
              </div>
              <p className='text-muted-foreground'>{item.detail}</p>
            </div>
          );
        })}
      </div>
    </div>
  );
}
