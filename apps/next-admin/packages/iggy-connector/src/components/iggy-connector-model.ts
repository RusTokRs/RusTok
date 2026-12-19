import type {
  IggyConnectorConfiguration,
  IggyConnectorInput
} from '../api/iggy-connector';

export const CONNECTOR_MODES = ['bundled', 'external'] as const;

export function isKnownMode(value: string): boolean {
  return CONNECTOR_MODES.some((mode) => mode === value);
}

export function parseAddresses(value: string): string[] {
  return value
    .split(/[\n,]/)
    .map((address) => address.trim())
    .filter(Boolean);
}

export function bundledState(configuration: IggyConnectorConfiguration) {
  if (!configuration.bundledSupported) return 'unsupported';
  if (!configuration.bundledAvailable) return 'missing';
  if (configuration.desiredMode === 'bundled' && configuration.restartRequired)
    return 'pending';
  return configuration.activeMode === 'bundled' ? 'enabled' : 'disabled';
}

export function canEnableBundled(
  configuration: IggyConnectorConfiguration,
  state: ReturnType<typeof bundledState>
): boolean {
  return (
    state === 'disabled' ||
    (state === 'enabled' && configuration.desiredMode !== 'bundled')
  );
}

export function isReadyForProfile(
  configuration: Pick<IggyConnectorConfiguration, 'configured' | 'desiredMode'>,
  mode: string,
  hasExternalEdits: boolean
): boolean {
  return (
    configuration.configured &&
    configuration.desiredMode === mode &&
    (mode !== 'external' || !hasExternalEdits)
  );
}

export function readinessKey(configuration: IggyConnectorConfiguration) {
  if (!configuration.configured) return 'configuration.required';
  if (configuration.restartRequired) return 'restart.required';
  return configuration.activeMode === 'inactive' ? 'inactive' : 'ready';
}

export function saveOutcomeKey(activeMode: string, restartRequired: boolean) {
  if (restartRequired) return 'saved.restart';
  return activeMode === 'inactive' ? 'saved.inactive' : 'saved';
}

export function bundledInput(): IggyConnectorInput {
  return {
    mode: 'bundled',
    externalAddresses: [],
    externalUsername: '',
    passwordResolver: '',
    passwordKey: '',
    tlsEnabled: false,
    tlsDomain: null
  };
}
