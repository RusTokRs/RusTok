/*
 * Copyright (c) 2026 RusTokRs.
 *
 * This file is part of RusTok.
 * Licensed under the Business Source License 1.1 with RusTok Additional Use Grant.
 * See the LICENSE file in the project root for full license terms.
 *
 * You may not remove or alter this copyright notice or license header.
 */

import assert from "node:assert/strict";
import test from "node:test";
import { formatBlogPublicationDate } from "./publication-date.ts";

test("the date reflects the publication instant in UTC and the active locale", () => {
  const value = "2026-12-18T00:10:00+03:00";
  assert.deepEqual(formatBlogPublicationDate(value, "en-US"), {
    dateTime: "2026-12-17T21:10:00.000Z",
    label: "Dec 17, 2026",
  });
  assert.equal(formatBlogPublicationDate(value, "de-DE")?.label, "17.12.2026");
});

test("missing and invalid publication dates do not render", () => {
  assert.equal(formatBlogPublicationDate(undefined, "en-US"), null);
  assert.equal(formatBlogPublicationDate("unknown", "en-US"), null);
});
