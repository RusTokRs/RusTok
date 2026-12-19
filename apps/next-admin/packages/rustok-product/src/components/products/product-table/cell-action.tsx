'use client';

import * as React from 'react';
import { Button } from '@/shared/ui/shadcn/button';
import {
  DropdownMenu,
  DropdownMenuContent,
  DropdownMenuItem,
  DropdownMenuLabel,
  DropdownMenuSeparator,
  DropdownMenuTrigger
} from '@/shared/ui/shadcn/dropdown-menu';
import { MoreHorizontal, ExternalLink, Edit } from 'lucide-react';
import Link from 'next/link';
import type { ProductListItem } from '../../../api/types';
import type { CatalogOperation } from '../../../catalog-batch';

interface CellActionProps {
  data: ProductListItem;
  blocked?: boolean;
  onOperation?: (
    operation: CatalogOperation,
    ids: string[]
  ) => Promise<boolean>;
}

export const CellAction: React.FC<CellActionProps> = ({
  data,
  blocked = false,
  onOperation
}) => {
  const run = (operation: CatalogOperation) => {
    if (blocked || !onOperation) return;
    if (
      operation === 'DELETE' &&
      !window.confirm(
        `Delete Product "${data.title || data.id}"? This cannot be undone.`
      )
    )
      return;
    void onOperation(operation, [data.id]);
  };
  return (
    <DropdownMenu modal={false}>
      <DropdownMenuTrigger asChild>
        <Button variant='ghost' className='h-8 w-8 p-0'>
          <span className='sr-only'>Open menu</span>
          <MoreHorizontal className='h-4 w-4' />
        </Button>
      </DropdownMenuTrigger>
      <DropdownMenuContent align='end'>
        <DropdownMenuLabel>Actions</DropdownMenuLabel>
        <DropdownMenuItem asChild>
          <Link href={`/dashboard/product/${data.id}`}>
            <Edit className='mr-2 h-4 w-4' /> Edit Details
          </Link>
        </DropdownMenuItem>
        <DropdownMenuSeparator />
        <DropdownMenuItem asChild>
          <Link href={`/dashboard/product/${data.id}`} target='_blank'>
            <ExternalLink className='mr-2 h-4 w-4' /> Open in new tab
          </Link>
        </DropdownMenuItem>
        {onOperation && (
          <>
            <DropdownMenuSeparator />
            <DropdownMenuItem
              disabled={blocked || data.status.toUpperCase() === 'ACTIVE'}
              onSelect={() => run('ACTIVE')}
            >
              Publish
            </DropdownMenuItem>
            <DropdownMenuItem
              disabled={blocked || data.status.toUpperCase() === 'DRAFT'}
              onSelect={() => run('DRAFT')}
            >
              Set to draft
            </DropdownMenuItem>
            <DropdownMenuItem
              disabled={blocked || data.status.toUpperCase() === 'ARCHIVED'}
              onSelect={() => run('ARCHIVED')}
            >
              Archive
            </DropdownMenuItem>
            <DropdownMenuItem disabled={blocked} onSelect={() => run('DELETE')}>
              Delete
            </DropdownMenuItem>
          </>
        )}
      </DropdownMenuContent>
    </DropdownMenu>
  );
};
