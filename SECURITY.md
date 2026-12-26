# Security

## Reporting

Report suspected vulnerabilities privately via GitHub's "Report a vulnerability" (Security → Advisories) rather than a public issue.

## Model

blackbox is a **LAN-only** service, bearer-token protected. It stores a ledger of agent runs (token/cost accounting, session titles) and changes (commit metadata, PR/CI/deploy notes), ingested by authenticated agents and sync CLIs.

- Never expose to the public internet.
- Never commit `.env` or tokens.
- `GET /healthz` is the only unauthenticated path.
- Ingested text is untrusted: 1 MiB body cap, 16 KB `meta` cap, control characters rejected (except `\n \r \t`), stored as data, never executed.
- Sync CLIs read local OpenCode SQLite **read-only** and never upload message content — only session metadata, titles, token/cost counters and tool-call counts.
- Threat model: [docs/threat-models/blackbox.md](docs/threat-models/blackbox.md).
