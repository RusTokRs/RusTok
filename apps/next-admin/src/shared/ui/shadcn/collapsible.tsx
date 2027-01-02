'use client';

import { Slot } from '@radix-ui/react-slot';
import {
  createContext,
  useContext,
  useId,
  useState,
  type ComponentProps,
  type MouseEvent
} from 'react';

type DisclosureState = {
  open: boolean;
  toggle: () => void;
  contentId: string;
};

const DisclosureContext = createContext<DisclosureState | null>(null);

function useDisclosure() {
  const context = useContext(DisclosureContext);
  if (!context) throw new Error('Collapsible must own its trigger and content');
  return context;
}

type CollapsibleProps = Omit<ComponentProps<'div'>, 'style'> & {
  asChild?: boolean;
  defaultOpen?: boolean;
};

// The shell's disclosures do not animate measured heights. Native button
// semantics and the hidden attribute need no inline styles or layout reads.
function Collapsible({
  asChild = false,
  defaultOpen = false,
  children,
  ...props
}: CollapsibleProps) {
  const [open, setOpen] = useState(defaultOpen);
  const contentId = useId();
  const Root = asChild ? Slot : 'div';

  return (
    <DisclosureContext.Provider
      value={{ open, toggle: () => setOpen(value => !value), contentId }}
    >
      <Root
        {...props}
        data-slot='collapsible'
        data-state={open ? 'open' : 'closed'}
      >
        {children}
      </Root>
    </DisclosureContext.Provider>
  );
}

function CollapsibleTrigger({
  asChild = false,
  onClick,
  ...props
}: Omit<ComponentProps<'button'>, 'style'> & { asChild?: boolean }) {
  const { open, toggle, contentId } = useDisclosure();
  const Trigger = asChild ? Slot : 'button';

  return (
    <Trigger
      {...props}
      type='button'
      data-slot='collapsible-trigger'
      data-state={open ? 'open' : 'closed'}
      aria-expanded={open}
      aria-controls={contentId}
      onClick={(event: MouseEvent<HTMLButtonElement>) => {
        onClick?.(event);
        if (!event.defaultPrevented) toggle();
      }}
    />
  );
}

function CollapsibleContent({
  children,
  ...props
}: Omit<ComponentProps<'div'>, 'style' | 'hidden' | 'id'>) {
  const { open, contentId } = useDisclosure();

  return (
    <div
      {...props}
      id={contentId}
      data-slot='collapsible-content'
      data-state={open ? 'open' : 'closed'}
      hidden={!open}
    >
      {open && children}
    </div>
  );
}

export { Collapsible, CollapsibleTrigger, CollapsibleContent };
