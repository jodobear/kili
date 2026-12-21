"""Trusted host callback for an explicit external event signer.

The caller supplies argv and environment independently of job state. No shell,
key discovery, ambient relay grants, retry or key storage. Signer stdout must
contain one signed event object. Kili remains the signature verification owner.
"""
import asyncio
import json
import os
from pathlib import Path

import importlib.util
_owned_spec = importlib.util.spec_from_file_location('owned_process', Path(__file__).with_name('owned_process.py'))
_owned = importlib.util.module_from_spec(_owned_spec)
_owned_spec.loader.exec_module(_owned)

LIMIT = 131072


def unique(pairs):
    result = {}
    for key, value in pairs:
        if key in result:
            raise ValueError('duplicate signer field')
        result[key] = value
    return result


def noninteger(_):
    raise ValueError('noninteger signer number')


def exact_event(raw, request):
    event = json.loads(raw, object_pairs_hook=unique, parse_float=noninteger,
                       parse_constant=noninteger)
    if not isinstance(event, dict) or set(event) != {'id', 'sig', *request['draft']}:
        raise ValueError('external signer schema')
    for key in ('id', 'sig'):
        size = 64 if key == 'id' else 128
        value = event[key]
        if type(value) is not str or len(value) != size or any(c not in '0123456789abcdef' for c in value):
            raise ValueError('external signer encoding')
    actual = {k: event[k] for k in request['draft']}
    # JSON spelling distinguishes bool/int and float/int, including nested tags.
    if (json.dumps(actual, sort_keys=True, allow_nan=False) !=
            json.dumps(request['draft'], sort_keys=True, allow_nan=False) or
            event['id'] != request['id']):
        raise ValueError('external signer changed intent')
    return event


class ExternalSigner:
    def __init__(self, argv, *, env, timeout=3):
        if not argv or not os.path.isabs(argv[0]) or not 0 < timeout <= 4:
            raise ValueError('absolute executable and timeout up to four seconds required')
        self.argv = tuple(argv)
        self.env = dict(env)
        self.timeout = timeout

    async def __call__(self, request):
        raw = json.dumps(request['draft'], ensure_ascii=False, separators=(',', ':')).encode() + b'\n'
        if len(raw) > LIMIT:
            raise ValueError('signer input exceeds limit')
        child = None
        tasks = []
        try:
            async with asyncio.timeout(self.timeout):
                child = await _owned.OwnedProcess.open(self.argv, env=self.env)
                async def bounded(stream):
                    raw = bytearray()
                    while True:
                        part = await stream.read(min(4096, LIMIT + 1 - len(raw)))
                        if not part:
                            return bytes(raw)
                        raw.extend(part)
                        if len(raw) > LIMIT:
                            raise ValueError('signer output exceeds limit')
                tasks = [asyncio.create_task(bounded(child.stdout)),
                         asyncio.create_task(bounded(child.stderr))]
                child.stdin.write(raw)
                await child.stdin.drain()
                child.stdin.close()
                stdout, _ = await asyncio.gather(*tasks)
                event = exact_event(stdout, request)
                if await child.wait() != 0:
                    raise ValueError('external signer failed')
                return event
        finally:
            async def retire():
                for task in tasks:
                    if not task.done():
                        task.cancel()
                if tasks:
                    await asyncio.gather(*tasks, return_exceptions=True)
                if child is not None:
                    await child.retire()
            await _owned.complete(asyncio.create_task(retire()))
