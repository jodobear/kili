#!/usr/bin/env python3
"""External process adapter controls. Synthetic event output, not real signing."""
import asyncio
import importlib.util
import json
import os
from pathlib import Path
import sys

ROOT = Path(__file__).resolve().parents[1]
spec = importlib.util.spec_from_file_location('adapter', ROOT / 'examples/external_signer.py')
module = importlib.util.module_from_spec(spec)
spec.loader.exec_module(module)
event = json.loads((ROOT / 'dev/publish.pinned.json').read_text())['fixtures'][0]
request = dict(id=event['id'], draft={k: event[k] for k in
               ('pubkey', 'created_at', 'kind', 'tags', 'content')})


def callback(code, timeout=1):
    return module.ExternalSigner([sys.executable, '-c', code], env=dict(os.environ), timeout=timeout)


async def main():
    parent_signals = []
    def forbidden_signal(*args):
        parent_signals.append(args)
        raise AssertionError('parent must never signal numeric group')
    os.killpg = forbidden_signal
    emit = 'import sys;sys.stdin.read();print(' + repr(json.dumps(event)) + ')'
    if await callback(emit)(request) != event:
        raise AssertionError('positive')
    wrong = dict(event, pubkey='0' * 64)
    cases = [
        'import sys;sys.exit(7)',
        'import sys;sys.stdin.read();print("not json")',
        'import sys;sys.stdin.read();print(' + repr(json.dumps(wrong)) + ')',
        emit + ';print("{}")',
        'import sys;sys.stdin.read();print("x"*131073)',
        'import time;time.sleep(10)',
    ]
    for code in cases:
        try:
            await callback(code, .2)(request)
        except (ValueError, TimeoutError, BrokenPipeError, ConnectionResetError):
            continue
        raise AssertionError('bad signer accepted')
    raw = json.dumps(event)
    invalid = [raw[:-1] + ',"kind":1}', raw.replace('"tags": ' + json.dumps(event['tags']), '"tags": [{"x":1,"x":2}]')]
    for field, value in [('kind', True), ('kind', 1.0), ('created_at', False), ('created_at', float(event['created_at']))]:
        invalid.append(json.dumps(dict(event, **{field: value})))
    for response in invalid:
        try:
            await callback('import sys;sys.stdin.read();print(' + repr(response) + ')')(request)
        except ValueError:
            continue
        raise AssertionError('ambiguous reply accepted')
    # Cancellation after OS spawn, before create_subprocess_exec returns handle.
    original = asyncio.create_subprocess_exec
    entered, release = asyncio.Event(), asyncio.Event()
    spawned = []
    async def delayed(*args, **kwargs):
        child = await original(*args, **kwargs)
        spawned.append(child)
        entered.set()
        await release.wait()
        return child
    asyncio.create_subprocess_exec = delayed
    pending = asyncio.create_task(callback('import time;time.sleep(10)')(request))
    try:
        await entered.wait()
        pending.cancel()
        release.set()
        try:
            await pending
        except asyncio.CancelledError:
            pass
        else:
            raise AssertionError('spawn cancellation lost')
        if any(child.returncode is None for child in spawned):
            raise AssertionError('spawned child abandoned')
    finally:
        release.set()
        asyncio.create_subprocess_exec = original
    # Return a handle whose leader is already waited/reaped. Cleanup must send
    # no numeric group signal, even when supervisor status is absent.
    original = asyncio.create_subprocess_exec
    async def reaped(*args, **kwargs):
        child = await original(sys.executable, '-c', 'pass',
                               stdin=asyncio.subprocess.PIPE,
                               stdout=asyncio.subprocess.PIPE,
                               stderr=asyncio.subprocess.PIPE,
                               start_new_session=True)
        await child.wait()
        return child
    asyncio.create_subprocess_exec = reaped
    try:
        try:
            await callback(emit)(request)
        except (ValueError, BrokenPipeError, ConnectionResetError):
            pass
        else:
            raise AssertionError('missing supervisor status accepted')
    finally:
        asyncio.create_subprocess_exec = original
    if parent_signals:
        raise AssertionError('signal after reap')
    if hasattr(os, 'fork'):
        # Grandchild holds/writes inherited pipes while parent overflows output.
        import time
        began = time.monotonic()
        code = "import os,time; p=os.fork(); os.write(1,b'x'*200000); os.write(2,b'y'*200000); time.sleep(10)"
        try:
            await callback(code, .5)(request)
        except (ValueError, TimeoutError):
            pass
        else:
            raise AssertionError('overflow accepted')
        if time.monotonic() - began > 3:
            raise AssertionError('pipe cleanup exceeded bound')
    slow = asyncio.create_task(callback('import time;time.sleep(10)')(request))
    sibling = asyncio.create_task(callback(emit)(request))
    await asyncio.sleep(.05)
    slow.cancel()
    try:
        await slow
    except asyncio.CancelledError:
        pass
    else:
        raise AssertionError('cancellation lost')
    if await sibling != event:
        raise AssertionError('sibling disturbed')
    print('17 external adapter controls passed; synthetic output, no real signing')


if __name__ == '__main__':
    asyncio.run(main())
