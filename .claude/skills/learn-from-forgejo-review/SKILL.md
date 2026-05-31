---
name: learn-from-forgejo-review
description: After a Forgejo review cycle is finished and the branch is in a good state, look back at the review feedback and the changes that were made in response, and capture durable lessons about working in this repository into CLAUDE.md. Use when the user asks to "learn from the review", "do a review retrospective", "capture lessons from the PR review", or otherwise wants the agent to reflect on review feedback so it avoids repeating the same mistakes next time.
---

# Learn from a Forgejo review

After a review cycle on the current branch's PR is complete and the user is happy
with the branch, your job is to look back at **what the reviewer asked for** and
**what had to change in response**, work out which of those corrections reflect a
*durable convention about working in this repository* (as opposed to a one-off
fix), and record those lessons in `CLAUDE.md` so future sessions follow them
automatically.

The goal is to stop making the same mistake twice. A good outcome is a small
number of sharp, actionable rules. A bad outcome is a pile of vague or
over-generalised notes — those are worse than nothing, because they silently
bias all future work in this repo. Bias hard toward fewer, higher-confidence
lessons.

Only run this when the user has confirmed the branch is in a state worth learning
from. Do not run it speculatively mid-review.

## Prerequisites (check first)

Same setup as the `respond-to-forgejo-review` skill:

- `FORGEJO_URL` and `FORGEJO_TOKEN` must be set (`printenv FORGEJO_URL FORGEJO_TOKEN`).
  `FORGEJO_REMOTE` is optional (defaults to `origin`). If a required one is
  missing, stop and ask the user.
- `forgejo-review` must be on `PATH` (`command -v forgejo-review`). If not, stop
  and ask the user to install it.
- Run from inside the working copy of the repo whose PR was reviewed, on the same
  branch — the tool finds the PR by matching the current branch.

## Workflow

### 1. Gather the three inputs

**(a) The full review record.** Unlike `comments`, the `history` command keeps
*resolved* threads — which is exactly what you need, because the comments that
taught lessons are resolved precisely because they were acted on.

```bash
forgejo-review history
```

This prints the PR, every review (with its `state`, summary `body`, and `author`)
and each review's inline comments, plus conversation comments. Each inline
comment carries `resolved` / `resolved_by`, `author`, `path`, and `diff_hunk`.
Within a single review you will see the reviewer's comment *and* the agent's
threaded reply — tell them apart by `author` (the reviewer is the human; replies
authored by the token's own account are the agent's). On error it prints
`{"ok": false, "error": "..."}` and exits non-zero.

**(b) The action log**, if present: `.forgejo-review-log.jsonl` in the repo root.
The `respond-to-forgejo-review` skill writes one JSON line per comment it acted
on, linking each piece of feedback to the change it caused (`feedback`, `action`,
`change`, `files`, `agreed`). Read it if it exists:

```bash
test -f .forgejo-review-log.jsonl && cat .forgejo-review-log.jsonl
```

This is your most reliable feedback→change linkage. If it is absent (e.g. the
review was handled without it), fall back to reconstructing the linkage from the
review record plus the diff in (c).

**(c) The code delta** — what actually changed in response to the review. Find
the review-response commits and inspect their diffs. The response skill commits
with messages like `Address review comments on PR #<index>`, so:

```bash
git log --oneline -15
# then inspect the relevant commits:
git show <commit>
```

If the boundary is unclear, ask the user which commits (or which base, e.g.
`origin/main`) represent the review-response work, rather than guessing.

### 2. Distil candidate lessons

Work through the reviewer's feedback (and the agent's disagreements, where
`agreed` is `false`). For each one, ask: **would a rule have prevented this
correction, and would that rule apply again to future work in this repo?**

Keep a lesson only if it is **generalisable** and **actionable**:

- **Generalisable** — it states a repeatable convention, preference, or
  constraint of *this codebase or this reviewer*, not a fact about one specific
  line. Good: "Surface CLI errors as `{"ok":false,...}` JSON and exit non-zero;
  never panic." Bad: "Rename `tmp` to `comments` in run_history."
- **Actionable** — it tells a future agent what to *do* or *avoid*, concretely
  enough to follow. Prefer the imperative ("Prefer X over Y because Z").

Drop a candidate when any of these holds:
- It is a one-off fix with no pattern behind it.
- It is already obvious from the code, an existing `CLAUDE.md` rule, or standard
  practice for the language/framework.
- It is purely stylistic and the repo has no consistent stance on it.
- You are inferring it from a single ambiguous comment — when unsure whether
  something generalises, leave it out.

For each surviving lesson write: a one-line **rule** (imperative), and a brief
**why** anchored to the evidence (which comment / which change prompted it).
Group near-duplicates into a single rule.

### 3. Confirm with the user before writing anything

Present the candidate lessons as a short numbered list (rule + why each), and ask
the user to accept, edit, or reject each one. Do **not** write to `CLAUDE.md`
until the user has confirmed. False lessons are the main failure mode of this
skill, and the user's judgement is the safeguard. If after filtering there are no
solid candidates, say so plainly and stop — that is a perfectly good outcome.

### 4. Write accepted lessons into CLAUDE.md

Record confirmed lessons in the repo's `CLAUDE.md` (create it if it does not
exist) under a dedicated section so future sessions load them automatically:

```markdown
## Review lessons

Durable lessons learned from past PR review feedback, captured by the
`learn-from-forgejo-review` skill. Each is a rule to follow when working in this
repo.

- <imperative rule> — <short why>
- ...
```

When writing:
- If the `## Review lessons` section already exists, **merge** into it: append
  genuinely new rules, and if a new lesson sharpens or supersedes an existing
  one, edit the existing bullet rather than adding a near-duplicate. Remove any
  bullet that the new evidence directly contradicts.
- Keep the list tight. If it grows long, consolidate related rules.
- Keep each bullet to one or two lines.

### 5. Clean up and summarise

After a successful retrospective, clear the consumed action log so the next cycle
starts fresh (only if it exists and you have finished with it):

```bash
rm -f .forgejo-review-log.jsonl
```

Then tell the user: which lessons were added or updated in `CLAUDE.md`, which
candidates you dropped and why (briefly), and remind them to commit `CLAUDE.md`
if they want the lessons shared with the team.

## Notes

- This skill reads the review history and the working copy; the only thing it
  writes to the repo is `CLAUDE.md` (and it deletes the scratch log). It posts
  nothing to Forgejo.
- Distinguish reviewer feedback from your own replies by author — only the
  reviewer's feedback (and your disagreements with it) should produce lessons.
- Lessons are about *how to work in this repo*. Resist turning them into a
  changelog of what happened on this one PR.
