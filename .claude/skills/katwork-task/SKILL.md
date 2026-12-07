---
name: katwork-task
description: Implement one task of a KatWork plan as a stacked PR. Use when asked to implement, build or pick up a plan task ("Task N"), or to address review findings on a task PR.
---

# Implement a plan task

One plan task per branch, one PR, stacked on the task it depends on. Sonnet builds every task; for a trust-core task an Opus planner has first written the task's exact steps. A builder follows the task's steps exactly and stops to ask rather than choosing. Two fresh reviewers who did not write it (a deep reviewer and a checklist reviewer) and a verifier take it from there, as the `katwork-review` skill describes; the coordinator merges it on the merge gate.

## Steps

1. **Read the task.** If a research brief for the task was supplied, read it first. Then open the task's plan (`docs/plans/2026-10-22-sp1-core-runtime.md` for SP1, `docs/plans/2026-10-24-sp2a-documents-evidence.md` for SP2a) and read the task, the Global Constraints, the Review Focus items the task names, and the **Dependency order** section. Check the task's **Builder** line: `Opus` means an Opus planner has written the exact steps first and you, the Sonnet builder, carry them out; stop and say so only if those steps are missing or the line names some other model. Then read `CODING_STANDARDS.md`: the review enforces every rule in it, and the Sonnet reviewer works through its checklist item by item. Done when you can list the task's Files, Interfaces and Tests, and the issue it closes.

2. **Branch, in a worktree of your own.** Another session switching branches in a shared checkout moves your commits onto its branch. Find the base: the branch of the task this one depends on, or `main` once that task's PR has merged (`gh pr list --state all --json number,headRefName,baseRefName,state`; without GraphQL, `gh api 'repos/{owner}/{repo}/pulls?state=all&per_page=100' --jq '.[] | {number, head: .head.ref, base: .base.ref, state, merged: (.merged_at != null)}'`, where `state` is only `open` or `closed`). Then:

   ```sh
   git fetch origin
   git worktree add -b <plan>/task-<N>-<slug> <dir> origin/<base>   # or git switch -c in a worktree that's already yours
   git config user.email   # must end in @users.noreply.github.com
   ```

   `<plan>` is `sp1` or `sp2a`; `<slug>` is one or two words from the task title, as in `sp1/task-4-tenancy` or `sp2a/task-4-xlsx`.

3. **Start this worktree's database.** `scripts/test-db.sh start` prints a `DATABASE_URL` for a private cluster. Claude Code sessions export it into later commands automatically; elsewhere, prefix test commands with `DATABASE_URL=<that url>`. Run tests only against this cluster: on a shared server, parallel workers' `#[sqlx::test]` databases collide.

4. **Red, then green, one step at a time.** For each plan step, write the failing test, run it and watch it fail for the reason you expect, commit that test on its own while it is still red, then write the code that makes it pass. Keep the red output for the PR body. A new script with its own self-test lands as a stub commit, then the fixture commit, then the real code (`CODING_STANDARDS.md`). Every failure mode the task or its Review Focus items name gets its own test. A task leaves no choice open: when you meet a case the task does not decide, stop and ask in the PR (or through your coordinator) instead of choosing. Done when every test the task lists exists and passes.

5. **Run every check** and fix until all pass:

   ```sh
   cargo fmt --check
   cargo clippy --workspace --all-targets --locked -- -D warnings
   cargo test --workspace --locked
   cargo deny check
   python3 -IB scripts/check-support-timers.py
   python3 -IB scripts/check-support-timers.py
   docker compose config -q
   cd web && npm test && npm run check:contrast && npm run build   # once web/ exists
   ```

   If a check can't run on this machine (no Docker, say), name it in the PR body; CI runs it.

