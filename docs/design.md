# Design: a network for USB devices

Status: proposal. Nothing here is built yet, except where the text says so.

People install a client on their computers and sign in. Each computer can share its USB devices with the other computers of its network, and a shared device looks like a local one there. A person who has no client can lend a device one time, through a link. This is today's feature.

## What people do

```
$ usb-tunnel login                      # opens the browser, adds this computer to your network
$ usb-tunnel share "iPhone"             # your own computers can now use it
$ usb-tunnel share "iPhone" --network   # all members can use it
$ usb-tunnel list
COMPUTER   DEVICE            STATE
studio     iPhone            free
lab        J-Link            used by sam
$ usb-tunnel connect "iPhone"           # the device is now local
$ usb-tunnel request                    # prints a link for one loan, needs no account on the other side
```

The macOS app does the same from the menu bar. On the web page, a person manages the members and computers of a network and invites people.

## Terms and rules

| Term | Meaning | Rule |
|---|---|---|
| User | A person who signed in | Can be a member of more than one network |
| Network | A group of users | Has at least one owner. Only owners invite and remove members |
| Computer | One installed client. Its identity is a public key, and the private key never leaves the computer | Belongs to one user and one network |
| Share | Who can use one device: nobody, my computers, or the network | The lending computer stores it and enforces it. The default is nobody |
| Loan | One computer uses one device | A device has at most one loan. The lender can end it at any time |
| Invitation | A link that makes one user a member | Works once and expires |
| Request | A link for one loan to the computer that made it | Works once and expires. It gives no access to the network |

```rust
enum Audience { Nobody, MyComputers, Network }

enum DeviceState {
    Free,
    Lent { to: ComputerId, since: Instant },
    /// The connection or the cable is gone. The same computer can continue until the time is over.
    Interrupted { to: ComputerId, until: Instant },
}

/// The only two ways to get a loan.
enum Permission { Member(ComputerId), Request(RequestSecret) }
```

## Parts

```
 app or command line ── local socket ── service ═══ iroh, encrypted ═══ service ── app or command line
                                           │                               │
                                           └──────── control plane ────────┘
                                             users, networks, computers
```

**Core.** A Rust library with all rules above, the USB/IP protocol, and access to devices. It gives a snapshot of its state and accepts commands. It has no user interface.

**Service.** The core in a background process with administrator rights, because both macOS and Linux need them to take a device and to make a virtual one. The app and the command line are small programs that show the snapshot and send commands on a local socket. So a new native client needs no USB or network code.

**Control plane.** A web server with a database. It knows users, networks, invitations and the public keys of computers. It gives each computer the list of the other computers in its network. It never sees USB data, device names or shares. TypeScript with Effect, on Cloudflare.

**Relay.** iroh connects two computers directly when it can. If it cannot, encrypted data goes through our `iroh-relay`, which asks the control plane if a computer may use it.

**Request page.** The page from today, but on our own address. It speaks the same iroh protocol as a computer, through the relay. This removes `cloudflared` and its wait of up to some minutes. The secret is in the part of the link after `#`, which browsers do not send to a server.

## Security

- The lending computer decides about each loan. A stolen control plane database alone gives no access, because private keys are not in it.
- An attacker who controls the running control plane can add a computer to a network, and then use devices that are shared with the network. A later version can let computers sign new members, as Tailscale does with Tailnet Lock.
- A removed computer loses access when the others get the new list. They ask every 30 seconds, and stop accepting members if they get no answer for 24 hours.
- A USB device can attack the computer that uses it, for example as a hidden keyboard. So nothing connects without a command on the receiving computer. For a request, that computer shows the kind of the device first and refuses keyboards and mice.

## Measurements

One prototype, two Macs in the same Wi-Fi, iroh 1.7.0, 2026-12-31. The speed is that of the Wi-Fi, so these numbers only show that iroh is not the limit.

| Connection | Ready after | Median round trip | Speed |
|---|---|---|---|
| Direct | 1.1 s | 11 ms | 12 to 25 MB/s |
| Our own relay, in the same Wi-Fi | 0.3 s | 12 ms | 10 to 26 MB/s |
| Free public relay | 1.2 s | 53 ms | Did not finish 6 MB in about 55 s |

So the product needs its own relay. The free ones are also [only for development and hobby use](https://docs.iroh.computer/iroh-services/relays/public.md).

## Not proven

- A direct connection between two different home or office networks, and its speed.
- iroh in the browser with WebUSB.
- The service with administrator rights from a signed app, and `usbip.app` below it.
- Apple's permission to make virtual USB devices. `usbip.app` has it, but has no license, so we cannot distribute it. Until we have our own permission, each Mac user who receives devices must install `usbip.app`.

## Alternatives

- **Tailscale for the connections.** Every person needs a second account, and a computer in another tailnet cannot connect.
- **All data through our server.** Simpler, but each byte costs money and time, and the server could read it.
- **The core in Blood.** It is what we have, and a test showed that Swift can call it. But iroh is a Rust library, so Blood needs a Rust layer anyway. Blood also describes its own cryptography as not for production, and its Windows support as experimental. About 1,000 lines move to Rust.
- **A library inside each app instead of a service.** The app would need administrator rights, and devices would disconnect when it closes.

## Steps

Each step is useful alone.

1. **Core, service and command line for macOS and Linux**, with `request` and `lend` between two installed clients. No accounts. It replaces the trial program for iPhones.
2. **Control plane** with sign-in, networks, invitations and computers, then `share`, `list` and `connect`.
3. **macOS app**, signed and notarized.
4. **Request page on our own address**, for people without a client. Then delete `cloudflared` and the Blood host.
