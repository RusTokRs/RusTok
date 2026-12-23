'use client';

import React, { useState } from 'react';

export function ForumCategoryImage({ url, fallback, className }: {
  url?: string | null;
  fallback: React.ReactNode;
  className: string;
}) {
  return (
    <span aria-hidden="true" className={`relative overflow-hidden flex shrink-0 items-center justify-center ${className}`}>
      {fallback}
      {url && <CategoryImage key={url} url={url} />}
    </span>
  );
}

function CategoryImage({ url }: { url: string }) {
  const [failed, setFailed] = useState(false);
  return failed ? null : <img src={url} alt="" loading="lazy" decoding="async"
    className="absolute inset-0 h-full w-full object-cover" onError={() => setFailed(true)} />;
}

export function ForumCategoryCover({ url }: { url?: string | null }) {
  return url ? <CategoryCover key={url} url={url} /> : null;
}

function CategoryCover({ url }: { url: string }) {
  const [failed, setFailed] = useState(false);
  return failed ? null : <img src={url} alt="" loading="lazy" decoding="async"
    className="mb-4 h-28 w-full rounded-xl object-cover sm:h-36" onError={() => setFailed(true)} />;
}
