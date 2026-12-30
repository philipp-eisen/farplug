"""Lends a simulated USB device through a real browser and uses it on the other side.

The kernel of the virtual machine has both sides. `dummy_hcd` with `g_zero` is the device that a
person connects, and `vhci-hcd` is where it must appear.
"""

import contextlib
import json
import os
import pathlib
import re
import subprocess
import sys
import time
import urllib.request
from collections.abc import Callable

import usb.core
import usb.util

HERE = pathlib.Path(__file__).parent
VENDOR, PRODUCT = 0x0525, 0xA4A0
ORIGIN = pathlib.Path("/tmp/origin")
POLICY = pathlib.Path("/etc/chromium/policies/managed/usb.json")
DEADLINE_SECONDS = 30
DEBUG_PORT = 9222
NOBODY = 65534
BROWSER_LOG = pathlib.Path("/tmp/chromium.log")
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


def page_is_loaded() -> bool | None:
    """Asks the browser for the titles of its tabs."""
    try:
        with urllib.request.urlopen(f"http://127.0.0.1:{DEBUG_PORT}/json") as tabs:
            return True if b"Lend a USB device" in tabs.read() else None
    except OSError:
        return None


def find_device(controller: str) -> usb.core.Device | None:
    """Finds the device that is connected to this USB controller."""
    for device in usb.core.find(find_all=True, idVendor=VENDOR, idProduct=PRODUCT):
        bus = pathlib.Path(f"/sys/bus/usb/devices/usb{device.bus}").resolve()
        if controller in str(bus):
            return device
    return None


def original_node() -> str | None:
    """The browser gets only this device, because it would also lend the copy."""
    device = find_device("dummy_hcd")
    return device and f"/dev/bus/usb/{device.bus:03}/{device.address:03}"


def lent_device() -> usb.core.Device | None:
    """Finds the copy, which the program made."""
    return find_device("vhci_hcd")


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


def prepare_kernel() -> None:
    """Turns on both sides, and keeps the kernel's own driver away from the test device."""
    pathlib.Path("/etc/modprobe.d/usbtest.conf").write_text("blacklist usbtest\n")
    modprobe("vhci-hcd")
    modprobe("dummy_hcd")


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


def start_browser(link: str) -> subprocess.Popen:
    """Opens the link in a browser that may use the device without a question."""
    grant = {"devices": [{"vendor_id": VENDOR, "product_id": PRODUCT}], "urls": [link]}
    POLICY.parent.mkdir(parents=True, exist_ok=True)
    POLICY.write_text(json.dumps({"WebUsbAllowDevicesForUrls": [grant]}))
    as_nobody = ["setpriv", f"--reuid={NOBODY}", f"--regid={NOBODY}", "--clear-groups"]
    options = [
        "--headless",
        "--no-sandbox",
        "--disable-gpu",
        "--enable-logging=stderr",
        f"--remote-debugging-port={DEBUG_PORT}",
        "--user-data-dir=/tmp/chromium",
    ]
    with BROWSER_LOG.open("w") as log:
        browser = subprocess.Popen(
            [*as_nobody, "chromium", *options, link], stderr=log, env={**os.environ, "HOME": "/tmp"}
        )
    wait_for("the page loads", page_is_loaded)
    return browser


def lend_and_use() -> None:
    """Connects the device, uses it on the other side, and disconnects it."""
    modprobe("g_zero", "loopdefault=1")
    os.chown(wait_for("the device is connected", original_node), NOBODY, NOBODY)
    device = wait_for("the device appears", lent_device)
    print("APPEARED", device.product, flush=True)
    device.set_configuration()
    output, source = endpoints(device)
    check_echo(output, source)
    check_timeout_loses_nothing(output, source)
    check_smaller_read_after_timeout(output, source)
    measure(output, source)
    check_configurations(device)
    modprobe("-r", "g_zero")
    wait_for("the device disappears", lambda: None if lent_device() else True)


def main() -> None:
    """Lends the device twice, because it must also work after a new connection."""
    prepare_kernel()
    program, link = start_program()
    try:
        browser = start_browser(link)
        lend_and_use()
        lend_and_use()
        browser.terminate()
        print("PASSED", flush=True)
    finally:
        program.terminate()
        print(program.communicate()[1])
        if BROWSER_LOG.exists():
            print(*re.findall(r".*CONSOLE.*", BROWSER_LOG.read_text()), sep="\n")


main()
