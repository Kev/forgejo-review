---
name: respond-to-forgejo-review
description: Respond to review comments on a Forgejo pull request. Use when the user asks to "respond to a Forgejo review", "address PR review comments", "reply to Forgejo comments", or otherwise wants you to triage and act on unresolved comments on the Forgejo PR for the current branch. Reads unresolved comments with the forgejo-review CLI, then for each comment either posts a reply or makes a code change and explains it, and commits any changes.
---

# Respond to a Forgejo review

You have a CLI tool, `forgejo-review`, that reads the unresolved comments on the
Forgejo pull request for the **current git branch** and lets you post replies.
Your job is to work through those comments: for each one, decide whether the
right action is to *reply* (answer a question, ask for clarification, propose a
resolution) or to *make a code change and then reply explaining it*. Commit any
resulting code changes at the end.

## Prerequisites (check first)

The tool reads configuration from environment variables. Confirm these are set
before doing anything else (`printenv FORGEJO_URL FORGEJO_TOKEN`):

- `FORGEJO_URL` — base URL of the Forgejo instance, e.g. `https://git.example.com` (required)
- `FORGEJO_TOKEN` — Forgejo application access token (required)
- `FORGEJO_REMOTE` — name of the git remote that points at Forgejo (optional, defaults to `origin`)

If `FORGEJO_URL` or `FORGEJO_TOKEN` is missing, stop and ask the user to set
them — do not guess.

The `forgejo-review` command must be installed on your `PATH`. Confirm it is
available:

```bash
command -v forgejo-review
```

If it is not found, stop and ask the user to install `forgejo-review` on the
`PATH`. Do not try to build it or run it from a build artifact.

All commands must be run **from inside the working copy of the repository whose
PR you are reviewing**, because the tool finds the PR by matching the current
branch. The tool always prints JSON to stdout; on error it prints
`{"ok": false, "error": "..."}` and exits non-zero.

## Workflow

### 1. Read the unresolved comments

```bash
forgejo-review comments
```

This prints the matched pull request and every unresolved comment:

```json
{
  "ok": true,
  "pull_request": { "index": 42, "branch": "feature-x", "title": "...", "url": "..." },
  "count": 2,
  "comments": [
    {
      "kind": "review",            // "review" = inline code comment, "conversation" = general PR comment
      "id": 123,                    // pass this to `reply --comment-id`
      "body": "This loop is O(n^2); can we use a set?",
      "author": "alice",
      "self_authored": false,       // true if YOU (the token's user) posted it — skip those
      "created_at": "2026-05-30T...",
      "html_url": "...",
      "path": "src/search.rs",      // review comments only: file the comment is on
      "position": 88,               // review comments only: diff-relative position (reply anchoring) — NOT a file line
      "diff_hunk": "@@ ...",        // review comments only
      "review_id": 55               // review comments only
    },
    {
      "kind": "conversation",
      "id": 999,
      "body": "Why did we drop the cache here?",
      "author": "bob",
      ...
    }
  ]
}
```

Notes:
- Resolved review threads are already filtered out — everything returned needs
  consideration.
- **To locate the code a review comment refers to, anchor on `path` + `diff_hunk`**
  — the commented line is the **last line of the hunk** — and then read the
  current working copy for surrounding context. Do **not** treat `position` as a
  file line number: it is a diff-relative offset used only to thread replies and
  it will not match line numbers in the file. The hunk also shows only a few
  lines of context, so for "fix every occurrence" comments, read the whole
  function/file rather than assuming the hunk shows them all.
- **Skip comments you yourself authored** — these have `"self_authored": true`.
  Replying does not resolve a thread, so your own past replies reappear here;
  do not reply to them again until the reviewer responds. Also skip any comment
  that is purely informational and needs no action.
- If `count` is 0, tell the user there are no unresolved comments and stop.

### 2. Triage each comment

For every comment, decide on one of two actions:

**(a) Reply only** — when the comment is a question you can answer, a request
for clarification, a discussion point, a suggestion you disagree with (explain
why), or something where the right outcome is a written response rather than a
code change. Compose a clear, specific reply.

**(b) Code change + reply** — when the comment asks for or implies a concrete
change to the code. In this case:
  1. Make the code change in the working copy.
  2. Verify it (build/tests as appropriate for the repo).
  3. Post a reply that explains *what* you changed and *why*, referencing the
     fix concretely.

