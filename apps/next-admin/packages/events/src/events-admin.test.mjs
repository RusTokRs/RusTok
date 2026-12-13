/*
 * Copyright (c) 2026 RusTokRs.
 *
 * This file is part of RusTok.
 * Licensed under the Business Source License 1.1 with RusTok Additional Use Grant.
 * See the LICENSE file in the project root for full license terms.
 *
 * You may not remove or alter this copyright notice or license header.
 */

import test from 'node:test';
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { stripTypeScriptTypes } from 'node:module';
import { compileFunction } from 'node:vm';

import {
  isRestartRequired,
  canSaveProfile,
  deliveryProfile,
  deliveryProfiles,
  formatSaveOutcomeKey
} from './components/events-model.ts';

// Load api/events.ts by injecting mock graphqlRequest
const apiSource = readFileSync(
  new URL('./api/events.ts', import.meta.url),
  'utf8'
);
const cleanApiSource = stripTypeScriptTypes(
  apiSource
    .replace("import { graphqlRequest } from '@/lib/graphql';", '')
    .replaceAll('export ', '')
);
const createApiModule = (mockGraphqlRequest) => {
  const exports = {};
  compileFunction(
    `${cleanApiSource}\nObject.assign(exports, {
      EVENTS_STATUS_QUERY,
      EVENT_DELIVERY_CONFIGURATION_QUERY,
      UPDATE_EVENT_DELIVERY_CONFIGURATION_MUTATION,
      getEventsStatus,
      getEventDeliveryConfiguration,
      saveEventDeliveryProfile
    });`,
    ['graphqlRequest', 'exports']
  )(mockGraphqlRequest, exports);
  return exports;
};

// Load nav.ts by stripping type import
const navSource = readFileSync(new URL('./nav.ts', import.meta.url), 'utf8');
const cleanNavSource = stripTypeScriptTypes(
  navSource
    .replace("import type { NavItem } from '@/types';", '')
    .replaceAll('export ', '')
);
const navModule = {};
compileFunction(
  `${cleanNavSource}\nnavModule.eventsNavItems = eventsNavItems;`,
  ['navModule']
)(navModule);
const { eventsNavItems } = navModule;

test('eventsNavItems specifies admin access and correct dashboard route', () => {
  assert.equal(eventsNavItems.length, 1);
  const root = eventsNavItems[0];
  assert.equal(root.title, 'Infrastructure');
  assert.deepEqual(root.access, { role: 'admin' });
  assert.equal(root.items.length, 1);
  assert.equal(root.items[0].title, 'Events');
  assert.equal(root.items[0].url, '/dashboard/events');
});

test('the selector offers standalone routes and labels the transition profile', () => {
  assert.deepEqual(
    deliveryProfiles.map(({ value }) => value),
    ['outbox', 'iggy']
  );
  assert.equal(deliveryProfile('outbox').route, 'transport.outboxRoute');
  assert.equal(
    deliveryProfile('outbox_iggy').route,
    'transport.outboxIggyRoute'
  );
  assert.equal(deliveryProfile('iggy').route, 'transport.iggyRoute');
});

test('isRestartRequired correctly evaluates profile drift and server flag', () => {
  // Matching active profile and no pending restart -> false
  assert.equal(isRestartRequired('outbox', 'outbox', false), false);

  // Profile differs from active -> true
  assert.equal(isRestartRequired('outbox_iggy', 'outbox', false), true);
  assert.equal(isRestartRequired('outbox', 'outbox_iggy', false), true);

  // Server already requires restart -> always true
  assert.equal(isRestartRequired('outbox', 'outbox', true), true);
  assert.equal(isRestartRequired('outbox_iggy', 'outbox', true), true);
});

test('Iggy needs an initialized journal and a ready connector', () => {
  const configuration = { activeProfile: 'outbox', iggyJournalReady: false };
  assert.equal(canSaveProfile('outbox', configuration, false), true);
  assert.equal(canSaveProfile('iggy', configuration, true), false);
  configuration.iggyJournalReady = true;
  assert.equal(canSaveProfile('iggy', configuration, false), false);
  assert.equal(canSaveProfile('iggy', configuration, true), true);
  assert.equal(canSaveProfile('outbox_iggy', configuration, true), false);
  configuration.activeProfile = 'iggy';
  assert.equal(canSaveProfile('outbox', configuration, true), true);
});

test('formatSaveOutcomeKey distinguishes restart required from no restart', () => {
  assert.equal(formatSaveOutcomeKey(true), 'saved');
  assert.equal(formatSaveOutcomeKey(false), 'savedWithoutRestart');
});

