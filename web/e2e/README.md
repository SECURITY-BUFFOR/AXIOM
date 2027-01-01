# Browser end-to-end tests

Playwright tests against a running AXIOM with the built frontend. `scripts/e2e.sh` does everything:
it builds, starts a server with a throwaway database, the demo plugin and a scripted model, and
stops all of it at the end.

```sh
scripts/e2e.sh                    # everything
scripts/e2e.sh account -g token   # arguments are passed to Playwright
```

Against a server that runs already:

```sh
cd web
npm run build                       # frontend served by the server from web/dist
E2E_USERNAME=… E2E_PASSWORD=… CHROMIUM_PATH=/usr/bin/chromium npx playwright test
```

* `AXIOM_E2E_URL` (default `http://127.0.0.1:8000`).
* The user must exist and be able to create projects; a global design must exist.
* The E2E user must be a superuser (some tests create a second user), and the starter design
  (`axiom seed`) must be there.
* `extensions.spec.ts` needs `PLUGIN_DIRS=./tests/plugins ENABLED_PLUGINS=…,demoplugin` and
  `AI_AGENT_MODELS` pointing to a model. For a deterministic model, run the scripted model
  `scripts/mock-llm.py` (`--port 8099`) and set
  `AI_AGENT_MODELS='[{"id":"mock","model":"mock-1","base_url":"http://127.0.0.1:8099/v1"}]'`.
* `CHROMIUM_PATH` uses an installed Chromium instead of Playwright's download
  (`npx playwright install chromium`).

The live editing, the scores and the order of findings also have checks that need no browser and no
server: `npm run check -w app` in `web`.
