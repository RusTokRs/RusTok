'use client';

import { useCallback } from 'react';
import {
  ProductEditorWorkspace,
  type ProductMediaLibraryItem,
  type ProductSession
} from '@rustok/product-admin';
import { listMedia } from '@rustok/media-admin';
import { useEnabledModulesContext } from '@/shared/lib/enabled-modules-context';

interface ProductEditorClientProps {
  productId: string;
  editorIntent?: string | string[];
  variantIntent?: string | string[];
  locale: string;
}

export function ProductEditorClient(props: ProductEditorClientProps) {
  const { enabledModules } = useEnabledModulesContext();
  const mediaEnabled = enabledModules.includes('media');

  const loadMediaLibrary = useCallback(
    async (session: ProductSession): Promise<ProductMediaLibraryItem[]> => {
      const res = await listMedia(session, { page: 1, perPage: 100 });
      return (
        res.items?.map((item) => ({
          id: item.id,
          name: item.originalName || item.filename,
          url: item.publicUrl ?? null
        })) ?? []
      );
    },
    []
  );

  return (
    <ProductEditorWorkspace
      {...props}
      loadMediaLibrary={mediaEnabled ? loadMediaLibrary : undefined}
    />
  );
}
