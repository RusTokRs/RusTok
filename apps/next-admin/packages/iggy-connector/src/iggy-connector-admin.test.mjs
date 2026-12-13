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
  CONNECTOR_MODES,
  bundledInput,
  bundledState,
  canEnableBundled,
  isKnownMode,
  isReadyForProfile,
  parseAddresses,
  readinessKey,
  saveOutcomeKey
} from './components/iggy-connector-model.ts';

// Load api/iggy-connector.ts with mock graphqlRequest
const apiSource = readFileSync(
  new URL('./api/iggy-connector.ts', import.meta.url),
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
      CONFIGURATION_QUERY,
      UPDATE_MUTATION,
      getIggyConnectorConfiguration,
      saveIggyConnectorConfiguration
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
  `${cleanNavSource}\nnavModule.iggyConnectorNavItems = iggyConnectorNavItems;`,
  ['navModule']
)(navModule);
const { iggyConnectorNavItems } = navModule;

test('iggyConnectorNavItems specifies admin access and dashboard iggy-connector route', () => {
  assert.equal(iggyConnectorNavItems.length, 1);
  const root = iggyConnectorNavItems[0];
  assert.equal(root.title, 'Iggy Connector');
  assert.deepEqual(root.access, { role: 'admin' });
  assert.equal(root.moduleSlug, 'events');
  assert.equal(root.url, '/dashboard/iggy-connector');
});

test('CONNECTOR_MODES contains bundled and external modes', () => {
  assert.deepEqual(CONNECTOR_MODES, ['bundled', 'external']);
});

test('isKnownMode identifies valid modes', () => {
  assert.equal(isKnownMode('bundled'), true);
  assert.equal(isKnownMode('external'), true);
  assert.equal(isKnownMode('embedded'), false);
  assert.equal(isKnownMode(''), false);
});

test('parseAddresses handles empty strings, commas, newlines, and whitespace', () => {
  assert.deepEqual(parseAddresses(''), []);
  assert.deepEqual(parseAddresses('   \n  \t  \n '), []);
  assert.deepEqual(parseAddresses('127.0.0.1:8090'), ['127.0.0.1:8090']);
  assert.deepEqual(parseAddresses('127.0.0.1:8090, 192.168.1.1:8090'), [
    '127.0.0.1:8090',
    '192.168.1.1:8090'
  ]);
  assert.deepEqual(
    parseAddresses('127.0.0.1:8090, 10.0.0.1:8090\n\n192.168.1.5:8090,  '),
    ['127.0.0.1:8090', '10.0.0.1:8090', '192.168.1.5:8090']
  );
});

test('configured settings only report readiness after runtime activation', () => {
  const configured = {
    configured: true,
    activeMode: 'inactive',
    restartRequired: false
  };
  assert.equal(readinessKey(configured), 'inactive');
  assert.equal(readinessKey({ ...configured, activeMode: 'bundled' }), 'ready');
  assert.equal(
    readinessKey({
      ...configured,
      activeMode: 'external',
      restartRequired: true
    }),
    'restart.required'
  );
  assert.equal(saveOutcomeKey('inactive', false), 'saved.inactive');
  assert.equal(saveOutcomeKey('external', true), 'saved.restart');
});

test('a profile requires the selected connector mode and saved external settings', () => {
  const bundled = { configured: true, desiredMode: 'bundled' };
  const external = { configured: true, desiredMode: 'external' };
  assert.equal(isReadyForProfile(bundled, 'bundled', false), true);
  assert.equal(isReadyForProfile(bundled, 'external', false), false);
  assert.equal(isReadyForProfile(external, 'external', true), false);
  assert.equal(isReadyForProfile(external, 'external', false), true);
  assert.equal(
    isReadyForProfile({ ...external, configured: false }, 'external', false),
    false
  );
});

