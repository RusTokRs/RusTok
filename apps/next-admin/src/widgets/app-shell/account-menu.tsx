'use client';

import {
  useEffect,
  useId,
  useRef,
  useState,
  type KeyboardEvent
} from 'react';
import { Avatar, AvatarFallback } from '@/shared/ui/shadcn/avatar';
import { SidebarMenuButton } from '@/shared/ui/shadcn/sidebar';
import { cn } from '@/shared/lib/utils';
import {
  IconChevronDown,
  IconChevronsDown,
  IconLogout,
  IconUserCircle
} from '@tabler/icons-react';
import { useDashboardProfile } from '@/entities/user/dashboard-profile';
import { useSession } from 'next-auth/react';
import { useConfirmedSignOut } from '@/shared/hooks/use-confirmed-sign-out';
import { useTranslations } from '@rustok/next-fluent/client';
import { useRouter } from 'next/navigation';
import { UserAvatarProfile } from './user-avatar-profile';

const ITEM_CLASSES =
  'hover:bg-accent hover:text-accent-foreground focus:bg-accent focus:text-accent-foreground flex w-full items-center rounded-sm px-2 py-1.5 text-left text-sm outline-none disabled:pointer-events-none disabled:opacity-50';

type Placement = 'header' | 'sidebar';

/** Both shell account entry points share one static, keyboard-operable menu.
 * Its two known placements need no portal, measured geometry or injected CSS. */
