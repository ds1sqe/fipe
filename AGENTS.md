# Repository Workflow

Follow global machine rules unless this explicit workflow overrides them.
Use the actual integration branch and its recorded tip; do not assume a branch
name. Existing uncommitted work requires its own verified adoption task.
Codex-to-Codex delegation must use built-in subagents, not tmux-codex.

## 1. Plan and investigate

The manager owns planning, investigation, scope, decisions, and coordination.
It may read and maintain external coordination records. Repository, product,
integration, and cleanup mutations require fresh task agents. Never resume a
completed actor for a new state-changing task; native agent histories may remain
as an audit trail.

## 2. Implement

Assign a fresh implementation agent an isolated task branch/worktree from the
recorded actual integration tip. Record its integration base, scope, owned
resources, and acceptance criteria before work begins. Fresh fix or rebase
agents may start from the candidate tip while retaining the recorded
integration base.
Create the worktree with `scripts/dev.sh new <name>` from the integration
checkout. Run builds and tests through `scripts/dev.sh run <name> -- ...`
(see "Worktrees with a warm cache" in `Documentation/development.md`).

## 3. Audit and test

A separate fresh, read-only audit/test agent validates the exact base and
candidate commit against the requirements and runs appropriate tests. Record
both SHAs, commands, results, and evidence. The auditor may create owned
build/test artifacts but must not edit reviewed source or fix findings.
Send findings to a fresh fix agent, then obtain a fresh independent re-audit.
Use `scripts/check.sh` and `scripts/test.sh` for checks (see "Verify a change"
in `Documentation/development.md`).

## 4. Integrate

After checks and independent audit pass, a fresh integration agent verifies
that the actual integration HEAD still equals the reviewed base and the
candidate still equals the reviewed commit, then merges fast-forward only.
Preserve unrelated dirty files and index entries.

If the integration base moved, a fresh change agent rebases the candidate onto
the actual integration tip. Rerun appropriate checks and obtain renewed fresh
independent audit of the new base and candidate before integration.

## 5. Finish

After a successful, verified merge, archive reports, SHAs, and verification
evidence outside the task worktree. A fresh cleanup agent ends owned task
agents and removes only exact task-owned clean, merged worktrees, branches,
and runtime resources. Completed native agent histories may remain archived.

After a verified merge, remove the worktree with `scripts/dev.sh drop <name>`.
Never use `--force` on dirty or unmerged work without the owner's approval.
Never delete unrelated resources.
Retain and report anything that cannot be safely removed.
Do not push or publish without an explicit user request.