test('GraphQL queries expose the required schema fields', () => {
  const api = createApiModule(async () => ({}));

  // Status query fields
  assert.match(api.EVENTS_STATUS_QUERY, /eventsStatus/);
  assert.match(api.EVENTS_STATUS_QUERY, /configuredProfile/);
  assert.match(api.EVENTS_STATUS_QUERY, /iggyMode/);
  assert.match(api.EVENTS_STATUS_QUERY, /relayIntervalMs/);
  assert.match(api.EVENTS_STATUS_QUERY, /dlqEnabled/);
  assert.match(api.EVENTS_STATUS_QUERY, /maxAttempts/);
  assert.match(api.EVENTS_STATUS_QUERY, /pendingEvents/);
  assert.match(api.EVENTS_STATUS_QUERY, /dlqEvents/);
  assert.match(api.EVENTS_STATUS_QUERY, /availableTransports/);

  // Configuration query fields
  assert.match(
    api.EVENT_DELIVERY_CONFIGURATION_QUERY,
    /eventDeliveryConfiguration/
  );
  assert.match(api.EVENT_DELIVERY_CONFIGURATION_QUERY, /activeProfile/);
  assert.match(api.EVENT_DELIVERY_CONFIGURATION_QUERY, /desiredProfile/);
  assert.match(api.EVENT_DELIVERY_CONFIGURATION_QUERY, /iggyMode/);
  assert.match(api.EVENT_DELIVERY_CONFIGURATION_QUERY, /iggyConfigured/);
  assert.match(api.EVENT_DELIVERY_CONFIGURATION_QUERY, /iggyJournalReady/);
  assert.match(api.EVENT_DELIVERY_CONFIGURATION_QUERY, /activeRouteReady/);
  assert.match(api.EVENT_DELIVERY_CONFIGURATION_QUERY, /restartRequired/);

  // Mutation fields
  assert.match(
    api.UPDATE_EVENT_DELIVERY_CONFIGURATION_MUTATION,
    /updateEventDeliveryConfiguration/
  );
  assert.match(
    api.UPDATE_EVENT_DELIVERY_CONFIGURATION_MUTATION,
    /desiredProfile/
  );
  assert.match(
    api.UPDATE_EVENT_DELIVERY_CONFIGURATION_MUTATION,
    /restartRequired/
  );
});

test('saveEventDeliveryProfile sends profile input and returns clean update outcome', async () => {
  let calledQuery = null;
  let calledVars = null;
  let calledSession = null;
  let calledTenant = null;

  const mockGraphqlRequest = async (query, vars, bearer, tenant, options) => {
    calledQuery = query;
    calledVars = vars;
    assert.equal(bearer, undefined);
    calledSession = options.expectedSessionId;
    calledTenant = tenant;
    return {
      updateEventDeliveryConfiguration: {
        desiredProfile: 'iggy',
        restartRequired: true
      }
    };
  };

  const api = createApiModule(mockGraphqlRequest);
  const result = await api.saveEventDeliveryProfile('iggy', {
    expectedSessionId: '11111111-1111-4111-8111-111111111111',
    tenantSlug: 'test-tenant'
  });

  assert.equal(result.desiredProfile, 'iggy');
  assert.equal(result.restartRequired, true);
  assert.match(calledQuery, /updateEventDeliveryConfiguration/);
  assert.deepEqual(calledVars, { input: { profile: 'iggy' } });
  assert.equal(calledSession, '11111111-1111-4111-8111-111111111111');
  assert.equal(calledTenant, 'test-tenant');
});

test('getEventsStatus propagates session scope and tenantSlug to gateway', async () => {
  const mockStatus = {
    configuredProfile: 'outbox',
    iggyMode: 'none',
    relayIntervalMs: 5000,
    dlqEnabled: true,
    maxAttempts: 5,
    pendingEvents: 12,
    dlqEvents: 0,
    availableTransports: ['outbox']
  };

  const api = createApiModule(async (query, vars, bearer, tenant, options) => {
    assert.match(query, /eventsStatus/);
    assert.equal(bearer, undefined);
    assert.equal(
      options.expectedSessionId,
      '11111111-1111-4111-8111-111111111111'
    );
    assert.equal(tenant, 'my-tenant');
    return { eventsStatus: mockStatus };
  });

  const res = await api.getEventsStatus({
    expectedSessionId: '11111111-1111-4111-8111-111111111111',
    tenantSlug: 'my-tenant'
  });
  assert.deepEqual(res, mockStatus);
});
