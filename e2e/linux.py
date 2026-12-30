"""Lends a simulated USB device through a real browser and uses it on the other side.

The kernel of the virtual machine has both sides. `dummy_hcd` with `g_zero` is the device that a
person connects, and `vhci-hcd` is where it must appear.
"""

import json
import os
import pathlib
import re
import subprocess
import urllib.request

import usb.core

from shared import check_device, start_program, wait_for

VENDOR, PRODUCT = 0x0525, 0xA4A0
POLICY = pathlib.Path("/etc/chromium/policies/managed/usb.json")
DEBUG_PORT = 9222
NOBODY = 65534
BROWSER_LOG = pathlib.Path("/tmp/chromium.log")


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


def prepare_kernel() -> None:
    """Turns on both sides, and keeps the kernel's own driver away from the test device."""
    pathlib.Path("/etc/modprobe.d/usbtest.conf").write_text("blacklist usbtest\n")
    modprobe("vhci-hcd")
    modprobe("dummy_hcd")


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
    check_device(device)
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