6. **Commit.** End every message with a `Co-Authored-By:` trailer for the model writing it: `Claude <model> <noreply@anthropic.com>`. Each new test goes in a commit before the commit with the code that makes it pass; never fold them together.

   Before every push, run the CI test-first guard from the repo root and push only when it prints `test-first: OK` (`<PR base>` is `main` unless the PR is stacked on another task's branch):

   ```sh
   git fetch origin && python3 -IB scripts/check-test-first.py "$(git merge-base origin/<PR base> HEAD)" HEAD
   ```

   `scripts/tests/test-first.py` only tests the guard itself and passes on any branch, so it proves nothing here. If the PR changes `scripts/check-test-first.py`, `scripts/rust_test_source.py` or its test classification, also run the base branch's copy of both files from an empty scratch folder, because CI runs the base's copy, and push only on `test-first: OK` from that run too:

   ```sh
   g=$(mktemp -d) && for f in check-test-first.py rust_test_source.py; do git show origin/<PR base>:scripts/$f > "$g/$f"; done && python3 -IB "$g/check-test-first.py" "$(git merge-base origin/<PR base> HEAD)" HEAD
   ```

   A PR that bumps a dependency also runs the fuzz lock parity check before the push, and pushes only when it exits 0 (CI's fuzz-smoke job runs the same script; update `fuzz/Cargo.lock` in the same commit):

   ```sh
   python3 -IB scripts/check-fuzz-lock.py
   ```

7. **Push and open the PR** against the base from step 2:

   ```sh
   git push -u origin HEAD
   gh pr create --base <base> --title "<SP1|SP2a> Task <N>: <task title>" --body-file <file>
   ```

   Without GraphQL (a cloud session, where most `gh pr` commands fail with HTTP 403), open it over REST: `gh api repos/{owner}/{repo}/pulls -f title="<title>" -f head=<branch> -f base=<base> -F body=@<file>`.

   The body, in this order:
   - `Closes #<issue>.`
   - `Stacked on #<base PR> (<base branch>).` when the base isn't `main`
   - What changed, in a few sentences, in the plan's words
   - **Tests**: each new test file and what its tests prove, the red output of each new test from before its code existed, then each check from step 5 and the test-first guard with its result
   - **Ambiguity rulings**: every place the plan was unclear and what you chose
   - **Out of scope**: what the task leaves for later tasks
   - **Written by**: your model and the task's Builder line; on an `Opus` Builder line, state that you followed the Opus planner's step plan given with the task; trust-core changes (approval, policy, evidence, sandbox) also flag that they need a security review, which the Opus reviewer gives

   Done when the PR is open against the right base, CI is green on its head (`gh pr checks <n>`; without GraphQL, `gh api 'repos/{owner}/{repo}/commits/<sha>/check-runs?per_page=100'`), and the body has every item. Then hand off: the two reviewers, the verifier and the coordinator's merge gate take it from here.

8. **Clean up** when you leave the worktree: `scripts/test-db.sh stop`.

## Addressing review findings

Fix each finding with a test that would have caught it (committed red first, as in step 4; add its red output to the PR body, as step 7 asks), run step 5 again, and push the fixes as new commits so the reviewer can read the delta from the head they reviewed. Answer the review with one PR comment that maps each finding to its commit.

## Keeping the stack healthy

- Before the PR opens, rebase onto `origin/<base>` freely.
- Once it's open, bring base changes in with `git merge origin/<base>` rather than rebasing, so reviewed commits stay valid and PRs stacked on yours keep their history. A clean merge keeps the last review valid for `gh pr merge` and its REST form; a merge that resolves conflicts needs a review of the merge. Merges into `main` are merge commits for the same reason.
- When your base PR merges, GitHub may retarget your PR to `main`; check it with `gh pr view <n> --json baseRefName` (without GraphQL, `gh api repos/{owner}/{repo}/pulls/<n> --jq .base.ref`). Before anyone deletes a base branch, every PR based on it is retargeted with `gh pr edit <n> --base <new-base>` (without GraphQL, `gh api -X PATCH repos/{owner}/{repo}/pulls/<n> -f base=<new-base>`); deleting it first closes them.
