# REST API

AXIOM's API matches SysReptor's (`/api/v1/…`, `/api/public/…`), with cursor pagination
(`{next, previous, results}`) and DRF-style errors (`{"detail": …}` or `{"field": ["…"]}`).

* **Reference**: `/api/public/utils/openapi/` (OpenAPI 3.1, generated from the route table) and
  `/api/public/utils/swagger-ui/` (overview page).
* **Authentication**: the session cookie (unsafe methods also send `X-CSRFToken` with the
  `csrftoken` cookie value), or an API token: `Authorization: Bearer axiom_…` (create under
  **Profile → Security**; tokens can expire and can carry superuser permissions).
* **Live collaboration**: WebSockets under `/api/ws/…`, with HTTP fallbacks (`…/fallback/`).
* **Plugins**: `/api/plugins/<id>/api/…` ([plugins.md](plugins.md)).
* **AI chat**: `/api/v1/utils/chat/…` ([ai-agent.md](ai-agent.md)).

## Scripts with an API token

1. Create a token under **Profile → Security → API tokens**: you confirm your password, give it a
   name and optionally an expiry date. The token (`axiom_…`) is shown once; store it like a
   password. It acts as you, with your permissions (superuser rights only if you enable them for
   the token). Delete it there to revoke it.
2. Send it as `Authorization: Bearer axiom_…`. Nothing else is needed: no cookies and no CSRF
   token, also for file uploads and imports.

A token cannot change its owner's password, username, email address, MFA methods or API tokens,
nor switch on superuser mode; those need a browser login.

```sh
export AXIOM=https://axiom.example.com AXIOM_TOKEN=axiom_…
auth=(-H "Authorization: Bearer $AXIOM_TOKEN")

curl -s "${auth[@]}" "$AXIOM/api/v1/pentestprojects/?search=acme"          # find projects
curl -s "${auth[@]}" -H 'Content-Type: application/json' \
  -d '{"data": {"title": "Outdated TLS configuration"}}' \
  "$AXIOM/api/v1/pentestprojects/$PROJECT/findings/"                        # add a finding
curl -s "${auth[@]}" -F file=@screenshot.png \
  "$AXIOM/api/v1/pentestprojects/$PROJECT/upload/"                          # upload an image
curl -sf "${auth[@]}" -H 'Content-Type: application/json' -d '{}' \
  -o report.pdf "$AXIOM/api/v1/pentestprojects/$PROJECT/generate/"          # render the PDF
```

The same in Python:

```python
import os, requests

api = requests.Session()
api.headers["Authorization"] = f"Bearer {os.environ['AXIOM_TOKEN']}"
base = os.environ["AXIOM"] + "/api/v1"

project = api.get(f"{base}/pentestprojects/", params={"search": "acme"}).json()["results"][0]
api.post(f"{base}/pentestprojects/{project['id']}/findings/",
         json={"data": {"title": "Outdated TLS configuration"}}).raise_for_status()
pdf = api.post(f"{base}/pentestprojects/{project['id']}/generate/", json={})
pdf.raise_for_status()  # on errors the body is JSON with the reason, not a PDF
with open("report.pdf", "wb") as f:
    f.write(pdf.content)
```

Every endpoint with its fields is in the OpenAPI description (`/api/public/utils/openapi/`).
Lists are paginated: follow `next` until it is `null`.
