"""AXIOM PDF service: lays out report HTML with WeasyPrint and returns the PDF.

The service has no network access and no data of its own: everything a document needs comes in
the request. Endpoints:

* ``GET /healthz`` answers ``ok``.
* ``POST /render`` takes ``{html, resources: {path: base64}, html_meta: {name: content},
  accessible_pdf, password}`` and answers ``{pdf: base64 | null, messages: [{level, message,
  details}], timings: {weasyprint, postprocess}}``. ``pdf`` is null when no document could be
  produced; the messages then contain an error explaining why. Malformed requests get HTTP 400.

Settings (environment):

* ``PDF_SIDECAR_PORT`` (default 8080): port, bound on all interfaces.
* ``PDF_SIDECAR_WORKERS`` (default 3): documents laid out at the same time; further requests wait.
* ``PDF_SIDECAR_MAX_REQUEST_MB`` (default 256): largest accepted request body.
"""

import base64
import binascii
import io
import json
import logging
import mimetypes
import os
import re
import sys
import threading
import time
from http import HTTPStatus
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path
from urllib.parse import quote, unquote, urlsplit

import pikepdf
from weasyprint import HTML
from weasyprint.urls import URLFetcher, URLFetcherResponse

PORT = int(os.environ.get('PDF_SIDECAR_PORT', '8080'))
WORKERS = max(1, int(os.environ.get('PDF_SIDECAR_WORKERS', '3')))
MAX_REQUEST_BYTES = max(1, int(os.environ.get('PDF_SIDECAR_MAX_REQUEST_MB', '256'))) << 20

# Relative URLs in the document are resolved against this origin. The `.invalid` top-level
# domain never resolves, and the fetcher below answers requests for it from the request data.
DOCUMENT_ORIGIN = 'https://report.axiom.invalid'
DOCUMENT_BASE_URL = DOCUMENT_ORIGIN + '/'

# The base styles shipped with AXIOM (`/assets/global/...`), next to this file.
GLOBAL_ASSETS_PREFIX = '/assets/global/'
GLOBAL_ASSETS_DIR = (Path(__file__).resolve().parent / 'global_assets').resolve()

# Metadata taken from `html_meta`: meta name -> attribute of WeasyPrint's DocumentMetadata.
LIST_METADATA = {'author': 'authors', 'keywords': 'keywords'}
TEXT_METADATA = {'title': 'title', 'subject': 'description'}

EXTRA_MIME_TYPES = {
    '.woff2': 'font/woff2', '.woff': 'font/woff', '.ttf': 'font/ttf', '.otf': 'font/otf',
    '.svg': 'image/svg+xml', '.css': 'text/css', '.webp': 'image/webp', '.avif': 'image/avif',
}

log = logging.getLogger('axiom.pdf')


# --------------------------------------------------------------------------------------------
# Messages
# --------------------------------------------------------------------------------------------

def message(level, text, details=None):
    return {'level': level, 'message': text, 'details': details}


class RenderLog:
    """Messages gathered while one document is rendered."""

    def __init__(self):
        self.messages = []
        self.missing_glyphs = []

    def add(self, level, text, details=None):
        entry = message(level, text, details)
        if entry not in self.messages:
            self.messages.append(entry)

    def finish(self):
        if self.missing_glyphs:
            chars = ', '.join(self.missing_glyphs[:40])
            if len(self.missing_glyphs) > 40:
                chars += f' and {len(self.missing_glyphs) - 40} more'
            self.add(
                'warning', 'Characters without a font',
                f'No available font contains these characters, so they print as empty boxes: '
                f'{chars}. Add a font that covers them to the design.')
        return self.messages


