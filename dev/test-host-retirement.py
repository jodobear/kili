#!/usr/bin/env python3
"""Owned CLI lifecycle. Synthetic processes, no real signing/publication."""
import asyncio
import importlib.util
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import time

ROOT = Path(__file__).resolve().parents[1]
spec = importlib.util.spec_from_file_location('host', ROOT / 'examples/schedule_host.py')
host = importlib.util.module_from_spec(spec)
spec.loader.exec_module(host)


def forbidden(*args):
    raise AssertionError('parent numeric process signal forbidden')


def retired(identity):
    fields = identity.rsplit(')', 1)[1].split()
    try:
        current = Path('/proc/' + identity.split(' ', 1)[0] + '/stat').read_text().rsplit(')', 1)[1].split()
    except (FileNotFoundError, ProcessLookupError):
        return True
    return current[19] != fields[19] or current[0] == 'Z'


async def main():
    os.killpg = os.kill = forbidden
    original = asyncio.create_subprocess_exec
    with tempfile.TemporaryDirectory(dir=ROOT.parent) as directory:
        base = Path(directory)
        helper = base / 'cli'
        helper.write_text('#!' + sys.executable + '\nimport sys,time\nsys.stdin.read()\nsys.stdout.write("x"*200000)\nsys.stdout.flush()\n')
        helper.chmod(0o700)
        child = await host.start(helper)
        await host.retire(child)
        if child.returncode != 0 or child.process.returncode is None:
            raise AssertionError('EOF drain did not reap owned session')
        await host.retire(child)
        entered, release = asyncio.Event(), asyncio.Event()
        owned = []
        async def held(*args, **kwargs):
            process = await original(*args, **kwargs)
            owned.append(process)
            entered.set()
            await release.wait()
            return process
        asyncio.create_subprocess_exec = held
        pending = asyncio.create_task(host.start(helper))
        try:
            await entered.wait()
            pending.cancel()
            # Exceeds the removed two-second abandoned-handle cutoff.
            await asyncio.sleep(2.1)
            if pending.done():
                raise AssertionError('late creation handle abandoned')
            pending.cancel()
            release.set()
            try:
                await pending
            except asyncio.CancelledError:
                pass
            else:
                raise AssertionError('creation cancellation lost')
            if any(c.returncode is None for c in owned):
                raise AssertionError('late supervisor not reaped')
        finally:
            release.set()
            asyncio.create_subprocess_exec = original
        helper.write_text('#!' + sys.executable + '\nimport sys,time\nsys.stdin.read()\ntime.sleep(.15)\nprint("done")\n')
        child = await host.start(helper)
        pending = asyncio.create_task(host.retire(child))
        await asyncio.sleep(.02)
        pending.cancel()
        try:
            await pending
        except asyncio.CancelledError:
            pass
        if child.returncode != 0 or child.process.returncode is None:
            raise AssertionError('canceled drain abandoned session')
        marker = base / 'live'
        helper.write_text('#!' + sys.executable + '\nimport os,time\nwith open(' + repr(str(marker)+'.tmp') + ',"w") as stream: stream.write(open("/proc/self/stat").read())\nos.replace(' + repr(str(marker)+'.tmp') + ',' + repr(str(marker)) + ')\ntime.sleep(20)\n')
        child = await host.start(helper)
        deadline = time.monotonic() + 3
        while not marker.exists():
            if time.monotonic() >= deadline:
                raise AssertionError('live helper barrier missing')
            await asyncio.sleep(.01)
        identity = marker.read_text()
        try:
            await host.retire(child)
        except host.InspectionRequired:
            pass
        else:
            raise AssertionError('interrupted exit evidence accepted')
        if child.process.returncode is None:
            raise AssertionError('forced owned session not reaped')
        deadline = time.monotonic() + 2
        while not retired(identity):
            if time.monotonic() >= deadline:
                raise AssertionError('interrupted child still live')
            await asyncio.sleep(.01)
        marker.unlink()
        # Process death closes the private control even when finally cannot run.
        source = ('import asyncio,importlib.util,os,time\n'
                  'from pathlib import Path\n'
                  's=importlib.util.spec_from_file_location("owned",' + repr(str(ROOT/'examples/owned_process.py')) + ')\n'
                  'm=importlib.util.module_from_spec(s);s.loader.exec_module(m)\n'
                  'async def run():\n p=await m.OwnedProcess.open([' + repr(str(helper)) + '])\n'
                  ' while not Path(' + repr(str(marker)) + ').exists(): await asyncio.sleep(.01)\n'
                  ' os._exit(0)\nasyncio.run(run())\n')
        # Popen kills are never used; the child exits itself after its barrier.
        parent = await original(sys.executable, '-c', source)
        if await asyncio.wait_for(parent.wait(), 4) != 0:
            raise AssertionError('parent exit control failed')
        identity = marker.read_text()
        deadline = time.monotonic() + 2
        while not retired(identity):
            if time.monotonic() >= deadline:
                raise AssertionError('parent death left child live')
            await asyncio.sleep(.01)
    print('6 host lifecycle ownership controls passed')


if __name__ == '__main__':
    asyncio.run(main())
