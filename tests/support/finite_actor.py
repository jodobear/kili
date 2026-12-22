#!/usr/bin/env python3
"""Test-only live session actor. Only this actor signals its own group."""
import json
import os
import signal
import subprocess
import sys
import threading

os.setsid()
signal.signal(signal.SIGINT, lambda *_: None)

def control():
    try:
        while True:
            byte = os.read(0, 1)
            if not byte:
                return
            if byte == b'I':
                os.killpg(os.getpgrp(), signal.SIGINT)
    finally:
        os.killpg(os.getpgrp(), signal.SIGKILL)

try:
    if os.read(0, 1) != b'G':
        raise SystemExit('launch not granted')
    threading.Thread(target=control, daemon=False).start()
    child = subprocess.Popen(sys.argv[1:], stdin=subprocess.DEVNULL,
                             stdout=subprocess.PIPE, stderr=subprocess.PIPE)
    out, err = child.communicate()
    # Complete the receipt before retirement. The parent holds control open.
    sys.stdout.write(json.dumps(dict(exit=child.returncode, stdout=out.decode(),
                                    stderr=err.decode())) + '\n')
    sys.stdout.flush()
finally:
    os.killpg(os.getpgrp(), signal.SIGKILL)
