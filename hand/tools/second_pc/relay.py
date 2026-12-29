"""Lets the second PC reach serve.py when only the second PC may open a port.

    second PC:  python relay.py wait 192.168.1.20              (its address in the network of the main PC)
    main PC:    python relay.py call 192.168.1.50 192.168.1.20

The main PC keeps a few connections to the second one open. A program there that connects to 127.0.0.1:48760
gets one of them, and with it serve.py on the main PC. The second PC takes calls from the main PC only.
"""
import queue
import socket
import sys
import threading
import time

LOCAL, CALLS, SPARE = 48760, 48761, 6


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


def join(a, b):
    t = threading.Thread(target=pump, args=(a, b), daemon=True)
    t.start()
    pump(b, a)
    t.join()
    a.close()
    b.close()


def wait(main_pc):
    spare = queue.Queue()

    def calls():
        s = socket.create_server(("0.0.0.0", CALLS))
        while True:
            c, who = s.accept()
            if who[0] == main_pc:
                spare.put(c)
            else:
                c.close()

    def serve(c):
        while True:
            line = spare.get()
            try:
                line.sendall(b"!")  # wakes the other side; a line that died is passed over
                return join(c, line)
            except OSError:
                line.close()

    threading.Thread(target=calls, daemon=True).start()
    s = socket.create_server(("127.0.0.1", LOCAL))
    print("relay waits", flush=True)
    while True:
        threading.Thread(target=serve, args=(s.accept()[0],), daemon=True).start()


def call(second_pc, own):
    def line():
        while True:
            try:
                c = socket.create_connection((second_pc, CALLS), 5)
                c.settimeout(None)
                c.setsockopt(socket.SOL_SOCKET, socket.SO_KEEPALIVE, 1)
                if c.recv(1) != b"!":
                    raise OSError("closed")
                threading.Thread(target=join, args=(c, socket.create_connection((own, LOCAL))), daemon=True).start()
            except OSError:
                time.sleep(3)

    for _ in range(SPARE):
        threading.Thread(target=line, daemon=True).start()
    while True:
        time.sleep(60)


if __name__ == "__main__":
    {"wait": wait, "call": call}[sys.argv[1]](*sys.argv[2:])
