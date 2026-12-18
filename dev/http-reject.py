#!/usr/bin/env python3
"""Owned HTTP-only rejection peer. No WebSocket parsing or frames."""
import argparse
import json
import socket
import sys
import threading
import time

RESPONSE = b'HTTP/1.1 403 Forbidden\r\nContent-Length: 0\r\nConnection: close\r\n\r\n'

def main():
    parser = argparse.ArgumentParser()
    parser.add_argument('--scenario', required=True)  # Supervisor-compatible argv.
    parser.parse_args()
    stop = threading.Event()
    def stdin():
        while True:
            line = sys.stdin.buffer.readline(257)
            if not line or line == b'stop\n' or len(line) > 256:
                stop.set(); return
    threading.Thread(target=stdin, daemon=True).start()
    seq = 0
    def emit(**row):
        nonlocal seq
        seq += 1
        print(json.dumps(dict(row, seq=seq)), flush=True)
    connections = 0
    ok = True
    with socket.socket() as listener:
        listener.bind(('127.0.0.1', 0)); listener.listen(8); listener.settimeout(.1)
        emit(type='ready', url=f'ws://127.0.0.1:{listener.getsockname()[1]}/')
        while not stop.is_set():
            try: conn, _ = listener.accept()
            except socket.timeout: continue
            connections += 1
            data = bytearray(); sent = False; eof = False
            deadline = time.monotonic() + 4
            with conn:
                conn.settimeout(.1)
                while not stop.is_set() and time.monotonic() < deadline and len(data) <= 65536:
                    try: chunk = conn.recv(8192)
                    except socket.timeout: continue
                    except ConnectionResetError: break
                    if not chunk: eof = True; break
                    data.extend(chunk)
                    if not sent and b'\r\n\r\n' in data:
                        conn.sendall(RESPONSE); sent = True
                # All bytes before/after HTTP response retained, never silently truncate.
                ok = ok and eof and sent and len(data) <= 65536
            emit(type='http-rejected', connection=connections, received_hex=data.hex(),
                 response_hex=RESPONSE.hex() if sent else '', eof=eof)
    emit(type='shutdown', connections=connections, ok=ok)
    return 0 if ok else 1

if __name__ == '__main__': sys.exit(main())
