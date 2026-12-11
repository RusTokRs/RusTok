import type { DashboardSessionScope } from '@/shared/hooks/use-dashboard-session-scope';
import {
  confirmedInviteToken,
  INVITE_LIST_LIMIT,
  isConfirmedRevocation,
  readInvitations,
  type InviteInput,
  type UserInvitation
} from '../model/user-invitation';
import { readUserRoleChoices } from '../model/user-role-choice';
import { requestInUsersScope } from './session-scope';

const INVITATIONS = `
query UserInvitations($limit: Int) {
  userInvites(limit: $limit) { id email role expiresAt revokedAt status }
}`;

const INVITE_ROLES = `
query InvitationRoles {
  inviteRoleChoices { id slug displayName }
}`;

const ISSUE_INVITATION = `
mutation IssueInvitation($input: IssueUserInviteInput!) {
  issueUserInvite(input: $input) {
    token
    invite { id email role issuedBy expiresAt revokedAt status }
  }
}`;

const REVOKE_INVITATION = `
mutation RevokeInvitation($id: UUID!) {
  revokeUserInvite(id: $id) { id email role expiresAt revokedAt status }
}`;

export async function loadUserInvitations(scope: DashboardSessionScope) {
  const { userInvites } = await requestInUsersScope<
    { limit: number },
    { userInvites?: unknown }
  >(scope, INVITATIONS, { limit: INVITE_LIST_LIMIT });
  return readInvitations(userInvites);
}

export async function loadInviteRoles(scope: DashboardSessionScope) {
  const { inviteRoleChoices } = await requestInUsersScope<
    undefined,
    { inviteRoleChoices?: unknown }
  >(scope, INVITE_ROLES);
  const roles = readUserRoleChoices(inviteRoleChoices);
  if (roles.some((role) => role.slug === 'customer')) {
    throw new Error('Invalid explicit invitation role choice');
  }
  return roles;
}

export async function issueInvitation(
  scope: DashboardSessionScope,
  input: InviteInput
): Promise<string> {
  const { issueUserInvite } = await requestInUsersScope<
    { input: InviteInput },
    { issueUserInvite?: unknown }
  >(scope, ISSUE_INVITATION, { input });
  const token = confirmedInviteToken(issueUserInvite, input, scope.actorId);
  if (!token) throw new Error('Invitation issuance receipt did not match');
  return token;
}

export async function revokeInvitation(
  scope: DashboardSessionScope,
  invite: UserInvitation
): Promise<void> {
  const { revokeUserInvite } = await requestInUsersScope<
    { id: string },
    { revokeUserInvite?: unknown }
  >(scope, REVOKE_INVITATION, { id: invite.id });
  if (!isConfirmedRevocation(revokeUserInvite, invite)) {
    throw new Error('Invitation revocation receipt did not match');
  }
}
