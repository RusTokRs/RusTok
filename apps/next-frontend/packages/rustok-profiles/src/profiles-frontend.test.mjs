/*
 * Copyright (c) 2026 RusTokRs.
 *
 * This file is part of RusTok.
 * Licensed under the Business Source License 1.1 with RusTok Additional Use Grant.
 * See the LICENSE file in the project root for full license terms.
 *
 * You may not remove or alter this copyright notice or license header.
 */

import test from "node:test";
import assert from "node:assert/strict";
import { getProfileInitials } from "./avatar.ts";
import {
  fetchProfileByHandle,
  loadProfilesStorefrontPage,
  setProfilesStorefrontFollow,
  PROFILE_QUERY,
  FOLLOW_STATE_QUERY,
  fetchProfileLocaleSettings,
  saveProfileLocaleSettings,
  PROFILE_LOCALE_SETTINGS_QUERY,
  PROFILE_LOCALE_SETTINGS_MUTATION,
  fetchProfileAvatarChoices,
  saveProfileAvatarSettings,
  PROFILE_AVATAR_QUERY,
  PROFILE_AVATAR_MUTATION,
  PROFILE_AVATAR_CHOICES_QUERY,
  acceptsProfileAvatarFile,
} from "./api.ts";

test("getProfileInitials handles various displayName and handle formats", () => {
  assert.equal(getProfileInitials({ displayName: "Alice Smith", handle: "alice" }), "AS");
  assert.equal(getProfileInitials({ displayName: "Bob", handle: "bob" }), "B");
  assert.equal(getProfileInitials({ displayName: "  Иван   Петров  ", handle: "ivan" }), "ИП");
  assert.equal(getProfileInitials({ displayName: "   ", handle: "charlie" }), "C");
  assert.equal(getProfileInitials({ displayName: "", handle: "" }), "?");
});

test("loadProfilesStorefrontPage marks isSelf and skips follow state for own profile", async () => {
  const mockGraphql = async ({ query }) => {
    if (query === PROFILE_QUERY) {
      return {
        data: {
          profile: {
            userId: "user-123",
            handle: "alice",
            displayName: "Alice",
            bio: "Developer",
            tags: ["rust", "nextjs"],
            avatarMediaId: null,
            bannerMediaId: null,
            avatarImage: null,
            bannerImage: null,
            preferredLocale: "en",
            visibility: "public",
          },
        },
      };
    }
    throw new Error("Should not fetch follow state for self");
  };

  const page = await loadProfilesStorefrontPage(
    mockGraphql,
    "alice",
    "en",
    "valid-jwt-token",
    null,
    "user-123" // same as profile.userId
  );

  assert.ok(page.profile);
  assert.equal(page.isSelf, true);
  assert.equal(page.viewerAuthenticated, true);
  assert.equal(page.followState, null);
});

test("loadProfilesStorefrontPage fetches follow state for other users when authenticated", async () => {
  const mockGraphql = async ({ query }) => {
    if (query === PROFILE_QUERY) {
      return {
        data: {
          profile: {
            userId: "user-456",
            handle: "bob",
            displayName: "Bob",
            bio: null,
            tags: [],
            avatarMediaId: null,
            bannerMediaId: null,
            avatarImage: null,
            bannerImage: null,
            preferredLocale: "en",
            visibility: "public",
          },
        },
      };
    }
    if (query === FOLLOW_STATE_QUERY) {
      return {
        data: {
          state: {
            userId: "user-456",
            following: true,
            revision: "rev-1",
          },
        },
      };
    }
    return { data: {} };
  };

  const page = await loadProfilesStorefrontPage(
    mockGraphql,
    "bob",
    "en",
    "valid-jwt-token",
    null,
    "user-123" // different viewer
  );

  assert.ok(page.profile);
  assert.equal(page.isSelf, false);
  assert.equal(page.viewerAuthenticated, true);
  assert.ok(page.followState);
  assert.equal(page.followState.following, true);
  assert.equal(page.followState.revision, "rev-1");
});

