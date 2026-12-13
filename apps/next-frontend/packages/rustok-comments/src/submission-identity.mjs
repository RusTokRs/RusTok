export class CommentSubmissionJournal {
  #entries = new Map();

  commandIdFor(scope, payloadFingerprint, allocate) {
    const key = JSON.stringify([scope, payloadFingerprint]);
    const existing = this.#entries.get(key);
    if (existing !== undefined) return existing;

    if (this.#entries.size >= 32) return null;
    const commandId = allocate();
    this.#entries.set(key, commandId);
    return commandId;
  }

  acknowledge(commandId) {
    for (const [key, id] of this.#entries) {
      if (id === commandId) this.#entries.delete(key);
    }
  }
}