# WeasyPrint's logging (see weasyprint/logger.py): the `weasyprint` logger reports errors for
# external resources it could not use, warnings for HTML/CSS it ignored and various non-fatal
# problems, and debug records with exception details; `weasyprint.progress` announces the
# rendering steps.
#
# Filter used here: each warning/error record is matched by its *format string*
# (`record.msg`, the literal text in WeasyPrint's source) against the rules below, in order.
# The first rule that matches decides the message level and our own headline; WeasyPrint's
# formatted text (which names the URL, the CSS declaration with line:column, the font...) goes
# into `details`. Records no rule matches are logged by this service only.
#
# * Resources (images, stylesheets, fonts, SVG, attachments) that could not be loaded:
#   warning. The template runtime reports failed images at the same level; a missing file
#   should not block publishing on its own.
# * CSS the layout engine ignored (unknown or unsupported properties, invalid values, parse
#   errors, unsupported at-rules and selectors): warning. It explains why the PDF differs from
#   the browser preview.
# * Fonts that could not be used, characters no font covers (collected into one message):
#   warning.
# * Layout problems (broken cross references and anchors, table rows with too many cells,
#   unsupported grid features): warning.
# * Accessibility gaps reported for PDF/UA (missing `lang`, images without `alt`): warning; the
#   PDF is produced but is not fully conformant.
# * Invalid dates in document metadata: info.
# * Ignored (service log only): debug records (WeasyPrint uses them for stack traces, vendor
#   prefixed CSS and print-irrelevant properties), progress records, notes about the
#   installation (HarfBuzz/fontTools versions), unknown options (a bug in this service) and
#   stream-closing problems.
RULES = [
    # Resources.
    (r'^Failed to load image', 'warning', 'Image could not be loaded'),
    (r'^Failed to render SVG image', 'warning', 'SVG image could not be drawn'),
    (r'^Failed to load inline SVG', 'warning', 'Inline SVG could not be drawn'),
    (r'^Failed to load stylesheet', 'warning', 'Stylesheet could not be loaded'),
    (r'^Unsupported stylesheet type', 'warning', 'Stylesheet could not be loaded'),
    (r'^Failed to load attachment|^Missing href in <link rel="attachment">', 'warning',
     'Attachment could not be added'),
    (r'^Relative URI reference without a base URI|^Malformed (base )?URL', 'warning',
     'Invalid URL'),
    # Fonts.
    (r'^Font-face .* cannot be loaded', 'warning', 'Font could not be loaded'),
    (r"^Missing %s descriptor in '@font-face' rule", 'warning', 'Incomplete @font-face rule'),
    (r'^Unable to (instantiate|subset|save)|^Too many glyphs missing'
     r'|^Unknown bitmap metrics|^Unsupported bitmap glyph|^Unknown subglyph'
     r'|^Unsupported subglyph', 'warning', 'Font problem'),
    # CSS that was not applied.
    (r'^Ignored `|^Deprecated `|^Error: .* at %d:%d', 'warning', 'CSS declaration ignored'),
    (r'^Parse error at|^Unknown empty rule|^Unknown rule|^Invalid or unsupported selector'
     r'|^@import rule|^Invalid @import|^Invalid layer name|^Invalid media type'
     r'|^Expected a media type|^Unsupported @page selector|^Unknown @page rule'
     r'|^Empty @page rule|^Invalid prelude|^Invalid color profile|^Unknown descriptor'
     r'|^No source for profile|^Invalid profile file|^Invalid counter style'
     r'|^In counter style|^Unsupported @layer|^@layer rule'
     r'|^Failed to apply CSS rule in SVG', 'warning', 'CSS rule ignored'),
    (r'^Invalid math function|^Unable to compute content|^Only strings are allowed'
     r'|is only allowed in page margins|unit resolved before first page layout'
     r'|^Unsupported color space', 'warning', 'CSS value not supported'),
    # Layout.
    (r'^No anchor #|^Content discarded: target points to undefined anchor', 'warning',
     'Link target not found'),
    (r'^Anchor defined twice', 'warning', 'Duplicate element id'),
    (r'^This row has more columns than the table', 'warning', 'Table row too wide'),
    (r'^Subgrids are unsupported|auto-fill" are unsupported|^Baseline alignment is not'
     r'|^Inline grids are not supported', 'warning', 'Grid layout feature not supported'),
    # Accessibility (PDF/UA).
    (r'^Missing required "lang" attribute', 'warning', 'Document language missing'),
    (r'has no required alt description', 'warning', 'Image without alternative text'),
    # Metadata.
    (r'^Invalid date in <meta|^Invalid .* date: ', 'info', 'Invalid date in document metadata'),
]
RULES = [(re.compile(pattern), level, text) for pattern, level, text in RULES]

MISSING_GLYPH = re.compile(r'^\.notdef glyph rendered')


class RecordRouter(logging.Handler):
    """Routes WeasyPrint's log records to the RenderLog of the thread rendering the document."""

    def __init__(self):
        super().__init__(logging.DEBUG)
        self._local = threading.local()

    def attach(self, render_log):
        self._local.render_log = render_log

    def detach(self):
        self._local.render_log = None

    def emit(self, record):
        render_log = getattr(self._local, 'render_log', None)
        if render_log is None or record.levelno < logging.INFO:
            return
        try:
            text = record.getMessage()
        except Exception:  # A malformed record must not break the render.
            return
        # Show document URLs as the paths the template wrote.
        text = text.replace(DOCUMENT_ORIGIN, '').rstrip(': ')
        template = str(record.msg)
        if MISSING_GLYPH.match(template):
            char = f'"{record.args[0]}" (U+{record.args[1]:04X})' if record.args else text
            if char not in render_log.missing_glyphs:
                render_log.missing_glyphs.append(char)
            return
        if ResourceUnavailable.__name__ in text:
            # Already reported by RequestFetcher; WeasyPrint's record only repeats it.
            return
        for pattern, level, headline in RULES:
            if pattern.search(template):
                render_log.add(level, headline, text)
                return
        log.info('WeasyPrint: %s', text)


