#!/usr/bin/env python3
"""Offline synthetic controls only. Never starts either product binary."""
import copy
import importlib.util
from importlib.machinery import SourceFileLoader
from types import SimpleNamespace
import json
from pathlib import Path
import tempfile
import sys
import hashlib
import unittest
from unittest.mock import patch

spec = importlib.util.spec_from_loader('joint', SourceFileLoader('joint', str(Path(__file__).with_name('check-relay'))))
j = importlib.util.module_from_spec(spec)
spec.loader.exec_module(j)
FIXTURE = {'id': '9ccafd06b3a7a935ef61dcfdde36de009d083536b3bf296aa149676243493014',
 'pubkey': '385c3a6ec0b9d57a4330dbd6284989be5bd00e41c535f9ca39b6ae7c521b81cd',
 'created_at': 1700000000,
 'kind': 1,
 'tags': [['e',
           'c8acc12a232ea6caedfaaf0c52148635de6ffd312c3f432c6eca11720c102e54',
           '',
           'root'],
          ['client-x', 'value', '', 'extra'],
          ['x'],
          ['t', 'dup'],
          ['t', 'dup'],
          ['p', '']],
 'content': 'héllo "nostr"\n🌰\t\\ done',
 'sig': 'd193fe86340926b0f27cdd4c48e8799874f1dbb43b906438d17d046b9b6dcc59f3a07dafa0216ea71ca1f55f6a1d4fd56d93755b804a8e6683561bab10aafcc0'}


def transcript(script, close=False, usage=False):
    rows = [{'type': 'ready', 'url': 'ws://127.0.0.1:32123', 'seq': 1}]
    ev = eo = 0
    if not usage:
        rows.append(dict(type='REQ', connection=1, request=1, filters=1, events=0, eose=0))
        for a in script:
            if a['type'] == 'disconnect':
                continue
            ev += a['type'] == 'event'
            eo += a['type'] == 'eose'
            rows.append(dict(type='EVENT' if a['type'] == 'event' else 'EOSE',
                             connection=1, request=1, events=ev, eose=eo))
        if close:
            rows.append(dict(type='CLOSE', connection=1, request=1, events=ev, eose=eo))
        rows.append(dict(type='disconnect', connection=1, requests=1, events=ev, eose=eo,
                         reason='script' if script and script[-1]['type'] == 'disconnect' else 'peer'))
    rows.append(dict(type='shutdown', requests=0 if usage else 1, events=ev, eose=eo,
                     connections=0 if usage else 1, ok=True))
    for i, row in enumerate(rows, 1):
        row['seq'] = i
    return rows


def cli_rows(scripts, urls):
    sources = sorted(u for s, u in zip(scripts, urls) if any(a['type'] == 'event' for a in s))
    rows = [dict(type='event', event=copy.deepcopy(FIXTURE), sources=sources)] if sources else []
    for s, u in zip(scripts, urls):
        end = 'timeout' if not s else ('failure' if s[-1]['type'] == 'disconnect' else 'eose')
        rows.append(dict(type='relay', relay=u, end=end, error=None if end == 'eose' else 'synthetic diagnostic',
                         clean=end == 'eose', coverage='unknown', retention_uncertain=False,
                         accepted=sum(a['type'] == 'event' for a in s), **dict.fromkeys(j.COUNTS, 0)))
    return rows


