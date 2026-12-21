#!/usr/bin/env python3
"""Fixed public signatures, real CLI/peer publication, no signer keys."""
import asyncio
import importlib.util
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
from unittest.mock import patch

ROOT = Path(__file__).resolve().parents[1]
LIMIT = 131072


def load(name, path):
    spec = importlib.util.spec_from_file_location(name, path)
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


def compact(value):
    return json.dumps(value, ensure_ascii=False, separators=(',', ':')).encode()


def fixture(count):
    row = next(r for r in json.loads((ROOT / 'fixtures/unicode-signing.json').read_text()) if r['repeat'] == count)
    return dict(row['event'], content='é' * count)


if sys.argv[1:2] == ['--fixture-worker']:
    event = fixture(int(sys.argv[2]))
    raw = sys.stdin.buffer.read(LIMIT + 1)
    draft = {k: event[k] for k in ('pubkey', 'created_at', 'kind', 'tags', 'content')}
    if json.loads(raw) != draft or len(raw) > LIMIT:
        raise SystemExit('fixture draft mismatch')
    Path(sys.argv[3]).write_text(json.dumps(dict(bytes=len(raw), utf8=(raw == compact(draft) + b'\n'))))
    sys.stdout.buffer.write(compact(event) + b'\n')
    raise SystemExit(0)

host = load('host', ROOT / 'examples/schedule_host.py')
adapter = load('adapter', ROOT / 'examples/external_signer.py')
CLI = os.environ.get('CLI_UNDER_TEST')


async def delayed_signer_revocation(root, peers):
    """Delay signer supervisor creation after callback entry, before its G byte."""
    event = fixture(21800)
    draft = {k: event[k] for k in ('pubkey', 'created_at', 'kind', 'tags', 'content')}
    peers.EVENT = event
    peer = peers.Peer([])
    try:
        job, policy, marker = root / 'revoked-job', root / 'revoked.policy', root / 'signer-invoked'
        authority = dict(version=1, allow=True, mode='sign-later', id=event['id'],
            pubkey=event['pubkey'], draft=draft, due=0, expires=2**64-1,
            relays=[peer.url], not_before=0, not_after=2**64-1)
        created = subprocess.run([CLI, 'schedule', 'create', '--mode', 'sign-later',
            '--job', str(job), '--due', '0', '--expires', str(2**64-1), peer.url],
            input=compact(draft), capture_output=True, timeout=5)
        if created.returncode:
            raise AssertionError(created.stderr)
        policy.write_bytes(compact(authority))
        policy.chmod(0o600)
        signer = adapter.ExternalSigner([sys.executable, str(Path(__file__).resolve()),
            '--fixture-worker', '21800', str(marker)], env=dict(os.environ))
        entered, release = asyncio.Event(), asyncio.Event()
        original = asyncio.create_subprocess_exec
        owned, signed = [], []
        async def delayed(*args, **kwargs):
            child = await original(*args, **kwargs)
            if '--fixture-worker' in args:
                owned.append(child)
                entered.set()
                await release.wait()
            return child
        async def callback(request):
            result = await signer(request)
            signed.append(result)
            return result
        pending = None
        with patch.object(asyncio, 'create_subprocess_exec', delayed):
            pending = asyncio.create_task(host.execute(CLI, job, policy, callback))
            try:
                await asyncio.wait_for(entered.wait(), 5)
                if marker.exists():
                    raise AssertionError('signer ran before supervisor launch authorization')
                authority['allow'] = False
                policy.write_bytes(compact(authority))
                release.set()
                try:
                    await asyncio.wait_for(pending, 10)
                except host.InspectionRequired as error:
                    if not isinstance(error.__cause__, host.Denied):
                        raise AssertionError('expected policy refusal after signing') from error
                else:
                    raise AssertionError('revoked signed response released')
            finally:
                release.set()
                if pending is not None and not pending.done():
                    pending.cancel()
                    await asyncio.gather(pending, return_exceptions=True)
        if signed != [event] or not marker.exists():
            raise AssertionError('delayed signer was not invoked with exact fixture')
        # The supervisor retires its own group after reporting the signer exit.
        if len(owned) != 1 or owned[0].returncode is None:
            raise AssertionError('signer supervisor not reaped successfully')
        shown = subprocess.run([CLI, 'schedule', 'show', '--job', str(job)],
            capture_output=True, timeout=5)
        if shown.returncode or json.loads(shown.stdout)['state'] != 'consumed':
            raise AssertionError(('revoked response state', shown.returncode, json.loads(shown.stdout).get('state'), json.loads(shown.stdout).get('error')))
        before = (job / 'state.json').read_bytes()
        authority['allow'] = True
        policy.write_bytes(compact(authority))
        async def forbidden(_):
            raise AssertionError('regranted consumed job invoked signer')
        try:
            await host.execute(CLI, job, policy, forbidden)
        except host.Denied:
            pass
        else:
            raise AssertionError('regranted consumed job replay accepted')
        if (job / 'state.json').read_bytes() != before or peer.contacts or peer.events:
            raise AssertionError('revocation/replay changed state or delivered')
    finally:
        peer.close()
    if peer.contacts or peer.events:
        raise AssertionError('delivery observed after peer retirement')


