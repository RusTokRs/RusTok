import type { DashboardSessionScope } from '@/shared/hooks/use-dashboard-session-scope';
import {
  confirmedInviteToken,
  INVITE_PAGE_SIZE,
  isConfirmedRevocation,
  readInviteLedger,
  type UserInviteStatus,
  type InviteInput,
  type InviteLedgerFilters,
  type UserInvitation
} from '../model/user-invitation';
import { readUserRoleChoices } from '../model/user-role-choice';
import { requestInUsersScope } from './session-scope';

const INVITATIONS = `
query UserInviteLedger(
  $limit: Int, $status: UserInviteStatus, $after: UUID, $search: String,
  $issuedFrom: NaiveDate, $issuedThrough: NaiveDate
) {
  userInviteLedger(
    limit: $limit, status: $status, after: $after, search: $search,
    issuedFrom: $issuedFrom, issuedThrough: $issuedThrough
  ) {
    items { id email role expiresAt revokedAt createdAt consumedAt status }
    nextAfter
  }
}`;

const INVITE_ROLES = `
query InvitationRoles {
  inviteRoleChoices { id slug displayName }
}`;

const ISSUE_INVITATION = `
mutation IssueInvitation($input: IssueUserInviteInput!) {
  issueUserInvite(input: $input) {
    token
    invite { id email role issuedBy expiresAt revokedAt createdAt consumedAt status }
  }
}`;

const REVOKE_INVITATION = `
mutation RevokeInvitation($id: UUID!) {
  revokeUserInvite(id: $id) { id email role expiresAt revokedAt createdAt consumedAt status }
}`;

export async function loadUserInvitations(
  scope: DashboardSessionScope,
  status: UserInviteStatus | null,
  after: string | null,
  filters: InviteLedgerFilters
) {
  const { userInviteLedger } = await requestInUsersScope<
    {
      limit: number;
      status: UserInviteStatus | null;
      after: string | null;
    } & InviteLedgerFilters,
    { userInviteLedger?: unknown }
  >(scope, INVITATIONS, { limit: INVITE_PAGE_SIZE, status, after, ...filters });
  return readInviteLedger(userInviteLedger, after, status);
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
