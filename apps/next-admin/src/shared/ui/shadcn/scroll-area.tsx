import type { ComponentProps } from 'react';
import { cn } from '@/shared/lib/utils';

/**
 * Host scroll containers use the browser's native overflow and scrollbar.
 * Unlike the Radix viewport this needs neither an injected style element nor
 * measured scrollbar geometry. The viewport stays keyboard-scrollable.
 */
function ScrollArea({
  className,
  tabIndex = 0,
  ...props
}: Omit<ComponentProps<'div'>, 'style'>) {
  return (
    <div
      {...props}
      data-slot='scroll-area'
      tabIndex={tabIndex}
      className={cn(
        'relative overflow-auto rounded-[inherit] focus-visible:ring-ring/50 focus-visible:outline-none focus-visible:ring-[3px]',
        className
      )}
    />
  );
}

export { ScrollArea };
