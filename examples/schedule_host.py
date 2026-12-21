#!/usr/bin/env python3
"""Foreground Linux host example. The caller owns policy and signer callbacks."""
import argparse
import asyncio
import json
import os
from pathlib import Path
import secrets
import stat
import time

LIMIT = 4 * 1024 * 1024
FIELDS = {'version', 'allow', 'mode', 'id', 'pubkey', 'draft', 'due', 'expires',
          'relays', 'not_before', 'not_after'}
DRAFT = {'pubkey', 'created_at', 'kind', 'tags', 'content'}


class Denied(Exception):
    pass


class InspectionRequired(Exception):
    pass


def unique(pairs):
    out = {}
    for key, value in pairs:
        if key in out:
            raise Denied('duplicate field')
        out[key] = value
    return out


def nonfinite(_):
    raise Denied('nonfinite number')


def decode(raw):
    try:
        return json.loads(raw, object_pairs_hook=unique, parse_constant=nonfinite)
    except RecursionError as error:
        raise Denied('excessive JSON nesting') from error


def policy(path):
    # Parent directories and replacement writers are trusted caller authority.
    fd = os.open(path, os.O_RDONLY | os.O_NOFOLLOW | os.O_NONBLOCK)
    with os.fdopen(fd, 'rb') as stream:
        info = os.fstat(stream.fileno())
        if not stat.S_ISREG(info.st_mode) or info.st_uid != os.getuid() or info.st_mode & 0o077:
            raise Denied('private policy required')
        raw = stream.read(65537)
    if len(raw) > 65536:
        raise Denied('policy too large')
    p = decode(raw)
    if not isinstance(p, dict) or set(p) != FIELDS or type(p['version']) is not int or p['version'] != 1:
        raise Denied('policy schema')
    if p['allow'] is not True or p['mode'] not in ('signed', 'sign-later'):
        raise Denied('permission required')
    for field in ('id', 'pubkey'):
        value = p[field]
        if not isinstance(value, str) or len(value) != 64 or any(c not in '0123456789abcdef' for c in value):
            raise Denied('identity')
    for field in ('due', 'expires', 'not_before', 'not_after'):
        if type(p[field]) is not int or not 0 <= p[field] <= 2**64 - 1:
            raise Denied('window')
    now = time.time()
    if not p['due'] <= now < p['expires'] or not p['not_before'] <= now < p['not_after']:
        raise Denied('outside permission window')
    if not isinstance(p['draft'], dict) or set(p['draft']) != DRAFT or p['draft']['pubkey'] != p['pubkey']:
        raise Denied('intent')
    draft = p['draft']
    if (type(draft['created_at']) is not int or not 0 <= draft['created_at'] <= 2**64 - 1
            or type(draft['kind']) is not int or not 0 <= draft['kind'] <= 65535
            or not isinstance(draft['content'], str) or not isinstance(draft['tags'], list)
            or any(not isinstance(tag, list) or not tag or any(not isinstance(v, str) for v in tag)
                   for tag in draft['tags'])):
        raise Denied('draft schema')
    relays = p['relays']
    if not isinstance(relays, list) or not 1 <= len(relays) <= 8 or any(not isinstance(r, str) for r in relays):
        raise Denied('destinations')
    if len(set(relays)) != len(relays):
        raise Denied('duplicate destination')
    return p


def recheck(path, expected):
    if policy(path) != expected:
        raise Denied('permission changed')


def matches(row, p):
    if row.get('error') is not None or row.get('state') != 'scheduled':
        raise Denied('job not eligible')
    for field in ('id', 'due', 'expires', 'relays'):
        if row.get(field) != p[field]:
            raise Denied('job differs from authority')
    if p['mode'] == 'sign-later':
        if row.get('mode') != 'sign-later' or row.get('draft') != p['draft']:
            raise Denied('draft differs from authority')
    else:
        event = row.get('event')
        if row.get('mode') is not None or not isinstance(event, dict) or event.get('id') != p['id']:
            raise Denied('signed job differs from authority')
        if {key: event.get(key) for key in DRAFT} != p['draft']:
            raise Denied('event differs from authority')


async def shield_completion(task):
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


async def start(cli, *args):
    creation = asyncio.create_task(asyncio.create_subprocess_exec(
        str(cli), 'schedule', *args, stdin=asyncio.subprocess.PIPE,
        stdout=asyncio.subprocess.PIPE, stderr=asyncio.subprocess.DEVNULL,
        limit=LIMIT + 1))
    try:
        return await asyncio.shield(creation)
    except asyncio.CancelledError:
        async def recover():
            child = await asyncio.wait_for(asyncio.shield(creation), 2)
            await retire(child)
        await shield_completion(asyncio.create_task(recover()))
        raise


async def retire(child):
    async def close_and_wait():
        # Trusted bounded Kili exits on signer stdin EOF. Never signal numeric
        # identities through asyncio, whose watcher may already have reaped them.
        child.stdin.close()
        excessive = False
        async def drain():
            nonlocal excessive
            size = 0
            while True:
                data = await child.stdout.read(4096)
                if not data:
                    return
                size += len(data)
                excessive |= size > LIMIT * 2
        await asyncio.wait_for(asyncio.gather(drain(), child.wait()), 8)
        if excessive:
            raise ValueError('excessive cleanup output')
    await shield_completion(asyncio.create_task(close_and_wait()))


