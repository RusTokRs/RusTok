import { graphqlRequest } from '@/lib/graphql';

export interface GqlOpts {
  expectedSessionId?: string | null;
  tenantSlug?: string | null;
  tenantId?: string | null;
}

export interface EventsStatus {
  configuredProfile: string;
  iggyMode: string;
  relayIntervalMs: number;
  dlqEnabled: boolean;
  maxAttempts: number;
  pendingEvents: number | null;
  dlqEvents: number | null;
  availableTransports: string[];
}

export interface EventDeliveryConfiguration {
  activeProfile: string;
  desiredProfile: string;
  iggyMode: string;
  iggyConfigured: boolean;
  iggyJournalReady: boolean;
  activeRouteReady: boolean | null;
  restartRequired: boolean;
}

export interface EventDeliveryUpdate {
  desiredProfile: string;
  restartRequired: boolean;
}

export const EVENTS_STATUS_QUERY = `
query EventsStatus {
  eventsStatus {
    configuredProfile iggyMode relayIntervalMs dlqEnabled maxAttempts
    pendingEvents dlqEvents availableTransports
  }
}`;

export const EVENT_DELIVERY_CONFIGURATION_QUERY = `
query EventDeliveryConfiguration {
  eventDeliveryConfiguration {
    activeProfile desiredProfile iggyMode iggyConfigured iggyJournalReady activeRouteReady restartRequired
  }
}`;

export const UPDATE_EVENT_DELIVERY_CONFIGURATION_MUTATION = `
mutation UpdateEventDeliveryConfiguration($input: UpdateEventDeliveryConfigurationInput!) {
  updateEventDeliveryConfiguration(input: $input) {
    desiredProfile restartRequired
  }
}`;

export async function getEventsStatus(
  opts: GqlOpts = {}
): Promise<EventsStatus> {
  const data = await graphqlRequest<
    Record<string, never>,
    { eventsStatus: EventsStatus }
  >(EVENTS_STATUS_QUERY, {}, undefined, opts.tenantSlug, {
    tenantId: opts.tenantId,
    expectedSessionId: opts.expectedSessionId
  });
  return data.eventsStatus;
}

export async function getEventDeliveryConfiguration(
  opts: GqlOpts = {}
): Promise<EventDeliveryConfiguration> {
  const data = await graphqlRequest<
    Record<string, never>,
    { eventDeliveryConfiguration: EventDeliveryConfiguration }
  >(EVENT_DELIVERY_CONFIGURATION_QUERY, {}, undefined, opts.tenantSlug, {
    tenantId: opts.tenantId,
    expectedSessionId: opts.expectedSessionId
  });
  return data.eventDeliveryConfiguration;
}

export async function saveEventDeliveryProfile(
  profile: string,
  opts: GqlOpts = {}
): Promise<EventDeliveryUpdate> {
  const trimmed = profile.trim();
  if (trimmed !== 'outbox' && trimmed !== 'iggy') {
    throw new Error(`unknown event delivery profile: ${profile}`);
  }
  const data = await graphqlRequest<
    { input: { profile: string } },
    {
      updateEventDeliveryConfiguration: EventDeliveryUpdate;
    }
  >(
    UPDATE_EVENT_DELIVERY_CONFIGURATION_MUTATION,
    { input: { profile: trimmed } },
    undefined,
    opts.tenantSlug,
    { tenantId: opts.tenantId, expectedSessionId: opts.expectedSessionId }
  );
  return {
    desiredProfile: data.updateEventDeliveryConfiguration.desiredProfile,
    restartRequired: data.updateEventDeliveryConfiguration.restartRequired
  };
}
