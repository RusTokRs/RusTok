'use client';

import * as React from 'react';
import { Slot } from '@radix-ui/react-slot';
import { usePathname } from 'next/navigation';

// The scoped CSS anchor and native top layer remove the need for a measured
// JS positioner. Older browsers retain their native title tooltip.
function supportsAnchoredPopover() {
  return typeof HTMLElement.prototype.showPopover === 'function' &&
    CSS.supports('anchor-scope', '--sidebar-tooltip-anchor') &&
    CSS.supports('position-area', 'right center');
}

const subscribe = () => () => {};
const serverSnapshot = () => false;

export function SidebarTooltip({
  label,
  children
}: {
  label: string;
  children: React.ReactElement;
}) {
  const supported = React.useSyncExternalStore(
    subscribe, supportsAnchoredPopover, serverSnapshot
  );
  const pathname = usePathname();
  const tip = React.useRef<HTMLDivElement>(null);
  const timer = React.useRef<ReturnType<typeof setTimeout> | null>(null);
  const hovered = React.useRef(false);
  const focused = React.useRef(false);

  const clearTimer = React.useCallback(() => {
    if (timer.current !== null) clearTimeout(timer.current);
    timer.current = null;
  }, []);

  const dismiss = React.useCallback(() => {
    clearTimer();
    if (tip.current?.matches(':popover-open')) tip.current.hidePopover();
  }, [clearTimer]);

  const show = () => {
    clearTimer();
    const element = tip.current;
    if (element?.isConnected && !element.matches(':popover-open')) {
      // A focused row and a hovered row must not display competing labels.
      for (const open of document.querySelectorAll<HTMLElement>(
        '[data-slot="sidebar-tooltip"]:popover-open'
      )) open.hidePopover();
      element.showPopover();
    }
  };

  const leave = () => {
    hovered.current = false;
    clearTimer();
    // Permit crossing the small gap into the tooltip without dismissing it.
    if (!focused.current) timer.current = setTimeout(dismiss, 180);
  };

  React.useEffect(() => {
    const escape = (event: KeyboardEvent) => {
      if (event.key === 'Escape') dismiss();
    };
    document.addEventListener('keydown', escape);
    return () => {
      document.removeEventListener('keydown', escape);
      hovered.current = false;
      focused.current = false;
      dismiss();
    };
  }, [dismiss, pathname]);

  if (!supported) return <Slot title={label}>{children}</Slot>;

  return (
    <>
      <Slot
        data-sidebar-tooltip-anchor=''
        onPointerEnter={(event: React.PointerEvent) => {
          if (event.pointerType === 'touch') return;
          hovered.current = true;
          show();
        }}
        onPointerLeave={leave}
        onFocus={(event: React.FocusEvent) => {
          if (!event.currentTarget.matches(':focus-visible')) return;
          focused.current = true;
          show();
        }}
        onBlur={() => {
          focused.current = false;
          if (!hovered.current) dismiss();
        }}
        onClick={dismiss}
      >
        {children}
      </Slot>
      <div
        ref={tip}
        popover='manual'
        data-slot='sidebar-tooltip'
        aria-hidden='true'
        onPointerEnter={() => {
          hovered.current = true;
          clearTimer();
        }}
        onPointerLeave={leave}
        className='bg-primary text-primary-foreground rounded-md px-3 py-1.5 text-xs shadow-md'
      >
        {label}
      </div>
    </>
  );
}
