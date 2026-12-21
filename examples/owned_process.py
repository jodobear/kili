"""Owned local subprocess session. No parent PID or group signals."""
import asyncio
from pathlib import Path
import socket
import sys


async def complete(task):
    cancelled = None
    while True:
        try:
            result = await asyncio.shield(task)
            break
        except asyncio.CancelledError as error:
            if task.done():
                task.result()
            cancelled = error
    if cancelled is not None:
        raise cancelled
    return result


class OwnedProcess:
    def __init__(self, process, control):
        self.process = process
        self.control = control
        self.stdin, self.stdout, self.stderr = process.stdin, process.stdout, process.stderr
        self.returncode = None
        self.status = None
        self.retirement = None

    @classmethod
    async def open(cls, argv, *, env=None, limit=131073, stderr=asyncio.subprocess.PIPE, before_launch=None):
        control, inherited = socket.socketpair()
        control.setblocking(False)
        creation = asyncio.create_task(asyncio.create_subprocess_exec(
            sys.executable, str(Path(__file__).with_name('external_signer_worker.py')),
            str(inherited.fileno()), *map(str, argv), pass_fds=(inherited.fileno(),),
            stdin=asyncio.subprocess.PIPE, stdout=asyncio.subprocess.PIPE,
            stderr=stderr, env=env, start_new_session=True, limit=limit))
        process = None
        try:
            process = await asyncio.shield(creation)
            owned = cls(process, control)
            # No await between acquiring the handle, authorizing launch and return.
            if before_launch is not None:
                before_launch()
            control.send(b'G')
            return owned
        except BaseException:
            control.close()  # Late supervisor sees EOF, never a launch grant.
            async def recover():
                nonlocal process
                # Never abandon a possible late handle. OS process creation has
                # no hard bound; cancellation waits for ownership to resolve.
                if process is None:
                    process = await asyncio.shield(creation)
                owned = cls(process, control)
                await owned.retire()
            await complete(asyncio.create_task(recover()))
            raise
        finally:
            inherited.close()

    async def wait(self):
        async def status():
            raw = bytearray()
            while not raw.endswith(b'\n'):
                part = await asyncio.get_running_loop().sock_recv(self.control, 32 - len(raw))
                if not part or len(raw) + len(part) >= 32:
                    raise ValueError('missing owned child exit status')
                raw.extend(part)
            value = bytes(raw[:-1]).decode('ascii')
            if not value or not value.lstrip('-').isdigit():
                raise ValueError('invalid owned child exit status')
            self.returncode = int(value)
            return self.returncode
        if self.status is None:
            self.status = asyncio.create_task(status())
        return await asyncio.shield(self.status)

    async def retire(self, grace=0):
        async def drain(stream):
            if stream is not None:
                while await stream.read(4096):
                    pass
        async def finish():
            self.stdin.close()
            drains = [asyncio.create_task(drain(s)) for s in (self.stdout, self.stderr)]
            forced = False
            try:
                if grace and self.returncode is None:
                    try:
                        await asyncio.wait_for(self.wait(), grace)
                    except (TimeoutError, ValueError):
                        forced = True
            finally:
                if self.status is not None and not self.status.done():
                    self.status.cancel()
                self.control.close()  # Live supervisor retires its own group.
                try:
                    await asyncio.wait_for(asyncio.gather(*drains, self.process.wait()), 2)
                finally:
                    for task in drains:
                        if not task.done():
                            task.cancel()
                    await asyncio.gather(*drains, return_exceptions=True)
                    if self.status is not None:
                        if not self.status.done():
                            self.status.cancel()
                        await asyncio.gather(self.status, return_exceptions=True)
            if forced:
                raise RuntimeError('child interrupted before exit evidence; inspect durable state')
        if self.retirement is None:
            self.retirement = asyncio.create_task(finish())
        return await complete(self.retirement)
