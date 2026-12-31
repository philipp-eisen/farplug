"""The parts of the test that are the same on each operating system."""

import contextlib
import os
import pathlib
import re
import subprocess
import sys
import tempfile
import time
from collections.abc import Callable

import usb.core
import usb.util

from simulated_device import PRODUCT, VENDOR

HERE = pathlib.Path(__file__).parent
ORIGIN = pathlib.Path(tempfile.gettempdir()) / "usb-tunnel-origin"
DEADLINE_SECONDS = 30
IS_PUBLIC = "--public" in sys.argv


def wait_for[Found](what: str, probe: Callable[[], Found | None]) -> Found:
    """Repeats the probe until it finds something."""
    deadline = time.monotonic() + DEADLINE_SECONDS
    while time.monotonic() < deadline:
        if (found := probe()) is not None:
            return found
        time.sleep(0.05)
    raise TimeoutError(what)


def modprobe(*arguments: str) -> None:
    """Loads or unloads a kernel module."""
    subprocess.run(["modprobe", *arguments], check=True)


def load_virtual_ports() -> None:
    """Loads the driver for lent devices, and keeps the kernel's own away from the test device."""
    pathlib.Path("/etc/modprobe.d/usbtest.conf").write_text("blacklist usbtest\n")
    modprobe("vhci-hcd")


def find_device(controller: str) -> usb.core.Device | None:
    """Finds the device that is connected to this USB controller."""
    for device in usb.core.find(find_all=True, idVendor=VENDOR, idProduct=PRODUCT):
        bus = pathlib.Path(f"/sys/bus/usb/devices/usb{device.bus}").resolve()
        if controller in str(bus):
            return device
    return None


def link_in(line: str) -> str | None:
    """Shows a line of the program, and gives the link if the line has it."""
    print(line, end="", flush=True)
    found = re.search(r"https://\S+", line)
    return found and found[0]


def start_program() -> tuple[subprocess.Popen, str]:
    """Starts the program and gives the link that the browser can open."""
    environment = {**os.environ, "E2E_ORIGIN": str(ORIGIN)}
    if not IS_PUBLIC:
        environment["PATH"] = f"{HERE / 'fake-bin'}:{environment['PATH']}"
    program = subprocess.Popen(
        [HERE.parent / "dist/usb-tunnel"], env=environment, stderr=subprocess.PIPE, text=True
    )
    started = time.monotonic()
    link = next(found for line in program.stderr if (found := link_in(line)))
    print(f"MEASURED {time.monotonic() - started:.1f} s until the link works", flush=True)
    if IS_PUBLIC:
        return program, link
    return program, ORIGIN.read_text().strip() + "/" + link.rsplit("/", 1)[1]


def endpoints(device: usb.core.Device) -> tuple[usb.core.Endpoint, usb.core.Endpoint]:
    """Gives the endpoint for writes and the one for reads."""
    interface = device.get_active_configuration()[(0, 0)]
    return tuple(
        usb.util.find_descriptor(
            interface,
            custom_match=lambda e, d=direction: (
                usb.util.endpoint_direction(e.bEndpointAddress) == d
            ),
        )
        for direction in (usb.util.ENDPOINT_OUT, usb.util.ENDPOINT_IN)
    )


def check_echo(output: usb.core.Endpoint, source: usb.core.Endpoint) -> None:
    """The device sends back what it receives."""
    for size in (1, 63, 64, 511, 513, 4000, 16383):
        sent = os.urandom(size)
        assert output.write(sent) == size
        assert source.read(16384).tobytes() == sent, f"echo of {size} bytes"


def check_timeout_loses_nothing(output: usb.core.Endpoint, source: usb.core.Endpoint) -> None:
    """Cancels reads, and then expects all data."""
    for _ in range(3):
        with contextlib.suppress(usb.core.USBTimeoutError):
            source.read(16384, timeout=100)
            sys.exit("A read without data must time out.")
    for number in range(5):
        output.write(bytes([number]) * 100)
    for number in range(5):
        assert source.read(16384).tobytes() == bytes([number]) * 100, "data after a timeout"


def check_smaller_read_after_timeout(output: usb.core.Endpoint, source: usb.core.Endpoint) -> None:
    """Cancels a large read, and then takes its data with smaller ones."""
    sent = os.urandom(1000)
    with contextlib.suppress(usb.core.USBTimeoutError):
        source.read(16384, timeout=100)
    output.write(sent)
    received = source.read(512).tobytes() + source.read(512).tobytes()
    assert received == sent, "smaller reads after a timeout"


def check_configurations(device: usb.core.Device) -> None:
    """Changes to the configuration that sends zeros, and back to the one that sends an echo."""
    echo, zeros = (configuration.bConfigurationValue for configuration in device)
    usb.util.dispose_resources(device)
    device.set_configuration(zeros)
    _, source = endpoints(device)
    assert source.read(4096).tobytes() == bytes(4096), "the other configuration"
    usb.util.dispose_resources(device)
    device.set_configuration(echo)
    check_echo(*endpoints(device))


def measure(output: usb.core.Endpoint, source: usb.core.Endpoint) -> None:
    """Prints the time of one write and read."""
    count, size = 200, 16383
    sent = os.urandom(size)
    started = time.monotonic()
    for _ in range(count):
        output.write(sent)
        assert len(source.read(16384)) == size
    elapsed = time.monotonic() - started
    print(f"MEASURED {elapsed / count * 1000:.2f} ms for each write and read of 16 KiB", flush=True)


def check_device(device: usb.core.Device) -> None:
    """Uses everything that programs do with a device.

    The device sends back what it receives in one configuration, and sends zeros in the other.
    """
    device.set_configuration()
    output, source = endpoints(device)
    check_echo(output, source)
    check_timeout_loses_nothing(output, source)
    check_smaller_read_after_timeout(output, source)
    measure(output, source)
    check_configurations(device)
