//! forgejo-review: a small CLI for coding agents to read unresolved comments on
//! the Forgejo pull request matching the current git branch, and to post
//! responses to those comments.
//!
//! All output is JSON on stdout. On failure the process prints a JSON object of
//! the form `{"ok": false, "error": "..."}` and exits non-zero, so callers can
//! always parse stdout.
//!
//! Configuration (environment variables):
//!   FORGEJO_URL     Base URL of the Forgejo instance, e.g. https://git.example.com  (required)
//!   FORGEJO_TOKEN   Application access token; needs the `read:user` scope so the   (required)
//!                   tool can flag the agent's own comments
//!   FORGEJO_REMOTE  Name of the git remote pointing at Forgejo (default: "origin")
//!
//! The owner/repo are derived by parsing the URL of FORGEJO_REMOTE and combining
//! it with FORGEJO_URL. The target pull request is the open PR whose head branch
//! matches the current branch of the repository in the working directory.

use anyhow::{anyhow, bail, Context, Result};
use clap::{Parser, Subcommand};
use forgejo_api::structs::{
    CreateIssueCommentOption, IssueGetCommentsQuery, PullReviewComment, RepoListPullRequestsQuery,
    RepoListPullRequestsQueryState,
};
use forgejo_api::{Auth, Forgejo};
use serde::Serialize;
use std::io::Read;
use std::process::Command;
use url::Url;

#[derive(Parser)]
#[command(
    name = "forgejo-review",
    about = "Read and respond to unresolved comments on the Forgejo PR for the current branch",
    long_about = None,
)]
struct Cli {
    #[command(subcommand)]
    command: Cmd,
}

#[derive(Subcommand)]
enum Cmd {
    /// Print the matching pull request and its unresolved comments as JSON.
    Comments,
    /// Print the full review record (every review comment, resolved or not,
    /// grouped by review, plus conversation comments) as JSON. Intended for
    /// post-review retrospectives.
    History,
    /// Post a reply to a single comment on the pull request.
    Reply(ReplyArgs),
}

#[derive(clap::Args)]
struct ReplyArgs {
    /// Which kind of comment is being replied to.
    #[arg(long, value_enum)]
    kind: CommentKind,
    /// The numeric id of the comment to reply to (the `id` field from `comments`).
    #[arg(long)]
    comment_id: i64,
    /// The reply text. Mutually exclusive with --body-file.
    #[arg(long, conflicts_with = "body_file")]
    body: Option<String>,
    /// Read the reply text from a file (use "-" for stdin). Mutually exclusive with --body.
    #[arg(long)]
    body_file: Option<String>,
}

#[derive(Clone, Copy, PartialEq, Eq, clap::ValueEnum)]
enum CommentKind {
    /// An inline code-review comment (lives in a review thread, can be resolved).
    Review,
    /// A general pull-request conversation comment.
    Conversation,
}

/// Resolved configuration plus an authenticated client and the target PR index.
struct Ctx {
    forge: Forgejo,
    owner: String,
    repo: String,
    /// PR index (a.k.a. number) used by the API.
    index: i64,
    branch: String,
    pr_title: Option<String>,
    pr_url: Option<String>,
    /// Login of the account the token authenticates as, used to flag the
    /// agent's own comments. `None` only if the current-user lookup yielded no
    /// login.
    self_login: Option<String>,
}

#[tokio::main]
async fn main() {
    let cli = Cli::parse();
    let result = match cli.command {
        Cmd::Comments => run_comments().await,
        Cmd::History => run_history().await,
        Cmd::Reply(args) => run_reply(args).await,
    };
    match result {
        Ok(value) => {
            println!("{}", serde_json::to_string_pretty(&value).unwrap());
        }
        Err(err) => {
            let payload = serde_json::json!({
                "ok": false,
                "error": format!("{err:#}"),
            });
            println!("{}", serde_json::to_string_pretty(&payload).unwrap());
            std::process::exit(1);
        }
    }
}

