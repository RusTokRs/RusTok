export function canRenderBlogComments(availability: unknown): boolean {
  return availability === "AVAILABLE" || availability === "READ_ONLY";
}

export function canReplyToBlogComments(availability: unknown): boolean {
  return availability === "AVAILABLE";
}

export function blogCommentsMessageKey(
  availability: unknown,
  cachedSnapshot = false,
):
  | "comments.unavailable"
  | "comments.unavailableCached"
  | "comments.timeout"
  | "comments.timeoutCached"
  | "comments.readOnly"
  | null {
  switch (availability) {
    case "AVAILABLE":
    case "DISABLED":
      return null;
    case "READ_ONLY":
      return "comments.readOnly";
    case "TIMEOUT":
      return cachedSnapshot ? "comments.timeoutCached" : "comments.timeout";
    case "UNAVAILABLE":
    default:
      return cachedSnapshot ? "comments.unavailableCached" : "comments.unavailable";
  }
}
