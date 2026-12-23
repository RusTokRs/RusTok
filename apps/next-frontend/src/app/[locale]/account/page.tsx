/*
 * Copyright (c) 2026 RusTokRs.
 *
 * This file is part of RusTok.
 * Licensed under the Business Source License 1.1 with RusTok Additional Use Grant.
 * See the LICENSE file in the project root for full license terms.
 *
 * You may not remove or alter this copyright notice or license header.
 */

import type { Metadata } from 'next';
import Link from '@/shared/locale/shopper-navigation';
import { getTranslations, setRequestLocale } from '@rustok/next-fluent/server';
import { storefrontGraphql } from '@/shared/lib/graphql.server';
import { getStorefrontTenantSlug } from '@/shared/api/modules';
import { buildRequestSeoMetadata } from '@/shared/seo/request-site.server';
import { resolveSeoPageContextForRoute } from '@/shared/seo/runtime';
import { fetchStorefrontOrders } from '@rustok/order-frontend';
import {
  fetchProfileAvatarChoices, fetchProfileAvatarSettings, fetchProfileLocaleSettings,
  ProfileAvatarForm, ProfileLocaleForm
} from '@rustok/profiles-frontend';
import { saveAccountProfileAvatar, uploadAccountProfileAvatar } from './profile-avatar-action';
import { saveAccountProfileLocale } from './profile-locale-action';
import { readStorefrontAccessToken } from '@/shared/lib/auth.server';
import {
  Package,
  User,
  ShieldCheck,
  CreditCard,
  MapPin,
  ArrowRight,
  Clock,
  CheckCircle2,
  ExternalLink
} from 'lucide-react';

interface AccountPageProps {
  params: Promise<{ locale: string }>;
}

export async function generateMetadata({
  params,
}: AccountPageProps): Promise<Metadata> {
  const { locale } = await params;
  const isRu = locale.toLowerCase().startsWith('ru');
  const path = '/account';
  const seoResolution = await resolveSeoPageContextForRoute({
    locale,
    route: path,
  });

  return buildRequestSeoMetadata({
    locale,
    title: isRu ? 'Личный кабинет | RusToK' : 'My Account | RusToK',
    description: isRu
      ? 'Управление профилем, просмотр истории заказов и настройки аккаунта'
      : 'Manage your profile, view order history, and configure account settings',
    path,
    context: seoResolution.context,
    noindex: true,
  });
}

