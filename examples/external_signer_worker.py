"""Private supervisor for owned CLI/signer processes. Do not invoke directly."""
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

    # A canceled/delayed creation never receives permission to start the child.
    if control.recv(1) != b'G':
        os.killpg(os.getpgrp(), signal.SIGKILL)
    threading.Thread(target=retire_on_close, daemon=False).start()
    try:
        try:
            child = subprocess.Popen(sys.argv[2:])
            # Only the signer owns stdio after launch. Its closed pipes must be
            # observable even when it stays alive awaiting cancellation.
            os.close(0)
            os.close(1)
            os.close(2)
            code = child.wait()
        except Exception:
            code = 127
        control.sendall((str(code) + '\n').encode())
        for fd in (0, 1, 2):
            try:
                os.close(fd)
            except OSError:
                pass
        threading.Event().wait()
    finally:
        # Includes failed status writes and closed-stdio races. Main never exits
        # leaving its watcher or descendants to race a reused numeric identity.
        os.killpg(os.getpgrp(), signal.SIGKILL)


if __name__ == '__main__':
    main()
