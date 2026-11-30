# Claude AI Assistant Guide

gwi (Google Workspace Interface) is a Rust CLI and MCP server for Gmail, Drive, Docs, Sheets
and Slides. It is being extracted from [omni-dev](https://github.com/rust-works/omni-dev)
(rust-works/omni-dev#2203), so the code, conventions and tooling deliberately mirror it.

## Status

Phase 0 of the extraction: the repository, CI and name reservation only. The shared-code
strategy (Phase 1) is undecided, so do not copy modules from omni-dev ad hoc.

## Conventions

- [docs/STYLE_GUIDE.md](docs/STYLE_GUIDE.md) is **seeded verbatim from omni-dev** and still
  contains rules and examples about omni-dev subsystems (Atlassian, Datadog, the daemon).
  Prune it as the code it describes does or does not arrive. Use the tag lookup at the top.
- Commits use conventional format, enforced by `commit-lint.yml`. Scopes live in
  `.omni-dev/scopes.yaml`; check locally with `omni-dev git commit message lint origin/main..HEAD`.
- Before a commit run these, which match CI. Clippy and the tests run with and without
  `--features mcp`, because code behind the feature (the `gwi-mcp` server) is otherwise not
  checked until CI. Run both doc builds: a public doc comment that links to a private item
  passes everything else, and only the public-only build catches it.

  ```bash
  cargo fmt --all -- --check
  cargo clippy --all-targets -- -D warnings
  cargo clippy --all-targets --features mcp -- -D warnings
  cargo test
  cargo test --features mcp
  RUSTDOCFLAGS="-D warnings" cargo doc --no-deps --document-private-items --features mcp
  RUSTDOCFLAGS="-D warnings" cargo doc --no-deps --features mcp
  ```

- `main` is protected and merges with a **merge commit** through a merge queue (set by the
  queue's ruleset; rebase merging stays enabled on the repo but the queue does not use it).
  Open a pull request and never merge with `--admin`. `gh pr merge` does not work here, even
  with every check green: it falls back to auto-merge, which is disabled. Enqueue with the
  merge queue button, or the `enqueuePullRequest` GraphQL mutation:

  ```bash
  gh api graphql -f query='mutation($id:ID!){enqueuePullRequest(input:{pullRequestId:$id}){mergeQueueEntry{position}}}' \
    -f id="$(gh pr view <number> --json id --jq .id)"
  ```
- Merge commits were chosen because GitHub refuses to rebase-merge a pull request of a few
  hundred commits (`rebaseable: false` although `mergeable: true`), which the omni-dev
  history import (591 commits) hit. Squash merging stays off: it discards history.
- Never edit `CHANGELOG.md` in a PR. Add a changelog fragment, `changelog.d/<issue>.<type>.md`
  (`<type>` is `added`, `changed`, `deprecated`, `removed`, `fixed` or `security`; `+<slug>`
  replaces the issue number when there is none), holding the entry exactly as it would read
  in `CHANGELOG.md`. A PR with no user-visible effect waives the CI check with a
  `[no changelog]` line in its body or the `no-changelog` label. See
  [changelog.d/README.md](changelog.d/README.md); `python3 scripts/changelog.py check` validates.
