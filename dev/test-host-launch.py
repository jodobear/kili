#!/usr/bin/env python3
"""Real CLI gate: revoke authority after spawn, before supervisor launch."""
import asyncio
import importlib.util
import json
import os
from pathlib import Path
import socket
import subprocess
import sys
import tempfile

ROOT = Path(__file__).resolve().parents[1]
spec = importlib.util.spec_from_file_location('host', ROOT / 'examples/schedule_host.py')
host = importlib.util.module_from_spec(spec)
spec.loader.exec_module(host)
CLI = os.environ['CLI_UNDER_TEST']
EVENT = json.loads((ROOT / 'dev/publish.pinned.json').read_text())['fixtures'][0]


async def main():
    for mode in ('revoke', 'expire'):
        with tempfile.TemporaryDirectory(dir=ROOT.parent) as directory, socket.socket() as peer:
            root = Path(directory)
            root.chmod(0o700)
            peer.bind(('127.0.0.1', 0))
            peer.listen()
            peer.setblocking(False)
            url = 'ws://127.0.0.1:%d/' % peer.getsockname()[1]
            job, policy = root / 'job', root / 'policy'
            created = subprocess.run([CLI, 'schedule', 'create', '--job', str(job),
                '--due', '0', '--expires', str(2**64-1), url], input=json.dumps(EVENT).encode(),
                capture_output=True, timeout=5)
            if created.returncode:
                raise AssertionError(created.stderr)
            original_state = (job / 'state.json').read_bytes()
            p = dict(version=1, allow=True, mode='signed', id=EVENT['id'], pubkey=EVENT['pubkey'],
                     draft={k:EVENT[k] for k in ('pubkey','created_at','kind','tags','content')},
                     due=0, expires=2**64-1, relays=[url], not_before=0, not_after=2**64-1)
            policy.write_text(json.dumps(p))
            policy.chmod(0o600)
            original = asyncio.create_subprocess_exec
            entered, release = asyncio.Event(), asyncio.Event()
            count = 0
            owned = []
            async def held(*args, **kwargs):
                nonlocal count
                child = await original(*args, **kwargs)
                owned.append(child)
                count += 1
                if count == 2:
                    entered.set()
                    await release.wait()
                return child
            asyncio.create_subprocess_exec = held
            pending = asyncio.create_task(host.execute(CLI, job, policy))
            try:
                await asyncio.wait_for(entered.wait(), 5)
                p['allow' if mode == 'revoke' else 'not_after'] = False if mode == 'revoke' else 0
                policy.write_text(json.dumps(p))
                release.set()
                try:
                    await asyncio.wait_for(pending, 10)
                except host.Denied:
                    pass
                else:
                    raise AssertionError('stale launch authority accepted')
                if (job / 'state.json').read_bytes() != original_state:
                    raise AssertionError('pre-signed job consumed before authorization')
                try:
                    contact, _ = peer.accept()
                except BlockingIOError:
                    pass
                else:
                    contact.close()
                    raise AssertionError('contact after denied launch')
                if len(owned) != 2 or any(c.returncode is None for c in owned):
                    raise AssertionError('owned supervisors not reaped')
            finally:
                release.set()
                if not pending.done():
                    pending.cancel()
                    await asyncio.gather(pending, return_exceptions=True)
                asyncio.create_subprocess_exec = original
    print('2 post-spawn pre-launch authority controls passed')


if __name__ == '__main__':
    asyncio.run(main())