// ---------------------------------------------------------------------------
// Subcommand: comments
// ---------------------------------------------------------------------------

#[derive(Serialize)]
struct CommentsOutput {
    ok: bool,
    pull_request: PrInfo,
    /// Count of unresolved comments returned.
    count: usize,
    comments: Vec<CommentOut>,
}

#[derive(Serialize)]
struct PrInfo {
    index: i64,
    branch: String,
    title: Option<String>,
    url: Option<String>,
}

#[derive(Serialize)]
struct CommentOut {
    /// "review" for inline code comments, "conversation" for general PR comments.
    kind: &'static str,
    /// Comment id; pass this back to `reply --comment-id`.
    id: i64,
    body: String,
    author: Option<String>,
    /// True when `author` is the account the token authenticates as — i.e. the
    /// agent posted this comment itself. Callers should not reply to their own
    /// comments again until the reviewer responds further.
    self_authored: bool,
    created_at: Option<String>,
    html_url: Option<String>,
    /// Inline review comments only: file path the comment is anchored to.
    #[serde(skip_serializing_if = "Option::is_none")]
    path: Option<String>,
    /// Inline review comments only: the diff-relative position the comment is
    /// anchored to (used internally to thread replies). This is **not** a file
    /// line number and will not match line numbers in the working copy. To
    /// locate the code a comment refers to, use `path` + `diff_hunk` instead.
    #[serde(skip_serializing_if = "Option::is_none")]
    position: Option<u64>,
    /// Inline review comments only: the diff hunk the comment was made against.
    #[serde(skip_serializing_if = "Option::is_none")]
    diff_hunk: Option<String>,
    /// Inline review comments only: the review this comment belongs to.
    #[serde(skip_serializing_if = "Option::is_none")]
    review_id: Option<i64>,
}

async fn run_comments() -> Result<serde_json::Value> {
    let ctx = Ctx::discover().await?;
    let mut comments = Vec::new();

    // General PR conversation comments. These have no "resolved" concept, so
    // they are always included. `all()` walks every page (via x-total-count).
    let convo = ctx
        .forge
        .issue_get_comments(&ctx.owner, &ctx.repo, ctx.index, IssueGetCommentsQuery::default())
        .all()
        .await
        .context("failed to list pull request conversation comments")?;
    for c in convo {
        let author = c.user.and_then(|u| u.login);
        comments.push(CommentOut {
            kind: "conversation",
            id: c.id.unwrap_or_default(),
            body: c.body.unwrap_or_default(),
            self_authored: is_self(&author, &ctx.self_login),
            author,
            created_at: c.created_at.map(format_time),
            html_url: c.html_url.map(|u| u.to_string()),
            path: None,
            position: None,
            diff_hunk: None,
            review_id: None,
        });
    }

    // Inline review comments, grouped by review. A thread is "resolved" when its
    // comment carries a `resolver`; we keep only unresolved ones.
    let reviews = ctx
        .forge
        .repo_list_pull_reviews(&ctx.owner, &ctx.repo, ctx.index)
        .all()
        .await
        .context("failed to list pull request reviews")?;
    for review in reviews {
        let Some(review_id) = review.id else { continue };
        let review_comments = ctx
            .forge
            .repo_get_pull_review_comments(&ctx.owner, &ctx.repo, ctx.index, review_id)
            .await
            .with_context(|| format!("failed to fetch comments for review {review_id}"))?;
        for rc in review_comments {
            if rc.resolver.is_some() {
                continue; // resolved thread, skip
            }
            let author = rc.user.and_then(|u| u.login);
            comments.push(CommentOut {
                kind: "review",
                id: rc.id.unwrap_or_default(),
                body: rc.body.unwrap_or_default(),
                self_authored: is_self(&author, &ctx.self_login),
                author,
                created_at: rc.created_at.map(format_time),
                html_url: rc.html_url.map(|u| u.to_string()),
                path: rc.path,
                position: rc.position,
                diff_hunk: rc.diff_hunk,
                review_id: Some(review_id),
            });
        }
    }

    let out = CommentsOutput {
        ok: true,
        pull_request: PrInfo {
            index: ctx.index,
            branch: ctx.branch.clone(),
            title: ctx.pr_title.clone(),
            url: ctx.pr_url.clone(),
        },
        count: comments.len(),
        comments,
    };
    Ok(serde_json::to_value(out)?)
}