ROUTER = RecordRouter()


def setup_logging():
    logging.basicConfig(
        level=logging.INFO, stream=sys.stderr,
        format='%(asctime)s %(levelname)s %(name)s: %(message)s')
    weasyprint_log = logging.getLogger('weasyprint')
    weasyprint_log.setLevel(logging.INFO)
    weasyprint_log.propagate = False
    weasyprint_log.addHandler(ROUTER)
    logging.getLogger('weasyprint.progress').setLevel(logging.WARNING)
    logging.getLogger('fontTools').setLevel(logging.ERROR)


# --------------------------------------------------------------------------------------------
# Resources
# --------------------------------------------------------------------------------------------

class ResourceUnavailable(Exception):
    """Raised for every URL this service does not serve."""


def guess_type(path):
    suffix = os.path.splitext(path)[1].lower()
    return EXTRA_MIME_TYPES.get(suffix) or mimetypes.guess_type(path)[0] \
        or 'application/octet-stream'


class RequestFetcher(URLFetcher):
    """Answers WeasyPrint's requests from the resources sent with the request.

    Lookup order: the exact path, the path decoded and re-encoded (the host sends both spellings
    of names with special characters), then the base styles for `/assets/global/...`. `data:`
    URLs are decoded locally. Every other URL is refused and reported as a warning.
    """

    def __init__(self, resources, render_log):
        super().__init__(allowed_protocols=('data',), allow_redirects=False)
        self._resources = resources
        self._log = render_log

    def fetch(self, url, headers=None):
        if url[:5].lower() == 'data:':
            return super().fetch(url, headers)
        parts = urlsplit(url)
        if f'{parts.scheme}://{parts.netloc}' != DOCUMENT_ORIGIN:
            # Same wording as the render host's report of the same URL (the host merges
            # identical messages).
            self._refuse(url, 'warning', 'External resource blocked',
                         f'"{url}" was not loaded because reports are rendered without network '
                         f'access. Upload the file to AXIOM as a design asset or project image '
                         f'and reference it by its path.')
        path = parts.path or '/'
        data = self._lookup(path)
        if data is None:
            # Worded like the render host's message for the same path (merged there).
            self._refuse(url, 'warning', 'Resource not found',
                         f'No resource exists at "{unquote(path)}". Check the path, or upload '
                         f'the file as a design asset or project image.')
        return URLFetcherResponse(url, data, {'Content-Type': guess_type(path)})

    def _lookup(self, path):
        decoded = unquote(path)
        for candidate in (path, decoded, quote(decoded, safe='/')):
            if candidate in self._resources:
                return self._resources[candidate]
        if decoded.startswith(GLOBAL_ASSETS_PREFIX):
            target = (GLOBAL_ASSETS_DIR / decoded[len(GLOBAL_ASSETS_PREFIX):]).resolve()
            if target.is_relative_to(GLOBAL_ASSETS_DIR) and target.is_file():
                return target.read_bytes()
        return None

    def _refuse(self, url, level, headline, details):
        self._log.add(level, headline, details)
        raise ResourceUnavailable(url)


# --------------------------------------------------------------------------------------------
# Rendering
# --------------------------------------------------------------------------------------------

class BadRequest(Exception):
    pass


def parse_request(body):
    try:
        data = json.loads(body)
    except (ValueError, UnicodeDecodeError) as exc:
        raise BadRequest(f'The request body is not valid JSON: {exc}')
    if not isinstance(data, dict):
        raise BadRequest('The request body must be a JSON object.')
    html = data.get('html')
    if not isinstance(html, str):
        raise BadRequest('"html" must be a string.')
    resources = {}
    raw = data.get('resources') or {}
    if not isinstance(raw, dict):
        raise BadRequest('"resources" must be an object of path to base64 content.')
    for path, content in raw.items():
        if not isinstance(content, str):
            raise BadRequest(f'Resource "{path}" must be base64 text.')
        try:
            resources[path] = base64.b64decode(content, validate=True)
        except (binascii.Error, ValueError):
            raise BadRequest(f'Resource "{path}" is not valid base64.')
    meta = data.get('html_meta') or {}
    if not isinstance(meta, dict):
        raise BadRequest('"html_meta" must be an object.')
    meta = {str(k).lower(): v for k, v in meta.items() if isinstance(v, str)}
    password = data.get('password')
    if password is not None and not isinstance(password, str):
        raise BadRequest('"password" must be a string or null.')
    return {
        'html': html,
        'resources': resources,
        'meta': meta,
        'accessible': bool(data.get('accessible_pdf')),
        'password': password or None,
    }


