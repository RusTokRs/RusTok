'use client';

import { BrandsPage } from '@rustok/product-admin';
import { MediaImagePicker } from '@rustok/media-admin';
import { useEnabledModulesContext } from '@/shared/lib/enabled-modules-context';

export function BrandsClient() {
  const { enabledModules } = useEnabledModulesContext();
  return <BrandsPage renderLogoPicker={enabledModules.includes('media')
    ? (onPick, disabled) => <MediaImagePicker onPick={onPick} disabled={disabled} />
    : undefined} />;
}
