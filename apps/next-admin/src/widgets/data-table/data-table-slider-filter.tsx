'use client';

import type { Column, RowData, StockFeatures } from '@tanstack/react-table';
import { useLocale, useTranslations } from '@rustok/next-fluent/client';
import * as React from 'react';

import { Button } from '@/shared/ui/shadcn/button';
import { Input } from '@/shared/ui/shadcn/input';
import { Label } from '@/shared/ui/shadcn/label';
import {
  Popover,
  PopoverContent,
  PopoverTrigger
} from '@/shared/ui/shadcn/popover';
import { Separator } from '@/shared/ui/shadcn/separator';
import { Slider } from '@/shared/ui/shadcn/slider';
import { cn } from '@/shared/lib/utils';
import { PlusCircle, XCircle } from 'lucide-react';

interface Range {
  min: number;
  max: number;
}

type RangeValue = [number, number];

function getIsValidRange(value: unknown): value is RangeValue {
  return (
    Array.isArray(value) &&
    value.length === 2 &&
    Number.isFinite(value[0]) &&
    Number.isFinite(value[1]) &&
    value[0] <= value[1]
  );
}

interface DataTableSliderFilterProps<TData extends RowData = any> {
  column: Column<StockFeatures, TData, unknown>;
  title?: string;
}

export function DataTableSliderFilter<TData extends RowData = any>({
  column,
  title
}: DataTableSliderFilterProps<TData>) {
  const id = React.useId();
  const t = useTranslations('data-table');
  const locale = useLocale();
  const stored = column.getFilterValue();
  const parsed = Array.isArray(stored)
    ? stored.map((value) => {
        if (typeof value === 'number') return value;
        return typeof value === 'string' && value.trim()
          ? Number(value)
          : Number.NaN;
      })
    : undefined;

  const columnFilterValue = getIsValidRange(parsed) ? parsed : undefined;

  const defaultRange = column.columnDef.meta?.range;
  const unit = column.columnDef.meta?.unit;
  const facetedRange = column.getFacetedMinMaxValues();

  const { min, max, step } = React.useMemo<Range & { step: number }>(() => {
    let minValue = 0;
    let maxValue = 100;

    if (defaultRange && getIsValidRange(defaultRange)) {
      [minValue, maxValue] = defaultRange;
    } else if (getIsValidRange(facetedRange)) {
      [minValue, maxValue] = facetedRange;
    }

    const rangeSize = maxValue - minValue;
    const step =
      rangeSize <= 20
        ? 1
        : rangeSize <= 100
          ? Math.ceil(rangeSize / 20)
          : Math.ceil(rangeSize / 50);

    return { min: minValue, max: maxValue, step };
  }, [defaultRange, facetedRange]);

  const range = React.useMemo((): RangeValue => {
    return columnFilterValue
      ? (columnFilterValue.map((value) =>
          Math.max(min, Math.min(max, value))
        ) as RangeValue)
      : [min, max];
  }, [columnFilterValue, min, max]);

  const formatValue = React.useCallback(
    (value: number) => {
      return value.toLocaleString(locale);
    },
    [locale]
  );

  const onFromInputChange = React.useCallback(
    (event: React.ChangeEvent<HTMLInputElement>) => {
      const numValue = event.target.valueAsNumber;
      if (!Number.isNaN(numValue) && numValue >= min && numValue <= range[1]) {
        column.setFilterValue([numValue, range[1]].map(String));
      }
    },
    [column, min, range]
  );

  const onToInputChange = React.useCallback(
    (event: React.ChangeEvent<HTMLInputElement>) => {
      const numValue = event.target.valueAsNumber;
      if (!Number.isNaN(numValue) && numValue <= max && numValue >= range[0]) {
        column.setFilterValue([range[0], numValue].map(String));
      }
    },
    [column, max, range]
  );

  const onSliderValueChange = React.useCallback(
    (value: RangeValue) => {
      if (Array.isArray(value) && value.length === 2) {
        column.setFilterValue(value.map(String));
      }
    },
    [column]
  );

  const onReset = React.useCallback(() => {
    column.setFilterValue(undefined);
  }, [column]);

  return (
    <Popover>
      <div className='inline-flex items-center'>
        {columnFilterValue && (
          <Button
            type='button'
            variant='ghost'
            size='icon'
            aria-label={
              title ? t('clear-named-filter', { title }) : t('clear-filters')
            }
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
            {!columnFilterValue && <PlusCircle />}
            <span>{title}</span>
            {columnFilterValue ? (
              <>
                <Separator
                  orientation='vertical'
                  className='mx-0.5 data-[orientation=vertical]:h-4'
                />
                {formatValue(columnFilterValue[0])} -{' '}
                {formatValue(columnFilterValue[1])}
                {unit ? ` ${unit}` : ''}
              </>
            ) : null}
          </Button>
        </PopoverTrigger>
      </div>
      <PopoverContent align='start' className='flex w-auto flex-col gap-4'>
        <div className='flex flex-col gap-3'>
          <p className='leading-none font-medium peer-disabled:cursor-not-allowed peer-disabled:opacity-70'>
            {title}
          </p>
          <div className='flex items-center gap-4'>
            <Label htmlFor={`${id}-from`} className='sr-only'>
              {t('range-from')}
            </Label>
            <div className='relative'>
              <Input
                id={`${id}-from`}
                type='number'
                aria-valuemin={min}
                aria-valuemax={max}
                inputMode='numeric'
                pattern='[0-9]*'
                placeholder={min.toString()}
                min={min}
                max={max}
                value={range[0]?.toString()}
                onChange={onFromInputChange}
                className={cn('h-8 w-24', unit && 'pr-8')}
              />
              {unit && (
                <span className='bg-accent text-muted-foreground absolute top-0 right-0 bottom-0 flex items-center rounded-r-md px-2 text-sm'>
                  {unit}
                </span>
              )}
            </div>
            <Label htmlFor={`${id}-to`} className='sr-only'>
              {t('range-to')}
            </Label>
            <div className='relative'>
              <Input
                id={`${id}-to`}
                type='number'
                aria-valuemin={min}
                aria-valuemax={max}
                inputMode='numeric'
                pattern='[0-9]*'
                placeholder={max.toString()}
                min={min}
                max={max}
                value={range[1]?.toString()}
                onChange={onToInputChange}
                className={cn('h-8 w-24', unit && 'pr-8')}
              />
              {unit && (
                <span className='bg-accent text-muted-foreground absolute top-0 right-0 bottom-0 flex items-center rounded-r-md px-2 text-sm'>
                  {unit}
                </span>
              )}
            </div>
          </div>
          <Label htmlFor={`${id}-slider`} className='sr-only'>
            {title}
          </Label>
          <Slider
            id={`${id}-slider`}
            min={min}
            max={max}
            step={step}
            value={range}
            onValueChange={onSliderValueChange}
          />
        </div>
        <Button
          type='button'
          aria-label={
            title ? t('clear-named-filter', { title }) : t('clear-filters')
          }
          variant='outline'
          size='sm'
          onClick={onReset}
        >
          {t('clear')}
        </Button>
      </PopoverContent>
    </Popover>
  );
}
