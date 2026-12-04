export class CommentSubmissionJournal {
  #entries = new Map();

  commandIdFor(scope, payloadFingerprint, allocate) {
    const key = JSON.stringify([scope, payloadFingerprint]);
    const existing = this.#entries.get(key);
    if (existing !== undefined) return existing;

    const commandId = allocate();
    this.#entries.set(key, commandId);
    if (this.#entries.size > 32) {
      const oldest = this.#entries.keys().next().value;
      if (oldest !== undefined) this.#entries.delete(oldest);
    }
    return commandId;
  }

  acknowledge() {
    this.#entries.clear();
  }
}