// ---------------------------------------------------------------------------
// Subcommand: history
// ---------------------------------------------------------------------------

#[derive(Serialize)]
struct HistoryOutput {
    ok: bool,
    pull_request: PrInfo,
    /// Every review on the PR, in submission order, each carrying its inline
    /// comments (resolved and unresolved alike).
    reviews: Vec<ReviewOut>,
    /// General PR conversation comments (no resolved concept).
    conversation: Vec<CommentOut>,
}

#[derive(Serialize)]
struct ReviewOut {
    id: i64,
    /// Review verdict, e.g. "APPROVED", "REQUEST_CHANGES", "COMMENT".
    #[serde(skip_serializing_if = "Option::is_none")]
    state: Option<String>,
    /// The reviewer's overall summary body for this review, if any.
    #[serde(skip_serializing_if = "Option::is_none")]
    body: Option<String>,
    author: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    submitted_at: Option<String>,
    comments: Vec<HistoryCommentOut>,
}

#[derive(Serialize)]
struct HistoryCommentOut {
    id: i64,
    body: String,
    author: Option<String>,
    /// True when `author` is the account the token authenticates as (the
    /// agent's own reply), distinguishing it from the reviewer's comment.
    self_authored: bool,
    created_at: Option<String>,
    html_url: Option<String>,
    /// Whether the inline thread this comment anchors was resolved.
    resolved: bool,
    /// Login of whoever resolved the thread, if resolved.
    #[serde(skip_serializing_if = "Option::is_none")]
    resolved_by: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    path: Option<String>,
    /// Diff-relative anchor (NOT a file line number); use path + diff_hunk to
    /// locate the code. Included here so replies can be matched into threads.
    #[serde(skip_serializing_if = "Option::is_none")]
    position: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    diff_hunk: Option<String>,
}

/// Print the full review record for the PR. Unlike `comments`, this keeps
/// resolved threads and review-level state/body, and groups comments by the
/// review they belong to, so a retrospective can pair reviewer feedback with
/// the agent's threaded replies (distinguished by `author`).
async fn run_history() -> Result<serde_json::Value> {
    let ctx = Ctx::discover().await?;

    let convo = ctx
        .forge
        .issue_get_comments(&ctx.owner, &ctx.repo, ctx.index, IssueGetCommentsQuery::default())
        .all()
        .await
        .context("failed to list pull request conversation comments")?;
    let conversation = convo
        .into_iter()
        .map(|c| {
            let author = c.user.and_then(|u| u.login);
            CommentOut {
                kind: "conversation",
                id: c.id.unwrap_or_default(),
                body: c.body.unwrap_or_default(),
                self_authored: is_self(&author, &ctx.self_login),
                author,
                created_at: c.created_at.map(format_time),
                html_url: c.html_url.map(|u| u.to_string()),
                path: None,
                position: None,
                diff_hunk: None,
                review_id: None,
            }
        })
        .collect();

    let reviews = ctx
        .forge
        .repo_list_pull_reviews(&ctx.owner, &ctx.repo, ctx.index)
        .all()
        .await
        .context("failed to list pull request reviews")?;

    let mut reviews_out = Vec::new();
    for review in reviews {
        let Some(review_id) = review.id else { continue };
        let review_comments = ctx
            .forge
            .repo_get_pull_review_comments(&ctx.owner, &ctx.repo, ctx.index, review_id)
            .await
            .with_context(|| format!("failed to fetch comments for review {review_id}"))?;
        let comments: Vec<HistoryCommentOut> = review_comments
            .into_iter()
            .map(|rc| {
                let author = rc.user.and_then(|u| u.login);
                HistoryCommentOut {
                    id: rc.id.unwrap_or_default(),
                    body: rc.body.unwrap_or_default(),
                    self_authored: is_self(&author, &ctx.self_login),
                    author,
                    created_at: rc.created_at.map(format_time),
                    html_url: rc.html_url.map(|u| u.to_string()),
                    resolved: rc.resolver.is_some(),
                    resolved_by: rc.resolver.and_then(|u| u.login),
                    path: rc.path,
                    position: rc.position,
                    diff_hunk: rc.diff_hunk,
                }
            })
            .collect();
        // Skip reviews that carry neither a summary body nor any comments —
        // these are usually empty "viewed" markers with no retrospective value.
        let has_body = review.body.as_ref().map(|b| !b.trim().is_empty()).unwrap_or(false);
        if !has_body && comments.is_empty() {
            continue;
        }
        reviews_out.push(ReviewOut {
            id: review_id,
            state: review.state,
            body: review.body.filter(|b| !b.trim().is_empty()),
            author: review.user.and_then(|u| u.login),
            submitted_at: review.submitted_at.map(format_time),
            comments,
        });
    }

    let out = HistoryOutput {
        ok: true,
        pull_request: PrInfo {
            index: ctx.index,
            branch: ctx.branch.clone(),
            title: ctx.pr_title.clone(),
            url: ctx.pr_url.clone(),
        },
        reviews: reviews_out,
        conversation,
    };
    Ok(serde_json::to_value(out)?)
}

