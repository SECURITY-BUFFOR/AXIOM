#!/usr/bin/env python3
"""Render an HTML test page with the WeasyPrint sidecar, passing every global asset inline.

Usage: render.py <input.html> <output.pdf> [sidecar-url]
The global stylesheets next to this folder are sent as /assets/global/<name> resources, so the
sidecar uses the working-tree versions, not the ones baked into its image.
"""
import base64
import json
import sys
import urllib.request
from pathlib import Path

GLOBAL = Path(__file__).resolve().parent.parent


def main():
    src, out = Path(sys.argv[1]), Path(sys.argv[2])
    url = (sys.argv[3] if len(sys.argv) > 3 else "http://127.0.0.1:8090").rstrip("/") + "/render"
    resources = {
        f"/assets/global/{p.name}": base64.b64encode(p.read_bytes()).decode()
        for p in GLOBAL.iterdir()
        if p.is_file() and p.suffix == ".css"
    }
    body = json.dumps({"html": src.read_text(), "resources": resources}).encode()
    req = urllib.request.Request(url, data=body, headers={"Content-Type": "application/json"})
    with urllib.request.urlopen(req, timeout=120) as resp:
        result = json.load(resp)
    for m in result.get("messages", []):
        print(f"{m['level']}: {m['message']}: {m.get('details')}", file=sys.stderr)
    if not result.get("pdf"):
        sys.exit("no PDF returned")
    out.write_bytes(base64.b64decode(result["pdf"]))
    print(f"wrote {out} ({result.get('timings')})")


if __name__ == "__main__":
    main()
