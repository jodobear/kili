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
    print('8 external adapter process controls passed; synthetic output, no real signing')


if __name__ == '__main__':
    asyncio.run(main())
