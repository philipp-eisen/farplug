# Design: USB devices for a team

Status: in work. `client/` has `request` and `lend` between two computers. macOS and Linux can lend and receive. `server/` is the control plane with sign-in, teams, invitations and computers, at https://yoinkport.com. `yoinkport login` adds a computer. With `yoinkport service`, the computers of a user and of a team share devices with `share`, `devices` and `connect`. The approval of a new computer by another one, the start of the service with the computer and the app do not exist yet. Our relay works, but the client still uses the public ones.

People install a client on their computers and sign in. Each computer can share its USB devices with the other computers of the same user and of the teams of this user, and a shared device looks like a local one there. A person who has no client can lend a device one time, through a link. This is today's feature.

## What people do

```
$ yoinkport login ABCD-EFGH-JKMN       # adds this computer, with the code from the web page
$ yoinkport computers                  # all computers that can share with this one
$ yoinkport service                    # runs in the background later
$ yoinkport share                      # your own computers can now use the iPhone of this computer
$ yoinkport share --team Lab           # all members can use it too
$ yoinkport devices
COMPUTER   USER   DEVICE               STATE
studio     anna   iPhone (05ac:12a8)   free
lab        sam    J-Link (1366:0105)   used by laptop
$ yoinkport connect iPhone             # a device of your own computer is now local
$ yoinkport connect J-Link --from sam/lab
$ yoinkport request                    # prints a link for one loan, needs no account on the other side
```

The macOS app does the same from the menu bar. On the web page, a person manages computers and teams and invites people.

## Our own code

We write all parts of the product ourselves. The code of similar projects is only for inspiration, and we do not copy it. Open source libraries such as iroh are dependencies, with a license that allows it.

## Terms and rules

| Term       | Meaning                                                                                           | Rule                                                                                                                 |
| ---------- | ------------------------------------------------------------------------------------------------- | -------------------------------------------------------------------------------------------------------------------- |
| User       | A person who signed in                                                                            | Can be a member of more than one team                                                                                |
| Team       | A group of users                                                                                  | Has at least one owner. Only owners invite and remove members                                                        |
| Computer   | One installed client. Its identity is a public key, and the private key never leaves the computer | Belongs to one user, not to a team                                                                                   |
| Device     | Vendor, product and serial number, as the lending computer sees them                              | Without a serial number, it is a new device after each unplug, and nobody can use it until its owner shares it again |
| Share      | Who can use one device                                                                            | The lending computer stores it and enforces it. The default is nobody                                                |
| Loan       | One computer uses one device                                                                      | A device has at most one loan. The lender can end it at any time                                                     |
| Invitation | A link that makes one user a member                                                               | Works once and expires. It ends when the person who made it is no longer an owner                                    |
| Request    | A link for one loan to the computer that made it                                                  | Works once and expires. It gives no access to a team                                                                 |

```rust
/// A device that nobody can use is not shared.
enum Audience { MyComputers, Team(TeamId) }

enum State { Free, UsedBy(Computer) }
```

A share lasts as long as the command `yoinkport share` runs, and a loan as long as `yoinkport connect` runs. After a lost connection, the borrower connects again and replaces its old connection. If the lender notices the loss first, the device is free, and another computer can take it.

An iPhone disconnects and returns with another configuration when a Mac starts to use it. The loan continues if the serial number is the same, but the receiving computer sees an unplugged and a new device. The same happens after a lost connection, because USB/IP cannot continue a transfer.

## Parts

```
 app or command line ── service ═══ iroh, encrypted ═══ service ── app or command line
                       │   │                              │   │
                  helper   └───────── control plane ──────┘   helper
                                users, teams, computers
```

**Core.** A Rust library with all rules above and the USB/IP protocol. It gives a snapshot of its state and accepts commands. It has no user interface.

**Service.** The core in a background process with the rights of the user. Only this process uses the key of the computer, because iroh accepts one connection for each key. The app and the command line are small programs that show the snapshot and send commands on a local socket, which only this user can open. So a new native client needs no USB or network code.

**Helper.** A small program with administrator rights and only two functions: take one device and give its USB/IP stream, and make one virtual device from such a stream. It has no network access. On macOS it accepts only programs with our signature.

