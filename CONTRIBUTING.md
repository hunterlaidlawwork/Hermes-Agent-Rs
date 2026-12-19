# Contributing

**Built by community, for community.** Every Hermes-cli-rs part is open: issues, bug reports,
feature requests, build requests, docs and code from anyone are welcome. You do not need write
access to the repo — the path is always fork → branch → pull request.

## The path for a commit

```sh
# 1. fork on GitHub (button on the repo page), then clone your fork
git clone git@github.com:<you>/Hermes-Agent-Rs.git
cd Hermes-Agent-Rs
git remote add upstream https://github.com/Hermes-cli-rs/Hermes-Agent-Rs.git

# 2. branch off main — short-lived, named per the type of change
git switch -c feat/my-change

# 3. make the change, run the gates locally (below), commit with a DCO sign-off
git commit -s -m "feat(cli): add a --limit flag to scan"

# 4. push your branch to your fork and open the pull request
git push -u origin feat/my-change
gh pr create --repo Hermes-cli-rs/Hermes-Agent-Rs --base main --fill
```

A maintainer reviews, CI must be green, then the PR is squash-merged to `main`. A release is
tagged (`vX.Y.Z`) and the release workflow builds and publishes the artifacts automatically.

## Branches

`main` is the only long-lived branch. Name branches `feat/<slug>`, `fix/<slug>`, `docs/<slug>`,
`chore/<slug>`, `refactor/<slug>`, `test/<slug>`, `perf/<slug>`, `ci/<slug>` or `build/<slug>`.
Delete the branch after merge. Never force-push `main` or rewrite published history.

## Commits — Conventional Commits + DCO

```text
<type>(<scope>): <imperative summary, <= 72 chars>

<what changed and why, not how>

Signed-off-by: Your Name <you@example.com>
```

Types: `feat`, `fix`, `docs`, `chore`, `refactor`, `test`, `perf`, `build`, `ci`, `revert`.
`!` after the type/scope or a `BREAKING CHANGE:` footer for breaking changes. No `wip`, no
`fix stuff`, one logical change per commit.

**DCO sign-off:** every commit must carry `Signed-off-by: Name <email>` (`git commit -s`), which
certifies you wrote the change or have the right to submit it under the repo licence
([developercertificate.org](https://developercertificate.org/)). There is no separate CLA form.
The PR template asks you to confirm it; the `ci.yml` gate checks that the PR has at least one
signed-off commit.

## Licence

Dual **MIT OR Apache-2.0**, at your option. Contributions are accepted under the same dual
licence. Keep new files compatible; `cargo deny check licenses` runs in `audit.yml`.

## Gates — run these before you push

```sh
cargo fmt --all -- --check
cargo clippy --locked --all-targets -- -D warnings
cargo test --locked
RUSTDOCFLAGS="-D warnings" cargo doc --locked --no-deps
cargo build --release --locked
sh -n install.sh
```

`ci.yml` runs exactly these on every push and pull request; nothing merges with a red run.
Tests must not need a live master brain, network or home directory — use a mock HTTP server
(see `tests/mock_brain.rs`), `tempfile`, and `COMMUNITY_BUILD_HOME`.

## What to work on

- Look for issues labelled **`good first issue`** — scoped, with a pointer to the file and the
  expected test. Labels are explained in [docs/LABELS.md](docs/LABELS.md).
- **Build requests** ask the community loop to produce a specific build; see how it works in
  [docs/COMMUNITY-LOOP.md](docs/COMMUNITY-LOOP.md).
- Comment on the issue you want to take so two people do not do the same work; open a draft PR
  early if the change is large.
- Docs, tests, templates and bug reports are as valuable as code.

## How the community loop picks up your issue

`community-build scan` → `plan` → `build` → `release` turns issues and build requests into a
planned, gated PR and the next version (see [docs/COMMUNITY-LOOP.md](docs/COMMUNITY-LOOP.md)).
A human still reviews every PR; the loop never pushes to `main`.

## Security and conduct

- Do not open a public issue for a vulnerability — see [SECURITY.md](SECURITY.md).
- Be decent. See [CODE_OF_CONDUCT.md](CODE_OF_CONDUCT.md).
