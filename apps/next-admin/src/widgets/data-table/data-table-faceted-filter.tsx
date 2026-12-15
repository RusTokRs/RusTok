'use client';

import type { Option } from '@/types/data-table';
import type {
  CellData,
  Column,
  RowData,
  StockFeatures
} from '@tanstack/react-table';
import { useTranslations } from '@rustok/next-fluent/client';
import { PlusCircle, XCircle } from 'lucide-react';

import { Badge } from '@/shared/ui/shadcn/badge';
import { Button } from '@/shared/ui/shadcn/button';
import {
  Command,
  CommandEmpty,
  CommandGroup,
  CommandInput,
  CommandItem,
  CommandList,
  CommandSeparator
} from '@/shared/ui/shadcn/command';
import {
  Popover,
  PopoverContent,
  PopoverTrigger
} from '@/shared/ui/shadcn/popover';
import { Separator } from '@/shared/ui/shadcn/separator';
import { cn } from '@/shared/lib/utils';
import {
  hasSelectionForKey,
  selectionAfterClear,
  selectionAfterToggle,
  selectionEntry,
  splitSelection
} from '@rustok/ui-grid';
import * as React from 'react';
import { CheckIcon } from '@radix-ui/react-icons';

interface DataTableFacetedFilterProps<
  TData extends RowData = any,
  TValue extends CellData = CellData
> {
  column: Column<StockFeatures, TData, TValue>;
  title?: string;
  options: Option[];
  multiple?: boolean;
}

export function DataTableFacetedFilter<
  TData extends RowData = any,
  TValue extends CellData = CellData
>({
  column,
  title,
  options,
  multiple
}: DataTableFacetedFilterProps<TData, TValue>) {
  const t = useTranslations('data-table');
  const [open, setOpen] = React.useState(false);

  // TanStack and the URL hold bare option IDs. Only the shared facet
  // transitions operate on entries qualified by their column.
  const current = column.getFilterValue();
  const selectedValues = new Set<string>(Array.isArray(current) ? current : []);
  const entries = Array.from(selectedValues, (value) =>
    selectionEntry(column.id, value)
  );
  const hasSelection = hasSelectionForKey(entries, column.id);

  function onItemSelect(option: Option, isSelected: boolean) {
    if (multiple) {
      const values = selectionAfterToggle(entries, column.id, option.value)
        .map((entry) => splitSelection(entry)?.value)
        .filter((value) => value !== undefined);
      column.setFilterValue(values.length ? values : undefined);
    } else {
      column.setFilterValue(isSelected ? undefined : [option.value]);
      setOpen(false);
    }
  }

  function onReset() {
    const cleared = selectionAfterClear();
    column.setFilterValue(cleared.length ? cleared : undefined);
  }

  return (
    <Popover open={open} onOpenChange={setOpen}>
      <div className='inline-flex items-center'>
        {hasSelection && (
          <Button
            type='button'
            aria-label={
              title ? t('clear-named-filter', { title }) : t('clear-filters')
            }
            variant='ghost'
            size='icon'
            className='size-8'
            onClick={onReset}
          >
            <XCircle />
          </Button>
        )}
        <PopoverTrigger asChild>
          <Button
            type='button'
            variant='outline'
            size='sm'
            className='border-dashed'
          >
            {!hasSelection && <PlusCircle />}
            {title}
            {selectedValues.size > 0 && (
              <>
                <Separator
                  orientation='vertical'
                  className='mx-0.5 data-[orientation=vertical]:h-4'
                />
                <Badge
                  variant='secondary'
                  className='rounded-sm px-1 font-normal lg:hidden'
                >
                  {selectedValues.size}
                </Badge>
                <div className='hidden items-center gap-1 lg:flex'>
                  {selectedValues.size > 2 ? (
                    <Badge
                      variant='secondary'
                      className='rounded-sm px-1 font-normal'
                    >
                      {t('facet-selection', { selected: selectedValues.size })}
                    </Badge>
                  ) : (
                    options
                      .filter((option) => selectedValues.has(option.value))
                      .map((option) => (
                        <Badge
                          variant='secondary'
                          key={option.value}
                          className='rounded-sm px-1 font-normal'
                        >
                          {option.label}
                        </Badge>
                      ))
                  )}
                </div>
              </>
            )}
          </Button>
        </PopoverTrigger>
      </div>
      <PopoverContent className='w-[12.5rem] p-0' align='start'>
        <Command>
          <CommandInput placeholder={title} />
          <CommandList className='max-h-full'>
            <CommandEmpty>{t('no-filter-options')}</CommandEmpty>
            <CommandGroup className='max-h-[18.75rem] overflow-x-hidden overflow-y-auto'>
              {options.map((option) => {
                const isSelected = selectedValues.has(option.value);

                return (
                  <CommandItem
                    key={option.value}
                    value={option.value}
                    keywords={[option.label]}
                    onSelect={() => onItemSelect(option, isSelected)}
                  >
                    <div
                      className={cn(
                        'border-primary flex size-4 items-center justify-center rounded-sm border',
                        isSelected
                          ? 'bg-primary'
                          : 'opacity-50 [&_svg]:invisible'
                      )}
                    >
                      <CheckIcon />
                    </div>
                    {option.icon && <option.icon />}
                    <span className='truncate'>{option.label}</span>
                    {option.count !== undefined && (
                      <span className='ml-auto font-mono text-xs'>
                        {option.count}
                      </span>
                    )}
                  </CommandItem>
                );
              })}
            </CommandGroup>
            {selectedValues.size > 0 && (
              <>
                <CommandSeparator />
                <CommandGroup>
                  <CommandItem
                    onSelect={() => onReset()}
                    className='justify-center text-center'
                  >
                    {t('clear-filters')}
                  </CommandItem>
                </CommandGroup>
              </>
            )}
          </CommandList>
        </Command>
      </PopoverContent>
    </Popover>
  );
}
