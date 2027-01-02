# /// script
# requires-python = ">=3.14"
# dependencies = ["libusb-package==1.0.30.0", "pyusb==1.3.1"]
# ///
"""Lends a simulated USB device from one client to another on the same computer, and uses it.

On Linux the kernel simulates the device, and the helper of the client takes it from there. This
runs in a virtual machine, because it changes the kernel. On macOS another helper simulates
the device.
"""

import collections
import os
import pathlib
import queue
import subprocess
import sys
import tempfile
import threading
import time

import usb.core

from shared import check_device, find_device, modprobe, wait_for
from simulated_device import PRODUCT, VENDOR

HERE = pathlib.Path(__file__).parent
CLIENT = HERE.parent / "client/target/debug/farplug"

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


def main() -> None:
    """Lends the device, disconnects and connects it, and stops the loan."""
    if IS_LINUX:
        modprobe("vhci-hcd")
        modprobe("dummy_hcd")
        modprobe("g_zero", "loopdefault=1")
    with tempfile.TemporaryDirectory() as directory:
        unplug = pathlib.Path(directory) / "unplug"
        clients = [Client("request")]
        borrower = clients[0]
        try:
            code = borrower.wait_for_line("farplug lend").split()[-1]
            started = time.monotonic()
            device = (
                [f"{VENDOR:04x}:{PRODUCT:04x}"]
                if IS_LINUX
                else ["--helper", str(HERE / "simulated_helper.py")]
            )
            lender = Client("lend", code, *device, UNPLUG=str(unplug))
            clients.append(lender)
            use(started)
            old = lent_device()
            if IS_LINUX:
                modprobe("-r", "g_zero")
            else:
                unplug.touch()
            borrower.wait_for_line("disconnected")
            if IS_LINUX:
                modprobe("g_zero", "loopdefault=1")
            # Its number is new, also if the old device never seemed to be away.
            wait_for("the old device is gone", lambda: is_other(lent_device(), old))
            use(time.monotonic())
            lender.process.terminate()
            borrower.wait_for_line("stopped the loan")
            wait_for("the device disappears", lambda: None if lent_device() else True)
            assert borrower.process.wait(10) == 0
            if IS_LINUX:
                wait_for("the lender has its device again", is_returned)
            print("PASSED", flush=True)
        except BaseException:
            for client in clients:
                client.show_log()
            if IS_LINUX:
                messages = subprocess.run(["dmesg"], capture_output=True, text=True, check=True)
                print(*messages.stdout.splitlines()[-60:], sep="\n", flush=True)
            raise
        finally:
            for client in clients:
                client.process.kill()


main()
