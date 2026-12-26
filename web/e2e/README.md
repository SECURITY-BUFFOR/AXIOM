# Browser end-to-end tests

Playwright tests against a running AXIOM with the built frontend.

```sh
cd web
npm run build                       # frontend served by the server from web/dist
# start AXIOM with the demo plugin and a model (a mock works, see below), then:
E2E_USERNAME=… E2E_PASSWORD=… CHROMIUM_PATH=/usr/bin/chromium npx playwright test
```

* `AXIOM_E2E_URL` (default `http://127.0.0.1:8000`).
* The user must exist and be able to create projects; a global design must exist.
* `collab.spec.ts` (two people editing at once) needs the E2E user to be a superuser (it creates
  the second user) and the starter design (`axiom seed`).
* `extensions.spec.ts` needs `PLUGIN_DIRS=./plugins ENABLED_PLUGINS=…,demoplugin` and
  `AI_AGENT_MODELS` pointing to a model. For a deterministic model, run the scripted model
  `scripts/mock-llm.py` (`--port 8099`) and set
  `AI_AGENT_MODELS='[{"id":"mock","model":"mock-1","base_url":"http://127.0.0.1:8099/v1"}]'`.
* `CHROMIUM_PATH` uses an installed Chromium instead of Playwright's download
  (`npx playwright install chromium`).