test("setProfilesStorefrontFollow and fetchProfileByHandle throw on GraphQL errors (anti-swallowing)", async () => {
  const mockFailingGraphql = async () => ({
    errors: [{ message: "Mutation rejected" }],
  });

  await assert.rejects(
    async () => {
      await fetchProfileByHandle(mockFailingGraphql, "charlie");
    },
    {
      name: "Error",
      message: "Mutation rejected",
    }
  );

  await assert.rejects(
    async () => {
      await setProfilesStorefrontFollow(mockFailingGraphql, {
        userId: "user-1",
        following: true,
        idempotencyKey: "idem-1",
      });
    },
    {
      name: "Error",
      message: "Mutation rejected",
    }
  );
});

test("profile locale settings never send a write for a stale account form", async () => {
  const calls = [];
  const graphql = async (input) => {
    calls.push(input.query);
    return { data: { meProfile: { userId: "new", tenantId: "site", preferredLocale: "en" } } };
  };
  await assert.rejects(saveProfileLocaleSettings(graphql, "bearer", "store",
    { userId: "old", tenantId: "site" }, "ru"));
  assert.deepEqual(calls, [PROFILE_LOCALE_SETTINGS_QUERY]);
});

test("profile locale clearing is explicit and requires a complete owner receipt", async () => {
  const own = { userId: "me", tenantId: "site" };
  for (const complete of [true, false]) {
    const graphql = async (input) => {
      if (input.query === PROFILE_LOCALE_SETTINGS_QUERY) {
        return { data: { meProfile: { ...own, preferredLocale: "ru" } } };
      }
      assert.equal(input.query, PROFILE_LOCALE_SETTINGS_MUTATION);
      assert.deepEqual(input.variables, { preferredLocale: null });
      return { data: { updateMyProfileLocale: complete ? { ...own, preferredLocale: null } : own } };
    };
    assert.deepEqual(await fetchProfileLocaleSettings(graphql, "bearer", "store"), { ...own, preferredLocale: "ru" });
    const action = saveProfileLocaleSettings(graphql, "bearer", "store", own, null);
    if (complete) assert.deepEqual(await action, { ...own, preferredLocale: null });
    else await assert.rejects(action);
  }
});

test("avatar selection queries only the current user's narrow Media choice contract", async () => {
  const id = "1593bed7-beac-4af1-8078-ed85265bbc21";
  const graphql = async (input) => {
    assert.equal(input.query, PROFILE_AVATAR_CHOICES_QUERY);
    assert.equal(input.token, "bearer");
    assert.equal(input.tenant, "store");
    return { data: { myMediaImages: [{ id, originalName: "portrait.png" }] } };
  };
  assert.deepEqual(await fetchProfileAvatarChoices(graphql, "bearer", "store"), [{ id, originalName: "portrait.png" }]);
});

test("avatar removal sends explicit null without patching the banner", async () => {
  const own = { userId: "me", tenantId: "site" };
  const id = "1593bed7-beac-4af1-8078-ed85265bbc21";
  const graphql = async (input) => {
    if (input.query === PROFILE_AVATAR_QUERY) {
      return { data: { meProfile: { ...own, avatarMediaId: id } } };
    }
    assert.equal(input.query, PROFILE_AVATAR_MUTATION);
    assert.deepEqual(input.variables, { avatarMediaId: null });
    assert.doesNotMatch(input.query, /bannerMediaId/);
    return { data: { updateMyProfileMedia: { ...own, avatarMediaId: null } } };
  };
  assert.deepEqual(await saveProfileAvatarSettings(graphql, "bearer", "store", own, null),
    { ...own, avatarMediaId: null });
});

test("avatar upload accepts only small supported image files", () => {
  const file = (length, type) => new File([new Uint8Array(length)], "avatar", { type });
  assert.equal(acceptsProfileAvatarFile(file(1, "image/png")), true);
  assert.equal(acceptsProfileAvatarFile(file(0, "image/png")), false);
  assert.equal(acceptsProfileAvatarFile(file(512 * 1024 + 1, "image/webp")), false);
  assert.equal(acceptsProfileAvatarFile(file(10, "image/svg+xml")), false);
});
