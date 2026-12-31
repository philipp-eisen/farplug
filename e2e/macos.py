# /// script
# requires-python = ">=3.14"
# dependencies = ["libusb-package==1.0.30.0", "pyusb==1.3.1", "websockets==16.0"]
# ///
"""Lends a simulated USB device through a real browser and uses it on the same Mac.

The Mac has both sides. `usbip.app` connects the simulated device, as a person does with a cable.
The program then uses `usbip.app` for the copy.
"""

import contextlib
import itertools
import json
import pathlib
import subprocess
import tempfile
import urllib.parse
from collections.abc import Iterator

import libusb_package
import usb.core
import usb.util
from websockets.sync.client import connect

import simulated_device
from shared import check_device, start_program, wait_for

CLIENT = "/Applications/usbip.app/Contents/MacOS/usbip-macos"
BROWSER = "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome"
VENDOR, PRODUCT = simulated_device.VENDOR, simulated_device.PRODUCT

# The browser would also lend the copy, which has the same identity. It appears after the original.
IGNORE_COPIES = """
  let count = 0;
  navigator.usb.addEventListener("connect", (event) => {
    count += 1;
    if (count % 2 === 0) event.stopImmediatePropagation();
  });
"""


def devices() -> list[usb.core.Device]:
    """Finds the simulated device and its copy."""
    backend = libusb_package.get_libusb1_backend()
    return list(usb.core.find(find_all=True, idVendor=VENDOR, idProduct=PRODUCT, backend=backend))


def free_copy(original: usb.core.Device) -> usb.core.Device | None:
    """Finds the copy when no other program has it open. The browser looks at each new device."""
    for device in devices():
        if device.bus != original.bus:
            try:
                device.set_configuration()
            except usb.core.USBError:
                usb.util.dispose_resources(device)
            else:
                return device
    return None


@contextlib.contextmanager
def running(command: list[str], **options: object) -> Iterator[subprocess.Popen]:
    """Stops the program at the end."""
    process = subprocess.Popen(command, **options)
    try:
        yield process
    finally:
        process.terminate()
        process.wait()


def write_profile(profile: pathlib.Path, link: str) -> None:
    """Lets the page use the device without a question."""
    origin = "{0.scheme}://{0.hostname}:{1}".format(
        parts := urllib.parse.urlsplit(link), parts.port or 443
    )
    device = {
        "name": simulated_device.STRINGS[1],
        "product-id": PRODUCT,
        "serial-number": simulated_device.STRINGS[2],
        "vendor-id": VENDOR,
    }
    grants = {f"{origin},*": {"setting": {"chosen-objects": [device]}}}
    preferences = profile / "Default/Preferences"
    preferences.parent.mkdir()
    preferences.write_text(
        json.dumps({"profile": {"content_settings": {"exceptions": {"usb_chooser_data": grants}}}})
    )


@contextlib.contextmanager
def browser(link: str) -> Iterator[None]:
    """Opens the link."""
    with tempfile.TemporaryDirectory(ignore_cleanup_errors=True) as directory:
        profile = pathlib.Path(directory)
        write_profile(profile, link)
        options = ["--headless", "--remote-debugging-port=0", f"--user-data-dir={profile}"]
        port_file = profile / "DevToolsActivePort"
        with running([BROWSER, *options, "about:blank"], stderr=subprocess.DEVNULL):
            port, path = wait_for(
                "the browser starts",
                lambda: port_file.read_text().split() if port_file.exists() else None,
            )
            with connect(f"ws://127.0.0.1:{port}{path}") as socket:
                open_page(socket, link)
                yield


def open_page(socket: object, link: str) -> None:
    """Loads the page through the debugger of the browser."""
    numbers = itertools.count()

    def call(method: str, session: str | None = None, **parameters: object) -> dict:
        number = next(numbers)
        message = {"id": number, "method": method, "params": parameters}
        socket.send(json.dumps(message | ({"sessionId": session} if session else {})))
        while (answer := json.loads(socket.recv(30))).get("id") != number:
            pass
        return answer["result"]

    target = call("Target.createTarget", url="about:blank")["targetId"]
    session = call("Target.attachToTarget", targetId=target, flatten=True)["sessionId"]
    call("Page.enable", session)
    call("Page.addScriptToEvaluateOnNewDocument", session, source=IGNORE_COPIES)
    call("Page.navigate", session, url=link)
    title = "Lend a USB device"
    wait_for(
        "the page loads",
        lambda: (
            True
            if call("Runtime.evaluate", session, expression="document.title")["result"]["value"]
            == title
            else None
        ),
    )


def lend_and_use(port: int) -> None:
    """Connects the device, uses its copy, and disconnects it."""
    attach = [CLIENT, "--remote", "127.0.0.1", "--tcp-port", str(port), "attach"]
    with running([*attach, "--busid", simulated_device.BUS_ID]):
        original = wait_for("the device is connected", lambda: next(iter(devices()), None))
        copy = wait_for("the device appears", lambda: free_copy(original))
        print("APPEARED", copy.product, flush=True)
        check_device(copy)
    wait_for("the device disappears", lambda: None if devices() else True)


def main() -> None:
    """Lends the device twice, because it must also work after a new connection."""
    port = simulated_device.start()
    program, link = start_program()
    try:
        with browser(link):
            lend_and_use(port)
            lend_and_use(port)
        print("PASSED", flush=True)
    finally:
        program.terminate()
        print(program.communicate()[1])


main()
