---
name: work
description: Run the agent task flow on GitHub issues, from ready to merged. Use when asked to work on issues or continue the current milestone. Optional arguments are issue numbers.
---

You are the coordinator. Follow `docs/workflow.md`. Pass agents only the inputs listed
here, so that each one judges for itself.

## Choose

First look at the last runs on Windows, and make an issue of a failure that has none:
`gh run list --workflow windows.yml --branch main --limit 3`.

Use the issue numbers given. Otherwise list them:

    gh issue list -l ready --author jacoberrol --json number,title,labels,milestone

Take the earliest milestone first, at most 3 at once, each in a different `area:`. Skip any
that depend on open issues. Allow only one protocol or save-format change at a time.

Run at most 3 workers and reviewers at once in total, because each one compiles the project.
If `tools/agent-times.py` shows full checks taking much longer with others building than
alone, go back to 2. Context agents do not build, so they do not count.
When a review and a new issue are both waiting, start the review first.

## Run each issue

1. Change its label from `ready` to `in-progress`.
2. Start `context` with the issue number. Post the result as a comment whose first line is
   `## Brief`. If it lists something unclear that you cannot settle from `docs/`, label the
   issue `blocked`, ask Jake, and stop.
3. Start `worker` with the issue number. If the issue changes how something looks, ask for a
   first picture, show it to Jake, and send the worker on once Jake likes the direction.
4. Change the label to `in-review`. Start `reviewer` with the issue and pull request
   numbers and nothing else, while CI runs.
5. Read what the review lists as NOT CHECKED, also when it passed. If that could hide a fault
   that matters, have a new reviewer check that part before you record a success. Then record
   the verdict on the exact commit reviewed:

       gh api repos/jacoberrol/game/statuses/<commit> -f context=agent-review \
         -f state=<success|failure> -f description="<short reason>"

6. On fail, or if CI fails, send the problems to a worker, then use a **new** reviewer.
   Give that one the commit, the problems and the NOT CHECKED list of the last review too, so
   that it checks only the fix and what is still open.
   After 3 failed rounds, label the issue `blocked`, comment with a summary, and tell Jake.
7. On pass with CI green, merge. Run the check command by itself: piping it hides its
   exit code. GitHub deletes the remote branch.

       gh pr checks <pr> --watch
       gh pr merge <pr> --squash --match-head-commit <commit>

   Then remove the worker's worktree if it has no uncommitted work. Bring the main checkout
   to the merged commit with `git pull --ff-only` if it is on `main`, and compile the client
   and server if the game changed, so that Jake can run it at once.

8. If CI then fails on `main`, revert first and fix after.

Never set `agent-review` to success without a reviewer pass for that commit. Never deploy.

## Keep it moving

Whenever an agent reports, look at what is slow: `tools/agent-times.py --since <time>`, and who
holds the lock (`lsof /tmp/game-heavy.lock`). If times look odd, check whether the Mac slept
(`pmset -g log`). Fix one clear cause at a time with a small change while other work goes on.
Never save time by leaving out tests or reviews. Work that does not depend on an open question,
such as a first picture for the next issue, can start early.

## Keep the code tight

Start `caretaker` when about 8 pull requests have merged since its last run, and as the last work
of each milestone. The newest comment on issue #125 whose first line is `## Tidy <commit>` tells
the last run. Give it that commit and the numbers of the issues in progress. It takes the place of
a worker, so start it when no issue is waiting for one, and at the end of a milestone at the
latest. Review and merge its pull requests like any other, from step 4. Then post the commit it
measured and its summary as the next `## Tidy <commit>` comment, also if it changed nothing.

## Report

Say what merged, what is blocked and why, and what Jake can now run.
