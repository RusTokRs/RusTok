import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import test from 'node:test';

const detail = readFileSync(new URL('./topic-detail-view.tsx', import.meta.url), 'utf8');
const api = readFileSync(new URL('../api/forum.ts', import.meta.url), 'utf8');

test('topic solution controls use server eligibility and an approved reply', () => {
  assert.match(api, /solutionReplyId canManageSolution/);
  assert.match(detail, /Boolean\(token && topic\.canManageSolution\)/);
  assert.match(detail, /canManageSolution && reply\.status === 'approved'/);
  assert.match(detail, /solutionReplyId === reply\.id \? 'removeSolution' : 'acceptSolution'/);
  assert.match(detail, /solutionRequest\.current === attempt && hostAuth\.isCurrent\(\)/);
});

test('solution removal targets the displayed answer and changes the thread only after acknowledgement', () => {
  assert.match(api, /clearForumTopicSolution\([^\n]*expectedReplyId: \$replyId\)/);
  assert.match(detail, /if \(applied\) \{\s*setSolutionChange\(\{ key: contentKey, solutionId: clear \? null : replyId \}\)/);
  assert.match(detail, /reply\.id === solutionOverride/);
  assert.match(detail, /<TopicSolutionLink topic=\{\{ \.\.\.topic, solutionReplyId \}\}/);
});