async def main():
    if not CLI or not __debug__:
        raise SystemExit('trusted CLI_UNDER_TEST and ordinary Python required')
    peers = load('peers', ROOT / 'dev/test-schedule-host.py')
    with tempfile.TemporaryDirectory() as directory:
        root = Path(directory)
        root.chmod(0o700)
        for count in (21800, 22000):
            event = fixture(count)
            draft = {k: event[k] for k in ('pubkey', 'created_at', 'kind', 'tags', 'content')}
            verified = subprocess.run([CLI, 'verify'], input=compact(event), capture_output=True, timeout=5)
            if verified.returncode or not json.loads(verified.stdout)['valid']:
                raise AssertionError('invalid public fixture')
            request = dict(id=event['id'], draft=draft)
            marker = root / ('callback-' + str(count))
            signer = adapter.ExternalSigner([sys.executable, str(Path(__file__).resolve()), '--fixture-worker', str(count), str(marker)], env=dict(os.environ))
            if await signer(request) != event or json.loads(marker.read_text()) != dict(bytes=len(compact(draft))+1, utf8=True):
                raise AssertionError('UTF8 callback wire mismatch')
            peers.EVENT = event
            peer = peers.Peer([])
            try:
                job, policy = root / str(count), root / (str(count) + '.policy')
                created = subprocess.run([CLI, 'schedule', 'create', '--mode', 'sign-later', '--job', str(job), '--due', '0', '--expires', str(2**64-1), peer.url], input=compact(draft), capture_output=True, timeout=5)
                if created.returncode:
                    raise AssertionError(created.stderr)
                authority = dict(version=1, allow=True, mode='sign-later', id=event['id'], pubkey=event['pubkey'], draft=draft, due=0, expires=2**64-1, relays=[peer.url], not_before=0, not_after=2**64-1)
                policy.write_bytes(compact(authority))
                policy.chmod(0o600)
                code, row = await host.execute(CLI, job, policy, signer)
                if code != 0 or row['attempts'] != [dict(relay=peer.url, outcome='accepted', message='host fixture')] or peer.contacts != 1 or peer.events != [event]:
                    raise AssertionError('one-shot UTF8 publication failed')
                before = (job / 'state.json').read_bytes()
                calls = 0
                async def forbidden(_):
                    nonlocal calls
                    calls += 1
                    raise AssertionError('restart signer invoked')
                try:
                    await host.execute(CLI, job, policy, forbidden)
                except host.Denied:
                    pass
                else:
                    raise AssertionError('consumed restart accepted')
                if calls or peer.contacts != 1 or (job/'state.json').read_bytes() != before:
                    raise AssertionError('restart changed durable outcome')
            finally:
                peer.close()
        await delayed_signer_revocation(root, peers)
        # Size refusal precedes any external process creation, deterministically.
        huge = dict(request, draft=dict(draft, content='é'*70000))
        with patch.object(adapter._owned.OwnedProcess, 'open', side_effect=AssertionError('oversized request launched')) as opened:
            try:
                await signer(huge)
            except ValueError as error:
                if str(error) != 'signer input exceeds limit':
                    raise
            else:
                raise AssertionError('oversized request accepted')
            opened.assert_not_called()
    print('6 signing controls passed: callback/host21800+22000, delayed signer revocation/replay, prelaunch oversize')


if __name__ == '__main__':
    asyncio.run(main())