export function AccountMenu({ placement }: { placement: Placement }) {
  const router = useRouter();
  const { data: session } = useSession();
  const tMenu = useTranslations('app.menu');
  const user = session?.user;
  const {
    observation: { profile }
  } = useDashboardProfile();
  const email = profile?.email ?? user?.email ?? '';
  const name = profile?.name?.trim() || null;
  const displayName = name || email || tMenu('defaultUser');
  const role = profile?.role || user?.role || 'user';
  const initial = displayName.trim().slice(0, 1).toUpperCase() || tMenu('userInitial');
  const { signOut, isSigningOut } = useConfirmedSignOut(user?.rustokSessionId);
  const avatarUser = user ? { email, name, role } : null;

  const [open, setOpen] = useState(false);
  const id = useId();
  const triggerId = id + '-trigger';
  const menuId = id + '-menu';
  const rootRef = useRef<HTMLDivElement>(null);
  const triggerRef = useRef<HTMLButtonElement>(null);
  const menuRef = useRef<HTMLDivElement>(null);
  const initialFocus = useRef<'first' | 'last'>('first');

  function enabledItems() {
    return Array.from(
      menuRef.current?.querySelectorAll<HTMLButtonElement>(
        'button[role="menuitem"]:not(:disabled)'
      ) ?? []
    );
  }

  function close(restoreFocus: boolean) {
    setOpen(false);
    if (restoreFocus) triggerRef.current?.focus();
  }

  function openMenu(focus: 'first' | 'last') {
    initialFocus.current = focus;
    setOpen(true);
  }

  useEffect(() => {
    if (!open) return;
    const menu = menuRef.current;
    const items = menu?.querySelectorAll<HTMLButtonElement>(
      'button[role="menuitem"]:not(:disabled)'
    );
    if (items?.length) {
      items[initialFocus.current === 'last' ? items.length - 1 : 0].focus();
    }
    const outside = (event: Event) => {
      if (event.target instanceof Node && !rootRef.current?.contains(event.target))
        setOpen(false);
    };
    document.addEventListener('pointerdown', outside);
    document.addEventListener('focusin', outside);
    return () => {
      document.removeEventListener('pointerdown', outside);
      document.removeEventListener('focusin', outside);
    };
  }, [open]);

  function onTriggerKey(event: KeyboardEvent<HTMLButtonElement>) {
    if (event.key === 'ArrowDown' || event.key === 'ArrowUp') {
      event.preventDefault();
      if (!open) openMenu(event.key === 'ArrowUp' ? 'last' : 'first');
      else {
        const items = enabledItems();
        (event.key === 'ArrowUp' ? items.at(-1) : items[0])?.focus();
      }
    } else if (event.key === 'Escape' && open) {
      event.preventDefault();
      close(true);
    }
  }

  function onMenuKey(event: KeyboardEvent<HTMLDivElement>) {
    if (event.key === 'Escape') {
      event.preventDefault();
      close(true);
      return;
    }
    if (event.key === 'Tab') {
      // Let the browser continue its normal tab traversal from the trigger.
      close(true);
      return;
    }
    const items = enabledItems();
    if (!items.length) return;
    const current = items.indexOf(document.activeElement as HTMLButtonElement);
    const next = event.key === 'ArrowDown'
      ? (current + 1) % items.length
      : event.key === 'ArrowUp'
        ? (current < 0 ? items.length - 1 : (current - 1 + items.length) % items.length)
        : event.key === 'Home' ? 0 : event.key === 'End' ? items.length - 1 : null;
    if (next !== null) {
      event.preventDefault();
      items[next]?.focus();
    }
  }

  const triggerProps = {
    ref: triggerRef,
    id: triggerId,
    type: 'button' as const,
    'aria-label': tMenu('defaultUser'),
    'aria-haspopup': 'menu' as const,
    'aria-expanded': open,
    'aria-controls': menuId,
    'data-state': open ? 'open' : 'closed',
    onClick: () => open ? close(true) : openMenu('first'),
    onKeyDown: onTriggerKey
  };

  return (
    <div ref={rootRef} className='relative' data-account-menu={placement}>
      {placement === 'header' ? (
        <button
          {...triggerProps}
          className='hover:bg-accent focus-visible:ring-ring flex items-center gap-2 rounded-lg p-2 transition-colors focus-visible:ring-2 focus-visible:outline-none'
        >
          <Avatar className='h-8 w-8'>
            <AvatarFallback className='bg-primary text-primary-foreground text-sm font-semibold'>
              {initial}
            </AvatarFallback>
          </Avatar>
          <div className='hidden text-left md:block'>
            <p className='text-foreground text-sm leading-none font-medium'>{displayName}</p>
            <p className='text-muted-foreground mt-1 text-xs'>{role}</p>
          </div>
          <IconChevronDown aria-hidden='true' className='text-muted-foreground size-4' />
        </button>
      ) : (
        <SidebarMenuButton
          {...triggerProps}
          size='lg'
          className='data-[state=open]:bg-sidebar-accent data-[state=open]:text-sidebar-accent-foreground'
        >
          {avatarUser && <UserAvatarProfile className='h-8 w-8 rounded-lg' showInfo user={avatarUser} />}
          <IconChevronsDown aria-hidden='true' className='ml-auto size-4' />
        </SidebarMenuButton>
      )}
      <div
        ref={menuRef}
        id={menuId}
        role='menu'
        aria-labelledby={triggerId}
        hidden={!open}
        data-slot='account-menu-panel'
        className={cn(
          'bg-popover text-popover-foreground absolute z-50 w-56 max-w-[calc(100vw-1rem)] rounded-lg border p-1 shadow-md',
          placement === 'header' ? 'end-0 top-full mt-1' : 'start-0 bottom-full mb-1'
        )}
        onKeyDown={onMenuKey}
      >
        <div className='px-2 py-1.5 text-sm' role='presentation'>
          <p className='truncate font-medium'>{displayName}</p>
          {email && email !== displayName && <p className='text-muted-foreground truncate text-xs'>{email}</p>}
        </div>
        <div role='separator' className='bg-border my-1 h-px' />
        <button
          type='button'
          role='menuitem'
          tabIndex={-1}
          className={ITEM_CLASSES}
          onClick={() => {
            close(true);
            router.push('/dashboard/profile');
          }}
        >
          <IconUserCircle aria-hidden='true' className='mr-2 size-4' />
          {tMenu('profile')}
        </button>
        <div role='separator' className='bg-border my-1 h-px' />
        <button
          type='button'
          role='menuitem'
          tabIndex={-1}
          disabled={isSigningOut}
          className={cn(ITEM_CLASSES, 'text-destructive focus:text-destructive')}
          onClick={() => {
            close(true);
            void signOut();
          }}
        >
          <IconLogout aria-hidden='true' className='mr-2 size-4' />
          {tMenu(isSigningOut ? 'signingOut' : 'signOut')}
        </button>
      </div>
    </div>
  );
}
