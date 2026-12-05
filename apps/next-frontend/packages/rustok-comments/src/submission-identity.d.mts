export declare class CommentSubmissionJournal {
  commandIdFor(
    scope: string,
    payloadFingerprint: string,
    allocate: () => string
  ): string;
  acknowledge(): void;
}
