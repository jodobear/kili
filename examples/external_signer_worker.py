"""Private supervisor for external_signer. Never invoke as a signer directly."""
import os
import signal
import socket
import subprocess
import sys
import threading


def main():
    control = socket.socket(fileno=int(sys.argv[1]))
    # Only this live session leader signals its own group. Parent never signals a
    # numeric PID after an asynchronous wait might have reaped that identity.
    if os.getpgrp() != os.getpid():
        raise SystemExit('supervisor requires its own session')

    def retire_on_close():
        try:
            while control.recv(1):
                pass
        finally:
            os.killpg(os.getpgrp(), signal.SIGKILL)

    threading.Thread(target=retire_on_close, daemon=True).start()
    try:
        child = subprocess.Popen(sys.argv[2:])
        code = child.wait()
    except Exception:
        code = 127
    control.sendall((str(code) + '\n').encode())
    os.close(1)
    os.close(2)
    # Remain the live group owner until the caller closes its private control.
    threading.Event().wait()


if __name__ == '__main__':
    main()
