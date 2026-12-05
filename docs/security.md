# Security

## Model

* All project data, notes, templates, files, history and chat messages are encrypted at rest
  with `ENCRYPTION_KEYS` (AES-256-GCM); search uses blind (HMAC) trigram indexes.
* Sessions are HTTP-only cookies with CSRF protection and origin checks; API tokens are hashed.
  Sensitive actions (MFA, tokens, superuser mode) require a recent re-authentication.
* Multi-factor authentication with TOTP, backup codes and FIDO2 security keys; accounts lock after
  repeated MFA failures.
* Password guessing is limited: after 10 attempts for a username from one client address, logins
  for it from there are refused for the rest of a 15-minute window, and after 100 from all
  addresses together (counted in Redis across instances when configured, otherwise per process).
  Someone guessing therefore cannot lock the owner out from their own address. The client address
  is the last `X-Forwarded-For` entry with `USE_X_FORWARDED_FOR=true`, so the reverse proxy must
  set that header (see [install.md](install.md#reverse-proxy)); without the setting every request
  comes from the proxy's address and the limit applies per username. Password-reset emails are limited to 5 per address and hour. Share
  links are revoked after repeated wrong passwords.
* A strict Content Security Policy with nonces; plugins and report previews run in sandboxes
  (WebAssembly with time/memory limits; iframes; the PDF sidecar sits on an internal network that
  only reaches AXIOM).
* Archived projects are encrypted to users' OpenPGP keys with Shamir key splitting; the server
  never sees private keys.
* Imports are size-limited and parsed defensively; the AI agent acts with the permissions of the
  user and treats project data as untrusted input.

## Dependency and code checks

Run before each release: `cargo audit` and `cargo deny` (advisories, licences, sources), `npm audit` for the web
interface, clippy with warnings as errors, robustness tests for the archive importer and the
collaboration decoder, browser tests (`web/e2e`).

Reviewed advisories without a fixed release (`.cargo/audit.toml`, `deny.toml`):

| Advisory | Why it does not apply |
|----------|-----------------------|
| RUSTSEC-2023-0071 (rsa, Marvin) | Affects RSA decryption; AXIOM only encrypts to public keys |
| RUSTSEC-2026-0387 (crypto-bigint) | Reached only for X448 encryption with per-message ephemeral keys |
| RUSTSEC-2026-0459 (libsqlite3-sys) | Not compiled (the SQLite driver of sqlx is disabled) |
| RUSTSEC-2026-0543 (chrono), RUSTSEC-2026-0542 (humantime) | Marked unmaintained, no known vulnerability; required by sqlx and object_store |
| npm: minimatch via vue-tsc | Development-only type checker, not shipped |

## Reporting vulnerabilities

Report vulnerabilities privately as described in the repository's `SECURITY.md`; please do not
open public issues for them.