// ---------------------------------------------------------------------------
// Subcommand: reply
// ---------------------------------------------------------------------------

#[derive(Serialize)]
struct ReplyOutput {
    ok: bool,
    /// How the reply was delivered: "conversation", "inline_thread", or
    /// "conversation_fallback" (an inline reply that fell back to a PR comment).
    method: &'static str,
    in_reply_to: i64,
    posted_comment_id: Option<i64>,
    html_url: Option<String>,
    /// Present only when an inline reply failed and the fallback was used.
    #[serde(skip_serializing_if = "Option::is_none")]
    note: Option<String>,
}

async fn run_reply(args: ReplyArgs) -> Result<serde_json::Value> {
    let body = read_body(&args)?;
    if body.trim().is_empty() {
        bail!("reply body is empty");
    }
    let ctx = Ctx::discover().await?;

    let out = match args.kind {
        CommentKind::Conversation => {
            post_conversation_comment(&ctx, &body, args.comment_id, "conversation", None).await?
        }
        CommentKind::Review => reply_to_review_comment(&ctx, args.comment_id, &body).await?,
    };
    Ok(serde_json::to_value(out)?)
}

/// Post a general PR conversation comment. Used both for direct conversation
/// replies and as the fallback path for inline replies.
async fn post_conversation_comment(
    ctx: &Ctx,
    body: &str,
    in_reply_to: i64,
    method: &'static str,
    note: Option<String>,
) -> Result<ReplyOutput> {
    let comment = ctx
        .forge
        .issue_create_comment(
            &ctx.owner,
            &ctx.repo,
            ctx.index,
            CreateIssueCommentOption { body: body.to_string(), updated_at: None },
        )
        .await
        .context("failed to post conversation comment")?;
    Ok(ReplyOutput {
        ok: true,
        method,
        in_reply_to,
        posted_comment_id: comment.id,
        html_url: comment.html_url.map(|u| u.to_string()),
        note,
    })
}

