'use client';

import type { ReactTable, RowData, StockFeatures } from '@tanstack/react-table';
import { useTranslations } from '@rustok/next-fluent/client';
import { Settings2 } from 'lucide-react';

import { Button } from '@/shared/ui/shadcn/button';
import {
  Command,
  CommandEmpty,
  CommandGroup,
  CommandInput,
  CommandItem,
  CommandList
} from '@/shared/ui/shadcn/command';
import {
  Popover,
  PopoverContent,
  PopoverTrigger
} from '@/shared/ui/shadcn/popover';
import { cn } from '@/shared/lib/utils';
import { CheckIcon, CaretSortIcon } from '@radix-ui/react-icons';

interface DataTableViewOptionsProps<TData extends RowData = any> {
  table: ReactTable<StockFeatures, TData>;
}

export function DataTableViewOptions<TData extends RowData = any>({
  table
}: DataTableViewOptionsProps<TData>) {
  const t = useTranslations('data-table');
  // Match the header's Hide action for computed cells as well as accessors.
  const columns = table
    .getAllLeafColumns()
    .filter((column) => column.getCanHide());
  if (!columns.length) return null;

  return (
    <Popover>
      <PopoverTrigger asChild>
        <Button
          aria-label={t('toggle-columns')}
          role='combobox'
          variant='outline'
          size='sm'
          className='ml-auto flex h-8'
        >
          <Settings2 />
          <span className='hidden lg:inline'>{t('view')}</span>
          <CaretSortIcon className='ml-auto opacity-50' />
        </Button>
      </PopoverTrigger>
      <PopoverContent align='end' className='w-44 p-0'>
        <Command>
          <CommandInput placeholder={t('search-columns')} />
          <CommandList>
            <CommandEmpty>{t('no-columns')}</CommandEmpty>
            <CommandGroup>
              {columns.map((column) => {
                const { meta, header } = column.columnDef;
                const label =
                  meta?.label ??
                  (typeof header === 'string' && header ? header : column.id);
                return (
                  <CommandItem
                    key={column.id}
                    value={column.id}
                    keywords={[label]}
                    onSelect={() =>
                      column.toggleVisibility(!column.getIsVisible())
                    }
                  >
                    <span className='truncate'>{label}</span>
                    <CheckIcon
                      className={cn(
                        'ml-auto size-4 shrink-0',
                        column.getIsVisible() ? 'opacity-100' : 'opacity-0'
                      )}
                    />
                  </CommandItem>
                );
              })}
            </CommandGroup>
          </CommandList>
        </Command>
      </PopoverContent>
    </Popover>
  );
}