test('local broker distinguishes a missing artifact, disabled runtime and activation', () => {
  const configuration = {
    bundledSupported: true,
    bundledAvailable: true,
    activeMode: 'inactive',
    desiredMode: 'bundled',
    restartRequired: false
  };
  assert.equal(
    bundledState({ ...configuration, bundledSupported: false }),
    'unsupported'
  );
  assert.equal(
    bundledState({ ...configuration, bundledAvailable: false }),
    'missing'
  );
  assert.equal(bundledState(configuration), 'disabled');
  assert.equal(
    bundledState({
      ...configuration,
      activeMode: 'external',
      restartRequired: true
    }),
    'pending'
  );
  assert.equal(
    bundledState({ ...configuration, activeMode: 'bundled' }),
    'enabled'
  );
  const pendingExternal = {
    ...configuration,
    activeMode: 'bundled',
    desiredMode: 'external',
    restartRequired: true
  };
  assert.equal(bundledState(pendingExternal), 'enabled');
  assert.equal(
    canEnableBundled(pendingExternal, bundledState(pendingExternal)),
    true
  );
  assert.equal(canEnableBundled(configuration, 'missing'), false);
  assert.equal(bundledInput().mode, 'bundled');
  assert.equal(bundledInput().passwordKey, '');
});

test('getIggyConnectorConfiguration executes CONFIGURATION_QUERY with session scope and tenantSlug', async () => {
  let capturedQuery = null;
  let capturedSession = null;
  let capturedTenant = null;

  const mockGraphql = async (query, vars, bearer, tenantSlug, options) => {
    capturedQuery = query;
    assert.equal(bearer, undefined);
    capturedSession = options.expectedSessionId;
    capturedTenant = tenantSlug;
    return {
      iggyConnectorConfiguration: {
        activeMode: 'bundled',
        desiredMode: 'bundled',
        bundledSupported: true,
        bundledAvailable: true,
        externalAddresses: ['127.0.0.1:8090'],
        externalUsername: 'iggy',
        passwordResolver: 'env',
        passwordKey: 'IGGY_PASSWORD',
        passwordConfigured: true,
        tlsEnabled: false,
        tlsDomain: null,
        configured: true,
        configurationError: null,
        restartRequired: false
      }
    };
  };

  const { getIggyConnectorConfiguration, CONFIGURATION_QUERY } =
    createApiModule(mockGraphql);
  const result = await getIggyConnectorConfiguration({
    expectedSessionId: '11111111-1111-4111-8111-111111111111',
    tenantSlug: 'tenant-demo'
  });

  assert.equal(capturedQuery, CONFIGURATION_QUERY);
  assert.equal(capturedSession, '11111111-1111-4111-8111-111111111111');
  assert.equal(capturedTenant, 'tenant-demo');
  assert.equal(result.activeMode, 'bundled');
  assert.equal(result.configured, true);
});

test('saveIggyConnectorConfiguration executes UPDATE_MUTATION with payload', async () => {
  let capturedMutation = null;
  let capturedVars = null;

  const mockGraphql = async (mutation, vars) => {
    capturedMutation = mutation;
    capturedVars = vars;
    return {
      updateIggyConnectorConfiguration: {
        desiredMode: 'external',
        configured: true,
        restartRequired: true
      }
    };
  };

  const { saveIggyConnectorConfiguration, UPDATE_MUTATION } =
    createApiModule(mockGraphql);
  const input = {
    mode: 'external',
    externalAddresses: ['192.168.1.10:8090'],
    externalUsername: 'admin',
    passwordResolver: 'env',
    passwordKey: 'IGGY_PASSWORD',
    tlsEnabled: true,
    tlsDomain: 'iggy.internal'
  };

  const outcome = await saveIggyConnectorConfiguration(input, {
    expectedSessionId: '11111111-1111-4111-8111-111111111111'
  });

  assert.equal(capturedMutation, UPDATE_MUTATION);
  assert.deepEqual(capturedVars, { input });
  assert.equal(outcome.desiredMode, 'external');
  assert.equal(outcome.restartRequired, true);
});