def apply_metadata(document, meta):
    """Lets `html_meta` override what WeasyPrint read from the document head."""
    metadata = document.metadata
    for name, attribute in TEXT_METADATA.items():
        value = meta.get(name, '').strip()
        if value:
            setattr(metadata, attribute, value)
    for name, attribute in LIST_METADATA.items():
        value = meta.get(name, '').strip()
        if value:
            items = [part.strip() for part in value.split(',')] if name == 'keywords' \
                else [value]
            setattr(metadata, attribute, [item for item in items if item])


def encrypt(pdf_bytes, password):
    """AES-256 encryption with the same user and owner password."""
    out = io.BytesIO()
    with pikepdf.open(io.BytesIO(pdf_bytes)) as pdf:
        pdf.save(out, encryption=pikepdf.Encryption(
            owner=password, user=password, R=6, aes=True))
    return out.getvalue()


def render(request):
    render_log = RenderLog()
    timings = {'weasyprint': 0.0, 'postprocess': 0.0}
    options = {'pdf_variant': 'pdf/ua-1'} if request['accessible'] else {}
    fetcher = RequestFetcher(request['resources'], render_log)

    started = time.monotonic()
    ROUTER.attach(render_log)
    try:
        html = HTML(string=request['html'], base_url=DOCUMENT_BASE_URL, url_fetcher=fetcher)
        document = html.render(**options)
        apply_metadata(document, request['meta'])
        pdf = document.write_pdf(**options)
    except Exception as exc:
        log.exception('layout failed')
        render_log.add('error', 'PDF layout failed', f'{type(exc).__name__}: {exc}')
        pdf = None
    finally:
        ROUTER.detach()
        timings['weasyprint'] = time.monotonic() - started

    if pdf is not None and request['password']:
        started = time.monotonic()
        try:
            pdf = encrypt(pdf, request['password'])
        except Exception as exc:
            log.exception('encryption failed')
            render_log.add('error', 'PDF could not be password-protected',
                           f'{type(exc).__name__}: {exc}')
            pdf = None
        timings['postprocess'] = time.monotonic() - started

    return {
        'pdf': base64.b64encode(pdf).decode('ascii') if pdf is not None else None,
        'messages': render_log.finish(),
        'timings': timings,
    }


# --------------------------------------------------------------------------------------------
# HTTP
# --------------------------------------------------------------------------------------------

RENDER_SLOTS = threading.BoundedSemaphore(WORKERS)


class Handler(BaseHTTPRequestHandler):
    server_version = 'axiom-pdf'
    sys_version = ''

    def log_message(self, format, *args):
        log.info('%s %s', self.address_string(), format % args)

    def do_GET(self):
        if self.path.split('?')[0] == '/healthz':
            self.reply(HTTPStatus.OK, b'ok', 'text/plain; charset=utf-8')
        else:
            self.reply_error(HTTPStatus.NOT_FOUND, 'Unknown path.')

    def do_POST(self):
        if self.path.split('?')[0] != '/render':
            self.reply_error(HTTPStatus.NOT_FOUND, 'Unknown path.')
            return
        try:
            length = int(self.headers.get('Content-Length', ''))
        except ValueError:
            self.reply_error(HTTPStatus.LENGTH_REQUIRED, 'Content-Length is required.')
            return
        if length < 0 or length > MAX_REQUEST_BYTES:
            self.reply_error(
                HTTPStatus.REQUEST_ENTITY_TOO_LARGE,
                f'The request is larger than {MAX_REQUEST_BYTES >> 20} MB '
                f'(PDF_SIDECAR_MAX_REQUEST_MB).')
            return
        # Wait for a free slot before reading the body, so queued requests hold no memory.
        with RENDER_SLOTS:
            body = self.rfile.read(length)
            try:
                request = parse_request(body)
            except BadRequest as exc:
                self.reply_error(HTTPStatus.BAD_REQUEST, str(exc))
                return
            result = render(request)
        self.reply(HTTPStatus.OK, json.dumps(result).encode('utf-8'), 'application/json')

    def reply_error(self, status, text):
        self.reply(status, json.dumps({'error': text}).encode('utf-8'), 'application/json')

    def reply(self, status, body, content_type):
        self.send_response(status)
        self.send_header('Content-Type', content_type)
        self.send_header('Content-Length', str(len(body)))
        self.end_headers()
        self.wfile.write(body)


class Server(ThreadingHTTPServer):
    daemon_threads = True
    request_queue_size = 64


def main():
    setup_logging()
    server = Server(('0.0.0.0', PORT), Handler)
    log.info('listening on port %d with %d render slot(s)', PORT, WORKERS)
    try:
        server.serve_forever()
    except KeyboardInterrupt:
        pass
    finally:
        server.server_close()


if __name__ == '__main__':
    main()
