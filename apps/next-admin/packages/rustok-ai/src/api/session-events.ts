export const AI_SESSION_EVENTS_SUBSCRIPTION = `
  subscription AiSessionEvents($sessionId: UUID!) {
    aiSessionEvents(sessionId: $sessionId) {
      sessionId
      runId
      eventKind
      contentDelta
      accumulatedContent
      errorMessage
      toolCall { id name arguments }
      usage { inputTokens outputTokens totalTokens }
      sequence
      createdAt
    }
  }
`;
