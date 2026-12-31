#!/usr/bin/env python3
"""Takes the place of the helper of the client, with a simulated device.

It disconnects the device for a moment when the file `UNPLUG` appears.
"""

import contextlib
import json
import os
import pathlib
import socket
import sys
import threading
import time

from simulated_device import PRODUCT, STRINGS, VENDOR, Transfers

DESCRIPTION = {
    "name": STRINGS[1],
    "vendor": VENDOR,
    "product": PRODUCT,
    "speed": "high",
    "id": 0x10001,
}
UNPLUG = pathlib.Path(os.environ["UNPLUG"])


def unplug_when_asked(connection: socket.socket) -> None:
    """Waits for the file."""
    while not UNPLUG.exists():
        time.sleep(0.05)
    UNPLUG.unlink()
    connection.shutdown(socket.SHUT_RDWR)


def main() -> None:
    """Connects the device until the client ends."""
    while True:
        with socket.socket(socket.AF_UNIX) as connection:
            try:
                connection.connect(sys.argv[1])
            except OSError:
                return
            threading.Thread(target=unplug_when_asked, args=(connection,), daemon=True).start()
            connection.sendall(json.dumps(DESCRIPTION).encode() + b"\n")
            transfers = Transfers(connection)
            with contextlib.suppress(EOFError, OSError):
                while True:
                    transfers.serve_one()


main()
