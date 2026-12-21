---
name: commit-push-pr
description: Commit selected changes, push a branch, or create or update a GitHub pull request. Use for 提交代码、推送、提交 PR、开 PR, commit, push, or pull request workflows.
---

# Commit, push, and open a pull request

Perform only the steps the user authorized. A local commit request never authorizes a push or PR. Do not merge, rewrite history, force-push, or change Git identity.

## Attribution

{{OPENBITFUN_GIT_COMMIT_COAUTHOR_POLICY}}

Keep the original author and existing co-authors. Never invent names, addresses, accounts, or links. Do not add product footers to PRs or amend commits to change attribution.

## Workflow

1. Read repository and contribution rules and the PR template. Inspect branch, upstream, remotes, staged and unstaged diffs, untracked files, and recent commit style. Confirm the real base and full branch diff for a PR. Distinguish the fork head from the target repository.
2. Respect the requested branch. For a PR from the base branch, use a feature branch following repository conventions. Ask before switching if unrelated changes are at risk. Never discard or stash user work to clean the tree.
3. Review sensitive files and generated artifacts; exclude secrets. Ask about ambiguous scope. Stage only intended paths, preserve unrelated staged changes, review the full staged diff and run `git diff --cached --check`. Stop if unrelated changes would be committed.
4. Run focused repository checks unless explicitly deferred. Report failures and skipped checks accurately. Commit only real changes with a subject derived from the diff. Verify HEAD, message, files and remaining status. Stop here for local-only requests.
5. Push only to the authorized writable remote and branch. Never push the base branch in a PR workflow. Stop on rejection or missing authentication; never ask for tokens in chat.
6. Use ReviewPlatform or `gh` to find the exact head repository, branch and base before creating a PR. Update a matching PR without changing its state. Default new PRs to draft; ready requires explicit approval and passing required checks. Follow the template and describe the full diff, actual verification results, risks and compatibility.
7. Report commit ID, remaining changes, verification, and, where applicable, push destination, head, base and PR URL.
