#!/usr/bin/env python3
"""Scripted language model for trying out and testing the AXIOM assistant without a real model.

Speaks the two protocols the model adapters use, both streamed as server-sent events:

* OpenAI-compatible chat completions: POST /v1/chat/completions
* Anthropic messages:                 POST /v1/messages

Configure AXIOM with, for example:

    AI_AGENT_MODELS='[{"id":"mock","model":"mock-1","base_url":"http://127.0.0.1:8099/v1"},
                      {"id":"mock-anthropic","model":"mock-2","provider":"anthropic",
                       "base_url":"http://127.0.0.1:8099"}]'

Behaviour (decided from the last user message and the tool results that follow it):

* a message containing "question"  -> asks the user (ask_question, choices Yes/No), then
  repeats the answer;
* a message containing "add a finding" in Agent mode -> creates a finding with add_finding,
  then reports the result;
* a message containing "slow"      -> waits 20 seconds before answering (for cancelling);
* anything else                    -> reads the outline, then summarises it as
  "This project has N report sections, N findings and N notes."

Only the Python standard library is used. Usage: scripts/mock-llm.py [--port 8099]
"""

import argparse
import json
import re
import time
import uuid
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer


# ---- the script ---------------------------------------------------------------------------


def split_situation(user_texts):
    """The last message of the user without AXIOM's situation blocks, and the mode the last of
    these blocks names. The blocks come as messages of their own or in front of the message."""
    everything = "\n".join(user_texts)
    modes = re.findall(r"^Mode: (\w+)", everything, re.M)
    plain = [re.sub(r"<situation>.*?</situation>", "", t, flags=re.S).strip() for t in user_texts]
    return next((t for t in reversed(plain) if t), ""), modes[-1] if modes else ""


def plan(user_texts, tool_results):
    """What to do next: ("text", str) or ("tools", [(name, args)])."""
    last_user, mode = split_situation(user_texts)
    if not tool_results:
        text = last_user.lower()
        if "slow" in text:
            time.sleep(20)
            return ("text", "Sorry, that took a while.")
        if "question" in text:
            return ("tools", [("ask_question", {"question": "Shall I go on?", "choices": ["Yes", "No"]})])
        if "add a finding" in text and mode == "Agent":
            return ("tools", [("add_finding", {"values": {"title": "Finding from the mock model"}})])
        return ("tools", [("outline", {})])
    name, content = tool_results[-1]
    if name == "outline":
        def count(label):
            m = re.search(label + r" \((\d+)", content)
            return m.group(1) if m else "0"
        return ("text", "This project has {} report sections, {} findings and {} notes.".format(
            count("REPORT SECTIONS"), count("FINDINGS"), count("NOTES")))
    if name == "ask_question":
        return ("text", "Noted. " + content)
    first = content.strip().splitlines()[0] if content.strip() else "(no output)"
    return ("text", "Done: " + first)


def tool_name_for(call_id, messages_before):
    """Name of the tool call with this id in the conversation (OpenAI format)."""
    for m in messages_before:
        for c in m.get("tool_calls") or []:
            if c.get("id") == call_id:
                return c.get("function", {}).get("name", "")
    return ""


def text_of(content):
    if isinstance(content, str):
        return content
    if isinstance(content, list):
        return "\n".join(b.get("text", "") for b in content if isinstance(b, dict) and b.get("type") == "text")
    return ""


# ---- OpenAI-compatible --------------------------------------------------------------------


