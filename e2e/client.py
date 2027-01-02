# /// script
# requires-python = ">=3.14"
# dependencies = ["libusb-package==1.0.30.0", "pyusb==1.3.1"]
# ///
"""Lends a simulated USB device from one client to another on the same computer, and uses it.

Then it shares the device between two computers of one user. Each one is only a home directory here.

On Linux the kernel simulates the device, and the helper of the client takes it from there. This
runs in a virtual machine, because it changes the kernel. On macOS another helper simulates
the device.
"""

import collections
import contextlib
import http.server
import json
import os
import pathlib
import queue
import subprocess
import sys
import tempfile
import threading
import time
from collections.abc import Iterator
from typing import ClassVar

import usb.core

from shared import check_device, find_device, modprobe, wait_for
from simulated_device import PRODUCT, VENDOR

HERE = pathlib.Path(__file__).parent
CLIENT = HERE.parent / "client/target/debug/yoinkport"

IS_LINUX = sys.platform == "linux"

if not IS_LINUX:
    import libusb_package


def lent_device() -> usb.core.Device | None:
    """Finds the device that the client made."""
    if IS_LINUX:
        return find_device("vhci_hcd")
    backend = libusb_package.get_libusb1_backend()
    return usb.core.find(idVendor=VENDOR, idProduct=PRODUCT, backend=backend)


def is_returned() -> bool | None:
    """Checks that the usual driver of Linux has the original device again."""
    device = find_device("dummy_hcd")
    if not device:
        return None
    ports = ".".join(map(str, device.port_numbers))
    driver = pathlib.Path(f"/sys/bus/usb/devices/{device.bus}-{ports}/driver")
    return True if driver.exists() and driver.resolve().name == "usb" else None


def is_other(device: usb.core.Device | None, old: usb.core.Device) -> bool | None:
    """Compares the numbers that the computer gave to the devices."""
    is_old = device and (device.bus, device.address) == (old.bus, old.address)
    return None if is_old else True


class Client:
    """A running client, and the lines that it prints."""

    def __init__(self, *arguments: str, **environment: str) -> None:
        """Starts the client. Its log appears only after a failure, because it is long."""
        self.name = arguments[0]
        self.log: collections.deque[str] = collections.deque(maxlen=200)
        self.lines: queue.Queue[str] = queue.Queue()
        self.process = subprocess.Popen(
            [CLIENT, *arguments],
            env={**os.environ, "RUST_LOG": "iroh=debug", **environment},
            stdout=subprocess.PIPE,
            stderr=subprocess.PIPE,
            text=True,
        )
        threading.Thread(target=self.read, daemon=True).start()
        threading.Thread(target=self.log.extend, args=(self.process.stderr,), daemon=True).start()

    def read(self) -> None:
        """Shows each line."""
        for line in self.process.stdout:
            print(f"{self.name}: {line}", end="", flush=True)
            self.lines.put(line)

    def show_log(self) -> None:
        """Shows the errors, and what the client logged before them."""
        print(f"The log of {self.name}:", "".join(self.log), sep="\n", flush=True)

    def wait_for_line(self, text: str) -> str:
        """Waits until the client prints this."""
        while text not in (line := self.lines.get(timeout=30)):
            pass
        return line


def use(first_seen: float) -> None:
    """Waits for the device, and checks it."""
    device = wait_for("the device appears", lent_device)
    print(f"MEASURED {time.monotonic() - first_seen:.1f} s until the device appears", flush=True)
    if not IS_LINUX:
        # macOS shows the device a moment before programs can use it.
        time.sleep(0.5)
    check_device(device)


class Server(http.server.BaseHTTPRequestHandler):
    """Takes the place of the control plane. All computers that log in belong to the same user."""

    computers: ClassVar[dict[str, str]] = {}

    def do_POST(self) -> None:
        """Adds a computer."""
        login = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
        self.computers[login["key"]] = login["name"]
        self.reply({"token": "token", "user": "anna"})

    def do_GET(self) -> None:
        """Gives the directory."""
        computers = [
            {"key": key, "name": name, "userId": "1"} for key, name in self.computers.items()
        ]
        users = [{"id": "1", "name": "anna"}]
        self.reply(
            {"computers": computers, "members": [], "teams": [], "userId": "1", "users": users}
        )

    def reply(self, answer: object) -> None:
        """Sends JSON."""
        body = json.dumps(answer).encode()
        self.send_response(200)
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)

    def log_message(self, *_: object) -> None:
        """Keeps the output short."""