**Control plane.** A web server with a database. It knows users, teams, invitations and the public keys and names of computers. It tells each computer who the members of its user's teams are. It never sees USB data, device names or shares. TypeScript with Effect, as a Cloudflare Worker with a D1 database. People sign in with GitHub, so we keep no passwords, and we ask GitHub for no permission. The pages are HTML without scripts.

**Adding a computer.** The web page shows a code, and the person types it on the new computer. The computer signs the code with its private key. It works the same way without a browser, for example over SSH. We do not open a link from the computer in place of this, because then an attacker could send a link that adds their computer to another person's account.

**Relay.** iroh connects two computers directly when it can. If it cannot, encrypted data goes through our relay. We write it ourselves as a Cloudflare Durable Object that speaks the relay protocol of iroh. Each computer has its own object at `/relay/<public key>/`, and the others visit it there. So each computer knows the address of the others without an address directory, and there is no central server to make larger. Only the computers of the same user and of the members of a common team can visit, and a visitor can send only to the owner. The relay checks this again every five minutes. The relay is done on the server (`server/relay.ts`), but the client does not use it yet. For `yoinkport request`, the relay will need a token for a visitor without an account.

**Address service.** To connect directly, a computer must learn its public address over UDP. We use [UDP for Workers](https://developers.cloudflare.com/changelog/post/2026-12-16-inbound-udp/), which is a public beta. iroh asks with QUIC, so the Worker contains a QUIC library in WebAssembly. A prototype gave the correct address to the iroh client in `workerd` on one Mac.

iroh expects the relay and the address service under one hostname, but Cloudflare [does not allow that](https://developers.cloudflare.com/spectrum/reference/troubleshooting/) for a Worker and a UDP application. So our client must send the two kinds of traffic to two hostnames. If this fails on Cloudflare's network, one small server with the relay of iroh does both.

**Request page.** The page from today, but on our own address. It speaks the same iroh protocol as a computer, through the relay. This removes `cloudflared` and its wait of up to some minutes. Browsers cannot connect directly, so all data of such a loan goes through our relay. The public key of the receiving computer and the secret are in the part of the link after `#`, which browsers do not send to a server.

## Security

- **The lending computer decides about each loan.** It checks the permission again during the loan. When the permission ends, the loan ends.
- **A new computer needs the approval of a computer that the user already has.** That computer signs the new key, and all others check the signature. So an attacker who controls the control plane cannot get a device that is shared with "my computers". A user who loses all computers starts again with a new first one, and must share the devices again.
- **For devices that are shared with a team, people must trust the control plane.** An attacker who controls it can add a member. Signatures of the owners can close this later, as Tailscale does with Tailnet Lock.
- **A removed member loses access when the lender gets the new list.** Each computer asks every 30 seconds. After one hour without an answer, it accepts only computers of the same user.
- **People must trust the person who lends them a device.** A USB device can attack the computer that uses it, for example as a hidden keyboard. Nothing connects without a command on the receiving computer. This command must name the other person, because anybody can give a device the name of yours. This is a warning and not a protection, because a changed client can give false information.
- **A person who lends through the web page must trust our web server**, because it sends the code of the page. The page is separate from the control plane, so an attack on one does not open the other.
- **A request secret works once.** The first computer that proves it gets the loan. After that, only the identity of that computer can continue the loan.

Known gaps of the client:

- A computer that knows the public key of a lender can open connections again and again, and so keep others from asking for a device.
- If the service crashes while the helper waits for a device, the helper stays and uses the next one for a moment.

## Measurements

One prototype, two Macs in the same Wi-Fi, iroh 1.7.0, 2026-12-31. The speed is that of the Wi-Fi, so these numbers only show that iroh is not the limit.

| Connection                       | Ready after | Median round trip | Speed                             |
| -------------------------------- | ----------- | ----------------- | --------------------------------- |
| Direct                           | 1.1 s       | 11 ms             | 12 to 25 MB/s                     |
| Our own relay, in the same Wi-Fi | 0.3 s       | 12 ms             | 10 to 26 MB/s                     |
| Free public relay                | 1.2 s       | 53 ms             | Did not finish 6 MB in about 55 s |

So the product needs its own relay. The free ones are also [only for development and hobby use](https://docs.iroh.computer/iroh-services/relays/public.md).

A second prototype is our own relay for Durable Objects, about 70 lines. The iroh client worked with it without changes. All parts ran on one Mac, in Cloudflare's runtime `workerd` 2026-12-17:

| Relay              | Speed           | Limit                                            |
| ------------------ | --------------- | ------------------------------------------------ |
| Ours, in `workerd` | 31 to 39 MB/s   | One processor core, about 25 µs for each message |
| The one from iroh  | 111 to 174 MB/s | Not examined                                     |

A message has about 1,000 bytes. At [Cloudflare's prices](https://developers.cloudflare.com/durable-objects/platform/pricing/), 1 GB is 1 million messages and costs about $0.01, above the $5 plan for each month. Outgoing data is free.

The finished relay, with the rules about who can visit, carried 39 to 46 MB/s in `workerd`. The iroh client was ready after 0.2 s. With the public relays it needs 3 s, because it also looks for its public address.

The prototype on Cloudflare's network, with both Macs behind one internet connection that measured 4.8 MB/s up and 4.6 MB/s down:

| Test                               | Median round trip | Speed                | Lost messages |
| ---------------------------------- | ----------------- | -------------------- | ------------- |
| One connection                     | 68 ms             | 1.8 to 4.4 MB/s      | 0             |
| Two connections through one object | 69 ms             | 1.6 to 2.9 MB/s each | 0             |

The fastest runs used almost all of the internet connection, so it was the limit. Cloudflare names a soft limit of 1,000 requests each second for one object, but on average more than 1,500 messages each second passed. A round trip to Cloudflare takes about 23 ms there, and a round trip through the relay contains two of them.

The client with an iPhone, directly between the two Macs in the same Wi-Fi: a file of 60 MB went to the iPhone and back at 3.2 MB/s.

## Not proven

- Taking a device with a signed helper. The trial program did it with `sudo`, and without a permission from Apple.
- A direct connection between two different home or office networks, and its speed.
- The highest speed of our relay on Cloudflare's network. The test above was limited by the internet connection.
- The address service on Cloudflare's network: its price, its limit of connections, and the two hostnames. The test needs a domain on the Pro plan.
- iroh in the browser with WebUSB.
- Apple's permission to make virtual USB devices, which our own code for this needs. We cannot test that code on a normal Mac before Apple gives the permission. `usbip.app`, a program of another developer, has it. We can use that app to test the other parts, but we do not distribute it.

## Alternatives

- **Tailscale for the connections.** Every person needs a second account, and a computer in another tailnet cannot connect.
- **All data through our server.** Simpler, but each byte costs money and time, and the server could read it.
- **The core in Blood.** It is what we have, and a test showed that Swift can call it. But iroh is a Rust library, so Blood needs a Rust layer anyway. Blood also describes its own cryptography as not for production, and its Windows support as experimental. About 1,000 lines move to Rust.
- **The core inside each app instead of a service.** Devices would disconnect when the app closes, and the command line could not see them.
- **The whole service with administrator rights.** One program less, but then code that reads data from the internet has full control of the computer.

## Steps

Each step is useful alone.

1. **Test the risks** on two different networks: a direct connection, iroh in the browser, and a signed and notarized helper. Ask Apple for the permission now, because the answer can take long. If Apple refuses, a Mac can lend devices but not receive them. Measure the relay on Cloudflare's network.
2. **Core, helper and command line for macOS and Linux**, with `request` and `lend` between two installed clients. No accounts. If two computers cannot connect directly, they use a relay with a fixed token and a data limit. It replaces the trial program for iPhones.
3. **Control plane** with sign-in, teams, invitations, computers and `login` (done), `share`, `devices` and `connect` (done). Then the approval of a new computer, the start of the service with the computer, and our relay.
4. **macOS app**, signed and notarized.
5. **Request page on our own address**, for people without a client. Then delete `cloudflared` and the Blood host. Until then, the released version continues to work.
