'use client';

import { MediaImagePicker } from '@rustok/media-admin';
import { CategoriesPage } from '@rustok/product-admin';

export function ProductCategoriesClient() {
  return <CategoriesPage renderImagePicker={(onPick, disabled) => (
    <MediaImagePicker onPick={onPick} disabled={disabled} />
  )} />;
}