def setup_probe(test, owner, invoke, fail):
    """No native threads, children, signals or sockets in setup fault probes."""
    import io
    threads, joins = [], []
    class Child:
        pid = 10423
        returncode = None
        def __init__(self):
            self.stdin, self.stdout, self.stderr = io.BytesIO(), io.BytesIO(), io.BytesIO()
            self.waits = 0
        def poll(self): return self.returncode
        def wait(self, timeout):
            self.waits += 1
            self.returncode = 0
            return 0
    child = Child()
    class Thread:
        ident = None
        def __init__(self, **kwargs):
            self.started = False
            threads.append(self)
        def start(self):
            if len(threads) == fail: raise RuntimeError('inert start failure')
            self.started = True
        def join(self, timeout):
            test.assertTrue(self.started, 'joined unstarted thread')
            test.assertEqual(timeout, 2)
            joins.append(self)
        def is_alive(self): return False
    def signal(pid, sig):
        test.assertIsNone(child.poll(), 'signal after reap')
    with tempfile.TemporaryDirectory(dir=owner.TEMP) as temp, \
         patch.object(owner.subprocess, 'Popen', return_value=child) as spawn, \
         patch.object(owner.threading, 'Thread', Thread), \
         patch.object(owner.os, 'killpg', side_effect=signal), \
         patch.object(owner.socket, 'socket', side_effect=AssertionError('socket forbidden')):
        directory = Path(temp)
        invoke(directory)
        spawn.assert_called_once()
        test.assertGreater(child.waits, 0)
        test.assertIsNotNone(child.poll())
        test.assertEqual(len(joins), fail - 1)
        test.assertTrue(all(stream.closed for stream in (child.stdin, child.stdout, child.stderr)))
        reports = list(directory.rglob('*status.json')) + list(directory.rglob('setup-failure.json'))
        test.assertTrue(reports, 'missing cleanup evidence')
        test.assertTrue(any('inert start failure' in path.read_text() for path in reports))


