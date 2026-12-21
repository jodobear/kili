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
    # Closed-stdio signer remains alive. Bad output is ValueError, not timeout;
    # valid output cannot succeed until the real signer exit status arrives.
    import tempfile
    import time
    with tempfile.TemporaryDirectory(dir=ROOT.parent) as directory:
        for label, output, error in [('invalid', 'bad JSON', ValueError),
                                     ('valid', json.dumps(event), TimeoutError)]:
            marker = Path(directory) / label
            code = ('import sys,os,time;sys.stdin.read();'
                    + 'open(' + repr(str(marker)) + ',"w").write(open("/proc/self/stat").read());'
                    + 'print(' + repr(output) + ',flush=True);os.close(1);os.close(2);time.sleep(10)')
            try:
                await callback(code, .5)(request)
            except error:
                pass
            else:
                raise AssertionError('closed stdio accepted or misclassified')
            if not marker.exists():
                raise AssertionError('closed-stdio child did not reach barrier')
            identity = marker.read_text()
            pid = identity.split(' ', 1)[0]
            old_start = identity.rsplit(')', 1)[1].split()[19]
            end = time.monotonic() + 2
            while True:
                try:
                    current = Path('/proc/' + pid + '/stat').read_text().rsplit(')', 1)[1].split()
                except (FileNotFoundError, ProcessLookupError):
                    break
                if current[19] != old_start or current[0] == 'Z':
                    break
                if time.monotonic() >= end:
                    raise AssertionError('owned closed-stdio child still live')
                await asyncio.sleep(.01)
    # Status send fails while its control peer remains open. The worker main
    # path must retire its live group, including a child holding stdio closed.
    with tempfile.TemporaryDirectory(dir=ROOT.parent) as directory:
        marker = Path(directory) / 'status-race'
        code = ('import os,sys,time\nr,w=os.pipe()\npid=os.fork()\n'
                'if pid==0:\n '
                + 'open(' + repr(str(marker)) + ',"w").write(open("/proc/self/stat").read())\n'
                ' os.write(w,b"1")\n os.close(1)\n os.close(2)\n time.sleep(10)\n'
                'else:\n os.read(r,1)\n print(' + repr(json.dumps(event)) + ',flush=True)\n')
        original = asyncio.create_subprocess_exec
        async def failed_status(*args, **kwargs):
            script = ('import sys,socket;sys.path.insert(0,' + repr(str(ROOT / 'examples'))
                      + ');import external_signer_worker as worker;'
                      + 'socket.socket.sendall=lambda *a: (_ for _ in ()).throw(BrokenPipeError());worker.main()')
            return await original(args[0], '-c', script, *args[2:], **kwargs)
        asyncio.create_subprocess_exec = failed_status
        try:
            try:
                await callback(code)(request)
            except ValueError:
                pass
            else:
                raise AssertionError('failed supervisor status accepted')
        finally:
            asyncio.create_subprocess_exec = original
        identity = marker.read_text()
        pid = identity.split(' ',1)[0]
        start = identity.rsplit(')',1)[1].split()[19]
        end = time.monotonic()+2
        while True:
            try:
                current=Path('/proc/'+pid+'/stat').read_text().rsplit(')',1)[1].split()
            except (FileNotFoundError, ProcessLookupError):
                break
            if current[19] != start or current[0]=='Z':
                break
            if time.monotonic()>=end:
                raise AssertionError('status race left owned child live')
            await asyncio.sleep(.01)
    # Cancel again while retirement waits for its recovered spawn handle.
    original = asyncio.create_subprocess_exec
    entered, release = asyncio.Event(), asyncio.Event()
    spawned = []
    async def held(*args, **kwargs):
        child = await original(*args, **kwargs)
        spawned.append(child)
        entered.set()
        await release.wait()
        return child
    asyncio.create_subprocess_exec = held
    pending = asyncio.create_task(callback('import time;time.sleep(10)')(request))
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
        if any(child.returncode is None for child in spawned):
            raise AssertionError('cleanup cancellation abandoned child')
    finally:
        release.set()
        asyncio.create_subprocess_exec = original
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
    print('21 external adapter controls passed; synthetic output, no real signing')


if __name__ == '__main__':
    asyncio.run(main())
