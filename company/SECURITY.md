# Security

## Stance

jazari reads a developer's Claude Code sessions, and it can send them messages, answer their
prompts and stop them. It also runs an AI team that writes code and merges it. So security is part of
the product, not an extra.

- Local by default. No account, no upload, no telemetry.
- Nothing leaves the machine unless the user sees it first (share post, Telegram).
- Credentials are redacted from everything jazari sends out.
- Risky tool calls are checked before they run. Turning a protection off asks for Touch ID on macOS.
- Worker output is not trusted. It runs in a container and passes gates before any merge.
- Dependencies are pinned. New ones need a reason, an exact version and a committed `Cargo.lock`.
- Development never writes to `~/.jazari` or `~/.claude`. Use `JAZARI_HOME`.

The threats and their mitigations are in `company/THREAT-MODEL.md`.

## Report a problem

Please report a vulnerability in private. Do not open a public issue.

1. Use GitHub's private vulnerability report on the repository:
   `https://github.com/forhad-h/jazari/security/advisories/new`.
2. Say what you found, the version (`jazari --version`), your system and the steps to repeat it.
3. Do not include real tokens or private transcripts. Redact them.

We aim to answer within 7 days and to fix a confirmed critical problem in the next release.
Only the latest release gets fixes.

## Rules for contributors

- Validate all input. Use parameterized queries. `jazari watch sql` accepts read-only statements.
- Never put a secret in code, tests, docs or logs.
- Tests never touch the network, clipboard, browser or `claude -p`.
- Resolve paths from other processes before you compare them (`docs/solutions/logic-errors/`).
- A change to hooks, rules injection or the store needs the matching note in `docs/solutions/` read first.
