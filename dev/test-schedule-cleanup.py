#!/usr/bin/env python3
"""Deterministic ownership controls for host acceptance worker cleanup."""
import importlib.util
import os
from pathlib import Path
import subprocess
import sys

spec = importlib.util.spec_from_file_location('host_tests', Path(__file__).with_name('test-schedule-host.py'))
host_tests = importlib.util.module_from_spec(spec)
spec.loader.exec_module(host_tests)


def forbidden(*args):
    raise AssertionError('reaped PID/group signaled')


os.killpg = forbidden
child = subprocess.Popen([sys.executable, '-c', 'pass'], stdout=subprocess.PIPE, stderr=subprocess.PIPE)
child.communicate(timeout=3)
child.kill = forbidden
host_tests.Acceptance.cleanup_worker(None, child)
live = subprocess.Popen([sys.executable, '-c', 'import time;time.sleep(10)'], stdout=subprocess.PIPE, stderr=subprocess.PIPE)
try:
    host_tests.Acceptance.cleanup_worker(None, live)
    if live.returncode is None:
        raise AssertionError('live owned child not reaped')
finally:
    if live.poll() is None:
        live.kill()
        live.communicate(timeout=3)
print('2 host worker cleanup ownership controls passed')
