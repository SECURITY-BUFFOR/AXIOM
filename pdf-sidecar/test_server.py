"""Tests of the PDF service, against the running program:

    python -m unittest discover pdf-sidecar      (needs the packages of requirements.txt)
"""

import base64
import json
import os
import socket
import subprocess
import sys
import threading
import time
import unittest
from http.client import HTTPConnection
from pathlib import Path
from unittest import mock

import server

SERVER = Path(__file__).with_name('server.py')
SMALL = {'html': '<html lang="en"><body><p>Hello</p>'}
# Takes about a minute.
ENDLESS = {'html': '<table>' + '<tr><td>a<td>b<td>c' * 40_000}


def free_port():
    with socket.socket() as s:
        s.bind(('127.0.0.1', 0))
        return s.getsockname()[1]


class Service(unittest.TestCase):
    environment = {}

    def setUp(self):
        self.port = free_port()
        environment = {**os.environ, 'PDF_SIDECAR_PORT': str(self.port), **self.environment}
        self.process = subprocess.Popen(
            [sys.executable, SERVER], env=environment, stderr=subprocess.PIPE, text=True)
        self.log = []
        threading.Thread(target=lambda: self.log.extend(self.process.stderr), daemon=True).start()
        self.addCleanup(self.stop)
        for _ in range(200):
            try:
                self.get('/healthz')
                return
            except OSError:
                time.sleep(0.05)
        self.fail('the service does not start')

    def stop(self):
        self.process.terminate()
        self.process.wait()
        self.process.stderr.close()

    def get(self, path):
        connection = HTTPConnection('127.0.0.1', self.port, timeout=5)
        self.addCleanup(connection.close)
        connection.request('GET', path)
        return connection.getresponse()

    def send(self, request, limit=60, timeout=60):
        """Sends a document and returns the open connection."""
        connection = HTTPConnection('127.0.0.1', self.port, timeout=timeout)
        self.addCleanup(connection.close)
        connection.request('POST', '/render', json.dumps(request), {'X-Time-Limit': str(limit)})
        return connection

    def render(self, request, **options):
        response = self.send(request, **options).getresponse()
        return response.status, json.loads(response.read())

    def assert_works(self, within):
        started = time.monotonic()
        status, answer = self.render(SMALL)
        self.assertEqual(status, 200)
        self.assertTrue(base64.b64decode(answer['pdf']).startswith(b'%PDF-'), answer)
        self.assertLess(time.monotonic() - started, within)


class Limits(Service):
    def test_endless_documents_are_ended_at_the_limit(self):
        self.assert_works(within=5)
        connections = [self.send(ENDLESS, limit=1) for _ in range(3)]
        self.assert_works(within=8)
        for connection in connections:
            answer = json.loads(connection.getresponse().read())
            self.assertIsNone(answer['pdf'])
            self.assertEqual(answer['messages'][0]['message'], 'PDF layout timed out')

    def test_nobody_waits_for_documents_that_were_given_up(self):
        self.assert_works(within=5)
        # Three of them are being laid out and two wait when everybody leaves.
        connections = [self.send(document) for document in [ENDLESS] * 3 + [SMALL] * 2]
        time.sleep(1)
        for connection in connections:
            connection.close()
        self.assert_works(within=5)


class SlowClients(unittest.TestCase):
    def test_a_body_that_never_comes_keeps_nobody_waiting(self):
        self.assertTrue(server.Handler.timeout)
        with mock.patch.object(server.Handler, 'timeout', 0.5):
            service = server.Server(('127.0.0.1', 0), server.Handler)
            self.addCleanup(service.server_close)
            self.addCleanup(service.shutdown)
            threading.Thread(target=service.serve_forever, daemon=True).start()
            for _ in range(server.WORKERS):
                unfinished = socket.create_connection(service.server_address)
                self.addCleanup(unfinished.close)
                unfinished.sendall(b'POST /render HTTP/1.1\r\nContent-Length: 100\r\n\r\n{')
            time.sleep(0.2)
            connection = HTTPConnection(*service.server_address, timeout=10)
            self.addCleanup(connection.close)
            connection.request('POST', '/render', json.dumps(SMALL))
            self.assertEqual(connection.getresponse().status, 200)


class Answers(Service):
    environment = {'PDF_SIDECAR_MAX_REQUEST_MB': '1'}

    def test_a_request_that_is_too_large_gets_its_reason(self):
        self.assertEqual(self.get('/healthz').getheader('X-Max-Request-Bytes'), str(1 << 20))
        status, answer = self.render({'html': 'x' * (40 << 20)})
        self.assertEqual(status, 413)
        self.assertIn('1 MB', answer['error'])

    def test_faults_are_told_to_the_log_only(self):
        # Nothing can be encrypted with this password: it is no Unicode text.
        status, answer = self.render({**SMALL, 'password': '\ud800'})
        self.assertEqual(status, 200)
        self.assertIsNone(answer['pdf'])
        details = answer['messages'][0]['details']
        self.assertIn('administrator', details)
        self.assertNotIn('Error', details)
        reference = details.split('reference ')[1].rstrip('.')
        self.assertTrue(any(reference in line for line in self.log), self.log)


if __name__ == '__main__':
    unittest.main()
