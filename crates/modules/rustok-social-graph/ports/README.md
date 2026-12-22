# rustok-social-graph-ports

Published read-only privacy contracts for directional blocks, mutes and follows.
`SocialGraphFollowBatchRequest` bounds the operation to 100 requested targets;
its response contains only distinct followed IDs from that request. The owner
validates tenant, actor, deadline and pair/batch input and reads authoritative
state. Hosts supply `SocialGraphPrivacyRuntime` with the selected implementation.
Consumers do not construct the owner service or use Index observations as grants.
Missing or invalid provider evidence must not authorize a protected profile.
The base package has no owner runtime, database driver or transport dependency.
The existing command and revision-bearing follow-state APIs remain owner-local
until their consumers are migrated under their own acceptance criteria.
