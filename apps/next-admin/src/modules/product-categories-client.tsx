'use client';

import { MediaImagePicker, SelectedMediaImage } from '@rustok/media-admin';
import { CategoriesPage } from '@rustok/product-admin';

export function ProductCategoriesClient() {
  return (
    <CategoriesPage
      renderImagePreview={(id) => <SelectedMediaImage id={id} />}
      renderImagePicker={(onPick, disabled) => (
        <MediaImagePicker onPick={onPick} disabled={disabled} />
      )}
    />
  );
}
