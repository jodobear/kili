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
        try:
            async with asyncio.timeout(self.timeout):
                child = await asyncio.create_subprocess_exec(
                    *self.argv, stdin=asyncio.subprocess.PIPE,
                    stdout=asyncio.subprocess.PIPE, stderr=asyncio.subprocess.PIPE,
                    env=self.env, start_new_session=True)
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
                event = json.loads(stdout)
                if (not isinstance(event, dict) or
                        set(event) != {'id', 'sig', *request['draft']} or
                        any(event.get(k) != v for k, v in request['draft'].items()) or
                        event.get('id') != request['id']):
                    raise ValueError('external signer changed intent')
                return event
        finally:
            if child is not None:
                # Retire descendants in this callback's owned session too.
                try:
                    os.killpg(child.pid, signal.SIGKILL)
                except ProcessLookupError:
                    pass
                await child.wait()
            for task in tasks:
                if not task.done():
                    task.cancel()
            if tasks:
                await asyncio.gather(*tasks, return_exceptions=True)
