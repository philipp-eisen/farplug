# USB tunnel

Ask someone to connect a USB device to their computer, and use it as if it were connected to yours.

1. You start `usb-tunnel` and send the link that it prints. Cloudflare can take some minutes to publish the link.
2. The other person opens the link in Chrome or Edge, connects the device, and selects it on the page. They install nothing.
3. The device appears in `lsusb` or in System Information, and your normal programs work with it.

## Install

You need [`cloudflared`](https://github.com/cloudflare/cloudflared) and `curl`. The other person can use macOS, Windows, Linux or ChromeOS.

### Linux

You need the kernel module `vhci-hcd`, which most distributions include.

```sh
mkdir -p ~/.local/bin
curl -fL https://github.com/philipp-eisen/usb-tunnel/releases/latest/download/usb-tunnel-linux-x86_64 -o ~/.local/bin/usb-tunnel
chmod +x ~/.local/bin/usb-tunnel
usb-tunnel
```

The program asks for `sudo` once after each restart of the computer, to turn on the virtual USB ports.

### macOS

You need a Mac with Apple silicon. Apple lets only programs with a special permission make virtual USB ports. [`usbip.app`](https://github.com/karstx/usbip-macos/releases) by Karolis Stasaitis has this permission. Put it in `/Applications`. You do not have to open it, because `usb-tunnel` starts it for each device.

```sh
mkdir -p ~/.local/bin
curl -fL https://github.com/philipp-eisen/usb-tunnel/releases/latest/download/usb-tunnel-macos-arm64 -o ~/.local/bin/usb-tunnel
chmod +x ~/.local/bin/usb-tunnel
usb-tunnel
```

## Devices

Phones, development boards, debuggers, printers and other devices with their own protocol can work.

Browsers do not lend keyboards, mice, USB sticks, cameras, audio devices, Bluetooth adapters, smart cards and security keys. Devices that need isochronous transfers do not work either.

If a program on the other computer uses the device, the page says so and waits. On Windows, the device needs the WinUSB driver.

### iPhone and iPad

1. Install `libimobiledevice` and `ideviceinstaller` on your computer. Linux also needs `usbmuxd`.
2. If the page says that another program uses the phone, the other person runs the command on the page. macOS starts `usbmuxd` again by itself, so the command can be necessary more than once.
3. The other person taps Trust on the phone.
4. Run `ideviceinstaller install App.ipa`. The app must be signed for this phone.

## Security

Everyone who has the link can connect any USB device to your computer, also a malicious one. Send it only to a person that you trust, and stop the program when you are done. The link has a random 128-bit path and stops working when the program ends.