When in genuine doubt about intent, prefer **(a)** and ask the commenter for
clarification rather than guessing at a change.

### 2b. Record what you did (for the later retrospective)

Right after you decide and act on each comment, append one JSON line to
`.forgejo-review-log.jsonl` in the repository root. This log is gitignored and
is consumed later by the `learn-from-forgejo-review` skill, which uses it to
distil durable lessons about working in this repo. Capturing the linkage *now*,
while you have the comment and the change in front of you, is far more reliable
than reconstructing it afterwards.

Append with `>>` (never overwrite — there may already be entries from earlier in
this session), one compact object per comment you acted on:

```bash
cat >> .forgejo-review-log.jsonl <<'EOF'
{"branch":"feature-x","pr_index":42,"comment_id":123,"kind":"review","reviewer":"alice","path":"src/search.rs","feedback":"inner loop is O(n^2); use a set","action":"code_change","change":"switched inner loop to a HashSet lookup","files":["src/search.rs"],"agreed":true}
EOF
```

Field guide (keep it factual; one line per acted-on comment):
- `branch`, `pr_index` — from the `pull_request` object in step 1.
- `comment_id`, `kind`, `reviewer` — the comment's `id`, `kind`, and `author`.
- `path` — file the comment was on (omit/`null` for conversation comments).
- `feedback` — a short paraphrase of what the reviewer asked for.
- `action` — `"code_change"` or `"reply_only"`.
- `change` — what you actually changed (omit for `reply_only`).
- `files` — files you edited (omit for `reply_only`).
- `agreed` — `true` if you did what was asked; `false` if you pushed back or
  proposed an alternative (these disagreements are valuable retrospective input).

Skip comments you authored yourself and purely informational ones — same as the
triage rule above. Do **not** commit this file.

### 3. Post each reply

Write the reply body to a temporary file (this avoids shell-quoting problems
with multi-line / Markdown content), then pass it with `--body-file`. Use the
comment's `kind` and `id` from step 1:

```bash
# Reply to an inline code-review comment (threads into the same code conversation):
printf '%s' "Good catch — switched the inner loop to a HashSet lookup in src/search.rs (commit abc1234), which makes this O(n)." > /tmp/reply.md
forgejo-review reply --kind review --comment-id 123 --body-file /tmp/reply.md

# Reply to a general PR conversation comment:
printf '%s' "We dropped the cache because it was returning stale results after the schema change; see the new invalidation in cache.rs." > /tmp/reply.md
forgejo-review reply --kind conversation --comment-id 999 --body-file /tmp/reply.md
```

You can also pass a short reply inline with `--body "..."`, or read from stdin
with `--body-file -`.

`reply` prints the result, including how it was delivered:

```json
{ "ok": true, "method": "inline_thread", "in_reply_to": 123, "posted_comment_id": 5567, "html_url": "..." }
```

`method` is one of:
- `inline_thread` — reply threaded inline on the code (review comments).
- `conversation` — posted as a general PR comment (conversation comments).
- `conversation_fallback` — an inline reply that could not be anchored to the
  code line, so it was posted as a quoted PR comment instead. A `note` field
  explains why. This is expected occasionally; the reply still landed.

Always check `ok` is `true`. If a reply fails, report the error to the user.

### 4. Commit code changes

After you have worked through all comments, commit any code changes you made
(do **not** commit if you only posted replies and changed nothing):

```bash
git add -A
git commit -m "Address review comments on PR #<index>

- <short summary of change 1>
- <short summary of change 2>"
```

Only push if the user asks you to. Then give the user a short summary: which
comments you replied to, which you implemented changes for, and the commit hash.

If you made any code changes in response to review feedback, end by offering the
retrospective: tell the user that once they are happy with the state of the
branch, the `learn-from-forgejo-review` skill can review this cycle and capture
any durable lessons about working in this repo. Do not run it yourself — the
user decides when the branch is in a state worth learning from.

## Guidance on writing good replies

- Be concrete and specific. Reference the file and the actual change you made.
- For code changes, mention the change so the reviewer can verify it quickly.
- If you disagree with a suggestion, explain your reasoning and propose an
  alternative rather than silently ignoring it.
- Keep replies focused on the single comment you are responding to.
- One reply per comment; don't batch unrelated responses into one comment.
