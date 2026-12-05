"""Download the fonts listed in fonts.lock and verify their SHA-256 (used at image build time).

Usage: python fetch_fonts.py fonts.lock /usr/share/fonts/truetype/axiom
"""
import hashlib
import pathlib
import sys
import urllib.parse
import urllib.request


def main(lock: str, dest: str) -> None:
    out = pathlib.Path(dest)
    out.mkdir(parents=True, exist_ok=True)
    commit = None
    for line in pathlib.Path(lock).read_text().splitlines():
        line = line.strip()
        if not line or line.startswith('#'):
            continue
        key, value = line.split(maxsplit=1)
        if key == 'commit':
            commit = value
            continue
        if commit is None:
            raise SystemExit('fonts.lock: "commit" must come before the files')
        url = f'https://raw.githubusercontent.com/google/fonts/{commit}/{value}'
        with urllib.request.urlopen(url, timeout=60) as resp:
            data = resp.read()
        digest = hashlib.sha256(data).hexdigest()
        if digest != key:
            raise SystemExit(f'checksum mismatch for {value}: expected {key}, got {digest}')
        parts = value.split('/')
        name = urllib.parse.unquote(parts[-1])
        if name.endswith('.txt'):
            name = f'{parts[-2]}-{name}'  # one licence per family
        (out / name).write_bytes(data)
        print(f'ok {name}')


if __name__ == '__main__':
    main(sys.argv[1], sys.argv[2])
