export function canRenderBlogComments(availability: unknown): boolean {
  return availability === "AVAILABLE" || availability === "READ_ONLY";
}

export function canReplyToBlogComments(availability: unknown): boolean {
  return availability === "AVAILABLE";
}

export function blogCommentsMessageKey(
  availability: unknown,
): "comments.unavailable" | "comments.timeout" | "comments.readOnly" | null {
  switch (availability) {
    case "AVAILABLE":
    case "DISABLED":
      return null;
    case "READ_ONLY":
      return "comments.readOnly";
    case "TIMEOUT":
      return "comments.timeout";
    case "UNAVAILABLE":
    default:
      return "comments.unavailable";
  }
}