async def line(child, limit=LIMIT):
    raw = await child.stdout.readline()
    if not raw.endswith(b'\n') or len(raw) > limit:
        raise Denied('incomplete or excessive child output')
    return decode(raw)


def terminal_valid(row, code, p):
    if not isinstance(row, dict) or row.get('type') != 'schedule' or row.get('action') != 'run':
        return False
    if set(row) == {'type', 'action', 'error'}:
        return code in (1, 2) and isinstance(row['error'], str)
    common = {'type', 'action', 'state', 'id', 'error'}
    if row.get('state') != 'attempted' or row.get('id') != p['id'] or row.get('error') is not None:
        return False
    if p['mode'] == 'signed' and len(p['relays']) == 1:
        if set(row) != common | {'relay', 'outcome', 'message'}:
            return False
        attempts = [{k: row[k] for k in ('relay', 'outcome', 'message')}]
    else:
        expected = common | {'attempts'}
        if p['mode'] == 'sign-later':
            expected |= {'mode'}
            if row.get('mode') != 'sign-later':
                return False
        if set(row) != expected or not isinstance(row['attempts'], list):
            return False
        attempts = row['attempts']
    if len(attempts) != len(p['relays']):
        return False
    for attempt, relay in zip(attempts, p['relays']):
        if not isinstance(attempt, dict) or set(attempt) != {'relay', 'outcome', 'message'}:
            return False
        outcome, message = attempt['outcome'], attempt['message']
        if attempt['relay'] != relay or outcome not in ('accepted', 'rejected', 'unknown', 'unsent'):
            return False
        if outcome in ('accepted', 'rejected'):
            if not isinstance(message, str):
                return False
        elif message is not None:
            return False
    return code == (0 if all(a['outcome'] == 'accepted' for a in attempts) else 1)


async def execute(cli, job, authority, signer=None):
    """Return (exit code, terminal row). signer is a trusted async callback.

    Callback receives the independently checked request and returns a signed
    event. It must own any external signer timeout, cancellation and cleanup.
    No key or signer process is opened here. Missing callback denies sign-later.
    """
    child = None
    dispatched = False
    try:
        async with asyncio.timeout(75):
            if Path(authority).resolve().is_relative_to(Path(job).resolve()):
                raise Denied('policy must be outside job')
            p = policy(authority)
            if p['mode'] == 'sign-later' and signer is None:
                raise Denied('signer callback required')
            child = await start(cli, 'show', '--job', str(job))
            child.stdin.close()
            row = await line(child)
            extra = await child.stdout.read(1)
            if await child.wait() != 0 or extra:
                raise Denied('show failed')
            matches(row, p)
            args = ['run', '--job', str(job), '--allow-id', p['id'], '--timeout-ms', '3000']
            token = secrets.token_hex(32)
            if p['mode'] == 'sign-later':
                args += ['--mode', 'sign-later', '--allow-pubkey', p['pubkey'],
                         '--correlation', token, '--signer-stdio', '--signer-timeout-ms', '5000']
            # Canonical stored default-port URLs need explicit ports for CLI input.
            args += [r.replace('127.0.0.1/', '127.0.0.1:80/').replace('[::1]/', '[::1]:80/') for r in p['relays']]
            recheck(authority, p)
            dispatched = True
            child = await start(cli, *args)
            if p['mode'] == 'sign-later':
                request = await line(child, 131072)
                expected = {'type': 'sign-request', 'version': 1, 'correlation': token,
                    'mode': 'sign-later', **{k: p[k] for k in ('id', 'pubkey', 'draft', 'due', 'expires', 'relays')}}
                if request != expected:
                    raise Denied('request differs from authority')
                recheck(authority, p)
                event = await signer(request)
                reply = json.dumps({'type': 'sign-response', 'version': 1,
                    'correlation': token, 'status': 'signed', 'event': event}).encode() + b'\n'
                if len(reply) > 131072:
                    raise Denied('response too large')
                recheck(authority, p)
                child.stdin.write(reply)
                await child.stdin.drain()
            child.stdin.close()
            terminal = await line(child)
            if await child.stdout.read(1):
                raise Denied('extra child output')
            code = await child.wait()
            if not terminal_valid(terminal, code, p):
                raise ValueError('invalid terminal evidence')
            return code, terminal
    except Exception as error:
        if dispatched:
            raise InspectionRequired('dispatch may have occurred; inspect job, never retry') from error
        raise
    finally:
        if child is not None:
            try:
                await retire(child)
            except Exception as error:
                if dispatched:
                    raise InspectionRequired('child cleanup uncertain; inspect job') from error
                raise


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--cli', type=Path, required=True)
    parser.add_argument('--job', type=Path, required=True)
    parser.add_argument('--policy', type=Path, required=True)
    args = parser.parse_args()
    try:
        code, row = asyncio.run(execute(args.cli.resolve(), args.job, args.policy))
    except InspectionRequired:
        code, row = 1, {'type': 'host', 'error': 'inspection-required'}
    except (Denied, OSError, ValueError, TypeError, KeyError, TimeoutError):
        code, row = 1, {'type': 'host', 'error': 'denied'}
    print(json.dumps(row))
    return code


if __name__ == '__main__':
    raise SystemExit(main())
