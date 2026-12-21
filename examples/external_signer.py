"""Trusted host callback for an explicit external event signer.

The caller supplies argv and environment independently of job state. No shell,
key discovery, ambient relay grants, retry or key storage. Signer stdout must
contain one signed event object. Kili remains the signature verification owner.
"""
import asyncio
import json
import os
import signal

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
        child = None
        tasks = []
        creation = None
        try:
            async with asyncio.timeout(self.timeout):
                creation = asyncio.create_task(asyncio.create_subprocess_exec(
                    *self.argv, stdin=asyncio.subprocess.PIPE,
                    stdout=asyncio.subprocess.PIPE, stderr=asyncio.subprocess.PIPE,
                    env=self.env, start_new_session=True))
                child = await asyncio.shield(creation)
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
                raw = json.dumps(request['draft']).encode() + b'\n'
                if len(raw) > LIMIT:
                    raise ValueError('signer input exceeds limit')
                child.stdin.write(raw)
                await child.stdin.drain()
                child.stdin.close()
                stdout, _ = await asyncio.gather(*tasks)
                if await child.wait() != 0:
                    raise ValueError('external signer failed')
                return exact_event(stdout, request)
        finally:
            # Shield acquisition so cancellation cannot lose a newly spawned handle.
            if child is None and creation is not None:
                try:
                    child = await asyncio.wait_for(asyncio.shield(creation), 2)
                except TimeoutError:
                    creation.cancel()
                    await asyncio.gather(creation, return_exceptions=True)
                    raise RuntimeError('signer creation cleanup uncertain')
            for task in tasks:
                if not task.done():
                    task.cancel()
            if tasks:
                await asyncio.gather(*tasks, return_exceptions=True)
            if child is not None:
                try:
                    os.killpg(child.pid, signal.SIGKILL)
                except ProcessLookupError:
                    pass
                child.stdin.close()
                async def discard(stream):
                    while await stream.read(4096):
                        pass
                # Drain after overflow as well. wait() alone can hang on paused pipes.
                await asyncio.wait_for(asyncio.gather(
                    discard(child.stdout), discard(child.stderr), child.wait()), 2)
