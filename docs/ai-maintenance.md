# V_share AI maintenance automation

This automation is part of the existing \`V_share CI\` workflow.

## What happens every scheduled run

1. GitHub Actions runs the regular project checks: pnpm tests, workspace type-check, desktop build, Android type-check/export, Rust tests, formatting and Clippy.
2. On a scheduled or manual run, \`scripts/ai-maintenance.mjs\` inspects tracked project source, recent commits, open issues, open pull requests and recent CI runs.
3. The OpenAI API reviews that context and either returns \`no_action\` or drafts one evidence-backed maintenance issue. The script skips duplicate work and avoids creating another automated issue while its previous one remains open.
4. When an issue is created and Claude credentials are configured, Claude Code Action implements it on a separate branch and opens a pull request targeting \`vshare\`.
5. Nothing is merged automatically. Review and merge the PR yourself.

## Required repository secrets

Open **GitHub → repository → Settings → Secrets and variables → Actions** and add:

| Secret | Required? | Purpose |
|---|---|---|
| \`OPENAI_API_KEY\` | Yes | OpenAI API reviewer used to inspect source and propose a GitHub issue. |
| \`ANTHROPIC_API_KEY\` | Yes, for Claude API billing | Claude Code implementation. |
| \`CLAUDE_CODE_OAUTH_TOKEN\` | Alternative | Use this instead of the Anthropic API key when authenticating through Claude Code OAuth. |

Add one of \`ANTHROPIC_API_KEY\` or \`CLAUDE_CODE_OAUTH_TOKEN\`. Do not put any of these values in source code or commit them.

**Billing note:** a ChatGPT subscription does not include OpenAI API usage. The scheduled reviewer calls the OpenAI API and requires an API key with API billing enabled. Claude API usage or OAuth access is handled separately by Anthropic.

## GitHub Actions permissions

The workflow declares least-privilege permissions by job:
- Reviewer: read repository contents, read PRs and workflow runs, create issues.
- Claude: read contents, create a feature branch/commit and open a PR.

Make sure repository Actions are enabled and workflow permissions allow the declared job token permissions. Claude Code Action must also be permitted to run in the repository. The official action is \`anthropics/claude-code-action@v1\`.

## Schedule

The workflow uses:

\`\`\`yaml
schedule:
  - cron: "30 2 */3 * *"
\`\`\`

That is 02:30 UTC / 08:00 India time on calendar days 1, 4, 7, 10, etc. GitHub cron is calendar-based, so it is approximately every three days, not an exact rolling 72-hour interval; the gap around month boundaries can differ.

To run it immediately, open **Actions → V_share CI → Run workflow**.

## Local script execution

The script uses Node.js built-in APIs and has no npm dependencies. From the repository root:

\`\`\`bash
GITHUB_REPOSITORY=vigneshuvn-21ITL133/vshare \
GITHUB_TOKEN=YOUR_GITHUB_TOKEN \
OPENAI_API_KEY=YOUR_OPENAI_API_KEY \
node scripts/ai-maintenance.mjs
\`\`\`

Use a GitHub token with issue-write permission. The script creates an issue when it finds a useful proposal.

## Safety rules

- One automated open issue at a time.
- Duplicate issue/PR title detection.
- No automatic merge.
- Claude must work on a separate branch and open a PR to \`vshare\`.
- Secrets are read from GitHub Actions Secrets, never from tracked files.
- Review every Claude pull request and CI result before merging.
