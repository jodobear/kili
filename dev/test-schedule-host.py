#!/usr/bin/env python3
"""Real CLI/host process acceptance on owned loopback peers. No signer or keys."""
if not __debug__:
    raise SystemExit('acceptance requires Python assertions; refusing optimized execution')

import asyncio
import base64
import hashlib
import importlib.util
import json
import os
from pathlib import Path
import signal
import socket
import struct
import subprocess
import sys
import tempfile
import threading
import time
import unittest
ROOT = Path(__file__).resolve().parent.parent
spec = importlib.util.spec_from_file_location('schedule_host', ROOT / 'examples/schedule_host.py')
host = importlib.util.module_from_spec(spec)
spec.loader.exec_module(host)
EVENT = json.loads((ROOT / 'dev/publish.pinned.json').read_text())['fixtures'][0]
DRAFT = {k: EVENT[k] for k in ('pubkey', 'created_at', 'kind', 'tags', 'content')}
CLI = os.environ.get('CLI_UNDER_TEST')

def dump(path, value):
    path.write_text(json.dumps(value))
    path.chmod(0o600)

def worker():
    cli, job, policy, marker, behavior = sys.argv[2:]
    original_line = host.line

    async def observed_line(child, limit=host.LIMIT):
        row = await original_line(child, limit)
        if behavior == 'before-callback' and row.get('type') == 'sign-request' or (behavior == 'before-dispatch' and row.get('action') == 'show'):
            p = json.loads(Path(policy).read_text())
            p['allow'] = False
            dump(Path(policy), p)
        if row.get('action') == 'run' and behavior in ('terminal-io', 'terminal-timeout', 'terminal-invalid'):
            if behavior == 'terminal-invalid':
                return {'type': 'schedule', 'action': 'run'}
            error = {'terminal-io': OSError, 'terminal-timeout': TimeoutError}[behavior]
            raise error('injected post-dispatch evidence failure')
        return row
    host.line = observed_line

    async def signed(request):
        Path(marker).write_text(json.dumps(request))
        if behavior == 'revoke':
            p = json.loads(Path(policy).read_text())
            p['allow'] = False
            dump(Path(policy), p)
        if behavior == 'expire':
            p = json.loads(Path(policy).read_text())
            p['not_after'] = 0
            dump(Path(policy), p)
        if behavior == 'stall':
            await asyncio.sleep(60)
        return EVENT
    try:
        code, row = asyncio.run(host.execute(cli, job, policy, signed))
        print(json.dumps(row))
        return code
    except host.InspectionRequired:
        print('{"type":"host","error":"inspection-required"}')
        return 1
    except (host.Denied, OSError, ValueError, TypeError, KeyError, TimeoutError):
        print('{"type":"host","error":"denied"}')
        return 1

class Peer:

    def __init__(self, order, ack=True):
        self.order = order
        self.sock = socket.socket()
        self.sock.bind(('127.0.0.1', 0))
        self.sock.listen()
        self.sock.settimeout(0.1)
        self.url = 'ws://127.0.0.1:%d/' % self.sock.getsockname()[1]
        self.contacts = 0
        self.events = []
        self.errors = []
        self.stop = threading.Event()
        self.ack = ack
        self.thread = threading.Thread(target=self.serve)
        self.thread.start()

    def serve(self):
        try:
            while not self.stop.is_set():
                try:
                    conn, _ = self.sock.accept()
                except socket.timeout:
                    continue
                self.contacts += 1
                with conn:
                    conn.settimeout(6)
                    f = conn.makefile('rb')
                    headers = {}
                    assert f.readline().startswith(b'GET ')
                    while True:
                        raw = f.readline()
                        if raw == b'\r\n':
                            break
                        key, value = raw.decode().split(':', 1)
                        headers[key.lower()] = value.strip()
                    key = headers['sec-websocket-key'] + '258EAFA5-E914-47DA-95CA-C5AB0DC85B11'
                    accept = base64.b64encode(hashlib.sha1(key.encode()).digest())
                    conn.sendall(b'HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Accept: ' + accept + b'\r\n\r\n')
                    while True:
                        start = f.read(2)
                        if not start:
                            break
                        opcode = start[0] & 15
                        n = start[1] & 127
                        if n == 126:
                            n = struct.unpack('!H', f.read(2))[0]
                        if n == 127:
                            n = struct.unpack('!Q', f.read(8))[0]
                        assert start[1] & 128 and n <= 65536
                        mask = f.read(4)
                        data = f.read(n)
                        assert len(data) == n
                        data = bytes((b ^ mask[i % 4] for i, b in enumerate(data)))
                        if opcode == 8:
                            conn.sendall(b'\x88\x00')
                            break
                        if opcode == 1:
                            event = json.loads(data)
                            assert event == ['EVENT', EVENT]
                            self.events.append(event[1])
                            self.order.append(self.url)
                            if self.ack:
                                reply = json.dumps(['OK', EVENT['id'], True, 'host fixture']).encode()
                                conn.sendall(bytes([129, len(reply)]) + reply)
        except Exception as e:
            self.errors.append(repr(e))

    def close(self):
        self.stop.set()
        self.thread.join(7)
        self.sock.close()
        assert not self.thread.is_alive() and (not self.errors), self.errors

