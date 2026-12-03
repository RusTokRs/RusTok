export const deliveryProfiles = [
  {
    value: 'outbox',
    label: 'transport.outbox',
    route: 'transport.outboxRoute'
  },
  {
    value: 'outbox_iggy',
    label: 'transport.outboxIggy',
    route: 'transport.outboxIggyRoute'
  }
] as const;

export function deliveryProfile(profile: string) {
  return deliveryProfiles.find((option) => option.value === profile);
}

export function isRestartRequired(
  selectedProfile: string,
  activeProfile: string,
  serverRestartRequired: boolean
): boolean {
  return serverRestartRequired || selectedProfile !== activeProfile;
}

export function canSaveProfile(profile: string, iggyReady: boolean): boolean {
  return profile === 'outbox' || (profile === 'outbox_iggy' && iggyReady);
}

export function formatSaveOutcomeKey(
  restartRequired: boolean
): 'saved' | 'savedWithoutRestart' {
  return restartRequired ? 'saved' : 'savedWithoutRestart';
}
