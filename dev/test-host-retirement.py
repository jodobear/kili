#!/usr/bin/env python3
"""Owned real processes challenge host EOF retirement and cancellation."""
import asyncio
import importlib.util
from pathlib import Path
import sys

spec = importlib.util.spec_from_file_location('host', Path(__file__).resolve().parents[1] / 'examples/schedule_host.py')
host = importlib.util.module_from_spec(spec)
spec.loader.exec_module(host)


def forbidden(*args):
    raise AssertionError('asyncio parent process signal forbidden')


async def main():
    original = asyncio.create_subprocess_exec
    async def create(*args, **kwargs):
        child = await original(sys.executable, '-c',
            'import sys;sys.stdin.read();sys.stdout.write("x"*200000);sys.stdout.flush()',
            stdin=asyncio.subprocess.PIPE, stdout=asyncio.subprocess.PIPE,
            stderr=asyncio.subprocess.DEVNULL)
        child.kill = child.terminate = child.send_signal = forbidden
        return child
    child = await create()
    await host.retire(child)
    if child.returncode != 0:
        raise AssertionError('EOF drain did not reap child')
    await host.retire(child)
    # Creation cancellation after spawn, with a second cancellation in cleanup.
    entered, release = asyncio.Event(), asyncio.Event()
    owned = []
    async def held(*args, **kwargs):
        process = await create()
        owned.append(process)
        entered.set()
        await release.wait()
        return process
    asyncio.create_subprocess_exec = held
    pending = asyncio.create_task(host.start('/unused'))
    try:
        await entered.wait()
        pending.cancel()
        await asyncio.sleep(.02)
        pending.cancel()
        release.set()
        try:
            await pending
        except asyncio.CancelledError:
            pass
        else:
            raise AssertionError('creation cancellation lost')
        if any(c.returncode != 0 for c in owned):
            raise AssertionError('creation cleanup abandoned child')
    finally:
        release.set()
        asyncio.create_subprocess_exec = original
    # Cancellation while draining a live child must still finish EOF retirement.
    child = await original(sys.executable, '-c',
        'import sys,time;sys.stdin.read();time.sleep(.15);print("done")',
        stdin=asyncio.subprocess.PIPE, stdout=asyncio.subprocess.PIPE)
    child.kill = child.terminate = child.send_signal = forbidden
    pending = asyncio.create_task(host.retire(child))
    await asyncio.sleep(.02)
    pending.cancel()
    try:
        await pending
    except asyncio.CancelledError:
        pass
    if child.returncode != 0:
        raise AssertionError('canceled drain abandoned child')
    print('4 host EOF/drain/cancellation ownership controls passed')


if __name__ == '__main__':
    asyncio.run(main())
