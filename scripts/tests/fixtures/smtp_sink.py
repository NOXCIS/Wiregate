#!/usr/bin/env python3
"""Minimal stdlib SMTP sink for spoofing email infrastructure in tests.

Speaks just enough ESMTP for Python's smtplib client (EHLO, AUTH PLAIN, MAIL,
RCPT, DATA, QUIT) and accepts everything — messages are discarded.  No external
dependencies, so it runs in any stock python:*-alpine image.

Usage:  python3 smtp_sink.py [port]   (default 1025)
"""
import socket
import sys
import threading


def handle(conn: socket.socket) -> None:
    def send(line: str) -> None:
        conn.sendall((line + "\r\n").encode())

    reader = conn.makefile("rb")
    send("220 wiregate-test-smtp ESMTP sink")
    in_data = False
    try:
        while True:
            raw = reader.readline()
            if not raw:
                break
            line = raw.decode("utf-8", "replace").rstrip("\r\n")

            if in_data:
                if line == ".":
                    in_data = False
                    send("250 2.0.0 Ok: queued (discarded)")
                continue

            cmd = line[:4].upper()
            if cmd in ("EHLO", "HELO"):
                # Advertise AUTH PLAIN so smtplib.login() succeeds in one round-trip.
                send("250-wiregate-test-smtp")
                send("250 AUTH PLAIN")
            elif cmd == "AUTH":
                send("235 2.7.0 Authentication successful")
            elif cmd == "MAIL":
                send("250 2.1.0 Ok")
            elif cmd == "RCPT":
                send("250 2.1.5 Ok")
            elif cmd == "DATA":
                send("354 End data with <CR><LF>.<CR><LF>")
                in_data = True
            elif cmd == "QUIT":
                send("221 2.0.0 Bye")
                break
            elif cmd in ("RSET", "NOOP"):
                send("250 2.0.0 Ok")
            else:
                send("250 2.0.0 Ok")
    finally:
        try:
            conn.close()
        except OSError:
            pass


def main() -> None:
    port = int(sys.argv[1]) if len(sys.argv) > 1 else 1025
    srv = socket.socket(socket.AF_INET, socket.SOCK_STREAM)
    srv.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1)
    srv.bind(("0.0.0.0", port))
    srv.listen(64)
    print(f"SMTP sink listening on 0.0.0.0:{port}", flush=True)
    while True:
        conn, _ = srv.accept()
        threading.Thread(target=handle, args=(conn,), daemon=True).start()


if __name__ == "__main__":
    main()
