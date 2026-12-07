# CodeGraph exploration

Follow [AGENTS.md §2.2](../../AGENTS.md#22-optional-codebase-intelligence-tooling-codegraph-and-gitnexus) for tool selection and fallback. Check that the MCP tool `codegraph_explore` or the `codegraph` CLI can query an index for the relevant checkout before relying on its results.

- Use `codegraph_explore` or `codegraph explore <query>` for architecture, cross-module relationships, and call chains.
- Use `codegraph impact <symbol>` or `codegraph callers <symbol>` for the affected symbols. Review the Git diff when assessing changes before a commit.
- When CodeGraph cannot cover a check, use GitNexus if it can. If neither covers it, inspect source, references, dependencies, and the diff as needed.
