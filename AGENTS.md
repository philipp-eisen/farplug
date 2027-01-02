# Yoinkport

A web page lends a USB device to another computer, where the device looks like a local one.

- `page/` runs in the browser of the person who has the device. It answers USB/IP requests with WebUSB. It is TypeScript with Effect.
- `host/` runs on the computer that uses the device. It serves the page, opens a temporary Cloudflare link, and gives the USB/IP connection to the driver. This is `vhci-hcd` on Linux and the program `usbip.app` on macOS. It is Blood.
- `client/` is the new client, which has a program on both computers and connects them directly. It is Rust, and `helper/` has the part that needs administrator rights. `docs/design.md` describes where this goes. It will replace `host/`.
- `server/` is the control plane, a Cloudflare Worker with the users, teams and computers. It is TypeScript with Effect.
- `e2e/` tests all parts with a simulated USB device, on Linux in a virtual machine.

The host does not look into the USB/IP data, and it knows nothing about types of devices. Keep it so.

## Rules

- Breaking changes are always fine. Choose simplicity over backward compatibility, always. There are no old versions to support.
- Merge to `main` as soon as a change is ready. Always deploy from `main`. Each merge publishes a release.
- Use Effect only where JavaScript is necessary, which is the page and the server. Write native code in Rust. The old `host/` stays in Blood until the client replaces it.
- Make an invariant a type or a lint rule, not a sentence in this file. All lint rules are errors. Turn a rule off only in `.oxlintrc.jsonc`, with the reason next to it.
- All code here is our own. Use the code of similar projects only for inspiration, and do not copy it. Open source libraries as dependencies are fine.
- This repository is public. Keep personal data and the names of private projects out.

## Commands

- `bun run build` builds the page, the server and the program `dist/yoinkport`, and `bun run build:client` builds the client. Run both before `check`, because the host includes the built page and the test of the server runs the built server and client.
- `bun run deploy` puts the server online at https://yoinkport.com. It needs `CLOUDFLARE_API_TOKEN`. The setting "Always Use HTTPS" of the domain is on, because the cookies need HTTPS.
- `bun run check` runs the formatter, type checks, lint rules and unit tests of both parts.
- `bun run test:e2e` runs the test for this operating system. Linux needs Docker and KVM. macOS needs `uv`, Chrome and `/Applications/usbip.app`. `bun run test:e2e:client` does the same for the client, after `bun run build:client`. It needs the internet. Add `--public` to use a real Cloudflare link.
