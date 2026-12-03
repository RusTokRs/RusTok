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