@unittest.skipUnless(CLI and sys.platform == 'linux', 'set trusted CLI_UNDER_TEST on Linux')
class Acceptance(unittest.TestCase):

    def setUp(self):
        self.temp = tempfile.TemporaryDirectory()
        self.root = Path(self.temp.name)
        self.root.chmod(0o700)
        self.order = []
        self.peers = []
        self.addCleanup(self.temp.cleanup)
        for _ in range(2):
            peer = Peer(self.order)
            self.peers.append(peer)
            self.addCleanup(peer.close)


    def create(self, mode):
        job = self.root / ('job-' + str(time.monotonic_ns()))
        args = [CLI, 'schedule', 'create', '--job', str(job), '--due', '0', '--expires', str(2 ** 64 - 1)]
        if mode == 'sign-later':
            args += ['--mode', mode]
        args += [p.url for p in self.peers]
        out = subprocess.run(args, input=json.dumps(DRAFT if mode == 'sign-later' else EVENT).encode(), capture_output=True, timeout=8)
        self.assertEqual(out.returncode, 0, out.stderr)
        policy = self.root / (job.name + '.policy')
        data = dict(version=1, allow=True, mode=mode, id=EVENT['id'], pubkey=EVENT['pubkey'], draft=DRAFT, due=0, expires=2 ** 64 - 1, relays=[p.url for p in self.peers], not_before=0, not_after=2 ** 64 - 1)
        dump(policy, data)
        return (job, policy, data)

    def launch(self, job, policy, behavior='ok'):
        marker = self.root / (job.name + '.callback')
        p = subprocess.Popen([sys.executable, '-B', __file__, '--worker', CLI, str(job), str(policy), str(marker), behavior], stdout=subprocess.PIPE, stderr=subprocess.PIPE, start_new_session=True)
        self.addCleanup(self.cleanup_worker, p)
        return p, marker

    def cleanup_worker(self, p):
        # Popen.kill polls under its wait lock; never signal an already reaped
        # worker or infer ownership of its former process group.
        if p.poll() is None:
            p.kill()
        p.communicate(timeout=8)

    def run_host(self, job, policy, behavior='ok'):
        p, marker = self.launch(job, policy, behavior)
        out, err = p.communicate(timeout=12)
        return (p.returncode, json.loads(out), marker)

    def test_allowed_and_restart_no_repeat(self):
        for index, mode in enumerate(('signed', 'sign-later'), 1):
            job, policy, _ = self.create(mode)
            code, row, marker = self.run_host(job, policy)
            self.assertEqual(code, 0, row)
            self.assertEqual([a['outcome'] for a in row['attempts']], ['accepted', 'accepted'])
            self.assertEqual(marker.exists(), mode == 'sign-later')
            self.assertEqual([p.contacts for p in self.peers], [index, index])
            self.assertEqual([len(p.events) for p in self.peers], [index, index])
            self.assertEqual(self.order, [p.url for p in self.peers] * index)
            self.assertEqual([a['relay'] for a in row['attempts']], [p.url for p in self.peers])
            before = (job / 'state.json').read_bytes()
            counts = [p.contacts for p in self.peers]
            code, row, _ = self.run_host(job, policy)
            self.assertEqual(code, 1)
            self.assertEqual(row, {'type': 'host', 'error': 'denied'})
            self.assertEqual((job / 'state.json').read_bytes(), before)
            self.assertEqual([p.contacts for p in self.peers], counts)

    def test_single_destination_both_modes(self):
        self.peers = self.peers[:1]
        for index, mode in enumerate(('signed', 'sign-later'), 1):
            job, policy, _ = self.create(mode)
            code, row, marker = self.run_host(job, policy)
            self.assertEqual(code, 0, row)
            self.assertEqual(marker.exists(), mode == 'sign-later')
            self.assertEqual(self.peers[0].contacts, index)
            self.assertEqual(len(self.peers[0].events), index)

    def test_default_deny_and_identity_order_windows(self):
        for mode in ('signed', 'sign-later'):
            for change in ('missing', 'malformed', 'deep', 'duplicate', 'revoked', 'expired', 'id', 'pubkey', 'draft', 'order'):
                job, policy, data = self.create(mode)
                before = (job / 'state.json').read_bytes()
                if change == 'missing':
                    policy.unlink()
                elif change == 'malformed':
                    policy.write_text('{}')
                elif change == 'deep':
                    policy.write_text('[' * 10001 + '0' + ']' * 10001)
                elif change == 'duplicate':
                    policy.write_text(json.dumps(data)[:-1] + ',"allow":true}')
                else:
                    if change == 'revoked':
                        data['allow'] = False
                    if change == 'expired':
                        data['not_after'] = 0
                    if change in ('id', 'pubkey'):
                        data[change] = '0' * 64
                    if change == 'draft':
                        data['draft'] = {**DRAFT, 'content': 'unapproved'}
                    if change == 'order':
                        data['relays'].reverse()
                    dump(policy, data)
                code, row, marker = self.run_host(job, policy)
                self.assertEqual((code, row), (1, {'type': 'host', 'error': 'denied'}), change)
                self.assertFalse(marker.exists(), change)
                self.assertEqual((job / 'state.json').read_bytes(), before)
            self.assertEqual([p.contacts for p in self.peers], [0, 0])

    def test_revocation_at_dispatch_and_callback_boundaries(self):
        for mode, behavior in [('signed', 'before-dispatch'), ('sign-later', 'before-dispatch'), ('sign-later', 'before-callback')]:
            job, policy, _ = self.create(mode)
            before = (job / 'state.json').read_bytes()
            code, row, marker = self.run_host(job, policy, behavior)
            self.assertEqual(code, 1)
            self.assertFalse(marker.exists())
            if behavior == 'before-dispatch':
                self.assertEqual(row, {'type': 'host', 'error': 'denied'})
                self.assertEqual((job / 'state.json').read_bytes(), before)
            else:
                self.assertEqual(row, {'type': 'host', 'error': 'inspection-required'})
                shown = subprocess.run([CLI, 'schedule', 'show', '--job', str(job)], capture_output=True, timeout=3)
                self.assertEqual(shown.returncode, 0, shown.stderr)
                self.assertEqual(json.loads(shown.stdout)['state'], 'consumed')
        self.assertEqual([p.contacts for p in self.peers], [0, 0])

    def test_reload_revocation_and_expiry_before_reply(self):
        for behavior in ('revoke', 'expire'):
            job, policy, data = self.create('sign-later')
            code, row, marker = self.run_host(job, policy, behavior)
            self.assertEqual(code, 1)
            self.assertTrue(marker.exists())
            before = (job / 'state.json').read_bytes()
            dump(policy, data)
            marker.unlink()
            code, row, marker = self.run_host(job, policy)
            self.assertEqual(code, 1)
            self.assertFalse(marker.exists())
            self.assertEqual((job / 'state.json').read_bytes(), before)
        self.assertEqual([p.contacts for p in self.peers], [0, 0])

    def test_crash_after_request_regrant_cannot_prompt_or_send(self):
        job, policy, data = self.create('sign-later')
        p, marker = self.launch(job, policy, 'stall')
        deadline = time.monotonic() + 8
        while not marker.exists() and time.monotonic() < deadline:
            time.sleep(0.01)
        self.assertTrue(marker.exists())
        p.kill()
        p.communicate(timeout=3)
        deadline = time.monotonic() + 7
        while True:
            shown = subprocess.run([CLI, 'schedule', 'show', '--job', str(job)], capture_output=True, timeout=3)
            if shown.returncode == 0:
                break
            self.assertLess(time.monotonic(), deadline)
            time.sleep(0.02)
        self.assertEqual(json.loads(shown.stdout)['state'], 'consumed')
        before = (job / 'state.json').read_bytes()
        dump(policy, data)
        marker.unlink()
        code, row, marker = self.run_host(job, policy)
        self.assertEqual(code, 1)
        self.assertFalse(marker.exists())
        self.assertEqual((job / 'state.json').read_bytes(), before)
        self.assertEqual([p.contacts for p in self.peers], [0, 0])

    def test_signed_host_crash_after_contact_cannot_resend(self):
        for peer in self.peers:
            peer.ack = False
        job, policy, data = self.create('signed')
        p, marker = self.launch(job, policy)
        deadline = time.monotonic() + 8
        while not self.peers[0].events and time.monotonic() < deadline:
            time.sleep(0.01)
        self.assertTrue(self.peers[0].events)
        p.kill()
        p.communicate(timeout=3)
        deadline = time.monotonic() + 10
        while True:
            shown = subprocess.run([CLI, 'schedule', 'show', '--job', str(job)], capture_output=True, timeout=3)
            if shown.returncode == 0:
                break
            self.assertLess(time.monotonic(), deadline)
            time.sleep(0.02)
        self.assertEqual(json.loads(shown.stdout)['state'], 'attempted')
        before = (job / 'state.json').read_bytes()
        counts = [peer.contacts for peer in self.peers]
        dump(policy, data)
        code, row, _ = self.run_host(job, policy)
        self.assertEqual(code, 1)
        self.assertEqual((job / 'state.json').read_bytes(), before)
        self.assertEqual([peer.contacts for peer in self.peers], counts)
        self.assertFalse(marker.exists())

    def test_post_dispatch_failure_requires_inspection_without_retry(self):
        count = 0
        for mode in ('signed', 'sign-later'):
            for behavior in ('terminal-io', 'terminal-timeout', 'terminal-invalid'):
                job, policy, _ = self.create(mode)
                code, row, marker = self.run_host(job, policy, behavior)
                count += 1
                self.assertEqual((code, row), (1, {'type': 'host', 'error': 'inspection-required'}))
                self.assertEqual([p.contacts for p in self.peers], [count, count])
                self.assertEqual([len(p.events) for p in self.peers], [count, count])
                before = (job / 'state.json').read_bytes()
                code, row, _ = self.run_host(job, policy)
                self.assertEqual(code, 1)
                self.assertEqual((job / 'state.json').read_bytes(), before)
                self.assertEqual([p.contacts for p in self.peers], [count, count])

    def test_optimized_runner_refuses_startup(self):
        out = subprocess.run([sys.executable, '-O', __file__], capture_output=True, timeout=3)
        self.assertNotEqual(out.returncode, 0)
        self.assertIn(b'refusing optimized execution', out.stderr)

    def test_mixed_result_preserves_accepted_and_unknown(self):
        self.peers[1].ack = False
        for index, mode in enumerate(('signed', 'sign-later'), 1):
            job, policy, _ = self.create(mode)
            code, row, _ = self.run_host(job, policy)
            self.assertEqual(code, 1)
            self.assertEqual([a['outcome'] for a in row['attempts']], ['accepted', 'unknown'])
            self.assertEqual(row['attempts'][0]['message'], 'host fixture')
            self.assertIsNone(row['attempts'][1]['message'])
            self.assertEqual([p.contacts for p in self.peers], [index, index])

    def test_silent_signed_attempt_cannot_resend_on_regrant(self):
        for p in self.peers:
            p.ack = False
        job, policy, data = self.create('signed')
        code, row, _ = self.run_host(job, policy)
        self.assertEqual(code, 1)
        self.assertEqual([a['outcome'] for a in row['attempts']], ['unknown', 'unknown'])
        before = (job / 'state.json').read_bytes()
        dump(policy, data)
        code, row, _ = self.run_host(job, policy)
        self.assertEqual(code, 1)
        self.assertEqual((job / 'state.json').read_bytes(), before)
        self.assertEqual([p.contacts for p in self.peers], [1, 1])
if __name__ == '__main__':
    if sys.argv[1:2] == ['--worker']:
        raise SystemExit(worker())
    if not CLI:
        raise SystemExit('CLI_UNDER_TEST must name a trusted freshly built CLI')
    subprocess.run([sys.executable, '-B', str(ROOT / 'dev/test-schedule-cleanup.py')],
                   check=True, timeout=10)
    for flags in (['-B'], ['-O', '-B']):
        subprocess.run([sys.executable, *flags, str(ROOT / 'dev/test-host-launch.py')],
                       check=True, timeout=30)
        subprocess.run([sys.executable, *flags, str(ROOT / 'dev/test-host-retirement.py')],
                       check=True, timeout=15)
        subprocess.run([sys.executable, *flags, str(ROOT / 'dev/test-external-signer.py')],
                       check=True, timeout=15)
    subprocess.run([sys.executable, '-B', str(ROOT / 'dev/test-unicode-signing.py')],
                   check=True, timeout=30)
    unittest.main()
