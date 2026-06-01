# forgejo-review

A small command-line tool for coding agents to read **unresolved** comments on
the Forgejo pull request that matches the current git branch, and to post
responses to those comments. All output is JSON.

It is built on the [`forgejo-api`](https://docs.rs/forgejo-api) crate.

## Note Well

This is an agent-driven experiment in interacting with agents on a code review,
if you stumble across this repo by chance, it is probably not for you.

## Prereqs

You'll need a Forgejo instance running, I'm running it on my local machine with:

```compose
services:
  server:
    image: codeberg.org/forgejo/forgejo:14
    container_name: forgejo
    environment:
      - USER_UID=1000
      - USER_GID=1000
    restart: always
    volumes:
      - ./data/data:/data
      - /etc/localtime:/etc/localtime:ro
    ports:
      - '3000:3000'
      - '3022:22'
```

You can run `forgejo-review` from within a repository that has forgejo as a remote.
The forgo will need (at least) two users - you and the agent. The agent's account
will need an API key set up with something like:

```text
read:activitypub
read:notification
read:organization
read:package
write:issue
write:repository
read:user
```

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
| `FORGEJO_TOKEN` | yes      | Forgejo application access token. Needs the `read:user` scope (to identify the agent's own comments) plus repo read/write for comments. |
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
      "self_authored": false,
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
- `self_authored` is `true` when the comment was posted by the account the
  `FORGEJO_TOKEN` authenticates as — i.e. the agent's own earlier reply. Since
  posting a reply does not resolve the thread, the agent's replies reappear in
  later `comments` runs; use this flag to skip your own comments and avoid
  replying to yourself until the reviewer responds again. (Determining this
  requires the token to have the `read:user` scope.)
- Every list is fully paginated: all pages of PRs, reviews, and comments are
  fetched, so nothing is silently dropped on busy PRs.
- Inline review threads that have been **resolved** (i.e. carry a `resolver`)
  are filtered out. Conversation comments have no resolved concept and are
  always included.
- `path` / `position` / `diff_hunk` / `review_id` are present only for review
  comments. `position` is a diff-relative offset used to anchor reply threading,
  **not** a file line number — to locate the code, use `path` + `diff_hunk` (the
  commented line is the last line of the hunk).

### `history`

Print the **full** review record for the PR — every review with its `state`,
summary `body` and `author`, each review's inline comments (resolved *and*
unresolved), and the general conversation comments. Unlike `comments`, resolved
threads are kept, since those are exactly the ones that drove changes.

```bash
forgejo-review history
```

Output:

```json
{
  "ok": true,
  "pull_request": { "index": 42, "branch": "feature-x", "title": "…", "url": "…" },
  "reviews": [
    {
      "id": 55,
      "state": "REQUEST_CHANGES",
      "body": "A couple of things before this merges.",
      "author": "alice",
      "submitted_at": "2026-05-30T12:00:00Z",
      "comments": [
        {
          "id": 123,
          "body": "This loop is O(n^2); can we use a set?",
          "author": "alice",
          "self_authored": false,
          "created_at": "2026-05-30T12:00:00Z",
          "html_url": "…",
          "resolved": true,
          "resolved_by": "alice",
          "path": "src/search.rs",
          "position": 88,
          "diff_hunk": "@@ … @@"
        }
      ]
    }
  ],
  "conversation": [
    { "kind": "conversation", "id": 999, "body": "Why drop the cache?", "author": "bob", "created_at": "…", "html_url": "…" }
  ]
}
```

Reviews with neither a summary body nor any comments are omitted. Within a
review, the reviewer's comment and the agent's threaded reply are both present —
tell them apart by `author`. This command is intended for post-review
retrospectives (see the `learn-from-forgejo-review` skill).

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

## Agent skills

Two Claude Code skills drive this tool:

- `.claude/skills/respond-to-forgejo-review/` — works a review end-to-end: read
  unresolved comments, decide per comment whether to reply or change code, post
  the responses, and commit. As it goes it appends a feedback→change log to
  `.forgejo-review-log.jsonl` (gitignored).
- `.claude/skills/learn-from-forgejo-review/` — a post-review retrospective. Once
  the branch is in a good state, it reads `history`, the action log, and the
  response diffs, distils durable lessons about working in this repo, and (after
  the user confirms) records them in a `## Review lessons` section of
  `CLAUDE.md`.