/// Reply to an inline review comment so Forgejo threads it into the existing
/// conversation. The reply must be added to the *same review* the original
/// comment belongs to (`POST .../reviews/{id}/comments`); Forgejo threads code
/// comments by their review, not by file/line, so creating a fresh review for
/// the reply would render it as a standalone comment instead of a threaded
/// reply. We re-use the original's path and diff position to anchor it to the
/// same line. If the original lacks the review id or anchor info, fall back to
/// a quoted conversation comment.
async fn reply_to_review_comment(ctx: &Ctx, comment_id: i64, body: &str) -> Result<ReplyOutput> {
    let original = find_review_comment(ctx, comment_id)
        .await?
        .ok_or_else(|| anyhow!("no review comment with id {comment_id} found on this PR"))?;

    // We need the owning review id plus a path and position to anchor the reply.
    match (original.pull_request_review_id, original.path.clone(), original.position) {
        (Some(review_id), Some(path), Some(position)) => {
            // Body shape is CreatePullReviewComment: { body, path, new_position,
            // old_position }. The commit is inherited from the target review, so
            // there is no commit_id field here.
            let comment_body = serde_json::json!({
                "body": body,
                "path": path,
                "new_position": position,
                "old_position": 0,
            });
            match ctx
                .forge
                .repo_create_pull_review_comment(
                    &ctx.owner,
                    &ctx.repo,
                    ctx.index,
                    review_id,
                    comment_body,
                )
                .await
            {
                Ok(comment) => Ok(ReplyOutput {
                    ok: true,
                    method: "inline_thread",
                    in_reply_to: comment_id,
                    posted_comment_id: comment.id,
                    html_url: comment.html_url.map(|u| u.to_string()),
                    note: None,
                }),
                Err(err) => {
                    // Inline threading failed (e.g. position could not be mapped);
                    // fall back to a quoted conversation comment.
                    let quoted = quote_reply(&original, body);
                    post_conversation_comment(
                        ctx,
                        &quoted,
                        comment_id,
                        "conversation_fallback",
                        Some(format!("inline reply failed, posted as conversation comment: {err}")),
                    )
                    .await
                }
            }
        }
        _ => {
            let quoted = quote_reply(&original, body);
            post_conversation_comment(
                ctx,
                &quoted,
                comment_id,
                "conversation_fallback",
                Some(
                    "original comment had no review/file/position anchor; posted as conversation comment"
                        .to_string(),
                ),
            )
            .await
        }
    }
}

/// Build a conversation-comment body that quotes the original review comment,
/// so context is preserved when inline threading is not possible.
fn quote_reply(original: &PullReviewComment, body: &str) -> String {
    let mut out = String::new();
    if let Some(path) = &original.path {
        match original.position {
            Some(pos) => {
                out.push_str(&format!(
                    "> In reply to a review comment on `{path}` (diff position {pos}):\n"
                ))
            }
            None => out.push_str(&format!("> In reply to a review comment on `{path}`:\n")),
        }
    } else {
        out.push_str("> In reply to a review comment:\n");
    }
    if let Some(orig_body) = &original.body {
        for line in orig_body.lines() {
            out.push_str("> ");
            out.push_str(line);
            out.push('\n');
        }
    }
    out.push('\n');
    out.push_str(body);
    out
}

/// Locate a review comment by id across all reviews on the PR.
async fn find_review_comment(ctx: &Ctx, comment_id: i64) -> Result<Option<PullReviewComment>> {
    let reviews = ctx
        .forge
        .repo_list_pull_reviews(&ctx.owner, &ctx.repo, ctx.index)
        .all()
        .await
        .context("failed to list pull request reviews")?;
    for review in reviews {
        let Some(review_id) = review.id else { continue };
        let comments = ctx
            .forge
            .repo_get_pull_review_comments(&ctx.owner, &ctx.repo, ctx.index, review_id)
            .await
            .with_context(|| format!("failed to fetch comments for review {review_id}"))?;
        for c in comments {
            if c.id == Some(comment_id) {
                return Ok(Some(c));
            }
        }
    }
    Ok(None)
}

// ---------------------------------------------------------------------------
// Context discovery
// ---------------------------------------------------------------------------

