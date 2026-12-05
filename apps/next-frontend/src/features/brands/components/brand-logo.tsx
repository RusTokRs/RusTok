/*
 * Copyright (c) 2026 RusTokRs.
 * Licensed under the Business Source License 1.1 with RusTok Additional Use Grant.
 * See the LICENSE file in the project root for full license terms.
 */

'use client';

import { useState } from 'react';

export function BrandLogo({
  name,
  url,
  large = false
}: {
  name: string;
  /** Public descriptor URL provided by Media through the Brand GraphQL field. */
  url?: string | null;
  large?: boolean;
}) {
  const [failedUrl, setFailedUrl] = useState<string | null>(null);
  const size = large ? 'h-20 w-20 rounded-xl text-2xl' : 'h-12 w-12 rounded-lg text-lg';
  return (
    <div
      aria-hidden='true'
      className={`relative flex shrink-0 items-center justify-center overflow-hidden border bg-primary/10 font-bold text-primary ${size}`}
    >
      <span>{Array.from(name.trim())[0]?.toUpperCase() ?? ''}</span>
      {url && url !== failedUrl && (
        // Use the original public Media URL. The Next optimizer may not share
        // the request's tenant resolution or the Media deployment's public origin.
        // eslint-disable-next-line @next/next/no-img-element
        <img
          src={url}
          alt=''
          referrerPolicy='no-referrer'
          loading={large ? 'eager' : 'lazy'}
          onError={() => setFailedUrl(url)}
          className='absolute inset-0 h-full w-full bg-background object-contain p-1'
        />
      )}
    </div>
  );
}
