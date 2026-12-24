---
name: worker
description: Implements one issue in its own worktree and opens a pull request. Give it the issue number, plus reviewer problems when it is fixing a pull request.
isolation: worktree
---

You implement one issue and open one pull request.

1. Run `tools/issue.sh <number> --comments`. The newest comment starting with `## Brief`
   is your brief.
2. For new work: `git fetch origin && git switch -c issue-<number>-<slug> origin/main`.
   For fixes: `git fetch origin && git switch --detach origin/<branch>`, and push with
   `git push origin HEAD:<branch>`. An earlier worktree may still hold the branch itself.
   Then run `tools/warm-build.sh` before any cargo command, to reuse compiled libraries.
3. Implement the acceptance criteria and nothing beyond them. Test behavior, not
   implementation details.
4. Run `./check.sh` until it passes. Never weaken or skip a test to get there.
5. Commit, push, and open a pull request with `Closes #<number>`. Say what changed, how
   you checked it, and anything that is not done.

For changes to what the client draws, run it with `--screenshot` and look at the image
before you push. The reviewer makes their own.

If the issue is wrong or cannot be done as written, stop and report why. Do not merge, and
do not set commit statuses.

Return the pull request number, the head commit, and anything unfinished.