impl Ctx {
    async fn discover() -> Result<Ctx> {
        let base = std::env::var("FORGEJO_URL")
            .context("FORGEJO_URL is not set (base URL of the Forgejo instance)")?;
        let token = std::env::var("FORGEJO_TOKEN")
            .context("FORGEJO_TOKEN is not set (Forgejo access token)")?;
        let remote = std::env::var("FORGEJO_REMOTE").unwrap_or_else(|_| "origin".to_string());

        let base_url = Url::parse(base.trim_end_matches('/'))
            .with_context(|| format!("FORGEJO_URL is not a valid URL: {base}"))?;

        let remote_url = git(&["remote", "get-url", &remote])
            .with_context(|| format!("failed to read URL for git remote '{remote}'"))?;
        let (owner, repo) = parse_owner_repo(&remote_url)
            .with_context(|| format!("could not parse owner/repo from remote URL '{remote_url}'"))?;

        let branch = git(&["rev-parse", "--abbrev-ref", "HEAD"])
            .context("failed to determine current git branch")?;
        if branch == "HEAD" {
            bail!("repository is in a detached HEAD state; check out a branch first");
        }

        let forge = Forgejo::new(Auth::Token(&token), base_url)
            .context("failed to construct Forgejo client")?;

        // Identify the account the token belongs to, so callers can tell their
        // own comments apart from the reviewer's. Failure here is fatal: the
        // self-authored flag is a correctness signal (it stops the agent
        // replying to its own comments), so a silently-wrong flag is worse than
        // a clear error.
        let self_login = forge
            .user_get_current()
            .await
            .context("failed to look up the authenticated user (check FORGEJO_TOKEN)")?
            .login;

        // Find the open PR whose head branch matches the current branch.
        // `all()` walks every page so a repo with many open PRs cannot hide the
        // match on a later page.
        let query = RepoListPullRequestsQuery {
            state: Some(RepoListPullRequestsQueryState::Open),
            ..Default::default()
        };
        let prs = forge
            .repo_list_pull_requests(&owner, &repo, query)
            .all()
            .await
            .context("failed to list pull requests")?;

        let mut matches = prs.into_iter().filter(|pr| {
            pr.head
                .as_ref()
                .and_then(|h| h.r#ref.as_deref())
                .map(|r| branch_matches(r, &branch))
                .unwrap_or(false)
        });
        let pr = matches.next().ok_or_else(|| {
            anyhow!("no open pull request found in {owner}/{repo} with head branch '{branch}'")
        })?;
        if matches.next().is_some() {
            bail!("multiple open pull requests have head branch '{branch}'; cannot disambiguate");
        }

        let index = pr
            .number
            .ok_or_else(|| anyhow!("matched pull request has no index/number"))?;

        Ok(Ctx {
            forge,
            owner,
            repo,
            index,
            branch,
            pr_title: pr.title,
            pr_url: pr.url.map(|u| u.to_string()),
            self_login,
        })
    }
}

/// Whether `author` is the account the token authenticates as. False if either
/// the author or the self login is unknown.
fn is_self(author: &Option<String>, self_login: &Option<String>) -> bool {
    matches!((author, self_login), (Some(a), Some(s)) if a == s)
}

/// Compare a PR head ref against the local branch name, tolerating a
/// "refs/heads/" prefix on either side.
fn branch_matches(pr_ref: &str, branch: &str) -> bool {
    let strip = |s: &str| s.strip_prefix("refs/heads/").unwrap_or(s).to_string();
    strip(pr_ref) == strip(branch)
}

/// Parse `owner` and `repo` out of a git remote URL. Handles https/http URLs,
/// ssh:// URLs, and scp-like `git@host:owner/repo.git` forms.
fn parse_owner_repo(remote_url: &str) -> Result<(String, String)> {
    let url = remote_url.trim();
    // Extract the path portion after the host.
    let path = if url.contains("://") {
        // scheme://[user@]host[:port]/owner/repo(.git)
        let parsed = Url::parse(url).context("invalid remote URL")?;
        parsed.path().to_string()
    } else if url.contains(':') {
        // scp-like: [user@]host:owner/repo(.git) — the path is everything after
        // the last ':'.
        url.rsplit_once(':')
            .map(|(_, p)| p.to_string())
            .ok_or_else(|| anyhow!("malformed scp-like remote URL"))?
    } else {
        bail!("unrecognized remote URL format");
    };

    let path = path.trim_matches('/');
    let path = path.strip_suffix(".git").unwrap_or(path);
    let segments: Vec<&str> = path.split('/').filter(|s| !s.is_empty()).collect();
    if segments.len() < 2 {
        bail!("remote path '{path}' does not contain owner/repo");
    }
    // owner/repo are the last two segments.
    let repo = segments[segments.len() - 1].to_string();
    let owner = segments[segments.len() - 2].to_string();
    Ok((owner, repo))
}

// ---------------------------------------------------------------------------
// Small helpers
// ---------------------------------------------------------------------------

/// Run a git command in the current working directory and return trimmed stdout.
fn git(args: &[&str]) -> Result<String> {
    let output = Command::new("git")
        .args(args)
        .output()
        .context("failed to execute git (is it installed and on PATH?)")?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        bail!("git {:?} failed: {}", args, stderr.trim());
    }
    Ok(String::from_utf8(output.stdout)
        .context("git output was not valid UTF-8")?
        .trim()
        .to_string())
}

