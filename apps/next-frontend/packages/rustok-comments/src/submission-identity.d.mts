export declare class CommentSubmissionJournal {
  commandIdFor(
    scope: string,
    payloadFingerprint: string,
    allocate: () => string
  ): string | null;
  acknowledge(commandId: string): void;
}