class Controls(unittest.TestCase):
    def test_relay_command_and_pin(self):
        with tempfile.TemporaryDirectory(dir=j.TEMP) as temp:
            root = Path(temp)
            cli = self.fake_relay(root)
            relay = Path(sys.executable)
            scenario = root / 'read.json'
            j.dump(scenario, {'fixtures': [FIXTURE]})
            cli_hash = hashlib.sha256(cli.read_bytes()).hexdigest()
            relay_hash = hashlib.sha256(relay.read_bytes()).hexdigest()
            fixture_hash = hashlib.sha256(scenario.read_bytes()).hexdigest()
            for mode, options, command, digest in (
                ('embedded', ['--embedded'], [str(cli), 'serve'], cli_hash),
                ('external', ['--relay', str(relay), '--relay-sha256', relay_hash], [str(relay)], relay_hash),
            ):
                out = root / mode
                argv = ['check-relay', '--cli', str(cli), '--cli-sha256', cli_hash,
                        '--scenario', str(scenario), '--case', 'empty', '--out', str(out), *options]
                with self.subTest(mode=mode), patch.object(sys, 'argv', argv), \
                     patch.object(j, 'FIXTURE_HASH', fixture_hash), \
                     patch.object(j.subprocess, 'Popen', side_effect=OSError('mock launch')) as spawn, \
                     patch('builtins.print'):
                    self.assertEqual(j.main(), 1)
                    spawn.assert_called_once()
                    self.assertEqual(spawn.call_args.args[0], command + ['--scenario', str(out / 'empty/0/scenario.json')])
                    inputs = json.loads((out / 'inputs.json').read_text())
                    self.assertEqual((inputs['relay'], inputs['relay_sha256']), (command[0], digest))
                    self.assertEqual(inputs['embedded'], mode == 'embedded')

    def test_incomplete_or_mixed_relay_options(self):
        for options in ([], ['--relay', 'path'], ['--embedded', '--relay', 'path'],
                        ['--embedded', '--relay-sha256', 'digest']):
            argv = ['check-relay', '--cli', 'cli', '--cli-sha256', 'digest',
                    '--scenario', 'scenario', '--out', 'out', *options]
            with self.subTest(options=options), patch.object(sys, 'argv', argv), \
                 patch.object(sys, 'stderr'), patch.object(j.subprocess, 'Popen') as spawn:
                with self.assertRaises(SystemExit) as error:
                    j.main()
                self.assertEqual(error.exception.code, 2)
                spawn.assert_not_called()

    def test_interrupted_started_thread_with_ident(self):
        from unittest.mock import Mock
        thread = Mock(ident=17)
        thread.start.side_effect = KeyboardInterrupt
        started = []
        with patch.object(j.subprocess, 'Popen', side_effect=AssertionError('child forbidden')), \
             patch.object(j.os, 'killpg', side_effect=AssertionError('signal forbidden')), \
             patch.object(j.socket, 'socket', side_effect=AssertionError('socket forbidden')), \
             patch.object(j.threading.Thread, 'start', side_effect=AssertionError('native thread forbidden')):
            with self.assertRaises(KeyboardInterrupt):
                j.start_child_thread(thread, started)
        self.assertEqual(started, [thread])

    def test_cleanup_continues_after_independent_errors(self):
        from unittest.mock import Mock
        proc = Mock()
        proc.stdin = Mock(closed=False)
        proc.stdout = Mock(closed=False)
        proc.stderr = Mock(closed=False)
        proc.stdin.close.side_effect = OSError('close failed')
        thread = Mock()
        thread.join.side_effect = RuntimeError('join failed')
        errors = []
        with patch.object(j, 'kill_reap', side_effect=RuntimeError('retire failed')), \
             patch.object(j.subprocess, 'Popen', side_effect=AssertionError('child forbidden')), \
             patch.object(j.os, 'killpg', side_effect=AssertionError('signal forbidden')), \
             patch.object(j.socket, 'socket', side_effect=AssertionError('socket forbidden')), \
             patch.object(j.threading.Thread, 'start', side_effect=AssertionError('native thread forbidden')):
            j.cleanup_child(proc, [thread], errors)
        thread.join.assert_called_once_with(timeout=2)
        proc.stdin.close.assert_called_once()
        proc.stdout.close.assert_called_once()
        proc.stderr.close.assert_called_once()
        self.assertEqual(len(errors), 3)
        for prefix, message in [('retire:', 'retire failed'), ('join:', 'join failed'), ('stdin close:', 'close failed')]:
            self.assertTrue(any(error.startswith(prefix) and message in error for error in errors))

    def test_relay_partial_thread_start(self):
        for fail in (1, 2):
            with self.subTest(fail=fail):
                def invoke(directory):
                    with self.assertRaisesRegex(RuntimeError, 'inert start failure'):
                        j.Relay('/inert/relay', directory / 'scenario', directory)
                setup_probe(self, j, invoke, fail)

    def test_cli_partial_thread_start(self):
        class Relay:
            canonical = 'ws://127.0.0.1:32123/'
            url = canonical
            def __init__(self, *args, **kwargs): pass
            def ready(self): return self.url
            def stop(self): pass
        for fail in (1, 2):
            with self.subTest(fail=fail):
                def invoke(directory):
                    with patch.object(j, 'Relay', Relay):
                        result = j.run_case('ready-url', SimpleNamespace(cli='/inert/cli', relay='/inert/relay', embedded=False), FIXTURE, directory)
                    self.assertFalse(result['ok'])
                    self.assertIn('inert start failure', result['error'])
                setup_probe(self, j, invoke, fail)

    def test_no_signal_after_reap(self):
        from unittest.mock import Mock
        child = Mock()
        child.poll.return_value = 0
        with patch.object(j.os, 'killpg') as signal:
            j.kill_reap(child)
        signal.assert_not_called()
        child.wait.assert_not_called()

    def test_reap_before_escalation(self):
        from unittest.mock import Mock
        child = Mock(pid=10423)
        child.poll.side_effect = [None, 0]
        child.wait.side_effect = [j.subprocess.TimeoutExpired('inert', 1), 0]
        with patch.object(j.os, 'killpg') as signal:
            j.kill_reap(child)
        self.assertEqual(signal.call_count, 1)
        self.assertEqual(signal.call_args.args, (10423, j.signal.SIGTERM))

    def test_every_case_positive(self):
        for case in j.CASES:
            scripts = j.actions(case)
            urls = [f'ws://127.0.0.1:{33000-i}/' for i in range(len(scripts))]
            expected = j.EXPECTED[case]
            with self.subTest(case=case):
                j.check_cli(cli_rows(scripts, urls), expected, urls, FIXTURE, expected['exit'])
                for s in scripts:
                    j.check_relay(transcript(s), s, 'ws://127.0.0.1:32123')
                    if not s or s[-1]['type'] != 'disconnect':
                        j.check_relay(transcript(s, close=True), s, 'ws://127.0.0.1:32123')

    def test_cli_mutations_rejected(self):
        scripts = j.actions('cross-duplicate')
        expected = j.EXPECTED['cross-duplicate']
        urls = ['ws://127.0.0.1:33000/', 'ws://127.0.0.1:32000/']
        original = cli_rows(scripts, urls)
        mutations = [
            lambda r: r[0]['event'].__setitem__('content', 'changed'),
            lambda r: r[0]['event']['tags'].reverse(),
            lambda r: r[0]['sources'].reverse(),
            lambda r: r[0]['sources'].pop(),
            lambda r: r[1].__setitem__('coverage', 'complete'),
            lambda r: r[1].__setitem__('accepted', 1),
            lambda r: r[1].__setitem__('invalid', False),
            lambda r: r[1].__setitem__('clean', False),
            lambda r: r[1].__setitem__('end', 'timeout'),
            lambda r: r[1].pop('dropped'),
            lambda r: r[1].__setitem__('retention_uncertain', True),
            lambda r: r.reverse(),
            lambda r: r.pop(),
            lambda r: r.append(r[0]),
        ]
        for i, mutate in enumerate(mutations):
            with self.subTest(mutation=i):
                rows = copy.deepcopy(original)
                mutate(rows)
                with self.assertRaises(AssertionError):
                    j.check_cli(rows, expected, urls, FIXTURE, 0)
        with self.assertRaises(AssertionError):
            j.check_cli(original, expected, urls, FIXTURE, 1)

    def test_dirty_not_borrow_clean(self):
        scripts = j.actions('clean-silent')
        expected = j.EXPECTED['clean-silent']
        urls = ['ws://127.0.0.1:33000/', 'ws://127.0.0.1:32000/']
        rows = cli_rows(scripts, urls)
        rows[-1]['end'] = 'eose'
        rows[-1]['clean'] = True
        rows[-1]['error'] = None
        with self.assertRaises(AssertionError):
            j.check_cli(rows, expected, urls, FIXTURE, 1)

    def test_relay_mutations_rejected(self):
        script = j.actions('duplicate-1')[0]
        original = transcript(script, close=True)
        mutations = [
            lambda r: r[1].__setitem__('connection', 2),
            lambda r: r[1].__setitem__('request', 2),
            lambda r: r[1].__setitem__('filters', 2),
            lambda r: r[2].__setitem__('seq', 9),
            lambda r: r[3].__setitem__('events', 1),
            lambda r: r[-1].__setitem__('events', 1),
            lambda r: r[-1].__setitem__('ok', False),
            lambda r: r[-2].__setitem__('reason', 'error'),
            lambda r: r[-2].__setitem__('eose', False),
            lambda r: r.pop(3),
            lambda r: r.insert(2, dict(r[1])),
            lambda r: r.reverse(),
        ]
        for i, mutate in enumerate(mutations):
            with self.subTest(mutation=i):
                rows = copy.deepcopy(original)
                mutate(rows)
                with self.assertRaises(AssertionError):
                    j.check_relay(rows, script, 'ws://127.0.0.1:32123')

    def test_usage_no_contact(self):
        script = j.actions('ready-url')[0]
        j.check_relay(transcript(script, usage=True), script, 'ws://127.0.0.1:32123', usage=True)
        with self.assertRaises(AssertionError):
            j.check_relay(transcript(script), script, 'ws://127.0.0.1:32123', usage=True)

    def test_urls_exact_and_safe(self):
        for suffix in ('', '/'):
            url = 'ws://127.0.0.1:32123' + suffix
            same_url, canonical, port = j.ready_url(dict(type='ready', url=url, seq=1))
            self.assertEqual(same_url, url)
            self.assertEqual(canonical, 'ws://127.0.0.1:32123/')
            self.assertEqual(port, 32123)
        for url in ('ws://example.com:10/', 'ws://127.0.0.1:0/', 'ws://127.0.0.1:65536/',
                    'ws://127.0.0.1:123/x', 'ws://127.0.0.1:123/?x', 'ws://localhost:123/',
                    'ws://127.0.0.1:123/\n'):
            with self.subTest(url=url), self.assertRaises(AssertionError):
                j.ready_url(dict(type='ready', url=url, seq=1))

    def test_duplicate_keys_and_hash_rejection(self):
        with self.assertRaises(AssertionError):
            j.load_lines(b'{"seq":1,"seq":2}\n')
        with self.assertRaises(AssertionError):
            j.pinned_path(str(Path(__file__)), '0' * 64)


    def fake_relay(self, directory, stall=False):
        path = directory / 'fake-relay'
        path.write_text('#!' + sys.executable + '\n' + """
import json, socket, sys, signal
print(json.dumps(dict(type='ready', url='ws://127.0.0.1:32123', seq=1)), flush=True)
sys.stderr.write('x' * 131072)
sys.stderr.flush()
WAIT
print(json.dumps(dict(type='shutdown', requests=0, events=0, eose=0, connections=0, ok=True, seq=2)), flush=True)
""".replace('WAIT', 'signal.pause()' if stall else 'sys.stdin.readline()'))
        path.chmod(0o700)
        return path

    def test_synthetic_relay_stop_and_forced_reap(self):
        for stall in (False, True):
            with self.subTest(stall=stall), tempfile.TemporaryDirectory(dir=j.TEMP) as temp, patch.object(j.socket, 'socket') as socket_mock:
                socket_mock.return_value.__enter__.return_value.connect_ex.return_value = 111
                directory = Path(temp)
                binary = self.fake_relay(directory, stall)
                relay = j.Relay(binary, directory / 'unused.json', directory)
                relay.ready()
                if stall:
                    with self.assertRaisesRegex(AssertionError, 'stop deadline'):
                        relay.stop()
                else:
                    relay.stop()
                self.assertTrue(relay.status['reaped'])
                self.assertTrue(relay.status['drains_done'])
                self.assertEqual(relay.status['forced'], stall)
                self.assertEqual(len((directory / 'relay.stderr').read_bytes()), 131072)

    def test_synthetic_exact_url_repro(self):
        with tempfile.TemporaryDirectory(dir=j.TEMP) as temp:
            directory = Path(temp)
            relay = self.fake_relay(directory)
            cli = directory / 'fake-cli'
            cli.write_text('#!' + sys.executable + '\nimport sys\n'
                           'assert sys.argv[-1].startswith("ws://127.0.0.1:")\n'
                           'assert not sys.argv[-1].endswith("/")\n'
                           'sys.stderr.write("synthetic missing slash\\n")\n'
                           'sys.exit(2)\n')
            cli.chmod(0o700)
            args = SimpleNamespace(cli=cli, relay=relay, embedded=False)
            with patch.object(j.socket, 'socket') as mock_socket:
                mock_socket.return_value.__enter__.return_value.connect_ex.return_value = 111
                result = j.run_case('ready-url', args, FIXTURE, directory)
            self.assertTrue(result.get('ready_url_mismatch_reproduced'), result)
            self.assertFalse(result['ok'])
            self.assertEqual(result['cleanup_errors'], [])
            self.assertEqual((directory / 'ready-url/cli.stderr').read_bytes(), b'synthetic missing slash\n')
            status = json.loads((directory / 'ready-url/cli.status.json').read_bytes())
            ready = j.load_lines((directory / 'ready-url/0/relay.stdout').read_bytes())[0]
            self.assertEqual(status['argv'][-1], ready['url'])
            self.assertEqual(status['returncode'], 2)
            self.assertTrue(status['reaped'])

    def test_empty_and_wrong_terminals(self):
        urls = ['ws://127.0.0.1:33000/']
        expected = j.EXPECTED['empty']
        rows = [dict(type='relay', relay=urls[0], end='eose', error=None, clean=True,
                     coverage='unknown', retention_uncertain=False, accepted=0,
                     invalid=0, unmatched=0, undecodable=0, dropped=0, future_dated=0,
                     id_mismatch=0, id_mismatch_control=0)]
        self.assertEqual(j.check_cli(rows, expected, urls, FIXTURE, 0)['events'], 0)
        for bad in ([], [dict(rows[0], accepted=1)], [dict(rows[0], end='closed')]):
            with self.subTest(bad=bad), self.assertRaises(AssertionError):
                j.check_cli(bad, expected, urls, FIXTURE, 0)
        scripts = j.actions('interrupted')
        expected = j.EXPECTED['interrupted']
        rows = cli_rows(scripts, urls)
        j.check_cli(rows, expected, urls, FIXTURE, 1)
        for end in ('closed', 'timeout', 'eose'):
            with self.subTest(end=end), self.assertRaises(AssertionError):
                j.check_cli([rows[0], dict(rows[1], end=end)], expected, urls, FIXTURE, 1)
        with self.assertRaises(AssertionError):
            j.check_cli(rows[1:], expected, urls, FIXTURE, 1)

    def test_output_limit_and_cleanup(self):
        import io
        target = io.BytesIO()
        with self.assertRaisesRegex(AssertionError, 'output limit'):
            j.drain(io.BytesIO(b'x' * (j.OUTPUT_LIMIT + 1)), target)
        self.assertEqual(len(target.getvalue()), j.OUTPUT_LIMIT)
        with tempfile.TemporaryDirectory(dir=j.TEMP) as temp:
            directory = Path(temp)
            binary = self.fake_relay(directory)
            binary.write_text(binary.read_text().replace('131072', str(j.OUTPUT_LIMIT + 1)))
            relay = j.Relay(binary, directory / 'unused.json', directory)
            relay.ready()
            with self.assertRaisesRegex(AssertionError, 'pipes not drained'):
                relay.stop()
            self.assertTrue(relay.status['reaped'])
            self.assertTrue(relay.status['drains_done'])
            self.assertEqual((directory / 'relay.stderr').stat().st_size, j.OUTPUT_LIMIT)

    def test_cli_overflow_and_timeout_reap(self):
        for body, error in (("sys.stdout.write('x' * 1048577)", 'output capture'),
                            ('import signal; signal.pause()', 'deadline 8s')):
            with self.subTest(error=error), tempfile.TemporaryDirectory(dir=j.TEMP) as temp:
                directory = Path(temp)
                relay = self.fake_relay(directory)
                cli = directory / 'fake-cli'
                cli.write_text('#!' + sys.executable + '\nimport sys\n' + body + '\n')
                cli.chmod(0o700)
                args = SimpleNamespace(cli=cli, relay=relay, embedded=False)
                with patch.object(j.socket, 'socket') as mock_socket:
                    mock_socket.return_value.__enter__.return_value.connect_ex.return_value = 111
                    result = j.run_case('ready-url', args, FIXTURE, directory)
                self.assertFalse(result['ok'])
                self.assertIn(error, result['error'])
                self.assertEqual(result['cleanup_errors'], [])
                status = json.loads((directory / 'ready-url/cli.status.json').read_bytes())
                self.assertTrue(status['reaped'])
                self.assertTrue(status['drains_done'])
                self.assertLessEqual((directory / 'ready-url/cli.stdout').stat().st_size, j.OUTPUT_LIMIT)

    def test_changed_script_cannot_change_acceptance(self):
        script = j.actions('duplicate-1')
        script[0].pop(0)
        urls = ['ws://127.0.0.1:33000/']
        with self.assertRaises(AssertionError):
            j.check_cli(cli_rows(script, urls), j.EXPECTED['duplicate-1'], urls, FIXTURE, 0)

    def test_invalid_inputs_never_start_products(self):
        with tempfile.TemporaryDirectory(dir=j.TEMP) as temp:
            path = Path(temp) / 'input'
            path.write_bytes(b'wrong scenario')
            cli = self.fake_relay(Path(temp))
            relay = Path(sys.executable)
            digest = hashlib.sha256(cli.read_bytes()).hexdigest()
            external = ['--relay', str(relay), '--relay-sha256']
            for cli_hash, options, rejected in (
                (digest, [*external, hashlib.sha256(relay.read_bytes()).hexdigest()], path),
                (digest, ['--embedded'], path),
                ('0' * 64, ['--embedded'], cli),
                (digest, [*external, '0' * 64], relay),
            ):
                argv = ['check-relay', '--cli', str(cli), '--cli-sha256', cli_hash,
                        '--scenario', str(path), '--out', str(Path(temp) / 'out'), *options]
                with self.subTest(argv=argv), patch.object(sys, 'argv', argv), patch.object(j.subprocess, 'Popen') as popen:
                    with self.assertRaises(AssertionError) as error:
                        j.main()
                    self.assertEqual(str(error.exception), f'hash mismatch {rejected}')
                    popen.assert_not_called()


if __name__ == '__main__':
    unittest.main(verbosity=2)