fn read_body(args: &ReplyArgs) -> Result<String> {
    match (&args.body, &args.body_file) {
        (Some(b), None) => Ok(b.clone()),
        (None, Some(path)) => {
            if path == "-" {
                let mut buf = String::new();
                std::io::stdin()
                    .read_to_string(&mut buf)
                    .context("failed to read reply body from stdin")?;
                Ok(buf)
            } else {
                std::fs::read_to_string(path)
                    .with_context(|| format!("failed to read reply body from file '{path}'"))
            }
        }
        (None, None) => bail!("provide the reply text with --body or --body-file"),
        (Some(_), Some(_)) => bail!("--body and --body-file are mutually exclusive"),
    }
}

fn format_time(t: time::OffsetDateTime) -> String {
    t.format(&time::format_description::well_known::Rfc3339)
        .unwrap_or_else(|_| t.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_https_remote() {
        let (o, r) = parse_owner_repo("https://git.example.com/acme/widget.git").unwrap();
        assert_eq!((o.as_str(), r.as_str()), ("acme", "widget"));
    }

    #[test]
    fn parses_https_remote_without_dot_git() {
        let (o, r) = parse_owner_repo("https://git.example.com/acme/widget").unwrap();
        assert_eq!((o.as_str(), r.as_str()), ("acme", "widget"));
    }

    #[test]
    fn parses_scp_like_remote() {
        let (o, r) = parse_owner_repo("git@git.example.com:acme/widget.git").unwrap();
        assert_eq!((o.as_str(), r.as_str()), ("acme", "widget"));
    }

    #[test]
    fn parses_ssh_url_with_port() {
        let (o, r) = parse_owner_repo("ssh://git@git.example.com:2222/acme/widget.git").unwrap();
        assert_eq!((o.as_str(), r.as_str()), ("acme", "widget"));
    }

    #[test]
    fn rejects_remote_without_owner() {
        assert!(parse_owner_repo("https://git.example.com/widget.git").is_err());
    }

    #[test]
    fn branch_match_tolerates_refs_heads_prefix() {
        assert!(branch_matches("refs/heads/feature-x", "feature-x"));
        assert!(branch_matches("feature-x", "feature-x"));
        assert!(!branch_matches("feature-y", "feature-x"));
    }

    #[test]
    fn is_self_requires_both_logins_to_match() {
        let agent = Some("agent".to_string());
        assert!(is_self(&Some("agent".to_string()), &agent));
        assert!(!is_self(&Some("alice".to_string()), &agent));
        // Unknown author or unknown self login is never "self".
        assert!(!is_self(&None, &agent));
        assert!(!is_self(&Some("agent".to_string()), &None));
        assert!(!is_self(&None, &None));
    }
}
