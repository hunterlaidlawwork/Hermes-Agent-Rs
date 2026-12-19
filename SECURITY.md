# Security

- **Report privately.** Use GitHub's [private vulnerability reporting](https://github.com/Hermes-cli-rs/Hermes-Agent-Rs/security/advisories/new)
  (Security tab → Report a vulnerability). Do not open a public issue for a vulnerability.
- **No secrets in the repo.** Keys, tokens, cookies, private profile data and machine paths never
  belong in tracked files, fixtures, logs, screenshots or release notes. Redact tokens before
  pasting logs into an issue.
- **Blast radius.** Changes that touch install scripts, workflows, auth or file paths need a
  maintainer review; the community updater never pushes to `main` and never force-pushes.
- **Dependencies.** `audit.yml` runs `cargo audit` on dependency changes and weekly; permissive
  licences only (`cargo deny check licenses` where configured).
- **Non-security bugs** go to https://github.com/Hermes-cli-rs/Hermes-Agent-Rs/issues.
