#!/usr/bin/env python3
"""Offline synthetic controls. No sockets, product binaries or relay binaries."""
import copy
import hashlib
import importlib.util
import json
from pathlib import Path
import sys
import tempfile
import unittest
from unittest.mock import patch

ROOT = Path(__file__).resolve().parent
from importlib.machinery import SourceFileLoader
spec = importlib.util.spec_from_loader('publication', SourceFileLoader('publication', str(ROOT / 'check-publish')))
p = importlib.util.module_from_spec(spec); spec.loader.exec_module(p)
URL = 'ws://127.0.0.1:7777/'

class Controls(unittest.TestCase):
    def test_embedded_and_http_helper_commands(self):
        cli = sys.executable
        digest = hashlib.sha256(Path(cli).read_bytes()).hexdigest()
        for case, command in (('accept', [cli, 'serve']), ('handshake-reject', [str(ROOT / 'http-reject.py')])):
            out = self.temporary() / 'out'
            argv = ['check-publish', '--cli', cli, '--cli-sha256', digest,
                    '--embedded', '--case', case, '--out', str(out)]
            with self.subTest(case=case), patch.object(sys, 'argv', argv), \
                 patch.object(p.subprocess, 'Popen', side_effect=OSError('mock launch')) as spawn, \
                 patch('builtins.print'):
                self.assertEqual(p.main(), 1)
                spawn.assert_called_once()
                self.assertEqual(spawn.call_args.args[0], command + ['--scenario', str(out / case / '0/scenario.json')])
                inputs = json.loads((out / 'inputs.json').read_text())
                self.assertTrue(inputs['embedded'])
                self.assertEqual((inputs['relay'], inputs['relay_sha256']), (cli, digest))

    def test_partial_thread_start(self):
        spec = importlib.util.spec_from_loader('relay_controls', SourceFileLoader('relay_controls', str(ROOT / 'test-check-relay.py')))
        controls = importlib.util.module_from_spec(spec); spec.loader.exec_module(controls)
        for fail in (1, 2, 3):
            with self.subTest(fail=fail):
                def invoke(directory):
                    with self.assertRaisesRegex(RuntimeError, 'inert start failure'):
                        p.process(['/inert/cli'], b'', directory)
                controls.setup_probe(self, p.s, invoke, fail)

    def row(self, outcome='accepted', message=''):
        return dict(type='publish', relay=URL, id=p.EVENT['id'], outcome=outcome, message=message)

    def check(self, rows, case='accept', code=0, urls=None):
        raw = b''.join((json.dumps(r, ensure_ascii=True) + '\n').encode() for r in rows)
        p.check_cli(raw, b'', code, case, urls or [URL])

    def transcript(self):
        return [dict(type='ready', url=URL, seq=1),
                dict(type='publish', connection=1, publication=1, seq=2),
                dict(type='OK', connection=1, publication=1, accepted=True, seq=3),
                dict(type='disconnect', connection=1, requests=0, events=0, eose=0,
                     publishes=1, acks=1, reason='peer', seq=4),
                dict(type='shutdown', requests=0, events=0, eose=0, connections=1,
                     publishes=1, acks=1, ok=True, seq=5)]

    def test_positive_outcomes(self):
        self.check([self.row()])
        self.check([self.row('rejected', p.REASON)], 'reject', 1)
        for case in ('silence', 'disconnect'): self.check([self.row('unknown', None)], case, 1)
        self.check([], 'empty', 2)
        p.check_transcript(self.transcript(), 'accept', URL)
        zero = [dict(type='ready', url=URL, seq=1), dict(type='shutdown', requests=0,
                events=0, eose=0, connections=0, publishes=0, acks=0, ok=True, seq=2)]
        p.check_transcript(zero, 'empty', URL)

    def test_false_outcomes(self):
        variants = [[], [self.row(), self.row()], [self.row('unknown', None)],
                    [self.row('unsent', None)], [self.row('rejected', '')]]
        for rows in variants:
            with self.subTest(rows=rows), self.assertRaises(AssertionError): self.check(rows)
        for key, value in [('id', '0'*64), ('relay', URL+'wrong'), ('message', None), ('type', 'event')]:
            row = self.row(); row[key] = value
            with self.subTest(key=key), self.assertRaises(AssertionError): self.check([row])
        with self.assertRaises(AssertionError): self.check([self.row()], code=1)
        with self.assertRaises(AssertionError): self.check([self.row('rejected', 'changed')], 'reject', 1)
        with self.assertRaises(AssertionError): self.check([self.row()], 'empty', 2)

    def test_mixed_order_and_reason(self):
        urls = [URL, 'ws://127.0.0.1:7778/', 'ws://127.0.0.1:7779/', 'ws://127.0.0.1:7780/']
        rows = [self.row('unknown', None), self.row(), self.row('rejected', p.REASON), self.row('unknown', None)]
        for row, url in zip(rows, urls): row['relay'] = url
        self.check(rows, 'mixed', 1, urls)
        rows[0], rows[1] = rows[1], rows[0]
        with self.assertRaises(AssertionError): self.check(rows, 'mixed', 1, urls)

    def test_retries_and_counts(self):
        for key, value in [('connections', 2), ('publishes', 2), ('acks', 2), ('ok', False), ('requests', 1)]:
            rows = self.transcript(); rows[-1][key] = value
            with self.subTest(key=key), self.assertRaises(AssertionError): p.check_transcript(rows, 'accept', URL)
        rows = self.transcript(); rows.insert(2, copy.deepcopy(rows[1]))
        for i, row in enumerate(rows, 1): row['seq'] = i
        with self.assertRaises(AssertionError): p.check_transcript(rows, 'accept', URL)
        with self.assertRaises(AssertionError): p.check_transcript(self.transcript(), 'empty', URL)

    def test_controls_and_json(self):
        for raw in (b'\x1b[31m', b'\x7f', '\u0085'.encode()):
            with self.assertRaises(AssertionError): p.safe(raw, True)
        with self.assertRaises(AssertionError): p.s.load_lines(b'{"type":1,"type":2}\n')
        with self.assertRaises(AssertionError): p.s.load_lines(b'[]\n')
        with self.assertRaises(AssertionError): p.s.ready_url(dict(type='ready', seq=1, url='ws://example.com/'))

    def test_publication_inputs_and_anchor(self):
        data = (ROOT / 'publish.pinned.json').read_bytes()
        self.assertEqual(hashlib.sha256(data).hexdigest(), p.FIXTURE_HASH)
        self.assertEqual(data, (ROOT.parent / 'fixtures/publish.pinned.json').read_bytes())
        scenario = json.loads(data)
        self.assertEqual(scenario['mode'], 'publication')
        self.assertNotIn('version', scenario)
        self.assertEqual(scenario['fixtures'], [p.EVENT])
        raw = p.payload('boundary')
        self.assertEqual(len(raw), 65536)
        self.assertEqual(json.loads(raw), p.EVENT)
        self.assertEqual(p.payload('oversize'), raw + b' ')
        self.assertEqual(len(p.payload('oversize')), 65537)
        self.check([self.row()], 'boundary', 0)
        p.check_transcript(self.transcript(), 'boundary', URL)
        for case in ('escaped-duplicate', 'unknown-field', 'invalid-utf8', 'oversize'):
            self.check([], case, 2)
            with self.assertRaises(AssertionError): self.check([self.row()], case, 2)
            with self.assertRaises(AssertionError): p.check_transcript(self.transcript(), case, URL)
        with self.assertRaises(AssertionError): p.s.load_lines(p.payload('escaped-duplicate'))
        self.assertIn('extension', json.loads(p.payload('unknown-field')))
        with self.assertRaises(UnicodeDecodeError): p.payload('invalid-utf8').decode('utf-8')

    def test_http_unsent_evidence(self):
        header = b'GET / HTTP/1.1\r\nHost: 127.0.0.1:7777\r\nUpgrade: websocket\r\nConnection: Upgrade\r\n\r\n'
        response = b'HTTP/1.1 403 Forbidden\r\nContent-Length: 0\r\nConnection: close\r\n\r\n'
        rows = [dict(type='ready', url=URL, seq=1), dict(type='http-rejected', seq=2,
                connection=1, received_hex=header.hex(), response_hex=response.hex(), eof=True),
                dict(type='shutdown', seq=3, connections=1, ok=True)]
        p.check_http(rows, URL)
        self.check([self.row('unsent', None)], 'handshake-reject', 1)
        for outcome in ('unknown', 'accepted', 'rejected'):
            with self.assertRaises(AssertionError): self.check([self.row(outcome, None)], 'handshake-reject', 1)
        for broken in ([], rows[:1], rows[:2], rows + [rows[1]]):
            with self.assertRaises(AssertionError): p.check_http(broken, URL)
        for key, value in [('eof', False), ('received_hex', (header + b'EVENT').hex()),
                           ('received_hex', ''), ('response_hex', ''),
                           ('response_hex', b'HTTP/1.1 101 Switching Protocols\r\n\r\n'.hex()),
                           ('connection', 2)]:
            bad = copy.deepcopy(rows); bad[1][key] = value
            with self.subTest(key=key), self.assertRaises(AssertionError): p.check_http(bad, URL)
        for key in list(rows[1]):
            bad = copy.deepcopy(rows); del bad[1][key]
            with self.subTest(missing=key), self.assertRaises(AssertionError): p.check_http(bad, URL)
        for key, value in [('connections', 2), ('ok', False)]:
            bad = copy.deepcopy(rows); bad[-1][key] = value
            with self.assertRaises(AssertionError): p.check_http(bad, URL)

    def test_wire_boundaries(self):
        self.assertEqual(len(p.CASES), 21)
        for size in (65536, 65537):
            event, obj, wire = p.boundary.checked(size)
            self.assertEqual(p.payload(f'wire-{size}'), obj)
            self.assertEqual(len(obj), size - 10)
            self.assertEqual(len(wire), size)
            self.assertEqual(event, p.event_for(f'wire-{size}'))
            for bad_obj, bad_wire in ((obj + b' ', wire), (obj, wire + b' '),
                                      (obj[:-1] + b' ', wire),
                                      (obj, wire[:-1] + b' ')):
                with self.assertRaises(AssertionError): p.boundary.verify(size, bad_obj, bad_wire)
            changed = bytearray(obj); changed[obj.index(b'xxx')] = ord('y')
            with self.assertRaises(AssertionError):
                p.boundary.verify(size, bytes(changed), b'["EVENT",' + bytes(changed) + b']')
        row = self.row(); row['id'] = p.event_for('wire-65536')['id']
        self.check([row], 'wire-65536', 0)
        p.check_transcript(self.transcript(), 'wire-65536', URL)
        with self.assertRaises(AssertionError): self.check([self.row()], 'wire-65536', 0)
        with self.assertRaises(AssertionError): self.check([], 'wire-65536', 2)
        self.check([], 'wire-65537', 2)
        with self.assertRaises(AssertionError): self.check([row], 'wire-65537', 2)
        with self.assertRaises(AssertionError): self.check([], 'wire-65537', 1)
        with self.assertRaises(AssertionError): p.check_transcript(self.transcript(), 'wire-65537', URL)
        zero = [dict(type='ready', url=URL, seq=1), dict(type='shutdown', requests=0,
                events=0, eose=0, connections=0, publishes=0, acks=0, ok=True, seq=2)]
        p.check_transcript(zero, 'wire-65537', URL)
        with self.assertRaises(AssertionError): p.check_transcript([], 'wire-65537', URL)

    def temporary(self):
        cache = Path.home() / '.cache/tmp'
        cache.mkdir(parents=True, exist_ok=True)
        temp = tempfile.TemporaryDirectory(prefix='publish-control-', dir=cache)
        self.addCleanup(temp.cleanup)
        return Path(temp.name)

    def test_delivery_failures(self):
        class Pipe:
            def __init__(self, failure): self.failure = failure
            def write(self, data):
                if self.failure == 'write': raise BrokenPipeError('write fault')
                if self.failure == 'short': return 0
                return min(3, len(data))
            def flush(self):
                if self.failure == 'flush': raise BrokenPipeError('flush fault')
            def close(self):
                if self.failure in ('write', 'close'): raise BrokenPipeError('close fault')
        for failure in ('write', 'short', 'flush', 'close'):
            delivery, errors = {}, []
            p.deliver(Pipe(failure), b'abcdef', delivery, errors)
            self.assertFalse(delivery['complete']); self.assertTrue(errors)
            if failure == 'write': self.assertEqual(len(errors), 2)
        delivery, errors = {}, []
        p.deliver(Pipe(None), b'abcdef', delivery, errors)
        self.assertTrue(delivery['complete']); self.assertEqual(delivery['written_bytes'], 6)
        self.assertEqual(errors, [])

    def test_early_stdin_close(self):
        import threading
        failures = []
        original = threading.excepthook
        threading.excepthook = failures.append
        self.addCleanup(setattr, threading, 'excepthook', original)
        # Larger than usual pipe capacity; child consumes zero bytes, exits 2.
        for case in ('oversize', 'wire-65537'):
            directory = self.temporary()
            data = p.payload(case) + b' ' * (4 * 1024 * 1024)
            with self.assertRaisesRegex(AssertionError, 'stdin delivery'):
                p.process([sys.executable, '-c', 'import os;os.close(0);os._exit(2)'], data, directory)
            status = json.loads((directory / 'cli.status.json').read_bytes())
            self.assertTrue(status['reaped']); self.assertTrue(status['drains_done'])
            self.assertFalse(status['stdin_delivery']['complete'])
            self.assertTrue(status['drain_errors'])
            print('early-close ' + case + ' ' + json.dumps(status, sort_keys=True))
        self.assertEqual(failures, [])

    def test_full_stdin_exit2(self):
        directory = self.temporary()
        code = 'import sys; data=sys.stdin.buffer.read(); sys.exit(2 if len(data)==65537 else 3)'
        raw, err, status = p.process([sys.executable, '-c', code], p.payload('oversize'), directory)
        self.assertEqual((raw, err, status), (b'', b'', 2))
        p.check_cli(raw, err, status, 'oversize', [URL])
        report = json.loads((directory / 'cli.status.json').read_bytes())
        self.assertTrue(report['stdin_delivery']['complete'])
        self.assertEqual(report['stdin_delivery']['written_bytes'], 65537)
        self.assertTrue(report['drains_done']); self.assertEqual(report['drain_errors'], [])
        print('full-read ' + json.dumps(report, sort_keys=True))

    def test_synthetic_process(self):
        directory = self.temporary()
        code = 'import sys; data=sys.stdin.buffer.read(); print(len(data)); sys.stderr.write("diagnostic\\n")'
        raw, err, status = p.process([sys.executable, '-c', code], b'fixture', directory)
        self.assertEqual((raw, err, status), (b'7\n', b'diagnostic\n', 0))

if __name__ == '__main__': unittest.main(verbosity=2)