def openai_events(body):
    messages = body.get("messages") or []
    results = []
    for m in reversed(messages):
        if m.get("role") != "tool":
            break
        results.insert(0, (tool_name_for(m.get("tool_call_id"), messages), text_of(m.get("content"))))
    user_texts = [text_of(m.get("content")) for m in messages if m.get("role") == "user"]
    kind, what = plan(user_texts, results)
    model = body.get("model", "mock-1")
    out = []
    if kind == "text":
        half = len(what) // 2
        out.append({"model": model, "choices": [{"index": 0, "delta": {"role": "assistant", "content": what[:half]}}]})
        out.append({"choices": [{"index": 0, "delta": {"content": what[half:]}}]})
        out.append({"choices": [{"index": 0, "delta": {}, "finish_reason": "stop"}]})
    else:
        out.append({"model": model, "choices": [{"index": 0, "delta": {"role": "assistant", "content": None}}]})
        for i, (name, args) in enumerate(what):
            raw = json.dumps(args)
            half = len(raw) // 2
            call_id = "call_" + uuid.uuid4().hex[:12]
            out.append({"choices": [{"index": 0, "delta": {"tool_calls": [{"index": i, "id": call_id, "type": "function", "function": {"name": name, "arguments": raw[:half]}}]}}]})
            out.append({"choices": [{"index": 0, "delta": {"tool_calls": [{"index": i, "function": {"arguments": raw[half:]}}]}}]})
        out.append({"choices": [{"index": 0, "delta": {}, "finish_reason": "tool_calls"}]})
    frames = ["data: {}\n\n".format(json.dumps(e)) for e in out]
    frames.append("data: [DONE]\n\n")
    return frames


# ---- Anthropic ----------------------------------------------------------------------------


def anthropic_events(body):
    messages = body.get("messages") or []
    names = {}
    for m in messages:
        if m.get("role") == "assistant" and isinstance(m.get("content"), list):
            for b in m["content"]:
                if b.get("type") == "tool_use":
                    names[b.get("id")] = b.get("name", "")
    results = []
    if messages and messages[-1].get("role") == "user" and isinstance(messages[-1].get("content"), list):
        for b in messages[-1]["content"]:
            if b.get("type") == "tool_result":
                c = b.get("content")
                results.append((names.get(b.get("tool_use_id"), ""), c if isinstance(c, str) else text_of(c)))
    user_texts = [text_of(m.get("content")) for m in messages if m.get("role") == "user"]
    kind, what = plan(user_texts, results)
    ev = [{"type": "message_start", "message": {"model": body.get("model", "mock-2"), "content": []}}]
    if kind == "text":
        ev += [
            {"type": "content_block_start", "index": 0, "content_block": {"type": "text", "text": ""}},
            {"type": "content_block_delta", "index": 0, "delta": {"type": "text_delta", "text": what}},
            {"type": "content_block_stop", "index": 0},
            {"type": "message_delta", "delta": {"stop_reason": "end_turn"}},
        ]
    else:
        for i, (name, args) in enumerate(what):
            ev += [
                {"type": "content_block_start", "index": i, "content_block": {"type": "tool_use", "id": "toolu_" + uuid.uuid4().hex[:12], "name": name, "input": {}}},
                {"type": "content_block_delta", "index": i, "delta": {"type": "input_json_delta", "partial_json": json.dumps(args)}},
                {"type": "content_block_stop", "index": i},
            ]
        ev.append({"type": "message_delta", "delta": {"stop_reason": "tool_use"}})
    ev.append({"type": "message_stop"})
    return ["event: {}\ndata: {}\n\n".format(e["type"], json.dumps(e)) for e in ev]


# ---- server -------------------------------------------------------------------------------


class Handler(BaseHTTPRequestHandler):
    protocol_version = "HTTP/1.1"

    def do_POST(self):
        length = int(self.headers.get("content-length") or 0)
        try:
            body = json.loads(self.rfile.read(length) or b"{}")
        except ValueError:
            self.send_error(400, "invalid JSON")
            return
        if self.path.rstrip("/").endswith("/chat/completions"):
            frames = openai_events(body)
        elif self.path.rstrip("/").endswith("/messages"):
            frames = anthropic_events(body)
        else:
            self.send_error(404)
            return
        self.send_response(200)
        self.send_header("content-type", "text/event-stream")
        self.send_header("cache-control", "no-cache")
        self.send_header("connection", "close")
        self.end_headers()
        for f in frames:
            self.wfile.write(f.encode())
            self.wfile.flush()
        self.close_connection = True

    def log_message(self, fmt, *args):
        print("mock-llm:", fmt % args, flush=True)


def main():
    p = argparse.ArgumentParser(description=__doc__.split("\n")[0])
    p.add_argument("--host", default="127.0.0.1")
    p.add_argument("--port", type=int, default=8099)
    a = p.parse_args()
    print("mock-llm listening on http://{}:{}".format(a.host, a.port), flush=True)
    ThreadingHTTPServer((a.host, a.port), Handler).serve_forever()


if __name__ == "__main__":
    main()
