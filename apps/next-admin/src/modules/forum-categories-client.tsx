'use client';

import { MediaImagePicker, SelectedMediaImage } from '@rustok/media-admin';
import { ForumCategories } from '@rustok/forum-admin';

export function ForumCategoriesClient() {
  return (
    <ForumCategories
      renderImagePreview={(id) => <SelectedMediaImage id={id} />}
      renderImagePicker={(onPick, disabled) => (
        <MediaImagePicker onPick={onPick} disabled={disabled} />
      )}
    />
  );
}
