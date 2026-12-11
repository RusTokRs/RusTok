import type { DashboardSessionScope } from '@/shared/hooks/use-dashboard-session-scope';
import {
  type CreateUserInput,
  isConfirmedCreation,
  readUserDirectoryAccess
} from '../model/user-creation';
import { readUserRoleChoices } from '../model/user-role-choice';
import { requestInUsersScope } from './session-scope';

const USER_DIRECTORY_ACCESS = `
query UserDirectoryAccess {
  me {
    id
    list: can(action: "users:list")
    create: can(action: "users:create")
    manage: can(action: "users:manage")
  }
}`;

const CREATION_ROLES = `
query UserCreationRoles {
  userRoleChoices { id slug displayName }
}`;

const CREATE_USER = `
mutation CreateUser($input: CreateUserInput!) {
  createUser(input: $input) { id email role status }
}`;

export async function loadUserDirectoryAccess(scope: DashboardSessionScope) {
  const { me } = await requestInUsersScope<undefined, { me?: unknown }>(
    scope,
    USER_DIRECTORY_ACCESS
  );
  return readUserDirectoryAccess(me, scope.actorId);
}

export async function loadUserCreationRoles(scope: DashboardSessionScope) {
  const { userRoleChoices } = await requestInUsersScope<
    undefined,
    { userRoleChoices?: unknown }
  >(scope, CREATION_ROLES);
  return readUserRoleChoices(userRoleChoices);
}

export async function createUser(
  scope: DashboardSessionScope,
  input: CreateUserInput
) {
  const { createUser } = await requestInUsersScope<
    { input: CreateUserInput },
    { createUser?: unknown }
  >(scope, CREATE_USER, { input });
  if (!isConfirmedCreation(input, createUser)) {
    throw new Error(
      'User creation receipt is missing or does not match the request'
    );
  }
}
