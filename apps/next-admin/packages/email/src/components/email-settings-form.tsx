'use client';

import { useTranslations } from '@rustok/next-fluent/client';
import {
  Card,
  CardContent,
  CardHeader,
  CardTitle
} from '@/shared/ui/shadcn/card';
import type { EmailSettings } from '../api/email';

interface EmailSettingsFormProps {
  initialSettings: EmailSettings;
}

export function EmailSettingsForm({
  initialSettings: settings
}: EmailSettingsFormProps) {
  const t = useTranslations('email');
  const fields = [
    [
      t('general.enabled'),
      t(
        settings.enabled && settings.provider === 'smtp'
          ? 'stateEnabled'
          : 'stateDisabled'
      )
    ],
    [t('provider'), settings.provider],
    [t('general.from'), settings.from],
    [t('general.resetBaseUrl'), settings.resetBaseUrl ?? t('notAvailable')],
    [t('smtp.host'), settings.smtpHost],
    [t('smtp.port'), String(settings.smtpPort)],
    [t('smtp.username'), settings.smtpUsername]
  ];

  return (
    <Card>
      <CardHeader>
        <CardTitle>{t('title')}</CardTitle>
      </CardHeader>
      <CardContent className='space-y-4'>
        <p role='status' className='text-muted-foreground text-sm'>
          {t('deploymentNotice')}
        </p>
        <dl className='space-y-3'>
          {fields.map(([label, value]) => (
            <div key={label}>
              <dt className='font-medium'>{label}</dt>
              <dd className='break-all'>{value}</dd>
            </div>
          ))}
        </dl>
      </CardContent>
    </Card>
  );
}