export default async function AccountPage({ params }: AccountPageProps) {
  const { locale } = await params;
  setRequestLocale(locale);
  const isRu = locale.toLowerCase().startsWith('ru');
  const tenantSlug = getStorefrontTenantSlug();

  const token = await readStorefrontAccessToken(tenantSlug);
  // The legacy user-cookie projection is not authoritative and can outlive
  // the session. Only the Auth owner's verified current user powers the banner.
  const user = token && tenantSlug
    ? await storefrontGraphql<{ me: { name: string | null; email: string } | null }>({
        query: 'query StorefrontAccountIdentity { me { name email } }',
        token, tenant: tenantSlug
      }).then((response) => response.errors?.length ? null : response.data?.me ?? null)
        .catch(() => null)
    : null;

  const [ordersData, profileSettings, avatarSettings, profileText] = await Promise.all([
    token ? fetchStorefrontOrders(storefrontGraphql, { perPage: 3 }, tenantSlug, token) : null,
    token && tenantSlug
      ? fetchProfileLocaleSettings(storefrontGraphql, token, tenantSlug)
          .then((profile) => ({ kind: 'loaded' as const, profile }))
          .catch(() => ({ kind: 'unavailable' as const }))
      : null,
    token && tenantSlug
      ? fetchProfileAvatarSettings(storefrontGraphql, token, tenantSlug)
          .then(async (profile) => profile && ({
            profile,
            choices: await fetchProfileAvatarChoices(storefrontGraphql, token, tenantSlug).catch(() => null)
          }))
          .catch(() => null)
      : null,
    getTranslations('ProfilesSettings')
  ]);
  const recentOrders = ordersData?.items ?? [];

  return (
    <main className='min-h-screen bg-background'>
      <div className='mx-auto max-w-6xl px-4 py-12 sm:px-6 lg:px-8 space-y-10'>
        {/* Welcome Banner */}
        <section className='rounded-3xl border border-border bg-card/60 p-8 backdrop-blur-md shadow-sm'>
          <div className='flex flex-col gap-6 sm:flex-row sm:items-center sm:justify-between'>
            <div className='flex items-center gap-4'>
              <div className='flex h-16 w-16 items-center justify-center rounded-2xl bg-primary/10 text-primary border border-primary/20'>
                <User className='h-8 w-8' />
              </div>
              <div className='space-y-1'>
                <h1 className='text-2xl font-bold tracking-tight text-foreground sm:text-3xl'>
                  {user?.name
                    ? isRu
                      ? `Здравствуйте, ${user.name}`
                      : `Welcome, ${user.name}`
                    : isRu
                    ? 'Личный кабинет'
                    : 'Customer Account'}
                </h1>
                <p className='text-sm text-muted-foreground'>
                  {user?.email ??
                    (user
                      ? isRu
                        ? 'Авторизованный покупатель'
                        : 'Authenticated Shopper'
                      : token
                        ? isRu
                          ? 'Сессия не подтверждена'
                          : 'Session unconfirmed'
                        : isRu
                          ? 'Гостевая сессия'
                          : 'Guest Session')}
                </p>
              </div>
            </div>
            <div className='flex items-center gap-3'>
              <Link
                href={`/${locale}/products`}
                className='inline-flex items-center gap-2 rounded-xl bg-primary px-4 py-2.5 text-xs font-semibold text-primary-foreground shadow transition hover:bg-primary/90'
              >
                {isRu ? 'В каталог товаров' : 'Browse Catalog'}
                <ArrowRight className='h-4 w-4' />
              </Link>
            </div>
          </div>
        </section>

        {profileSettings?.kind === 'loaded' && profileSettings.profile && (
          <ProfileLocaleForm
            key={profileSettings.profile.tenantId + ':' + profileSettings.profile.userId}
            initial={profileSettings.profile.preferredLocale}
            action={saveAccountProfileLocale.bind(null, {
              userId: profileSettings.profile.userId,
              tenantId: profileSettings.profile.tenantId
            })}
            text={{
              label: profileText('label'),
              hint: profileText('hint'),
              save: profileText('save'),
              saved: profileText('saved'),
              invalid: profileText('invalid'),
              failed: profileText('failed')
            }}
          />
        )}
        {profileSettings?.kind === 'unavailable' && (
          <p role='alert' className='text-sm text-destructive'>{profileText('unavailable')}</p>
        )}

        {avatarSettings && (
          <ProfileAvatarForm
            key={avatarSettings.profile.tenantId + ':' + avatarSettings.profile.userId}
            initial={avatarSettings.profile.avatarMediaId}
            choices={avatarSettings.choices}
            action={saveAccountProfileAvatar.bind(null, {
              userId: avatarSettings.profile.userId,
              tenantId: avatarSettings.profile.tenantId
            })}
            uploadAction={uploadAccountProfileAvatar.bind(null, {
              userId: avatarSettings.profile.userId,
              tenantId: avatarSettings.profile.tenantId
            })}
            text={{
              label: profileText('avatarLabel'),
              hint: profileText('avatarHint'),
              clear: profileText('avatarClear'),
              current: profileText('avatarCurrent'),
              save: profileText('avatarSave'),
              saved: profileText('avatarSaved'),
              invalid: profileText('avatarInvalid'),
              failed: profileText('avatarFailed'),
              unavailable: profileText('avatarUnavailable'),
              upload: profileText('avatarUpload'),
              uploadHint: profileText('avatarUploadHint'),
              uploaded: profileText('avatarUploaded'),
              uploadInvalid: profileText('avatarUploadInvalid'),
              uploadFailed: profileText('avatarUploadFailed')
            }}
          />
        )}

        {/* Quick Nav Cards Grid */}
        <section className='grid gap-6 sm:grid-cols-2 lg:grid-cols-4'>
          <Link
            href={`/${locale}/account/orders`}
            className='group rounded-2xl border border-border bg-card p-5 transition hover:border-primary/40 hover:shadow-md'
          >
            <div className='flex items-center gap-3 mb-3'>
              <div className='flex h-10 w-10 items-center justify-center rounded-xl bg-blue-500/10 text-blue-500 border border-blue-500/20'>
                <Package className='h-5 w-5' />
              </div>
              <h3 className='font-semibold text-card-foreground group-hover:text-primary transition'>
                {isRu ? 'Мои заказы' : 'My Orders'}
              </h3>
            </div>
            <p className='text-xs text-muted-foreground'>
              {isRu
                ? 'История покупок, электронные чеки и статусы отправлений'
                : 'Purchase history, receipts, and shipment progress'}
            </p>
          </Link>

          <div className='rounded-2xl border border-border bg-card p-5 opacity-80'>
            <div className='flex items-center gap-3 mb-3'>
              <div className='flex h-10 w-10 items-center justify-center rounded-xl bg-emerald-500/10 text-emerald-500 border border-emerald-500/20'>
                <MapPin className='h-5 w-5' />
              </div>
              <h3 className='font-semibold text-card-foreground'>
                {isRu ? 'Адреса доставки' : 'Addresses'}
              </h3>
            </div>
            <p className='text-xs text-muted-foreground'>
              {isRu
                ? 'Сохраненные адреса для быстрого оформления в 1 клик'
                : 'Saved shipping locations for fast 1-click checkout'}
            </p>
          </div>

          <div className='rounded-2xl border border-border bg-card p-5 opacity-80'>
            <div className='flex items-center gap-3 mb-3'>
              <div className='flex h-10 w-10 items-center justify-center rounded-xl bg-amber-500/10 text-amber-500 border border-amber-500/20'>
                <CreditCard className='h-5 w-5' />
              </div>
              <h3 className='font-semibold text-card-foreground'>
                {isRu ? 'Способы оплаты' : 'Payment Methods'}
              </h3>
            </div>
            <p className='text-xs text-muted-foreground'>
              {isRu
                ? 'Привязанные карты и счета безопасных платежей'
                : 'Linked cards and secure digital wallets'}
            </p>
          </div>

          <div className='rounded-2xl border border-border bg-card p-5 opacity-80'>
            <div className='flex items-center gap-3 mb-3'>
              <div className='flex h-10 w-10 items-center justify-center rounded-xl bg-violet-500/10 text-violet-500 border border-violet-500/20'>
                <ShieldCheck className='h-5 w-5' />
              </div>
              <h3 className='font-semibold text-card-foreground'>
                {isRu ? 'Безопасность' : 'Security'}
              </h3>
            </div>
            <p className='text-xs text-muted-foreground'>
              {isRu
                ? 'Пароль, двухфакторная аутентификация и сессии'
                : 'Password, two-factor auth, and active sessions'}
            </p>
          </div>
        </section>

        {/* Recent Orders Section */}
        <section className='rounded-3xl border border-border bg-card p-6 shadow-sm space-y-4'>
          <div className='flex items-center justify-between'>
            <div>
              <h2 className='text-lg font-bold text-foreground'>
                {isRu ? 'Недавние заказы' : 'Recent Orders'}
              </h2>
              <p className='text-xs text-muted-foreground'>
                {isRu
                  ? 'Последние операции оформления заказа'
                  : 'Latest checkout and fulfillment activity'}
              </p>
            </div>
            <Link
              href={`/${locale}/account/orders`}
              className='text-xs font-semibold text-primary hover:underline flex items-center gap-1'
            >
              {isRu ? 'Все заказы' : 'View all'}
              <ArrowRight className='h-3.5 w-3.5' />
            </Link>
          </div>

          {recentOrders.length === 0 ? (
            <div className='flex flex-col items-center justify-center py-10 text-center space-y-3 rounded-2xl border border-dashed border-border bg-muted/20'>
              <Package className='h-10 w-10 text-muted-foreground/40' />
              <p className='text-sm font-medium text-foreground'>
                {isRu ? 'Заказов пока нет' : 'No orders yet'}
              </p>
              <p className='text-xs text-muted-foreground max-w-sm'>
                {isRu
                  ? 'Когда вы оформите покупку, информация о ней появится здесь.'
                  : 'Once you complete a purchase, it will appear here.'}
              </p>
              <Link
                href={`/${locale}/products`}
                className='inline-flex items-center gap-1.5 rounded-lg border border-border bg-background px-3 py-1.5 text-xs font-medium text-foreground hover:bg-accent transition'
              >
                {isRu ? 'Перейти к покупкам' : 'Start shopping'}
              </Link>
            </div>
          ) : (
            <div className='divide-y divide-border'>
              {recentOrders.map((order) => (
                <div
                  key={order.id}
                  className='flex flex-col gap-3 py-4 sm:flex-row sm:items-center sm:justify-between'
                >
                  <div className='space-y-1'>
                    <div className='flex items-center gap-2'>
                      <span className='font-mono text-xs font-bold text-foreground'>
                        #{order.id.slice(0, 8)}
                      </span>
                      <span className='inline-flex items-center gap-1 rounded-full border border-primary/20 bg-primary/10 px-2 py-0.5 text-[11px] font-semibold text-primary capitalize'>
                        <Clock className='h-3 w-3' />
                        {order.status}
                      </span>
                    </div>
                    <p className='text-xs text-muted-foreground'>
                      {new Date(order.createdAt).toLocaleDateString(locale, {
                        year: 'numeric',
                        month: 'short',
                        day: 'numeric'
                      })}
                      {order.lineItems?.length
                        ? ` • ${order.lineItems.length} ${
                            isRu ? 'товаров' : 'items'
                          }`
                        : ''}
                    </p>
                  </div>
                  <div className='flex items-center gap-4 justify-between sm:justify-end'>
                    <span className='font-semibold text-sm text-foreground'>
                      {order.totalAmount} {order.currencyCode}
                    </span>
                    <Link
                      href={`/${locale}/orders/${order.id}`}
                      className='inline-flex items-center gap-1 rounded-lg border border-border px-2.5 py-1 text-xs font-medium text-muted-foreground hover:text-foreground hover:bg-accent transition'
                    >
                      {isRu ? 'Подробнее' : 'Details'}
                      <ExternalLink className='h-3 w-3' />
                    </Link>
                  </div>
                </div>
              ))}
            </div>
          )}
        </section>
      </div>
    </main>
  );
}
