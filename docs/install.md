# Installing AXIOM

AXIOM runs as a Docker Compose stack: `axiom` (API and web interface), `axiom-worker`
(background jobs and maintenance), `axiom-pdf` (PDF rendering, on an internal network that only
reaches `axiom`), PostgreSQL and Redis.

## Requirements

* Linux host with Docker Engine and the Compose v2 plugin, 2 CPU cores and 4 GB RAM or more.
* A host name for the instance and a TLS reverse proxy (Caddy, nginx, Traefik…).

## Install

```sh
git clone https://github.com/SECURITY-BUFFOR/AXIOM.git axiom && cd axiom
deploy/install.sh --host axiom.example.com
```

The installer

1. asks for the first superuser (name and password, entered twice);
2. writes `deploy/.env` (database and Redis passwords, published port) and `deploy/app.env` with
   fresh `SECRET_KEY`, `ENCRYPTION_KEYS`, `DEFAULT_ENCRYPTION_KEY_ID`, `BACKUP_KEY` and the
   service addresses (`DATABASE_URL`, `REDIS_URL`, `PDF_SIDECAR_URL`; change them there to use
   external services);
3. builds the images from the source, or uses images you built and pushed to your own registry
   with `--image registry.example.com/axiom:<version>` (the PDF image is derived as
   `…/axiom-pdf:<version>`; pass `--pdf-image` for other names);
4. starts the stack, applies the database migrations, creates the superuser and loads the
   starter design and finding templates (`axiom seed`).

Options: `--port 127.0.0.1:8000` (published address; keep it on localhost behind the proxy),
`--no-tls` (cookies without `Secure`, only for testing), `--force-wildcard` (no host name; this
disables origin checks, FIDO2 and password reset).

**Back up `deploy/app.env` separately.** Without `ENCRYPTION_KEYS` the data cannot be decrypted;
without `BACKUP_KEY` backups cannot be restored.

## Reverse proxy

Forward everything to the published port, including WebSockets (`/api/ws/…`), raise the
upload size limit, and pass the client address in `X-Forwarded-For` (Caddy does this by
default; `USE_X_FORWARDED_FOR=true` in `app.env` makes AXIOM use it for the login limits). Caddy:

```caddyfile
axiom.example.com {
    reverse_proxy 127.0.0.1:8000
    request_body {
        max_size 200MB
    }
}
```

nginx:

```nginx
server {
    listen 443 ssl http2;
    server_name axiom.example.com;
    client_max_body_size 200m;
    location / {
        proxy_pass http://127.0.0.1:8000;
        proxy_set_header Host $host;
        proxy_set_header X-Forwarded-Proto https;
        proxy_set_header X-Forwarded-For $remote_addr;   # client address for the login limits
        proxy_http_version 1.1;
        proxy_set_header Upgrade $http_upgrade;
        proxy_set_header Connection "upgrade";
        proxy_read_timeout 300s;
        proxy_buffering off;   # live AI output (server-sent events)
    }
}
```

## Optional services

* **Email** (password reset): `EMAIL_HOST`, `EMAIL_PORT`, `EMAIL_USE_TLS`, `EMAIL_HOST_USER`,
  `EMAIL_HOST_PASSWORD`, `DEFAULT_FROM_EMAIL`, then enable `FORGOT_PASSWORD_ENABLED`.
* **Spell checking**: run LanguageTool (`erikvl87/languagetool`) and set
  `SPELLCHECK_URL=http://languagetool:8010`.
* **Single sign-on**: [configuration.md](configuration.md#single-sign-on).
* **AI assistant**: [ai-agent.md](ai-agent.md).
* **S3 storage** for uploads: `DEFAULT_STORAGE=s3` and the `*_S3_*` settings in
  [configuration.md](configuration.md#storage).

## Without Docker

Build with `cargo build --release -p axiom` and `cd web && npm ci && npm run build`, run
PostgreSQL 14+ and Redis 7, the PDF sidecar (`pdf-sidecar/`, Python with WeasyPrint), then
`axiom serve --migrate` and `axiom worker` with the settings from `deploy/app.env.example` plus
`FRONTEND_DIR`, `PDF_RENDER_SCRIPT_PATH`, `PDF_SIDECAR_URL` and `PLUGIN_DIRS`.

## Command line

| Command | |
|---------|---|
| `axiom serve [--migrate]` | API server and web interface |
| `axiom worker` | Background jobs and periodic maintenance. Workers announce themselves in Redis; while none is running, jobs such as "Run now" on the Tasks page run inside `axiom serve` |
| `axiom migrate` | Apply database migrations |
| `axiom user create --username NAME [--superuser]…` | Create a user |
| `axiom seed [--as USER]` | Add the starter design and templates that are missing |
| `axiom keygen` | Print new secrets for `app.env` |
| `axiom check` | Validate configuration and connectivity |
| `axiom backup --output FILE` / `axiom restore --input FILE --yes` | [Backups](backup.md) |
| `axiom plugin list\|enable\|disable\|secret\|new` | [Plugins](plugins.md) |
