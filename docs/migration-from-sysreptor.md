# Migrating from SysReptor

AXIOM reads and writes SysReptor's export archives and offers the same REST API, so migration is
an export/import of your content.

## What moves

| Content | How |
|---------|-----|
| Designs | **Designs → Export** in SysReptor, **Designs → Import** in AXIOM (`projecttypes/v1` and `v2`) |
| Finding templates | Export/import under **Templates** (`templates/v1` and `v2`, all translations and images) |
| Projects | **Project → Export** (choose *all* to include notes and files), import under **Projects** (`projects/v1` and `v2`): report data, findings, sections, notes and drawings, comments, images, files, the embedded design |
| Notes | Notebook export/import (`notes/v1`) for project and personal notes |
| Users | Not exported by SysReptor. Create them in AXIOM (or let them sign in with SSO) |

Project members whose accounts do not exist in AXIOM are kept as imported member information (as
in SysReptor). Template links of findings are kept when the template exists in AXIOM.

Bulk migration over the API (with a SysReptor API token on the old instance and an AXIOM token
on the new one):

```sh
OLD=https://sysreptor.example.com NEW=https://axiom.example.com
for id in $(curl -s -H "Authorization: Bearer $OLD_TOKEN" "$OLD/api/v1/pentestprojects/?page_size=500" | jq -r '.results[].id'); do
  curl -s -H "Authorization: Bearer $OLD_TOKEN" -H "Content-Type: application/json" -d '{"export_all": true}' \
       -X POST "$OLD/api/v1/pentestprojects/$id/export/" -o "$id.tar.gz"
  curl -s -H "Authorization: Bearer $NEW_TOKEN" -F "file=@$id.tar.gz" "$NEW/api/v1/pentestprojects/import/"
done
```

## What stays the same

* Field types, design templates and CSS, rendering data and components, CVSS and CWE handling.
* The REST API paths and payloads (route parity is tested against SysReptor's route table), so
  scripts and tools written for SysReptor work after changing the base URL and token. API tokens
  look like `axiom_…`; create new ones in AXIOM.
* Settings names (`ENABLED_PLUGINS`, `STATUS_DEFINITIONS`, `OIDC_AUTHLIB_OAUTH_CLIENTS`, …) and
  their meaning.
* Roles, project permissions, archiving with key splitting, history, sharing of notes.

## Differences

* **No licence.** Every feature is available, with any number of users; there are no
  Professional-only settings and no licence server.
* **Encryption keys and backups are not portable** between the two: data moves through exports,
  not database dumps. AXIOM's backups (`axiom backup`) are for AXIOM.
* **Plugins**: AXIOM plugins are WebAssembly modules, separate services or built in
  ([plugins.md](plugins.md)); SysReptor's Python/Django plugins do not run in AXIOM. Built in:
  scan import (Nessus, Nmap), webhooks, project numbers, markdown export. Frontend plugins use
  the same `addRoute`/`iframeComponent` helpers.
* **AI assistant** uses its own runtime ([ai-agent.md](ai-agent.md)); `AI_AGENT_MODELS` uses the
  same JSON objects, with extra options.
* **PDF engine** is WeasyPrint like SysReptor's; Chromium is used to run the template only.
* **Fields of undefined report data**: values of fields that the design does not define are kept
  but not exported (as in SysReptor).

## Checklist

1. Install AXIOM ([install.md](install.md)) and configure SSO, email and spell checking as before.
2. Import designs, then templates, then projects (designs first, so projects can reuse them).
3. Create users and link SSO identities; add them to the imported projects.
4. Render a few reports and compare them with the PDFs from SysReptor.
5. Point scripts and integrations at the new URL with an AXIOM API token.
