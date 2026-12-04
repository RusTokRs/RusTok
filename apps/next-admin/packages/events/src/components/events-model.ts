import type { EventDeliveryConfiguration } from '../api/events';

export const deliveryProfiles = [
  {
    value: 'outbox',
    label: 'transport.outbox',
    route: 'transport.outboxRoute'
  },
  {
    value: 'iggy',
    label: 'transport.iggy',
    route: 'transport.iggyRoute'
  }
] as const;

export function deliveryProfile(profile: string) {
  if (profile === 'outbox_iggy') {
    return {
      value: 'outbox_iggy',
      label: 'transport.outboxIggy',
      route: 'transport.outboxIggyRoute'
    } as const;
  }
  return deliveryProfiles.find((option) => option.value === profile);
}

export function isRestartRequired(
  selectedProfile: string,
  activeProfile: string,
  serverRestartRequired: boolean
): boolean {
  return serverRestartRequired || selectedProfile !== activeProfile;
}

export function canSaveProfile(
  profile: string,
  configuration: Pick<EventDeliveryConfiguration, 'activeProfile' | 'iggyJournalReady'>,
  iggyReady: boolean
): boolean {
  switch (profile) {
    case 'outbox':
      return configuration.activeProfile !== 'iggy';
    case 'iggy':
      return configuration.iggyJournalReady && iggyReady;
    default:
      return false;
  }
}

export function formatSaveOutcomeKey(
  restartRequired: boolean
): 'saved' | 'savedWithoutRestart' {
  return restartRequired ? 'saved' : 'savedWithoutRestart';
}
