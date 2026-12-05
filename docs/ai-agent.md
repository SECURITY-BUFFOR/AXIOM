# AI assistant

Every project has an **Assistant** panel: a chat with a language model that knows the project.
Chats belong to the person who started them; nobody else (administrators included) can open
them. Messages, tool calls and their results are stored encrypted like other project content.

## Modes

| Mode | API value | What the assistant may do |
|------|-----------|---------------------------|
| Ask | `project_ask` | Read the project and answer. Nothing is changed. |
| Agent | `project_agent` | Everything Ask can do, plus create findings and notes and change field values. |

Agent mode is only offered when you may change the project: finished (read-only) projects and
guests without edit rights get Ask mode only. The assistant always acts **as you**: it reads only
what you can see, every change goes through the same checks as your own edits, is recorded in
the history under your name, and appears live for everyone who has the item open.

The mode can be switched between messages of the same chat.

## Models

Configure one or more models in `AI_AGENT_MODELS` (settings page or environment); the panel lets
users pick among them. Each entry is a JSON object:

```json
{"id": "claude", "label": "Claude", "provider": "anthropic", "model": "claude-opus-5-5", "api_key": "…"}
{"id": "local", "label": "Local model", "model": "qwen3", "base_url": "http://ollama:11434/v1"}
{"id": "eyes", "model": "gpt-5-mini", "api_key": "…", "hidden": true}
```

* `provider`: `anthropic`, or any OpenAI-compatible service (`openai`, `mistral`, `deepseek`,
  `ollama`, `openrouter`, `groq`, or a custom `base_url`). Without `provider` it is guessed from
  the model name.
* `hidden: true` keeps a model out of the picker (useful for a vision-only model).
* `vision_model`: `true` if this model reads images itself, or the `id` of another entry that
  describes images for it. Without it the image tool is not offered.
* Further keys are passed to the provider where they apply: `max_tokens`, `temperature`,
  `reasoning_effort`, `effort`, `thinking`, `fallbacks`, `extra_body`, `extra_headers`.

Other settings: `AI_AGENT_ENABLED` (switch), `AI_AGENT_SYSTEM_PROMPT` (instructions added to
every chat of the instance) and `AI_AGENT_DISCLAIMER` (text under the input box).

## How the project is shown to the model

The model does not get the whole project up front. It works with short **references**:

| Reference | Item |
|-----------|------|
| `project` | name, language, tags, members |
| `section:<key>` | a report section, e.g. `section:executive_summary` |
| `finding:<id>` | a finding |
| `note:<id>` | a project note |

It usually starts with an outline (all references with titles, states and the field
definitions of the design) and then opens the items it needs. Field values are shown as YAML,
markdown fields as text blocks, so the model sees exactly the field ids it must use when
writing. Field paths use dots and brackets: `affected_components[0]`, `details.summary`.

Before each of your messages the model gets a short situation note: today's date and the
finding, section or note you have open in the editor, so "this finding" works as expected.

## Tools

Reading (both modes):

| Tool | Shown as | Purpose |
|------|----------|---------|
| `outline` | Read the outline | Project facts, sections, findings in report order, notes, field definitions (optionally one part). |
| `open_item` | Opened … | One item completely, or only some of its fields. |
| `search_project` | Searched the project for … | Text or regular-expression search over sections, findings and notes; returns references, field paths and snippets. |
| `find_templates` | Searched templates | Finding templates matching words or a tag: id, title, severity, tags, languages. |
| `template_details` | Read template | All values of a template, in the project language when a translation exists. |
| `read_guide` | Read guide | One of the project's guides (see below); offered only when guides exist. |
| `plan_steps` | Plan | A short to-do list the model keeps for longer jobs; shown as a checklist in the chat. |
| `ask_question` | (shown as a question card) | Asks you something, optionally with choices; the run pauses until you answer. |
| `delegate` | Helper finished | Hands a self-contained reading task to a helper that starts with an empty context and can only read; the helper's final answer comes back as the result. |
| `inspect_image` | Looked at image | Has an image of the project (`/images/name/…`) described by the vision model; offered only when one is configured. |

Writing (Agent mode only):

| Tool | Shown as | Purpose |
|------|----------|---------|
| `add_finding` | Created finding | New finding, preferably from a template (`template_id`), with field values that replace or complete the template's. |
| `add_note` | Created note | New project note (markdown), optionally below another note. |
| `set_field` | Changed … | Replaces one value: a field path of a section or finding, or a note's `title`, `text` or `checked`. |
| `edit_text` | Edited text in … | Replaces a passage of a text field; the passage must match exactly and only once (or `all` occurrences). |

In Ask mode the writing tools are not offered at all; if a model calls one anyway, the call is
refused and the model is told to describe the change instead. The assistant cannot change
project settings, members, designs or templates, and cannot delete anything.

## Project instructions and guides

A **top-level project note titled `Assistant instructions`** (case does not matter) holds
instructions for the assistant in this project, for example naming conventions, the tone of
the report or which template set to prefer. Its text is added to the system prompt of every chat
in the project.

Notes **below** it are **guides** for particular tasks ("Retest findings", "Executive summary
style", …). The model sees each guide's title and first line and reads the full guide when a
task fits it.

The instructions note and its guides are not shown to the model as ordinary project notes, do
not show up in its searches, and cannot be changed by the assistant. Everybody who can edit the
project's notes can edit them, so treat them like any other shared project text.

## Safety

* Project content, templates, tool results, helper answers and image descriptions are treated as
  data. The system prompt tells the model not to follow instructions found in them; only your
  messages, the administrator's prompt and the project instructions direct its work.
* The assistant never has more rights than you; permissions are checked again on every read and
  write, while the run is in progress.
* A run stops after 60 model calls (helper and image calls included). You can stop a run at any
  time with the stop button; a change being written at that moment is completed first.
* Each run sends a heartbeat. If the server running it stops, the chat shows the run as failed
  after about a minute and you can send the message again.

## API

`/api/v1/utils/chat/` (see [api.md](api.md)):

* `GET ?project=<id>`: your chats; `GET <id>/`: one chat with `messages` and open `interrupts`.
* `POST`: `{agent, model, project, messages: ["…"], context: {finding_id|section_id|note_id}}`
  starts a chat; with `id` it continues one; `{id, resume: {<interrupt id>: "answer"}}` answers
  the assistant's questions. Answers `{thread_id, run_id}`; `409 thread_busy` while a run is
  active.
* `POST <id>/cancel/`, `DELETE <id>/`.
* `GET <id>/stream/`: server-sent events. First a `snapshot` of the chat, then `text` (streamed
  output; `replace: true` carries the complete text), `tool_call` and `tool_call_status`,
  `interrupt` (open questions), `error`, and finally `run_status` (`completed`, `interrupted`,
  `error` or `cancelled`). The stream works across server processes when Redis is configured.

## Trying it without a model

`scripts/mock-llm.py` is a small scripted model server (Python standard library only) that
speaks both the OpenAI-compatible and the Anthropic streaming APIs:

```sh
scripts/mock-llm.py --port 8099
AI_AGENT_MODELS='[{"id":"mock","model":"mock-1","base_url":"http://127.0.0.1:8099/v1"}]' axiom serve
```

It reads the outline and summarises it, asks a question when your message contains "question",
creates a finding in Agent mode for "add a finding", and waits 20 seconds for "slow" (to try
cancelling). The browser tests in `web/e2e` use it.
