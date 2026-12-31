"""A simulated USB device, which a USB/IP client can attach. It works as `g_zero` of Linux does.

https://docs.kernel.org/usb/usbip_protocol.html
"""

import collections
import socket
import struct
import threading

VENDOR, PRODUCT = 0x0525, 0xA4A0
BUS_ID = "1-1"
HIGH_SPEED = 3
ECHO, ZEROS = 1, 2
STALLED, CANCELLED = -32, -104
LIST_REQUEST = 0x8005
UNLINK = 2
STRINGS = ("USB tunnel", "Simulated device", "0001")

DEVICE_DESCRIPTOR = struct.pack(
    "<BBHBBBBHHHBBBB", 18, 1, 0x0200, 0xFF, 0, 0, 64, VENDOR, PRODUCT, 0x0100, 1, 2, 3, 2
)
INTERFACE = (
    struct.pack("<9B", 9, 4, 0, 0, 2, 0xFF, 0, 0, 0)
    + struct.pack("<BBBBHB", 7, 5, 0x81, 2, 512, 0)
    + struct.pack("<BBBBHB", 7, 5, 0x01, 2, 512, 0)
)


def descriptor(kind: int, index: int) -> bytes | None:
    """Gives a descriptor, or nothing if the device does not have it."""
    match kind:
        case 1:
            return DEVICE_DESCRIPTOR
        case 2 if index < 2:
            value = (ECHO, ZEROS)[index]
            length = 9 + len(INTERFACE)
            return struct.pack("<BBHBBBBB", 9, 2, length, 1, value, 0, 0x80, 50) + INTERFACE
        case 3 if index == 0:
            return struct.pack("<BBH", 4, 3, 0x0409)
        case 3 if index <= len(STRINGS):
            text = STRINGS[index - 1].encode("utf-16le")
            return bytes([len(text) + 2, 3]) + text
    return None


def take(connection: socket.socket, length: int) -> bytes:
    """Reads exactly this many bytes."""
    data = b""
    while len(data) < length:
        if not (part := connection.recv(length - len(data))):
            raise EOFError
        data += part
    return data


class Transfers:
    """Answers the transfers of one attached device."""

    def __init__(self, connection: socket.socket) -> None:
        """Starts without a configuration."""
        self.connection = connection
        self.configuration = 0
        self.written: collections.deque[bytes] = collections.deque()
        self.reads: collections.OrderedDict[int, int] = collections.OrderedDict()

    def reply(self, sequence: int, status: int, data: bytes = b"", length: int = 0) -> None:
        """Finishes a transfer."""
        header = struct.pack(">5IiI12x8x", 3, sequence, 0, 0, 0, status, length or len(data))
        self.connection.sendall(header + data)

    def control(self, sequence: int, setup: bytes) -> None:
        """Answers a transfer to endpoint zero."""
        kind, request, value, _, length = struct.unpack("<BBHHH", setup)
        if (kind, request) == (0x80, 6) and (found := descriptor(value >> 8, value & 0xFF)):
            self.reply(sequence, 0, found[:length])
        elif (kind, request) == (0x00, 9):
            self.configuration = value
            self.written.clear()
            self.reply(sequence, 0)
        else:
            self.reply(sequence, STALLED)

    def match_reads(self) -> None:
        """Gives data to the reads that wait."""
        while self.reads and (self.written or self.configuration == ZEROS):
            sequence, length = self.reads.popitem(last=False)
            data = bytes(length) if self.configuration == ZEROS else self.written.popleft()
            if len(data) > length:
                self.written.appendleft(data[length:])
            self.reply(sequence, 0, data[:length])

    def unlink(self, sequence: int, target: int) -> None:
        """Cancels a read."""
        status = 0 if self.reads.pop(target, None) is None else CANCELLED
        self.connection.sendall(struct.pack(">5Ii24x", 4, sequence, 0, 0, 0, status))

    def serve_one(self) -> None:
        """Reads one request."""
        header = take(self.connection, 48)
        command, sequence, _, is_input, endpoint, target, length = struct.unpack_from(">7I", header)
        if command == UNLINK:
            self.unlink(sequence, target)
            return
        data = b"" if is_input else take(self.connection, length)
        if endpoint == 0:
            self.control(sequence, header[40:])
        elif is_input:
            self.reads[sequence] = length
            self.match_reads()
        else:
            self.written.append(data)
            self.reply(sequence, 0, length=length)
            self.match_reads()


def serve(connection: socket.socket) -> None:
    """Tells the client about the device, and then answers its transfers."""
    device = struct.pack(">256x32s3I12x", BUS_ID.encode(), 1, 1, HIGH_SPEED)
    with connection:
        _, code, _ = struct.unpack(">HHI", take(connection, 8))
        if code == LIST_REQUEST:
            connection.sendall(struct.pack(">HHII", 0x0111, 0x0005, 0, 1) + device)
            return
        take(connection, 32)
        connection.sendall(struct.pack(">HHI", 0x0111, 0x0003, 0) + device)
        transfers = Transfers(connection)
        try:
            while True:
                transfers.serve_one()
        except (EOFError, ConnectionError):
            return


def start() -> int:
    """Serves the device in the background and gives the port."""
    listener = socket.create_server(("127.0.0.1", 0))

    def accept() -> None:
        while True:
            connection, _ = listener.accept()
            threading.Thread(target=serve, args=(connection,), daemon=True).start()

    threading.Thread(target=accept, daemon=True).start()
    return listener.getsockname()[1]
