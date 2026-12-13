/** Remove only the consumed link, never a new link opened during an attempt. */
export function clearFinishedConfirmationLink(
  originalPath: string,
  originalToken: string
): void {
  if (!originalToken) return;
  const url = new URL(window.location.href);
  if (
    url.pathname !== originalPath ||
    url.searchParams.get('token') !== originalToken
  )
    return;

  url.searchParams.delete('token');
  url.searchParams.delete('email');
  try {
    window.history.replaceState(
      window.history.state,
      '',
      url.pathname + url.search + url.hash
    );
  } catch {
    // Cleanup failure does not reopen a terminal confirmation.
  }
}
