"""Forward a TCP port: tls-proxy.py CERT LISTEN [HOST:]PORT. CERT "-" means no TLS."""

import socket
import ssl
import sys
import threading

ctx = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
if sys.argv[1] != "-":
    ctx.load_cert_chain(sys.argv[1])
host, _, port = sys.argv[3].rpartition(":")
server = socket.create_server(("", int(sys.argv[2])))


def pump(a, b):
    try:
        while data := a.recv(65536):
            b.sendall(data)
    except OSError:
        pass
    for s in (a, b):
        try:
            s.shutdown(socket.SHUT_RDWR)
        except OSError:
            pass


def serve(raw):
    try:
        tls = raw if sys.argv[1] == "-" else ctx.wrap_socket(raw, server_side=True)
        plain = socket.create_connection((host or "127.0.0.1", int(port)))
    except OSError:
        raw.close()
        return
    threading.Thread(target=pump, args=(plain, tls), daemon=True).start()
    pump(tls, plain)


while True:
    threading.Thread(target=serve, args=(server.accept()[0],), daemon=True).start()
