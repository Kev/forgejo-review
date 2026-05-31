# forgejo-review

A small command-line tool for coding agents to read **unresolved** comments on
the Forgejo pull request that matches the current git branch, and to post
responses to those comments. All output is JSON.

It is built on the [`forgejo-api`](https://docs.rs/forgejo-api) crate.

## Build

```bash
cargo build --release
# binary: target/release/forgejo-review
```

## Configuration

The tool is configured entirely through environment variables:

| Variable        | Required | Description                                                        |
| --------------- | -------- | ------------------------------------------------------------------ |
| `FORGEJO_URL`   | yes      | Base URL of the Forgejo instance, e.g. `https://git.example.com`.  |
| `FORGEJO_TOKEN` | yes      | Forgejo application access token.                                  |
| `FORGEJO_REMOTE`| no       | Name of the git remote pointing at Forgejo. Defaults to `origin`.  |

The owner and repository are derived by parsing the URL of the `FORGEJO_REMOTE`
remote (https, ssh, and scp-like `git@host:owner/repo.git` forms are all
supported) and combining it with `FORGEJO_URL`. The target pull request is the
**open** PR whose head branch matches the current branch of the working copy.

Run the tool from inside the repository whose PR you want to work on.

## Commands

### `comments`

Print the matched pull request and its unresolved comments.

```bash
forgejo-review comments
```

Output:

```json
{
  "ok": true,
  "pull_request": { "index": 42, "branch": "feature-x", "title": "…", "url": "…" },
  "count": 1,
  "comments": [
    {
      "kind": "review",
      "id": 123,
      "body": "This loop is O(n^2); can we use a set?",
      "author": "alice",
      "created_at": "2026-05-30T12:00:00Z",
      "html_url": "…",
      "path": "src/search.rs",
      "position": 88,
      "diff_hunk": "@@ … @@",
      "review_id": 55
    }
  ]
}
```

- `kind` is `"review"` for inline code-review comments or `"conversation"` for
  general PR conversation comments.
- Inline review threads that have been **resolved** (i.e. carry a `resolver`)
  are filtered out. Conversation comments have no resolved concept and are
  always included.
- `path` / `position` / `diff_hunk` / `review_id` are present only for review
  comments. `position` is a diff-relative offset used to anchor reply threading,
  **not** a file line number — to locate the code, use `path` + `diff_hunk` (the
  commented line is the last line of the hunk).

### `reply`

Post a reply to a single comment.

```bash
forgejo-review reply --kind <review|conversation> --comment-id <id> --body "text"
# or, for multi-line / Markdown bodies:
forgejo-review reply --kind review --comment-id 123 --body-file reply.md
forgejo-review reply --kind review --comment-id 123 --body-file -   # read stdin
```

- `--kind review` posts a threaded inline reply at the same file/position so it
  joins the existing code conversation. If the position cannot be anchored, it
  falls back to a quoted PR conversation comment.
- `--kind conversation` posts a general PR comment.

Output:

```json
{
  "ok": true,
  "method": "inline_thread",
  "in_reply_to": 123,
  "posted_comment_id": 5567,
  "html_url": "…"
}
```

`method` is `inline_thread`, `conversation`, or `conversation_fallback` (with a
`note` explaining why the fallback was used).

## Errors

On failure the tool prints a JSON object and exits non-zero:

```json
{ "ok": false, "error": "no open pull request found in acme/widget with head branch 'feature-x'" }
```

## Agent skill

See `.claude/skills/respond-to-forgejo-review/` for a Claude Code skill that
drives this tool end-to-end: read unresolved comments, decide per comment
whether to reply or change code, post the responses, and commit the changes.