class Clients:
    """Starts clients with the simulated device, and stops them at the end."""

    def __init__(self, directory: pathlib.Path) -> None:
        """Starts nothing yet."""
        self.directory = directory
        self.running: list[Client] = []

    def start(self, *arguments: str, home: str = "") -> Client:
        """Starts a client with its own home directory."""
        (self.directory / home).mkdir(exist_ok=True)
        environment = {"HOME": str(self.directory / home), "UNPLUG": str(self.directory / "unplug")}
        client = Client(*arguments, **environment)
        self.running.append(client)
        return client

    def unplug(self) -> None:
        """Disconnects the original device. On macOS it returns after a moment."""
        if IS_LINUX:
            modprobe("-r", "g_zero")
        else:
            (self.directory / "unplug").touch()

    def plug(self) -> None:
        """Connects the original device again."""
        if IS_LINUX:
            modprobe("g_zero", "loopdefault=1")


@contextlib.contextmanager
def clients() -> Iterator[Clients]:
    """Shows what happened if the test fails, and always stops the clients."""
    with tempfile.TemporaryDirectory() as directory:
        started = Clients(pathlib.Path(directory))
        try:
            yield started
        except BaseException:
            for client in started.running:
                client.show_log()
            if IS_LINUX:
                messages = subprocess.run(["dmesg"], capture_output=True, text=True, check=True)
                print(*messages.stdout.splitlines()[-60:], sep="\n", flush=True)
            raise
        finally:
            for client in started.running:
                client.process.kill()


TYPE = f"{VENDOR:04x}:{PRODUCT:04x}"
DEVICE = [TYPE] if IS_LINUX else ["--helper", str(HERE / "simulated_helper.py")]


def use_again(started: Clients, borrower: Client) -> None:
    """Uses the device, disconnects and connects it, and uses it again."""
    use(time.monotonic())
    old = lent_device()
    started.unplug()
    borrower.wait_for_line("disconnected")
    started.plug()
    # Its number is new, also if the old device never seemed to be away.
    wait_for("the old device is gone", lambda: is_other(lent_device(), old))
    use(time.monotonic())


def wait_for_return() -> None:
    """Waits until only the lender has the device."""
    wait_for("the device disappears", lambda: None if lent_device() else True)


def lend_with_code() -> None:
    """Lends the device, and stops the loan."""
    with clients() as started:
        borrower = started.start("request")
        code = borrower.wait_for_line("yoinkport lend").split()[-1]
        lender = started.start("lend", code, *DEVICE)
        use_again(started, borrower)
        lender.process.terminate()
        borrower.wait_for_line("stopped the loan")
        wait_for_return()
        assert borrower.process.wait(10) == 0
        if IS_LINUX:
            wait_for("the lender has its device again", is_returned)


def share_with_own_computer() -> None:
    """Shares the device. The other computer uses it three times."""
    server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), Server)
    threading.Thread(target=server.serve_forever, daemon=True).start()
    address = f"http://127.0.0.1:{server.server_port}"
    with clients() as started:
        for home in ("studio", "laptop"):
            login = started.start("login", "ABCD", "--name", home, "--server", address, home=home)
            login.wait_for_line("account of anna")
        services = {home: started.start("service", home=home) for home in ("studio", "laptop")}
        for service in services.values():
            service.wait_for_line("The service runs")
        share = started.start("share", *DEVICE, home="studio")
        share.wait_for_line("shared")

        def is_listed(state: str) -> bool | None:
            environment = {**os.environ, "HOME": str(started.directory / "laptop")}
            command = [CLIENT, "devices"]
            devices = subprocess.run(
                command, env=environment, capture_output=True, text=True, check=True
            )
            print(devices.stdout, flush=True)
            return True if state in devices.stdout else None

        wait_for("the laptop sees the device", lambda: is_listed("free"))
        borrower = started.start("connect", TYPE, home="laptop")
        use_again(started, borrower)
        assert is_listed("used by laptop")
        borrower.process.terminate()
        share.wait_for_line("returned the device")
        wait_for_return()

        borrower = started.start("connect", TYPE, "--from", "studio", home="laptop")
        use(time.monotonic())
        share.process.terminate()
        borrower.wait_for_line("ended the loan")
        wait_for_return()
        assert borrower.process.wait(10) == 0
        if IS_LINUX:
            wait_for("the studio has its device again", is_returned)

        share = started.start("share", *DEVICE, home="studio")
        share.wait_for_line("shared")
        borrower = started.start("connect", TYPE, home="laptop")
        use(time.monotonic())
        # The laptop learns immediately that the loan is over, and does not try to continue it.
        services["studio"].process.terminate()
        borrower.wait_for_line("ended the loan")
        wait_for_return()
        assert borrower.process.wait(10) == 0
        assert share.process.wait(10) == 1
        services["laptop"].process.terminate()
        assert services["laptop"].process.wait(10) == 0


def main() -> None:
    """Runs both tests."""
    if IS_LINUX:
        modprobe("vhci-hcd")
        modprobe("dummy_hcd")
        modprobe("g_zero", "loopdefault=1")
    lend_with_code()
    share_with_own_computer()
    print("PASSED", flush=True)


main()
