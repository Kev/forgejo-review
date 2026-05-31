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
- **Skip comments you yourself authored** (compare `author` against the token's
  account) and any comment that is purely informational and needs no action.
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

## Guidance on writing good replies

- Be concrete and specific. Reference the file and the actual change you made.
- For code changes, mention the change so the reviewer can verify it quickly.
- If you disagree with a suggestion, explain your reasoning and propose an
  alternative rather than silently ignoring it.
- Keep replies focused on the single comment you are responding to.
- One reply per comment; don't batch unrelated responses into one comment.
