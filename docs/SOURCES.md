# Source review: stacks, docs, and what to build on

Written 2026-10-26. Every claim below is traced to the source it came from; the
"How to cite" line under each entry is the citation form to use in code
comments, docs, and PRs when that source is actually leaned on.

## The one-paragraph verdict

The listed sources are mostly **adapter** (device-side, target) stacks. The
thing you described — an open-source box that *configures and talks to*
customers' devices — is a **scanner / explicit-message client** (originator).
Only one of the six code links (EIPScanner) is on that side of the wire, and it
is the least maintained of the three real stacks. OpENer and CIPster are the
right references for *how the wire protocol behaves* and for building a
test target, but they are not the thing you wrap. The TI link is a
hardware-locked vendor SDK page and is useful only as a feature checklist. The
ibexuk link is unrelated. Of the three PDFs, the ODVA Developers Guide
(PUB00213) is the one worth reading end to end; PUB00138 is a brochure; the
Rockwell 2001 white paper is a historical curiosity.

## Licensing, in plain terms

The license you pasted is CIPster's copy of the OpENer license (Rockwell 2009 +
SoftPLC 2016). It is BSD-shaped with two riders:

1. **Trademark.** "nor does this software result in any license to use the
   EtherNet/IP mark owned by ODVA." Your project must not carry "EtherNet/IP"
   in its name, logo, or marketing. "CIP" is also an ODVA trademark
   (PUB00213R0, Copyright Notice, p.2). Describe the protocol; don't brand with
   it. The repo name `tcpethernet` is fine.
2. **Patents / Terms of Usage.** The license says it conveys no right to
   "make, have made, use, import, offer to sell, sell ... any products that
   implement this software," and clause (c) extends that to "enabling
   technology products, such as any other EtherNet/IP or other network protocol
   stack ... to the extent they implement portions of the Final Specification."
   A scanner-side client *does* implement portions of the spec. That rider
   binds whoever ships a product, not the open-source code itself. Your
   downstream users who sell devices still need their own ODVA Terms of Usage
   Agreement and a Vendor ID (PUB00213R0, "Getting started," p.10, and the
   Development Checklist, p.27). Your project doesn't change that for them, and
   shouldn't claim to.

Practical consequence: get ODVA's "we're okay with it" in writing (an email is
enough), file it in the repo under `docs/`, and put a short notice in the
README that the project is not an ODVA product and does not grant any license
to the EtherNet/IP technology. The verbal confirmation is worth nothing if
someone at ODVA changes roles.

Also note the Rockwell white paper is © IEEE / Rockwell and PUB00213 says
"For permission to reproduce excerpts ... contact ODVA." Quote sparingly;
paraphrase and cite page numbers instead.

## Code sources

### OpENer — EIPStackGroup/OpENer

- **What:** C adapter stack. "OpENer is an EtherNet/IP stack for I/O adapter
  devices. It supports multiple I/O and explicit connections" (README).
- **License:** the adapted-BSD text above, Rockwell 2009 copyright.
- **Health (checked 2026-10-26 via GitHub API):** 867 stars, 318 forks, 96
  open issues, 14 open PRs. Last human commit 2026-07-24 ("Fix: Memory leaks",
  Tomasz Lisowski); maintainers Martin Melik Merkumians and Alois Zoitl were
  active in late 2025 on CI and branding. Last tagged release is **v2.3 from
  March 2019**; everything since lives on `master` only. Dependabot keeps the
  Actions pinned, and there's an AFL fuzz harness (`fuzz/`) and a MegaLinter
  config, which is more hygiene than any other stack here.
- **Objects implemented** (from `source/src/cip/`): Identity, Message Router,
  Assembly, Connection Manager, Connection Object, I/O connection, Class 3
  connection, Electronic Key, EPATH, Ethernet Link, TCP/IP Interface, QoS,
  **DLR**, CIP strings. No CIP Security, no CIP Sync, no Time Sync object.
- **Ports:** POSIX, WIN32, MINGW, **STM32** (bare metal via
  `ports/STM32/`), plus `nvdata` for persisted TCP/IP config.
- **Application surface** (`source/src/opener_api.h`): `CipStackInit`,
  `CreateCipClass`/`AddCipInstance`/`InsertAttribute`/`InsertService` to
  define objects; `CreateAssemblyObject` plus
  `ConfigureExclusiveOwnerConnectionPoint` / `...InputOnly...` /
  `...ListenOnly...` for I/O; a full `EncodeCip*` / `DecodeCip*` family for
  every CIP elementary type. The app implements the callbacks in
  `sampleapplication.c`: `ApplicationInitialization`, `HandleApplication`,
  `CheckIoConnectionEvent`, `AfterAssemblyDataReceived`,
  `BeforeAssemblyDataSend`, `ResetDevice`, `RunIdleChanged`.
- **Use it for:** (a) the reference semantics when writing the originator side
  (the Forward_Open parsing in `cipconnectionmanager.c` is the most readable
  description of the connection path encoding you'll find outside the spec);
  (b) a *test target* in CI — build the POSIX sample, run it in Docker, and
  point your client at it. The README's "swarm" Docker setup exists for exactly
  this. (c) The `Encode/Decode` tables are a checklist for your own codec.
- **Don't use it for:** the client role. There's no originator, no
  List_Identity scanning, no Forward_Open *sending*.
- **How to cite:** `OpENer v2.3+master (EIPStackGroup/OpENer, commit <sha>),
  source/src/cip/<file>.c`.
- **Class 1 connection IDs and ports** (commit `0e1ab7ee`, the one
  `docker/opener/Dockerfile` pins; read 2026-10-31 for `enip-io-port`,
  `helmsman_proto::endpoint`):
  - `cipconnectionobject.c` `ConnectionObjectInitializeFromMessage`: the
    `Forward_Open`'s O->T ID becomes the consumed ID, its T->O ID the
    produced ID; `ConnectionObjectGeneralConfiguration` then, for a
    point-to-point O->T, replaces the consumed ID with `GetConnectionId()`
    ("if we have a point to point connection for the O to T direction the
    target shall choose the connection ID"). So each direction's ID is
    the consumer's choice: O->T the target's, T->O (point-to-point) the
    originator's.
  - `cipconnectionmanager.c` `HandleReceivedConnectedData` /
    `GetConnectedObject`: an incoming I/O datagram is matched to an
    established connection by its consumed connection ID, then dropped
    unless the sender's IP equals the connection's `originator_address`
    (the IP only, not the port).
  - `cipioconnection.c` `SendConnectedData`: the sequenced address item
    carries `cip_produced_connection_id`.
    `OpenProducingPointToPointConnection`: T->O goes to the session peer's
    IP at `kOpenerEipIoUdpPort` (2222), "the default port to be used if
    no port information is part of the forward open request", or at the
    `sin_port` of a T->O socket-address item (0x8001) in it.
    `OpenConsumingPointToPointConnection` stores the peer IP "for packet
    scanning".

### CIPster — liftoff-sr/CIPster

- **What:** "CIPster is a C++ port of C based OpENer with additional
  features" (README). Still adapter-only. Library builds to `libeip.a`.
- **License:** same adapted-BSD, with SoftPLC 2016 added. README: "this
  project does not require copyright assignment."
- **Health:** 183 stars, 53 forks, 3 open issues, **no tagged releases**. But
  it is the most *recently* alive of the three: Dick Hollenbeck landed a
  security fix on 2026-10-19 ("Fix UDP reply length disclosing stale buffer
  contents"), and July 2026 merged a batch of hardening PRs from one
  contributor (assembly write-access enforcement, I/O size lower bound, type
  confusion on assembly size, connection-slot leak on Forward_Open failure)
  with regression tests under `tests/security`. That batch is worth reading
  because each one is a bug class your client must tolerate on the *other* end.
- **Verdict:** Prefer OpENer as the reference and test target. CIPster is a
  one-maintainer C++ fork with no releases and a freelists.org mailing list.
  Its value to you is the July 2026 security PR set as a list of adversarial
  cases. Don't take a dependency on it.
- **How to cite:** `CIPster (liftoff-sr/CIPster, commit <sha>), source/src/cip/<file>`.

### EIPScanner — nimbuscontrols/EIPScanner

- **What:** "Free implementation of Ethernet/IP scanner in C++" (README).
  The only **originator** in the list. MIT, © 2019 Aleksey Timin.
- **Features (README):** explicit messaging; implicit messaging "(only
  point-to-point)"; discovery (List_Identity); Identity, File (upload only)
  and Parameter (read only) objects; one vendor-specific object (RA DPI
  Fault). C++20, CMake, Linux/macOS/Windows.
- **Health:** 319 stars, 125 forks, 42 open issues. **Last commit
  2024-11-26**, last release 1.3.0 in June 2021. Open issues as of today
  include "Incorrect session closing" (#127, Aug 2026), two competing PRs to
  add multicast T2O (#125/#126, Jul 2026), "Device stops sending due to
  timeout" (#118), and "Incomplete installation process" (#119). That is a
  project with users and no maintainer.
- **Why it still matters:** `examples/ImplicitMessagingExample.cpp` is the
  most compact working description of what an originator has to send in a
  Forward_Open: connection path `{0x20,0x04, 0x24,<cfg>, 0x2C,<out>, 0x2C,<in>}`
  (class 4 = Assembly, config instance, then O->T and T->O connection
  points), `o2tRealTimeFormat` (the 32-bit run/idle header), originator
  vendor ID + serial, the network-connection-parameter bitfields (P2P,
  scheduled priority, size), RPIs in microseconds, and `CLASS1` in the
  transport trigger. Port that shape, not the code.
- **Verdict:** Use as a *behavioral reference* and as a second interop
  partner in tests (it's trivially buildable). Do not wrap it or bind to it;
  you'd inherit 42 issues and a C++20 toolchain requirement.
- **How to cite:** `EIPScanner 1.3.0 (nimbuscontrols/EIPScanner), examples/<file>.cpp`.
- **`src/ConnectionManager.cpp`** (master, read 2026-10-31 for
  `enip-io-port`): `forwardOpen` sends no socket-address item (an empty
  additional-items list), so targets use their default T->O port; it
  reads an O->T socket-address item from the reply (address 0.0.0.0
  meaning the session's host). Received T->O is dispatched by connection
  ID through `_connectionMap`, keyed by the reply's T->O ID, with no check
  of the sender's address ("TODO: Check TypeIDs and sequence").

### TI AM64x Industrial Communications SDK — EtherNet/IP Adapter quickstart

Two links were given (09_00_00_03 and `latest`). They are the same page across
SDK versions.

- **What:** Adapter example for Sitara AM64x. "Designed for Texas Instruments
  Sitara AM64x based platforms with PRU-ICSS IP" (index page); runs on an R5F
  core under FreeRTOS with protocol handling in PRU firmware.
- **Licensing:** The quickstart and index pages state no license, no source
  availability, and no evaluation terms. The datasheet page splits features
  into Standard vs Premium and says "This feature is part of premium SDK ...
  please contact your regional TI sales representative for additional
  details." Treat it as a proprietary, hardware-locked binary SDK.
- **Useful bit, the datasheet (`eip_datasheet.html`):** this is a concrete
  feature list for a conformance-tested (ODVA CT22) adapter and is a good
  checklist of what a *real device* on the other end of your client may do:
  Identity, Message Router, Assembly, Connection Manager, Time Sync, DLR,
  QoS, TCP/IP Interface, Ethernet Link, LLDP; Exclusive Owner / Input Only /
  Listen Only; Class 1 max 8 connections, Class 3 max 32; 1 ms cyclic;
  QuickConnect ~300 ms to Forward_Open; CIP Sync with PTP over UDP; ACD.
  The quickstart adds the gotchas "Concurrent connections are currently not
  supported" and "Get_Attribute_All returns only Attribute IDs 1 to 22 for
  the Identity Object," both things a client should tolerate.
- **Verdict:** Trash as a *source*, keep the datasheet as a *checklist*. Nothing
  here can be built on, linked, or redistributed. If a customer runs AM64x,
  this page tells you what their device supports.
- **How to cite:** `TI IND_COMMS_SDK AM64x, EtherNet/IP Adapter datasheet (eip_datasheet.html), accessed 2026-10-26`.

### ibexuk/C_Communications_Ethernet_TCP_IP_Driver

- **What:** "TCP/IP Ethernet stack for embedded microcontrollers" (repo
  description) for PIC18/24/32, LPC2000 and ENC28J60-class NICs. MIT. Last
  commit **2016-10-04**. Modules: ARP, DHCP, DNS, HTTP, ICMP, IP, NetBIOS,
  POP3, SMTP, SNTP, TCP, UDP.
- **Relevance:** none. It contains no CIP or encapsulation code; it's the
  layer *under* an adapter stack on a 2010-era 8/16-bit micro. Every target
  you'd plausibly run on (Linux SBC, STM32 with lwIP, AM64x) already has a
  TCP/IP stack.
- **Verdict:** Trash. Drop it from the reading list.

### Not on your list, and should be

Your stack note says Python or Rust, one language per project, and the role
you need is scanner/client. The Python originators are more mature than
anything above:

| Repo | Lang | License | Stars | Last push | Notes |
|---|---|---|---|---|---|
| ottowayi/pycomm3 | Python | MIT | 521 | 2025-12-22 | `CIPDriver` does generic CIP (List_Identity, generic messaging, Forward_Open); `LogixDriver` adds Rockwell tag services. |
| pjkundert/cpppo | Python | dual GPL/commercial | 391 | 2025-07-08 | Full originator *and* a simulated target; licensing is the problem. |
| libplctag/libplctag | C | MPL-2.0 | 904 | 2026-10-04 | PLC-tag focused (AB + Modbus), not generic CIP objects. |

pycomm3 is the one to study first for the Python shape of the problem. It
doesn't do implicit I/O, which is the gap EIPScanner's example fills.

### pycomm3 — ottowayi/pycomm3 (Logix tag services, prior art)

- **What:** Python client for Logix-family controllers over explicit
  messaging. MIT (Ian Ottoway, Agostino Ruscito). Read 2026-10-30 at
  `master` = `36aeb19b5cb47495df9fd1caa38ce9d2f6d12ea3`, for byte layouts
  only; no code copied.
- **Leaned on by** `crates/helmsman-proto/src/logix/` and the fixture in
  `crates/helmsman-adapter/src/logix.rs`:
  - `pycomm3/cip/data_types.py`: elementary type codes (BOOL `0xC1` ..
    LREAL `0xCB`, BYTE `0xD1` .. LWORD `0xD4`); `DataSegment` extended
    symbolic `0x91` with length byte and odd-length pad; `LogicalSegment`
    member type and 8/16-bit widths.
  - `pycomm3/const.py`: `STRUCTURE_READ_REPLY = b"\xa0\x02"`,
    `INSUFFICIENT_PACKETS = 6`, `PRIORITY = b"\x0a"`,
    `TIMEOUT_TICKS = b"\x05"`.
  - `pycomm3/packets/logix.py`: Read Tag request (service, path, element
    count `UINT`); Read Tag Fragmented adds a `UDINT` byte offset; reply
    type is 2 bytes for atomics, 4 for structures;
    `MultiServiceRequestPacket` (to Message Router instance 1, count,
    offsets from the count field, requests) and its response parser.
  - `pycomm3/packets/util.py`: `tag_request_path` (split on `.`, indexes
    as member segments), `wrap_unconnected_send` (priority, timeout ticks,
    length, message, pad if odd, route path), `parse_read_reply`.
  - `pycomm3/logix_driver.py`: `_get_instance_attribute_list_service`
    (Symbol object `0x6B`, Get Instance Attribute List, attribute ids),
    `_parse_instance_attribute_list` (instance `UDINT`, name as `UINT`
    length + bytes, then the requested attributes in order),
    continuation on status `0x06` from `instance + 1`, `_create_tag`
    (symbol type bits: 15 structure, 13-14 dimension count, 12 system,
    0-11 template id, 0-7 atomic code; bits 8-10 as a BOOL's bit position
    are read there but not used here),
    `_send_read_fragmented` (offset advances by bytes received).
  - `pycomm3/cip_driver.py`: the route path is encoded
    `length=True, pad_length=True` with `PortSegment("bp", slot)` for the
    backplane. The bytes (`words, 0x00, 0x01, slot`) are our reading of
    those flags (the encoder itself was not read); unverified on hardware.
  - `pycomm3/cip/status_info.py`: meanings of general status `0x04`,
    `0x05`, `0x06`, `0x13`, `0x1E`, `0x26` and extended `0x2104`,
    `0x2105`, `0x2107` under `0xFF` (the fixture's error choices).
- **How to cite:** `pycomm3 <file> <function or constant>`.

### libplctag — libplctag/libplctag (Logix tag paths, prior art)

- **What:** C library for PLC tag access. MPL-2.0 (the repo's SPDX id;
  older releases also offered LGPL). Read 2026-10-30 at `release` =
  `7712ed7f1ee05ba0ebfca641b3f5c43da52a66ed`, for layouts and parsing
  rules only; **no code copied** (copyleft).
- **Leaned on by** `crates/helmsman-proto/src/logix/path.rs`:
  `src/libplctag/protocols/ab/cip.c` `parse_numeric_segment` (element
  index segments `0x28` 8-bit, `0x29 0x00` + 16-bit, `0x2A 0x00` + 32-bit),
  `cip_encode_tag_name` (at most three dimensions; a `.N` bit suffix is
  kept out of the encoded path), `parse_symbolic_segment` (name
  characters: letters, digits, `_`, `:`; length byte, odd pad). This
  repo is stricter on the first character (letter or `_`).
- **How to cite:** `libplctag cip.c <function>`.

## Document sources

### ODVA PUB00213R0, EtherNet/IP Quick Start for Vendors Handbook (2008, 41 pp)

**Read this one.** It's the only source that explains what the pieces are and
what a vendor is obliged to do. Dated (it predates CIP Security, DLR as a
mandatory feature, and the current spec volume numbering), but the core model
hasn't moved.

What to pull from it, by page:

- **p.11, Table 1 and text:** explicit = TCP, request/reply, connected or
  unconnected; implicit = UDP, cyclic/CoS/application trigger, unicast or
  multicast. "Connections are established using the ForwardOpen Request
  service of the Connection Manager Object ... Connection clean-up takes place
  when a ForwardClose Request service request is issued or when either
  connection end point times out."
- **p.12, device taxonomy:** Explicit Message Server, Explicit Message Client,
  I/O Adapter, I/O Scanner. "All EtherNet/IP devices are required to have
  minimal explicit server capability." Your box is an Explicit Message Client
  first and an I/O Scanner second.
- **p.13, Security:** minimum robustness checklist for *devices* (nmap,
  Nessus, broadcast flood, malformed packets). Invert it: those are the
  adversarial inputs your client's parser must survive from a hostile or
  broken device.
- **p.17, essentials:** Run/Idle notification ("Controllers/scanners
  typically use it to notify their devices that they have gone into program
  (idle) mode. It is important that target devices react to this notification
  appropriately."), the Assembly object as the I/O data carrier, TCP/IP
  Interface + Ethernet Link as mandatory for embedded devices.
- **p.18, EDS:** "An EDS file can be placed in a device using the File Object"
  — that's why EIPScanner has a File Object with upload only. A config tool
  should try to pull the EDS from the device before asking the user for it.
- **p.23–26, Glossary:** port 44818 for encapsulation and explicit, UDP 2222
  for I/O; Class 1 I/O carries a 16-bit sequence count, Class 0 doesn't, Class
  3 is explicit; Exclusive Owner / Input Only / Listen Only definitions
  (Listen Only "can only be attached to an existing Exclusive Owner or Input
  Only Connection"). This glossary is your type vocabulary.
- **`ListIdentity` sent to one address, not only broadcast
  (`scan-every-interface`, 2026-11-24): no section cited.** The box asks
  one host with a unicast `ListIdentity` and the whole LAN with the
  limited broadcast, both to UDP 44818. The Quick Start extract here was
  not open when this was written, so the claim rests on what was
  measured instead: a unicast `ListIdentity` to the Novanta MDrive at
  192.168.33.1 was answered when the broadcast did not reach it from the
  default-route interface, and the unicast ask is pinned by
  `crates/helmsman-io/tests/enip.rs` and
  `crates/helmsman-plc/tests/discover.rs`. Replace this with the spec's
  section once someone has read it.
- **p.28–29, Appendix A (EDS):** which sections matter ([Device] matching on
  the first four Identity attributes excluding minor rev; [Connection
  Manager] `ConnectionN` entries; the three application paths config /
  consumed / produced). This is the spec for an EDS parser.
- **p.37–39, Appendix C:** sequence diagrams for unconnected explicit,
  connected explicit, and I/O. The text survives extraction; the figures
  don't, open the PDF for those.
- **p.40, Appendix D:** Wireshark has a built-in CIP decoder. Use it as the
  oracle in tests.

How to cite: `ODVA PUB00213R0 p.<n>` or `PUB00213R0 Appendix A`.

### ODVA PUB00138R8, EtherNet/IP Technology Overview (Feb 2024, 7 pp)

A brochure. Current (2024), so it's the right citation for the *feature
landscape*: Ethernet-APL, PRP, QuickConnect, CIP Safety/Sync/Motion/
Security/Energy (p.1), DLR (p.2), and the Messaging / Adapter / Scanner class
definitions (pp.4–5). The one genuinely useful paragraph is p.5 on
producer/consumer: "If a second (third, fourth, etc.) node wants the same
data, when it asks for it, the device will provide the multicast address and
Connection ID of the message already being produced." Everything else is in
PUB00213 with more detail.

Verdict: cite it for feature names and the three device classes; don't read
it for implementation.

### Rockwell ENET-WP001A-EN-P, "EtherNet/IP: Industrial Protocol" (Paul Brooks, EFTA 2001, 12 pp)

A 2001 conference paper reprinted as a Rockwell white paper. Historical
context only:

- It argues that switched full-duplex Ethernet is deterministic *enough* for
  control (§V), which was the live debate in 2001 and isn't now.
- §IV.D–E and §V.D are a decent prose description of UCMM vs Connection
  Manager, explicit vs implicit, and the multicast-plus-heartbeat mechanism.
  §V.D is the clearest statement anywhere in your sources of *why* the
  consumer heartbeat exists: "As UDP and IP are unacknowledged transmission
  mechanisms, the producer has no way of knowing if the consumer is online."
- It calls CIP "Control an Information Protocol" (sic, p.1) — that expansion
  was retired for "Common Industrial Protocol." The Identity Object attribute
  table (p.6) is still accurate.
- Three of its trigger types (Polled, Strobed) are DeviceNet-isms that don't
  apply to EtherNet/IP; PUB00213 p.11 gives the real three (Cyclic, CoS,
  Application).

Verdict: trash as a reference. Cite only §V.D if you want a quotable
explanation of the heartbeat connection. Don't let its 2001 vocabulary leak
into the code.

### Modbus Organization, MODBUS Application Protocol Specification V1.1b3 (2012-04-26, 50 pp)

- **Where:** https://www.modbus.org/file/secure/modbusprotocolspecification.pdf
  (linked from https://www.modbus.org/modbus-specifications as "Modbus
  Protocol Specification"). Fetched 2026-10-29, sha256
  `f80d0d7132fd035104c3f21b01026470e3310ca3d8d493d9a9737d0d32ad2eb1`. Not
  vendored: Modbus Organization copyright.
- **Leaned on by** `crates/helmsman-io/src/modbus.rs` and `sim.rs`: PDU
  limit of 253 bytes (§4.1 p.3), 0-based PDU addressing (§4.4), function codes
  0x01-0x06 (§6.1-6.6 pp.11-19) with their quantity limits (2000 bits, 125
  registers) and coil encoding (0xFF00/0x0000, §6.5 p.17), LSB-first bit
  packing with zero padding (§6.1 p.11), 0x10 Write Multiple Registers (§6.12
  p.30, 1-123 registers), exception replies and codes (§7 p.47). The same
  application layer runs over RTU (`rtu.rs`), which also takes reply lengths
  from it. The edge node's plans (`crates/helmsman-nodecore/src/ioplan.rs`)
  keep to the same limits: 125 registers a read (§6.3 p.15, §6.4 p.16),
  123 a write (§6.12 p.30), and 0x0F Write Multiple Coils (§6.11 p.29, which
  `sim.rs` answers since the node's map work).
- **Gateway exceptions** (card `gateway-unit-down`;
  `helmsman-io` `driver::Error::is_link`): the exception code table (§7
  pp.47-49) lists 0x0A "Gateway Path Unavailable" (the gateway could not
  allocate an internal path from input port to output port; usually
  misconfigured or overloaded) and 0x0B "Gateway Target Device Failed to
  Respond" (no response from the target device; usually not present on the
  network), both p.49 (checked against the fetched PDF, the sha256 above).
  A Modbus TCP gateway answers them for a dead serial unit; the driver
  treats both as a link error of that unit alone, and the connection and the
  other units behind the gateway stay up. Every other code stays a refused
  point.
- **Read Device Identification** (card `modbus-identification`;
  `crates/helmsman-modbus` `pdu::read_device_id` / `reply::device_id`,
  `helmsman-io` `modbus::app::read_device_identification` and
  `modbus::identify`, the simulator's `sim::Identification`): FC 43 is the
  Encapsulated Interface Transport (§6.19 p.41) and MEI type 14 (0x0E) Read
  Device Identification (§6.21 "43 / 14 (0x2B / 0x0E) Read Device
  Identification", pp.43-46). Used from it: the object table, with
  VendorName 0x00, ProductCode 0x01 and MajorMinorRevision 0x02 the
  mandatory Basic category, all ASCII strings (p.43); the request (function,
  MEI type, Read Device ID code 01-04, Object Id) and response layout
  (conformity level 0x01-0x03 / 0x81-0x83, More Follows 0x00 / 0xFF, Next
  Object Id, Number of Objects, then id, length, value per object) and the
  0xAB exception (pp.43-44); exception 03 for an illegal Read Device ID
  code, a stream from an unknown Object Id restarting at object 0, the
  client asking again from the Next Object Id while More Follows is 0xFF,
  individual access (code 04) answering exception 02 for an unknown object
  (p.44); the worked examples, whose object lengths are hex (0x16 for the
  22-byte "Company identification"), one reply and a two-transaction More
  Follows (p.45); the server state diagram, Figure 30 (p.46). Page numbers
  re-checked 2026-11-04 against the file above (same sha256, read with
  `pdftotext -layout`; the page footer's "n/50").
- **How to cite:** `App §<x> p.<n>` in the module, after the module docs name
  the document once.

### Modbus Organization, MODBUS Messaging on TCP/IP Implementation Guide V1.0b (2006-10-24, 46 pp)

- **Where:** https://www.modbus.org/file/secure/messagingimplementationguide.pdf
  (linked as "Modbus TCP/IP"). Fetched 2026-10-29, sha256
  `065d71170475642e82f370c648bf5135263cb20f61ce92c921add975fab6f669`. Not
  vendored.
- **Leaned on by** `modbus.rs` and `sim.rs`: the 7-byte MBAP header
  (transaction id, protocol id 0, length counting unit id + PDU, unit id;
  §3.1.3 p.5) and port 502 (p.5).
- **Leaned on by** `modbus.rs`'s shared connection (`Client`, `Line`) and
  `sim.rs`'s `Gateway`, read again 2026-11-07 (same sha256, `pdftotext
  -layout`, the page footer's "n/46"): the server copies the transaction
  id back "for transaction pairing", and the unit id routes a request to
  a serial slave "through a gateway" (§3.1.3 pp.5-6); a client should
  open few connections to one server, "one connection per application",
  and transactions sharing a connection are told apart by transaction id
  (§4.2.1.1 p.10, implementation rules 3 and 4); past a server's
  connection limit "the oldest unused connection is closed" (§4.2.1.2
  p.12); a transaction id "must be unique" on a connection at a time,
  and the TCP-to-serial gateway reconciles TCP's several requests in
  flight with the serial line's one (§4.4.1.2 p.23).
- **How to cite:** `TCP §<x> p.<n>`.

### Modbus Organization, MODBUS over Serial Line Specification and Implementation Guide V1.02 (2006-12-20, 44 pp)

- **Where:** https://www.modbus.org/file/secure/modbusoverserial.pdf (linked
  from https://www.modbus.org/modbus-specifications). Fetched 2026-10-30 with
  WebFetch (curl gets 403), read with `pdftotext -layout`; sha256
  `85a91e278b26d68c94a2f61a5300cd39c9e4c855034833f391abc6541fbdf7e5`. Not
  vendored: Modbus Organization copyright.
- **Leaned on by** `crates/helmsman-io/src/rtu.rs` and `rtu/sim.rs`:
  - unicast and broadcast; broadcast requests are writes and get no reply
    (§2.1 p.7); address 0 broadcast, 1-247 units, 248-255 reserved (§2.2 p.8);
  - the master's response time-out, which keeps running past a reply from an
    unexpected slave, and the turnaround delay after a broadcast, typically
    100-200 ms (§2.4.1 pp.9-10); a slave sends nothing for a frame in error
    or not addressed to it (§2.4.2 p.10);
  - RTU characters of 11 bits: start, 8 data LSB first, parity, stop; even
    parity the required default; no parity takes 2 stop bits (§2.5.1 p.12);
  - the RTU frame (address, function, data, CRC low byte then high byte) and
    its 256-byte maximum (§2.5.1 p.13);
  - frames separated by at least t3.5 of silence, a frame with a silence over
    t1.5 inside it discarded, and fixed 750 µs / 1.750 ms above 19200 baud
    (§2.5.1.1 p.13);
  - the CRC field and its byte order (§2.5.1.2 pp.14-15); the CRC procedure,
    preset 0xFFFF and polynomial 0xA001 (§6.2.2 pp.39-40) and the worked
    example (frame 02 07 gives register 0x1241, sent as 41 12, p.41);
  - 9600 and 19200 baud required, 19200 the default (§3.2 p.20).
- **Where we differ, and why:** the receiver does not apply the t1.5 rule
  unless the device says `timing=strict`. A host behind a USB serial bridge
  timestamps bytes in bursts several milliseconds apart (the bridge's latency
  timer), which the rule would throw away; the CRC and the hunt for the
  expected unit and function do the framing instead. The transmit side
  always keeps t3.5 of silence before a frame.
- **How to cite:** `Serial §<x> p.<n>`.

### Linux GPIO character device, uAPI v2 (kernel documentation)

- **Where:** https://docs.kernel.org/userspace-api/gpio/chardev.html, read
  2026-10-30. GPL-2.0 kernel documentation; nothing copied.
- **Leaned on by** `crates/helmsman-io/src/board/linux.rs` through the
  `gpiocdev` crate: chips are `/dev/gpiochipX` ("Chip"), lines are requested
  with `GPIO_V2_GET_LINE_IOCTL` and read and driven through the request's
  file descriptor ("Line Request", "Get Line Values", "Set Line Values").
  First added in Linux 5.10.
- **How to cite:** the section name, e.g. `chardev "Line Request"`.

### Linux I2C device interface, `/dev/i2c-N` (kernel documentation)

- **Where:** https://docs.kernel.org/i2c/dev-interface.html, read 2026-10-30.
- **Leaned on by** `board.rs` and `board/linux.rs` (through `i2cdev`):
  adapters are named `i2c-%d`, all 256 minor numbers reserved for I2C
  ("Implementing I2C device drivers in userspace"); `I2C_RDWR` does a combined
  write-then-read "without stop in between", which plain read()/write()
  cannot ("Full interface description", "C example"). The register read is
  that combined transfer.
- **How to cite:** the section name.

### i2cdetect(8), i2c-tools (Debian trixie manual page)

- **Where:** https://manpages.debian.org/trixie/i2c-tools/i2cdetect.8.en.html,
  read 2026-10-30.
- **Leaned on by** `board.rs`: the 7-bit addresses an `i2c:` point accepts,
  0x08-0x77, are the range i2cdetect scans by default ("default: from 0x08 to
  0x77"); the others it calls "non-regular addresses".

### Logix 5000 Controllers Data Access, programming manual (publication 1756-PM020)

- **What:** Rockwell, *Logix 5000 Controllers Data Access*, publication
  1756-PM020I-EN-P, September 2025, 92 pp. A copy Nick downloaded
  (2026-10-31) lives outside the repo in `~/github/helmsman-refs/`
  (vendor copyright: never committed). Cite as `PM020 p.<n>` (printed
  page numbers).
- **Checked against it (2026-10-31), byte-exact in
  `helmsman-proto/tests/logix_pm020.rs`:** Read Tag request and DINT reply
  (p.18); Read Tag Fragmented requests at byte offsets 0 and 490, the
  offset in bytes whatever the type (pp.20-21); Multiple Service Packet
  request and reply to the Message Router (class 2, instance 1), offsets
  counted from the start of the request/reply data (pp.38-39); the
  Symbol object (class 0x6B, attribute 1 name, attribute 2 type,
  Get_Instance_Attribute_List 0x55, status 0x06 = more instances, instance
  ID u32 then name as UINT length + bytes then the type WORD; pp.44-49);
  the Symbol Type word: bit 15 structure (bits 0-11 the template
  instance), bit 12 system, bits 13-14 dimensions (p.50); the data type
  codes (BOOL 0x0nC1 ... LINT 0x00C5; p.12); the error codes 0x04, 0x05,
  0x06, 0x13 and 0xFF/0x2105 (pp.19-20, 26). BOOL read as 0 / 0xFF on
  5570/5370 firmware v29 and earlier (p.18) is handled (any non-zero is
  true).
- **Not in PM020, still from pycomm3:** attribute 8 (array dimensions) of
  the Symbol object (PM020's examples ask for 1 and 2 only); the
  Unconnected_Send wrapper and the backplane route bytes: PM020 p.15 sends
  network-specific delivery to the ODVA CIP Networks Library Vol. 1 ch. 3
  and Vol. 2, which are not in hand. Real-controller verification waits for
  a CompactLogix on the bench (TODO `logix-tag-read`).

### Logix 5000 Controllers Import/Export, reference manual (publication 1756-RM014)

- **What:** Rockwell, *Logix 5000 Controllers Import/Export*, publication
  1756-RM014D-EN-P, September 2025, 385 pp. Same location as PM020, not
  committed. Cite as `RM014 p.<n>`.
- **Checked against it (2026-10-31):** what `helmsman_iec::l5x` reads is
  the documented shape: the `RSLogix5000Content` root holding version and
  export information around one `Controller` (pp.37-38, 55);
  `SoftwareRevision` (p.99); `ProcessorType` (p.57); tag `TagType` with
  `Base` / `Alias` and `AliasFor` (p.106); `Usage` (`Input`, `Output`,
  `InOut`, `Public`) and `ExternalAccess` (`Read/Write`, `Read Only`,
  `None`), `Constant`, `Dimensions` (p.107); `DataTypes` (p.37ff.);
  `MainRoutineName` (p.196); `RLLContent` / `Rung` (pp.206-208);
  `STContent` / `Line` (p.264ff.); tasks and `ScheduledProgram` (p.313).
- **A task's `Rate` (p.313, checked 2026-11-04):** "how often to run the
  task (1.000...2,000,000.000 µs)". The unit there contradicts the same
  chapter: its safety-task example has `Rate := 10` and the note under
  it puts that rate between 5 ms and 500 ms (p.315). Still to confirm on
  a real Studio 5000 export (`l5x-real-export`). `helmsman_iec` reads `Rate` as ms,
  whole (`10` or `10.000`), and refuses a periodic task with any other.
- **Not in RM014's text:** the root's `TargetName` and `TargetType`
  attributes (they are in real exports and in the `l5x` package; RM014's
  root example is not in the extracted text). Still to do: run the reader
  over a real Studio 5000 export (TODO `l5x-real-export`).
- **Leaned on by `helmsman_iec::ladder` (2026-10-31):** decorated tag
  data, `DataValue`, `Array`/`Element Index`, `Structure`/
  `DataValueMember` and `ForceValue` (pp.43-46); rung neutral text, a rung
  ends with `;`, branches `[leg,leg]` with empty legs allowed (pp.209-211);
  the neutral text of every converted instruction, e.g.
  `TON(timer,preset,accum)`, `CPT(destination,expression)`,
  `COP(source,destination,length)`,
  `JSR(routine_name,input_1,...,return_n)` (pp.211-221). The order a rung
  runs in (left to right; a branch's legs top to bottom, ORed) is not
  stated in RM014 or RM003; it is Logix's documented ladder model in the
  Ladder Diagram programming manual (1756-PM008), not in hand.

### Logix 5000 Controllers General Instructions, reference manual (publication 1756-RM003)

- **What:** Rockwell, *Logix 5000 Controllers General Instructions*,
  publication 1756-RM003Z-EN-P, September 2024, 905 pp. Rockwell's
  literature site answers 403 to scripts; the copy read is the official
  PDF as Rockwell's distributor NHP hosts it
  (https://www.nhp.com.au/public/assets/pim/Original/10045/Allen-Bradley-Logix5000-Controllers-General-Instructions-User-Manual.pdf,
  fetched 2026-10-31, sha256
  f7016d7c2d9cdbf8c7910935db3b16b61d6f5ce82181ea9462ec74dd9bc7c409), kept
  with PM020 and RM014 in `~/github/helmsman-refs/1756-rm003_-en-p.pdf`,
  not committed. Printed page numbers equal PDF page numbers. Cite as
  `RM003 p.<n>`. The flow charts are images: read rendered, not as text.
- **Leaned on by `helmsman_iec::ladder` (its `lib.st` and the converter),
  and by the reference evaluator in `helmsman-iec/tests/ladder_equiv.rs`:**
  - XIC, XIO (pp.80-85), OTE (pp.76-77; prescan and postscan clear the
    bit), OTL (pp.77-78), OTU (pp.79-80). The OTU execution table on p.80
    says "the data bit is set to true", contradicting its own text on
    p.79 ("clears (unlatches)"); the text is taken.
  - ONS (pp.65-67 and its flow chart p.67): rung false clears the
    storage bit and the rung; rung true with the bit clear sets it and
    passes the rung, with it set makes the rung false; prescan sets it.
    OSR (pp.72-73, flow chart p.73) and OSF (pp.67-69, flow chart p.69):
    the rung passes through; storage and output bits as charted; prescan
    sets OSR's storage bit, clears OSF's, clears both outputs.
  - TON (pp.119-122, flow chart p.122), TOF (pp.111-114, flow chart
    p.114), RTO (pp.103-106): the TIMER members (pp.104-105,
    111-112, 119-120); time base 1 ms (p.87); `ACC = ACC +
    (current_time - last_time_scanned)` (pp.105, 112-113, 120); a
    negative PRE or ACC is major fault 4/34 (pp.105, 113, 121); overflow
    pins ACC at 2147483647; the rung-false and prescan rows. ACC is not
    clamped to PRE: the flow chart sets DN on the scan ACC reaches PRE and
    stops timing, so ACC may pass PRE by part of a scan. **Not verified:**
    RTO's flow chart is missing from p.106 (the heading has no figure);
    its rung-true path is taken from TON's chart, which RTO's description
    (p.105) matches.
  - CTU (pp.92-96, flow charts pp.95-96), CTD (pp.87-91, flow charts
    pp.90-91): the COUNTER members (pp.88-89, 93); counting on the
    false-to-true edge held in CU/CD; on wrap, OV (CTU) or UN (CTD) is
    set unless the opposite flag was set, in which case both clear; DN =
    ACC >= PRE, updated only while OV and UN are clear (both charts; CTD's
    member table on p.88 describes DN as "when clear indicates ...
    complete", which its own chart does not do; the chart is taken).
    Prescan sets CU/CD (pp.89, 94).
  - RES (pp.101-102): ACC to 0 and the status bits false (all of a
    COUNTER's: CU, CD, DN, OV, UN; p.97's example says "clears the status
    bits").
  - Compares (pp.319-388): the v36 renames EQU->EQ, GRT->GT, GEQ->GE,
    LES->LT, NEQ->NE, LIM->LIMIT, MOV->MOVE (pp.320, 331, 338, 348, 364,
    379, 482; p.356 says "from LES to LE", a typo for LEQ); EQ is false
    and NE true on a NaN (pp.324, 383); LIMIT's circular range when
    Low > High and false on a NaN (pp.364, 368). LIMIT's three operands
    are converted to one type before it compares (pp.852-853: integer
    inputs mixed with a REAL in one instruction become REAL "before the
    instruction executes"), so DINT limits one apart can round to the same
    REAL and Low <= High holds.
  - Math: ADD (pp.395-400), SUB (pp.433-438), MUL (pp.417-421), DIV
    (pp.405-410: integer results truncated; by zero, Source A for
    integers and infinity ("1.$") for floats, a minor fault), MOD
    (pp.411-416: `Dest = Source A - (truncate(Source A / Source B) *
    Source B)`, by zero 0 (p.416, stated under the FBD function and taken
    for all)), CPT (pp.401-404: REAL when any operand or the destination
    is REAL; operator order, equal order left to right).
  - Conversions (pp.849-856): integer immediates are DINT, non-decimal
    radixes zero-filled to 32 bits (pp.850-851, 855); operands rank SINT <
    INT < DINT < REAL (p.851); SINT/INT sign-extend (pp.851-852); REAL to
    integer rounds to the nearest, ties to even, and keeps the low bits
    (pp.853, 855-856); narrowing keeps the low bits (pp.853, 855); integer
    overflow wraps (S:V example, p.849). Pseudo-operands (PRE, ACC of
    timers and counters) are initial values written at download (pp.856-
    858). MOVE copies with these conversions (pp.482-485). CLR sets 0
    (pp.473-475). COP is a byte copy of Length destination elements,
    clamped to the destination tag's end, and on 5x80 controllers also to
    the source's (p.510; the converter refuses a length past the source
    so the controller family does not matter); an overlapping forward copy
    replicates (p.512, example 5).
  - Array subscripts out of range are major fault 4/20 (p.864); bit
    addressing `tag.n` (p.864).
  - JSR (pp.622-627): `JSR(RoutineName,InputCount,...)` (p.623, so
    `JSR(Name,0)` is a JSR without parameters); a JSR may not
    call the main routine (p.626); at most 25 nested subroutines (p.627);
    rung false does nothing, rung true runs the routine (p.627); prescan
    runs every called routine once, ignoring RET (p.627).
- **Not in RM003 / not verified:** what `/` and `MOD` by zero do inside a
  CPT expression (the converter applies DIV's and MOD's rules); the sign
  of a float division by zero and 0/0 (IEEE is used: ±inf, NaN); signed
  zero: RM003 never mentions -0.0, so whether a REAL MOD's "truncate"
  (p.411) keeps the sign of a zero quotient is not stated (both sides
  take the IEEE REAL truncate, so -0.0 MOD 5.0 is +0.0 and 0.0 /
  -2147483648.0 is -0.0, which a later division by zero can show as
  -inf); a REAL
  too large for any integer (the converter stores 0, the low bits of its
  integer value); whether ADD/SUB/MUL with integer sources and a REAL
  destination compute in REAL (the converter does, by CPT's rule on
  p.401 and DIV's footnote on p.410); the rung condition after a JSR
  (refused unless JSR ends the rung); p.853's note that Logix Designer
  reads literal 2 as a REAL on 5x70 controllers (the converter follows
  p.855: immediates are DINT). Real-controller checks wait for the bench
  CompactLogix and a real export (`l5x-real-export`).

### Model Context Protocol specification, revisions 2026-07-28 and 2025-11-25

- **Where:** https://modelcontextprotocol.io/specification/2026-07-28 (the
  `latest` redirect on 2026-10-30) and
  https://modelcontextprotocol.io/specification/2025-11-25, read as the
  site's Markdown (`<page>.md`) on 2026-10-30. Pages read: `changelog`,
  `basic/index` (messages, `resultType`, error codes, `_meta`
  per-request fields, statelessness), `basic/versioning` (dual-era
  servers, compatibility matrix), `basic/transports` and
  `basic/transports/streamable-http` (POST-only endpoint, `Origin` check,
  `MCP-Protocol-Version` / `Mcp-Method` / `Mcp-Name` headers and the
  Base64 sentinel, `-32020` header mismatch, 405 for GET and DELETE,
  backward compatibility), `server/discover`, `server/tools` (list and
  call shapes, tool errors vs protocol errors, stateful tools by handle),
  `server/utilities/caching` (`ttlMs`, `cacheScope`), `deprecated`, and
  for the legacy era 2025-11-25 `basic/lifecycle` (`initialize`) and
  `basic/transports` (sessions optional, `MCP-Protocol-Version` after
  initialization). The `claude-api` skill's MCP material covers the
  Messages API's MCP *client* side only, so the spec was the source.
- **Leaned on by** `crates/helmsman-plc/src/api/mcp.rs` (`box-mcp`):
  served revisions `2026-07-28` (stateless, per-request `_meta`) and
  `2025-11-25` / `2025-06-18` (after `initialize`, no session minted);
  JSON responses only (no SSE), no batches, no `subscriptions/listen`,
  no resources or prompts.
- **How to cite:** `MCP 2026-07-28 <page> § <heading>`, e.g.
  `MCP 2026-07-28 basic/transports/streamable-http § Server Validation`.

### agent-relay protocol v2 (the relay holds the conversation)

- **Where:** `docs/relay-protocol-v2.md` in this repo, copied byte for byte
  from `docs/relay-protocol-v2.md` of the private repo
  JimothyJohn/agent-relay at commit `26cd6dc9098aaa015b2361017a7a5e590c865c5a`
  (its `origin/dev` on 2026-11-17). Its `docs/harness.md` at the same commit
  says why (compaction, relay-run tools, documents, retention). No v1
  copy is held here: protocol v1 is the relay repo's
  `docs/relay-protocol.md`, which `helmsman-agent` was built from.
- **Leaned on by** `crates/helmsman-agent/src/session.rs` (sessions, steps,
  the event stream, `GET /v2/docs/{id}/raw`) and the v2 loop in
  `crates/helmsman-agent/src/agent.rs` (`relay-v2-client`). How the box
  knows a profile is v2: `GET /v1/agents/{agent}` carries `"protocol"`
  ("Everything in protocol v1 still holds ... each profile now says
  `"protocol": 1` or `2`"), so no version list is kept. The bare
  aliases stop at `v7` (v1 doc, "Naming an agent profile"): a bare name the
  relay does not know is asked again as `helmsman/{name}`.
- **Not in it, so the box decides:** what to do when a session is gone
  (the doc says only that a session expires 7 days after its last step and
  that another client's id answers 404 like an unknown one: the box reads
  every 404 on a step as "lost", reopens once and says so), and how many
  client tool calls one yield may name (the box takes at most 64).
- **How to cite:** `relay-protocol-v2.md § Steps`, `§ Documents`.

### IEC 61131-3, by secondary references (the standard itself is not held)

- **The standard:** IEC 61131-3 "Programmable controllers – Part 3:
  Programming languages", current edition 4.0, IEC 61131-3:2025 (May 2025;
  https://webstore.iec.ch/en/publication/68533), after edition 3.0 of 2013.
  Decided (Nick, 2026-11-08, TODO card `iec-standard-source`): not bought.
  Nothing in this repo cites a clause, table or page of the standard, and
  nothing may until a copy is held; "IEC 61131-3 Structured Text" in the
  docs means the language as the references below and ruSTy describe it.
- **What pins the semantics instead:** agreement with ruSTy
  (`crates/helmsman-iec/tests/oracle.rs`, docker/rusty/, an independent
  compiler of the same language; its own reading of the standard is not
  ours to cite) and the PLCopen TC6 corpus above. Where they and a
  reference disagree, the disagreement is written down in the test
  (`small_int_negation_is_dint_wide_on_both_sides` in oracle.rs was the
  pattern while the two disagreed; Nick's call on 2026-11-08 moved ours
  to ruSTy's side, and the test now pins the agreement).
- **Secondary references, marked as such:**
  - Fernhill Software, "Structured Text (ST)", in the Fernhill SCADA help,
    https://www.fernhillsoftware.com/help/iec-61131/structured-text/
    (version 4.39, read 2026-11-08). One page per statement (assignment,
    function call, IF, CASE, FOR, WHILE, REPEAT, EXIT, RETURN; FOR EACH is
    Fernhill's own) and a "Common Elements" section for types, literals
    and operators. It names no edition of the standard, and some of it is
    Fernhill's dialect: check a claim against ruSTy before leaning on it.
  - The PLCopen Coding Guidelines v1.0 (2016), for the lints (card
    `st-lints`): a free PDF from https://www.plcopen.org/downloads
    (no login; checked 2026-11-08, downloaded and read 2026-11-17,
    127 pages, Coding Guidelines V.1.0, April 20 2016). The rule numbers
    and pages below are the PDF's own contents list and rule headings. A
    lint's message never quotes the document.
    - `PLCOPEN-CP12`: rule CP12, "Physical outputs shall be written once
      per PLC cycle", §5.13, page 68. Its exception ("clear and explicit
      requirements ... more than one location, with caution") is what the
      override pragma is for.
    - `PLCOPEN-CP3`: CP3, "All variables shall be initialized before being
      used", §5.3, page 47.
    - `PLCOPEN-CP8`: CP8, "Floating point comparison shall not be equality
      or non-equality", §5.8, page 58.
    - `PLCOPEN-L12`: rule L12, "Loop variables should not be modified
      inside a FOR loop", §6.5.4, page 113 (the contents list prints it as
      L22; the rule heading says L12).
    - `PLCOPEN-CP24`: CP24, "Do not declare variables that are not used",
      §5.25, page 94.
    - `PLCOPEN-CP2`: CP2, "All code shall be used in the application",
      §5.2, page 45. The lint covers the unreachable half only.
    - Recursion is CP13 (§5.14, page 69): the checker already refuses it
      as an error, so there is no lint.
    - `HELMSMAN-L1` (a function block instance called inside a condition)
      and `HELMSMAN-L2` (a pragma that overrides nothing) are Helmsman's
      own. L1 is stricter than the guidelines: CP20 (§5.21, page 84, "each
      instance should be called only once per cycle") says "the call may
      be conditional". L1 follows INVESTIGATION.md §1 (the timer-in-IF bug)
      and is overridable on its line for that reason.
- **STRING (card `st-string`):** the behaviours below are pinned by the
  oracle, not by a clause. Assignment cuts at the declared length, `LEN`
  sees the cut text, `LEFT`/`RIGHT`/`MID`/`FIND`/`INSERT`/`DELETE`/`REPLACE`
  at every boundary, comparisons and the `X_TO_STRING` / `STRING_TO_X`
  conversions, including text that is no number (0), spaces around a
  number (ignored) and a fraction or exponent for an integer type (cut
  toward zero): `strings_agree_with_rusty` in oracle.rs (ruSTy 1.0.8). The
  `$` escapes and the 255-character cap are not cited to any reference:
  the escapes are pinned by tests/strings.rs (ruSTy reads `$N` in the same
  literals), the cap is a one-byte length. WSTRING is not built.
- **DATE, TOD and DT (card `st-tod-date`):** no clause is cited. The
  representation (64-bit nanoseconds, DATE and DT from 1970-01-01, TOD
  from midnight), the arithmetic table (`TOD +/- TIME` wrapping at
  midnight, `DT +/- TIME`, the differences as TIME, and nothing else),
  `CONCAT_DATE_TOD`, `CONCAT_DATE`, `CONCAT_TOD`, `DAY_OF_WEEK`
  (0 = Sunday) and `DT_TO_DATE` / `DT_TO_TOD` are ruSTy 1.0.8's
  (read in its `src/typesystem.rs`, `libs/stdlib/iec61131-st/*.st` and
  `libs/stdlib/src/date_time_*.rs` at tag v1.0.8, 2026-11-18) and are
  pinned by `calendar_agrees_with_rusty` in oracle.rs (7 cases), which passed
  against ruSTy 1.0.8 in CI's oracle job on PR #513 (2026-11-18).
  Helmsman's own, pinned in
  tests/calendar.rs against a calendar written independently of `dt.rs`:
  the literal syntax and its refusals, the text forms, the range, the
  wall clock. The `L` types and `SPLIT_*` are not built.
- **How to cite:** `IEC 61131-3 (secondary: Fernhill ST "<page>")`, never
  a `§` of the standard. A behaviour pinned by the oracle cites the oracle
  test by name.

### PROFINET IO, by secondary references (IEC 61158 is not held)

- **The standard:** PROFINET IO is IEC 61158-5-10 (services) and
  IEC 61158-6-10 (protocol), with IEC 61784-2 for the profiles; PI
  publishes the same text to its members. None of it is held, so nothing
  in this repo cites a clause of it. What `helmsman-profinet` puts on the
  wire is taken from the three open implementations below, and each
  layout is cited by file and function where the code states it.
- **p-net** (rtlabs-com/p-net, commit `19782d52`, read 2026-11-10): an IO
  device stack in C, dual-licensed GPLv3 / commercial. **Read for facts,
  nothing copied**: no code, table or test vector of it is in this
  repository. It is the device side of every exchange, so it says what a
  device accepts: `src/device/pf_block_reader.c` (the Connect's blocks:
  `pf_get_ar_param`, `pf_get_iocr_param`, `pf_get_alarm_cr_request`,
  `pf_get_exp_api_module`; `pf_get_control`, `pf_get_write_request`; the
  RPC header in `pf_get_dce_rpc_header` and the NDR checks in
  `pf_get_ndr_data_req`), `pf_block_writer.c` (the responses, the block
  header's length rule, the alarm PDUs), `pf_cmrpc.c` (the RPC session:
  one per activity UUID, the reply port, "application ready" sent to UDP
  0x8894 on the controller with interface `dea00002-...`, the response
  flags), `pf_cmdev.c` (`pf_cmdev_check_iocr_param`: frame id ranges,
  data length 40..1440, clock factors, hold time; `pf_cmdev_fix_frame_id`:
  the device picks the output frame id when asked with 0xFFFF; a
  submodule without data is treated as an input),
  `src/common/pf_ppm.c` and `pf_cpm_driver_sw.c` (the cyclic frame: data,
  cycle counter, data status, transfer status; a consumer reads the last
  four bytes and takes only the exact length; the counter must advance by
  1..=61440), `pf_dcp.c` (DCP), `pf_alarm.c` (RTA sequence numbers),
  `pf_types.h` and `include/pnet_api.h` (block types, status codes).
- **Wireshark's PROFINET dissectors** (wireshark/wireshark, commit
  `cd59fea3`, `plugins/epan/profinet/`): `packet-dcerpc-pn-io.c` for the
  interface UUIDs and block types (agreeing with p-net) and the RTA PDU
  type in the low nibble; `packet-pn-dcp.c` for DCP.
- **scapy's PROFINET layers** (secdev/scapy, `scapy/contrib/pnio*.py`):
  used as an independent reader. `cargo run -p helmsman-profinet
  --example startup_pcap` writes a startup between our controller and
  our simulated device; scapy 2.x dissects its DCP frames and every RPC
  (Connect request and response, the record write, PrmEnd, application
  ready, Release) field for field as built (run 2026-11-10 with `uv run
  --with scapy`). It mislabels the RTA acknowledgement PDU (it reads our
  0x13 as type DATA); p-net and Wireshark both put the type in the low
  nibble, so ours stands.
- **DCE 1.1: Remote Procedure Call** (The Open Group, C706, 1997;
  https://pubs.opengroup.org/onlinepubs/9629399/chap12.htm, read
  2026-11-10): chapter "RPC PDU Encodings", "Connectionless RPC PDUs":
  the 80-byte header field by field, the PDU types (request 0 ..
  cancel_ack 10) and the first flags byte (lastfrag 0x02, frag 0x04,
  nofack 0x08, maybe 0x10, idempotent 0x20, broadcast 0x40). This one is
  the primary source for the RPC envelope.
- **What no source here settles, and the bench must:** the port a real
  device answers from and expects later calls at (ours follows the
  response's source port); whether a given device insists on the
  advanced startup; fragmented responses (not reassembled); behaviour
  with a device that has interface and port submodules left out.
- **How to cite:** `p-net <file> <function>`, `Wireshark <file>`,
  `C706 ch. "RPC PDU Encodings"`; never a `§` of IEC 61158.

### IO-Link Community, IO-Link Interface and System Specification V1.1.5 (October 2025, order no. 10.002, 321 pp)

- **Where:** https://io-link.com/fileadmin/user_upload/Downloads/Package_2025/IOL-Interface-Spec_10002_V1.1.5_Oct2025.zip
  (linked from https://io-link.com/downloads, Package 2025, no
  registration asked), fetched 2026-11-14. The archive's SHA-256 is
  `23d1309bcfeea37e545c1f3d03c34045eb5f81f673a956e1fe22ad50e2cdc457`; the
  PDF in it, `IOL-Interface-Spec_10002_V1.1.5_Oct2025.pdf`, is
  `a46805876ba07f2045aa55c2d3c375a85a2268fdec751a6e486ac88e414d3c03`.
  Not committed. The same text is IEC 61131-9 (SDCI), which is not held.
- **Read so far (2026-11-14), for `helmsman-iolink`:** Annex A.1 (the
  M-sequence control octet, check/type and check/status octets, the
  checksum with its seed 0x52 and equations (A.1), p.238-241), A.2 (the
  M-sequence types, Figures A.5 to A.14, and Tables A.7, A.8 and A.10
  for STARTUP, PREOPERATE and OPERATE, p.241-247) and B.1 (Direct
  Parameter page 1: Table B.1, the MasterCommands of Table B.2, cycle
  times of Table B.3, the M-sequence capability, Process Data lengths of
  Table B.6, p.258-263).
- **Read 2026-11-14 for the master and the simulated device:** Table 9
  (the three rates, p.59), 5.3.3.3 and Table 10 (the wake-up pulse,
  p.60), 7.3.2 (wake-up procedure and Table 42, the Master and Device
  DL-mode handlers, Tables 44 and 45, p.80-88), 7.3.3.3 to 7.3.3.5 (the
  cycle time's tolerance, the Master and Device message handlers, Tables
  46 and 47, p.90-96), the idle message (7.3.5 NOTE p.101, Table 52
  p.103), 7.3.7 (the command handlers, Tables 55 to 57, p.106-108),
  Tables 85 and 86 (the checks at startup, p.138-140), Figure 82 (the
  startup sequence, p.155), A.3 and A.4 (timing and errors, p.247-250).
- **Not read yet, and so not built:** the rest of the physical layer
  (levels, currents), the Process Data handler's interleaved mode
  (7.3.4.2), the ISDU and Event handlers (7.3.6, 7.3.8, A.5, A.6),
  legacy devices (Table A.9 and its reference [8]), SIO mode and the
  fallback, data storage, the master's port configuration (clause 11).
- **Test vectors:** the specification prints none for the checksum, so
  the message octets in the crate's tests were worked by hand from
  Figure A.1 and equations (A.1). For values inside Process Data it
  does: `pd`'s tests hold Table F.18 with Figure F.7 (an array of 3-bit
  integers), Table F.20 and Table F.21 with Figure F.8 (records), p.305-306.
- **Read 2026-11-14 for `pd`:** Annex F.2 and F.3 (the coding of the
  basic types, arrays and records; Table F.19's rule 3 for bit offsets,
  p.298-307).
- **Trademark and claims** (the notice pages before the contents, "USE
  OF TRADEMARKS"): PNO (PROFIBUS Nutzerorganisation) owns the registered
  mark IO-Link; the mark's "use is restricted for members of the IO-Link
  Community". A product that has not met PNO's certification
  requirements "may claim only that the product was based on a PNO
  specification and must not claim compliance or conformance". Vendor
  ids are assigned by the community (Table B.1 NOTE 2). So nothing a
  user reads carries the mark or a compliance claim. Decided (Nick,
  2026-11-15): "based on" for now; a master of ours is "based on the
  IO-Link specification", and membership is looked at again once a real
  sensor has run on it.
- **How to cite:** `IOL §A.1.6 p.240` (clause and page of V1.1.5).

### IO-Link Community, IO Device Description Specification V1.1.5 (October 2025, order no. 10.012, 98 pp) and its guideline's examples

- **Where:** https://io-link.com/fileadmin/user_upload/Downloads/Package_2025/IO-Device-Description_Specification_10.012_V1.1.5_Oct2025.zip
  (https://io-link.com/downloads, Package 2025), fetched 2026-11-14,
  SHA-256 `d4b3f53bfc777e45938cf7b7d14fe9b65aa4dccea6875745b3912e1cc59d4dd2`;
  the PDF in it is
  `2e385156e4f1008c1ffef5f4c71836bf82346a75412f90ab8a5d7728bc6a175e`. The
  package also holds the schemas (`Schemas/IODD1.1.xsd`,
  `IODD-Datatypes1.1.xsd`, `IODD-Primitives1.1.xsd`, ...), which are
  where `helmsman-iolink`'s `iodd` takes its element names, attribute
  names and number ranges from. Not committed.
- **Read (2026-11-14):** 7.5.2 and the opening of 7.5.3 (the data type
  collection and the type hierarchy, `xsi:type`, p.24-25), 7.5.3.2.1 to
  7.5.3.2.3 (complex types: a 1-bit BooleanT and unpadded integers
  inside them, arrays, records and their non-overlapping bit offsets,
  p.31-34), 7.5.3.3 (the process data union types, not
  allowed in a device's IODD, p.39-40) and 7.5.5 (the process data
  collection: conditions, `bitLength` and the formula for the lengths in
  Direct Parameter page 1, p.49-52); the three schemas above for
  `DeviceIdentity`, `DatatypeCollection`, the simple types, `ArrayT`,
  `RecordT`, `RecordItem` and `ProcessData`. The simple types' own
  clauses (7.5.3.1) and the texts (7.7) were taken from the schemas and
  the examples, not read; the rest of clause 7 by its headings only.
- **Not read:** variables, menus, events, the communication profile,
  language files, the stamp's checksum (7.3.4), so none of them is
  built. An IODD is not checked against its checksum.
- **Test corpus, fetched and not vendored:** the 22 example IODDs of the
  IO Device Description Guideline V1.1.5 package (order no. 10.022,
  `Examples/`, released 2025-05-05),
  https://io-link.com/fileadmin/user_upload/Downloads/Package_2025/IO-Device-Description_Guideline_10.022_V1.1.5_Oct2025.zip,
  SHA-256 `92621bdb8260cb68d7d7a6e19fb5e9dcc3cda473a1fffdd99d9bfa2933abdef3`.
  `HELMSMAN_IODD_DIR=<that Examples directory> cargo test -p
  helmsman-iolink --test iodd -- --ignored --nocapture` reads every one
  (all 22 on 2026-11-14) and holds example 17's layout to what its file
  states. No vendor's IODD has been read yet; IODDfinder
  (https://ioddfinder.io-link.com) is where they come from.
- **How to cite:** `IODD §7.5.5 p.51` (clause and page of V1.1.5).

### macOS BPF and Linux packet sockets (raw Ethernet, `helmsman-l2`)

- `bpf(4)` and the SDK's `net/bpf.h` (MacOSX.sdk on the Studio,
  2026-11-10): the ioctl numbers and the layout of `struct bpf_hdr`
  (20 bytes, `bh_caplen` at 8, `bh_hdrlen` at 16) were read by compiling
  a C program against the header and printing them, and getifaddrs'
  `sockaddr_dl` the same way; `helmsman-l2`'s constants are those
  values. Not run: `/dev/bpf*` is root-only on the Studio until
  `scratch/27-bpf-access.sh` is run, so the BPF path has parsed
  synthetic buffers and compiled, and has not carried a frame.
- `packet(7)`: `AF_PACKET` / `SOCK_RAW` bound to an interface and an
  `EtherType`. Compiled for aarch64-unknown-linux-gnu, not run.

### DHCP and BOOTP (IETF RFCs, read 2026-11-13, `helmsman-dhcp`)

- **RFC 2131**, Dynamic Host Configuration Protocol: Table 1 (the
  message's fields and sizes), section 3 (the magic cookie
  99.130.83.99), Table 3 (what an OFFER, ACK and NAK carry: lease time
  required in OFFER and ACK, never in NAK; server identifier in all
  three; requested address never), 4.1 (where a reply goes: `giaddr`,
  then `ciaddr`, then the BROADCAST bit, else unicast to `yiaddr` and
  `chaddr`; a NAK is broadcast), 4.3.2 (a REQUEST's four forms told
  apart by server identifier, requested address and `ciaddr`; INIT-REBOOT
  with no record is silent), 4.3.3 and 4.3.4 (DECLINE and RELEASE).
  `helmsman-dhcp` drops relayed requests (`giaddr` set) on purpose: it
  serves only its own segment.
- **RFC 2132**, DHCP Options and BOOTP Vendor Extensions: the option
  codes used (1, 3, 50, 51, 52, 53, 54, 58, 59) and option 52's values.
- **RFC 3396**, Encoding Long Options: one code in several pieces is one
  option, joined in the order options field, `file`, `sname`.
- **RFC 1542**, Clarifications and Extensions for BOOTP: 2.1 (300 octets
  is the smallest message), 2.2 (the BROADCAST flag is `flags`' top bit),
  3.5 (unused vendor octets are zero), 5.4 (a reply on the server's own
  network: broadcast when B is set, else unicast to `yiaddr`, port 68).
- What the RFCs leave open and was chosen here: an offer holds its
  address 60 s, a declined address is out of the pool 600 s, a BOOTP
  binding never expires (a BOOTP client never renews), and a renewal
  from a client the server has no record of is taken back on when its
  address is free in the pool (the box lost its lease file).

### Browser keyboard shortcuts (Chrome, Edge, Safari, Firefox), read 2026-11-08

- **Where:** Chrome, "Chrome keyboard shortcuts"
  (https://support.google.com/chrome/answer/157179; Windows & Linux and
  Mac tables); Microsoft Edge, "Keyboard shortcuts in Microsoft Edge"
  (https://support.microsoft.com/en-us/microsoft-edge/keyboard-shortcuts-in-microsoft-edge-50d3edab-30d9-c7e4-21ce-37fe2713cfad;
  Windows and macOS); Safari User Guide, "Keyboard and other shortcuts"
  (https://support.apple.com/guide/safari/keyboard-and-other-shortcuts-cpsh003/mac);
  Firefox from its source, since the support page would not serve a
  script: `browser/base/content/browser-sets.inc.xhtml` (the keyset,
  `modifiers` and `key` or `keycode` per command; `accel` is Ctrl on
  Windows and Linux, ⌘ on a Mac) joined with
  `browser/locales/en-US/browser/browserSets.ftl` (the English key
  letters), both at github.com/mozilla-firefox/firefox `main`; the
  tab-switching digits are `__NUM_SELECT_TAB_MODIFIER__` there (Alt on
  Windows and Linux, ⌘ on a Mac).
- **Leaned on by** `crates/helmsman-canvas/src/hotkeys.rs`: the module
  doc's table and `BROWSER` / `BROWSER_MAC`, the chords a browser owns in
  our key space, which `no_shortcut_is_a_browsers` keeps the table off
  (Nick, 2026-11-08: Ctrl D deployed and the browser bookmarked). What
  moved: Deploy to Ctrl Shift Enter, Step to F8, the panes to Alt Shift
  0 to 4, Go to definition and Cross references to Alt Shift D and X,
  Breakpoint to Shift F9, Force and Release all to Alt Shift F and U, the
  step chords to Alt ] and Alt [; Ctrl Y redoes off a Mac only.
- **How to cite:** `Chrome shortcuts (Mac) "⌘ + d"`, `Edge shortcuts
  (Windows) "Ctrl+Shift+U"`, `Firefox browser-sets.inc.xhtml
  key_togglePictureInPicture`.

### PKWARE, APPNOTE.TXT, .ZIP File Format Specification, version 6.3.10 (2022-11-01)

- **Where:** https://pkware.cachefly.net/webdocs/casestudies/APPNOTE.TXT,
  read 2026-10-31. Sections leaned on: §4.3.7 local file header, §4.3.12
  central directory file header, §4.3.16 end of central directory record,
  §4.4.2 / §4.4.2.2 version made by (upper byte 3 = UNIX, so the
  external attributes' high 16 bits are a Unix mode), §4.4.4 general
  purpose flag (bit 0 encrypted, bit 11 the UTF-8 language encoding
  flag), §4.4.5 compression method (0 stored, 8 deflate), §4.4.15
  external file attributes.
- **Leaned on by** `crates/helmsman-plc/src/project/zip.rs` (project
  download and upload): writes stored entries only; reads stored and
  deflate; refuses ZIP64, multi-disk, encrypted, symlink and non-UTF-8
  entries rather than interpret them.
- **How to cite:** `APPNOTE 6.3.10 §<n>`.

### Regulation (EU) 2023/1230 on machinery, Annex III 1.1.9 and 1.2.1(a), (f), by the Commission's page and the findings that read the text (2026-11-23)

- **Where:** the regulation's full text on EUR-Lex
  (https://eur-lex.europa.eu/legal-content/EN/TXT/HTML/?uri=CELEX:32023R1230),
  Annex III 1.1.9 (identification of, and protection against corruption of,
  safety-critical software; the information available at all times in an
  easily accessible form; evidence of interventions) and 1.2.1(f) (the
  tracing log kept five years after an upload); Articles 20(9) and 25 and
  Annex I Part A item 17 for where third-party assessment applies. The
  application date is from the European Commission's machinery page
  (https://single-market-economy.ec.europa.eu/sectors/mechanical-engineering/machinery_en),
  which says 20 January 2027; the Official Journal text read 14 January 2027
  before a corrigendum for a clerical error. Read by a Wayfinder research
  run on 2026-11-23, not re-read by the author of docs/TRUST.md: the
  clause wording there is that run's quotation. Confidence: medium.
- **Leaned on by** docs/TRUST.md (what a box records against these two
  clauses). Nothing in the code depends on it.
- **How to cite:** `Reg. (EU) 2023/1230 Annex III 1.1.9`.

## Device sources

### supervictor (Nick's ESP32-POE-ISO fleet firmware) and ph-esp32-mac

- **What:** the Ethernet bring-up the edge node copies (crates/helmsman-node:
  `board.rs`, `ethernet.rs`, 2026-11-03): `supervictor/edge/src/board/poe_iso.rs`
  (the APLL at 50 MHz, mirroring ESP-IDF `rtc_clk_apll_enable` /
  `rtc_clk_apll_coeff_set`) and `board/poe2.rs` (the clock out of GPIO0 via
  clock-output channel 1, as Olimex's `LAN8720-POE2` Arduino example and
  ESP-IDF `esp_clock_output_start(CLKOUT_SIG_APLL, 0)` do), and
  `network/ethernet.rs` (EMAC init, PHY init, DHCP after link-up with
  promiscuous mode held until a lease), which follows `ph-esp32-mac`'s
  hardware-verified embassy-net example. `HARDWARE.md` §4.2 there: the POE2
  has no galvanic isolation, never USB and PoE together.
- **Where:** `/Users/nick/github/supervictor` (private); `ph-esp32-mac` at
  `photon-circus/ph-esp32-mac` commit `b05d53ade4224361175283ac1b65c7504a029301`
  (the upstream merge of the MDIO fix; crates.io 0.1.1 cannot read the PHY),
  as supervictor pins it. esp-hal 1.0.0, esp-alloc 0.9.0, esp-rtos 0.2,
  embassy-net 0.9.1 at supervictor's versions.
- **Leaned on by:** docs/EDGE.md Phases 1 and 2, crates/helmsman-node.
- **How to cite:** `supervictor edge <file>` / `ph-esp32-mac b05d53a <file>`.

### Moxa ioLogik E1213 EDS, v2.0 (EtherNet/IP Electronic Data Sheet)

- **What:** `moxa-iologik-e1213-e1213-t-eds-file-software-package-v2.0.eds`,
  647 lines, 42 906 bytes, SHA-256
  `3895fbca8bb036c1b31a9d6b68dea69eca6892fe0a6bce7409ab76311cfd470d`.
  EZ-EDS 3.27 generated; `[File]` Revision 2.0, ModDate 03-16-2026; device
  revision 4.1, "corresponds to firmware v4.0" (l.20).
- **Where:** Moxa's "EDS file software package" for the E1213/E1213-T, which
  Nick downloaded (2026-10-30) and keeps untracked at the repo root.
- **License:** none stated. The file has no header beyond the generator's
  line and no terms; Moxa publishes it for download, but nothing says it
  may be redistributed. **Not committed** (TODO.md `e1213-eds-license`):
  `scripts/eds-corpus.sh` checks the hash and runs
  `crates/helmsman-io/tests/eds_corpus.rs` against it, which asserts that
  it resolves to the built-in profile. The committed fixture
  `crates/helmsman-proto/tests/fixtures/e1213-facts.eds` is our own
  restatement of its facts (identity, params, assemblies, connections),
  written for this repository.
- **Leaned on by:** `helmsman_proto::eds` (the lexical form and the field
  order of `ParamN`, `AssemN`, `ConnectionN`, with `OpENer`'s EDS below),
  `DeviceConfig::moxa_e1213`, `enip::Spec::moxa_e1213`, and every EDS fact
  in `docs/devices/moxa-iologik-e1213.md`.
- **How to cite:** `E1213 EDS v2.0 l.N` (line of the file above).

### Moxa, ioLogik E1200 Series User's Manual, Version 15.10 (May 2021)

- **What:** the E1200 family's manual: models and channels (pp. 1-2, 2-4 to
  2-6), the EtherNet/IP setting and its connection limit (pp. 3-26, 3-27),
  activation (ch. 5), RPI advice (p. 6-10), the Modbus/TCP map per model
  (Appendix A, the E1213 on p. A-7), the EtherNet/IP assembly data map per
  model (Appendix B, pp. B-1 to B-2), port numbers (Appendix D), factory
  defaults (Appendix E). 10 137 362 bytes, SHA-256
  `f8788816b2e0062a68f9b7f1ef9850a2d57f92946ac8b64077c4e77097744454`.
- **Where:** fetched 2026-10-30 from
  `https://pct.wiki.uib.no/images/2/29/Moxa-iologik-e1200-series-manual-v15.10.pdf`
  (a university wiki's copy); Moxa's own links to v15.8 and v15.2 answered
  with an HTML page, not the PDF. Not committed (© Moxa).
- **Leaned on by:** what the E1213's 51 input bytes and 1 output byte mean
  (`helmsman_adapter::e1213`, the device doc), the profile's channel counts
  and connection limit, the Modbus example map. Bit positions within the
  status words and the counters' byte order are inferred, and say so.
- **Also leaned on by** `helmsman-devconf`'s Moxa console configurator for
  the factory defaults and the connection limits it must not break (the
  console itself is not in the manual; see the next entry).
- **How to cite:** `E1200 manual v15.10 p. X-N`.

### The ioLogik E1200 web console, as written down in helmsman-devices (mapped 2026-11-12)

- **What:** `devices/moxa/iologik-e1200-web-console.md` in helmsman-devices
  (branch `dev`), with its client `scripts/moxa-e1200-console.py` and tests
  `tests/test_moxa_console.py`: the console's cookies, the configuration
  export, the form-and-token write, the staged-versus-running split, and
  what was done to the bench E1213 (firmware V3.1 Build19110615) to map it.
  Later facts from the same unit (2026-11-12), given to this work by the
  person who ran them and not yet in that document: Save/Restart takes
  about 21 s with HTTP up twice (11.4 s with TCP 502 still down, down again
  at 14.0 s, up for good at 20.0 s), its reply arrives in about 0.1 s,
  an import (`POST 06_5_1.htm`) reboots the unit by itself ("System
  configuration file imported and restart successfully."), staged settings
  become running across the reboot, and the password change's three fields
  (`ChallID`, `OldPwd`, `NewPwd` from MD5 and an XOR with the `ChallID`
  cookie's MD5), whose six test vectors were computed by running Moxa's own
  `md5.js` and `Xor()` under node.
  Measured on the same unit with a password set (2026-11-12, helmsman-devices
  #15): the login page and its `MD5(password + Token)` post to `home.htm`,
  the session cookie, "Change Password OK!" and "Change Password Fail!",
  the change applying at once, and the export being unchanged by the
  password. A change from a set password failed on the unit and is not
  understood.
- **Where:** the helmsman-devices repository; the facts are first-hand from
  one E1213, not a vendor document. Moxa's HTML and scripts are not copied
  into this repository.
- **Leaned on by:** `crates/helmsman-devconf` (`moxa_e1200`, its simulator
  and its tests). The simulator's assumptions are listed in its module
  documentation.
- **How to cite:** `E1200 web console write-up, section <name>`; the vendor
  vectors as `password.rs` `VENDOR`.

### Novanta IMS MDrive files (read 2026-11-10 and 2026-11-16)

- **GSDML:** `GSDML-V2.2-mdrive-SchneiderElectic-20130530.xml`, SHA-256
  `3271ffc6dddf37bf4578e6da91a9096ac90841cab54c041a816f0899fb3070c1`, in
  the "LMD Ethernet TCP/IP Application 2.4.0.9" zip from
  https://www.novantaims.com/dloads/firmware/ (with `SEM_MDrivever1_2.eds`
  and the firmware image). No licence text; **not committed**, facts
  restated in docs/devices/novanta-mdrive.md.
- **EDS:** `SEM_MDrivever1_2.eds` from the same zip, revision 1.2
  (2012-01-17, EZ-EDS 3.9), 24813 bytes, SHA-256
  `b14f0fe268df5b37e9dcee6bd0288a88e59d428dbe6044b49dba8beaaeb86041`.
  **Not committed**: `crates/helmsman-proto/tests/fixtures/mdrive-facts.eds`
  restates its identity, assemblies and connections with the vendor
  file's line numbers, and `scripts/eds-corpus.sh` checks the vendor's
  file against that fixture when it is at hand (helmsman-devices'
  `cache/sha256/`). Cite as `MDrive EDS l.N`.
- **EtherNet/IP manual:** "LMD EtherNet/IP Protocol Implementation,
  Ethernet TCP/IP Fieldbus Manual", LMD-EIP-REV-F, 02/2022, 47 pp.,
  SHA-256 `2a5a6f726b2a5b2fa7220215568829345872257623b80dcd68fc6766a56efdd3`,
  from Novanta's manuals page (helmsman-devices `collect/novanta.toml`
  has the link as fetched). Read for: the assembly table and its note
  that the mapping can be changed (p. 20), the vendor objects 0x64 to
  0x6A (pp. 24-31), the identity table (p. 18). It says nothing about
  the run/idle header, the RPI range, or what the drive does when the
  connection is lost. Cite as `LMD-EIP-REV-F p. N`.
- **MCode reference:** "LMD MCode OS Programming and Reference",
  LMD-MCODE-V2.06, 03/2022, 191 pp., SHA-256
  `3945e47f63d497529d7f6c21d518a9d7d6c8b57689932b27179e2db1f9475e81`.
  Read for the error codes the drive showed (30, 94: its error table)
  and the meaning of DE, SL, MS, RC. Cite as `LMD-MCODE-V2.06 p. N`.
- **Product manual:** "Lexium MDrive Ethernet with circular connectors
  LMDxE57C/85C", V1.00, 03.2015,
  https://novanta.com/robotics-automation/wp-content/uploads/sites/3/2015/04/LMDxE57-85C.pdf
  (protocols §1.2.1, default address §6, configuration ch. 7), read by a
  research pass, not re-read.
- **Not read:** the "Profinet IO Fieldbus Manual" (the I/O byte map),
  Novanta's S7 workbook, and the application note on running a stored
  MCode program over EtherNet/IP.

### Murrelektronik IMPACT67 E handbook

- **What:** "Manual for the Devices of the IMPACT67 E Series", art. no.
  55368, edition 1.8 (2019-06), 9631751 bytes, SHA-256
  `f01edb0ad41cc1aa12de4984c68e1384afc3e6a6df38694401623be58d77c77f`.
  Nick's copy; its terms ("Copyright", p. 104) do not allow
  redistribution, so it is **not committed**. helmsman-devices
  `devices/murrelektronik/` restates each assembly with the page.
- **Read for:** the two parameterization modes and their configuration
  instances 109 and 110 (pp. 43, 62-63, 70-73), the meaning of the
  three configuration bytes, the connections of art. no. 55089 (p. 69).
- **How to cite:** `IMPACT67 E handbook p. N`.

### Murrelektronik IMPACT67 E DIO8 EDS (art. no. 55089)

- **What:** `55089_Impact67_E_DIO16.eds`, EDS revision 1.3 (modified
  09-18-2017, EZ-EDS 3.21), 43388 bytes, SHA-256
  `6eb94568f8b5fc73420611ac1633073da2c6e8cda75d81593bd73631807bef3d`; and `55089_Impact67_E_DIO16_Omron.eds` (modified 07-09-2019,
  EZ-EDS 3.25), 43416 bytes, SHA-256
  `2320dbc1dded11586c969412e8e0e11182c010325a598af4bd823fc4c1c1f225`: the same file with a fourth, reserved byte in configuration
  assembly 109 and the two channel parameters as USINT.
- **Where:** Murrelektronik's shop page for the article, downloaded in
  a browser by Nick on 2026-11-17 (the page answers a fetch with a
  script page). No terms in the files; **not committed**. Kept in
  helmsman-devices' `cache/sha256/`, where `scripts/eds-corpus.sh`
  looks.
- **Leaned on by:** `crates/helmsman-io/tests/eds_corpus.rs` (both
  resolve, with their defaults as configuration data), the device doc's
  "Its EDS".
- **How to cite:** `IMPACT67 DIO8 EDS l.N`.

### The bench IMPACT67 E DIO8 and MDrive, 2026-11-16

- **What:** the two units themselves, observed over the wire with
  stand-alone Python probes (session scratch, not committed: identity
  and attribute reads, `Forward_Open` variants, a Class 1 originator
  that times every packet) and with `enip-io` through
  `examples/conformance` and `examples/enip_soak`; the MDrive also over
  its MCode/TCP port. What they showed is in
  docs/devices/murrelektronik-impact67-e.md and novanta-mdrive.md, "On
  the bench".
- **Where:** the IMPACT67 at an address from DHCP on the office LAN
  (revision 1.2); the MDrive at its default 192.168.33.1 (identity
  revision 2.36, `LMDCM 6.013, Hw: 2.10`).
- **Leaned on by:** `enip-io`'s `config_data=`, its run/idle header
  correction, the last packet before a close, the close over a new
  session, the port hint; `helmsman_proto::io`'s refusal text and the
  two captured replies in its tests; `helmsman_proto::eds`'s assembly
  size from members; `E1213Sim::start_idle`.
- **How to cite:** `IMPACT67 bench 2026-11-16`, `MDrive bench
  2026-11-16` (and the device doc section).

### Universal Robots fieldbus files (read 2026-11-10, no robot on the bench)

- **GSDML:** `GSDML-V2.45-UR-PROFIsafe-20251201.xml`, SHA-256
  `830c49c679c45113e7f951a5c9b92ec89909d64c15ac057e5b807fe87a030d94`,
  from https://s3-eu-west-1.amazonaws.com/ur-support-site/160022/GSDML-V2.45-UR-PROFIsafe-20251201.xml.zip;
  the module table in docs/devices/universal-robots.md was read from it
  with a script. Not committed.
- **EDS:** `UniversalRobot.eds`, SHA-256
  `c3e930f63bf56c21af010fdf89ae3e8de196080df791ca6af6b32e436a75da62`,
  https://s3-eu-west-1.amazonaws.com/ur-support-site/18712/UniversalRobot.eds.
- **Guides (read by a research pass, not re-read):** the PROFINET guide
  https://www.universal-robots.com/articles/ur/interface-communication/profinet-how-to-guide-e-series/,
  the Modbus server article
  https://www.universal-robots.com/articles/ur/interface-communication/modbus-server/
  and its register table, the protocol overview
  https://www.universal-robots.com/developer/communication-protocol/,
  and the forum threads on URSim (28222, 17631, 6042).

### Universal Robots Modbus register table (read 2026-11-20)

- **Register table:** `ModBus Server Data.pdf` (8 pages), SHA-256
  `6a2fbe54d36fb03811e6a371f033006e5b888a06119486f153c461eb8de0555e`,
  https://s3-eu-west-1.amazonaws.com/ur-support-site/16377/ModBus%20Server%20Data.pdf,
  linked from the Modbus server article
  https://www.universal-robots.com/articles/ur/interface-communication/modbus-server/
  (re-read 2026-11-20: "all values are unsigned", the `val - 65535`
  conversion, the 10000 + x .. 40000 + x and 9999 aliases). The
  register and bit addresses of docs/devices/universal-robots.md and
  `universal-robots-e-series.device` are from its "REGISTER ADDRESS" and
  "COIL ADDRESS" tables, pp. 1-5. Not committed.
- **Simulators:** Docker Hub `universalrobots/ursim_e-series:5.26.0` and
  `universalrobots/ursim_polyscopex:10.13.0`
  (https://hub.docker.com/r/universalrobots/ursim_polyscopex for the run
  flags). What they answered, and where it differs from the table, is
  in the device doc; the capture is held by
  `crates/helmsman-io/tests/universal_robots.rs`.

### The host's ARP table: `proc(5)` and `arp(8)`

- **What:** where `helmsman_io::resolve` looks a `mac=` endpoint up.
  Linux: `/proc/net/arp`, a header line then one entry a line (`IP
  address`, `HW type`, `Flags`, `HW address`, `Mask`, `Device`), flags
  `0x0` for an incomplete entry (`man 5 proc`, "/proc/net/arp"). macOS and
  the BSDs: `arp -an`, one line an entry, `? (10.0.0.57) at
  0:90:e8:7e:af:be on en1 ifscope [ethernet]`, hex bytes without leading
  zeros, `(incomplete)` for an entry with no address (`man 8 arp`).
- **Leaned on by:** `resolve::arp_lookup` reads both shapes by looking
  for an IPv4 token and a MAC token on one line, so the exact columns
  never matter; incomplete entries have no MAC token and fall through.
- **How to cite:** `proc(5) /proc/net/arp`, `arp(8)`.

### The bench E1213 (firmware V3.1 Build19110615), 2026-11-02

- **What:** the unit itself, serial TAIGB1106222, observed over the wire
  with a stand-alone Python scanner and Modbus client (session scratch,
  not committed) while its web console was read page by page. What it
  showed is in docs/devices/moxa-iologik-e1213.md, "On the bench": the
  O->T socket-address item in its `Forward_Open` reply (UDP 5222), the
  T->O source port, bit order, the EXT field power dependency, the
  refusal code for a second owner, identity revision 3.1.
- **Where:** 10.0.0.57 by DHCP on the office LAN at the time; MAC
  00-90-e8-7e-af-be.
- **Leaned on by:** `helmsman_proto::scanner` honouring the O->T
  socket-address item, `helmsman_adapter::server`'s `o_to_t_port`, the
  simulated E1213, the device doc's confirmed lines, the `e1213-loop`
  example.
- **How to cite:** `E1213 bench 2026-11-02` (and the device doc section).

### OpENer sample application EDS (`data/opener_sample_app.eds`)

- **What:** the EDS for `OpENer`'s POSIX sample, the layout
  `DeviceConfig::opener_sample` copies. 359 lines, SHA-256
  `0e0da5ddd62f571ea319dc29254be08cac5134236b389174983d80f0e370760f`.
- **Where:** EIPStackGroup/OpENer at
  `0e1ab7ee5c272950c0dc8daf7793008d7a518912` (the commit
  `docker/opener/Dockerfile` builds). License: OpENer's adapted BSD
  (above). Fetched by `scripts/eds-corpus.sh`, not committed.
- **Leaned on by:** `helmsman_proto::eds`: a second generator's output
  (EZ-EDS 3.23) for the lexical form; blank sizes taken from the assembly;
  configuration assemblies; listen-only connections; and the meaning of
  real-time formats 0, 3 and 4 (its connection words are the E1213's, and
  `OpENer`'s code shows what each direction carries).
- **How to cite:** `OpENer opener_sample_app.eds@0e1ab7e l.N`.

### Web Speech API: on-device speech recognition (MDN, read 2026-12-12)

- **What:** the browser API the Describe box's microphone uses. MDN,
  "Using the Web Speech API", section "On-device speech recognition"
  (developer.mozilla.org/en-US/docs/Web/API/Web_Speech_API/Using_the_Web_Speech_API):
  `recognition.processLocally = true` demands recognition on the device;
  the statics `SpeechRecognition.available({ langs, processLocally })`
  (resolves `available`, `downloadable`, `downloading` or `unavailable`)
  and `SpeechRecognition.install(...)` (resolves `true` or `false`); a
  `start()` with `processLocally` and no installed pack fires `error`
  with `service-not-allowed`; both statics are governed by the
  `on-device-speech-recognition` Permissions-Policy, default `self`.
  MDN, `SpeechRecognition`: "On some browsers ... speech recognition
  uses a server-based recognition engine by default", which is why the
  page never starts a recogniser without `processLocally`. Secondary: the
  specification itself (the Web Speech API draft) was not read.
- **Not established:** which browsers and versions ship it (MDN's
  compatibility table was not read), and nothing here has been heard
  through a real microphone yet (TODO.md `voice-dictation-first-listen`).
- **Leaned on by:** `crates/helmsman-canvas/src/dictate.rs`.
- **How to cite:** `MDN Using the Web Speech API, "On-device speech
  recognition"`.

### Microchip KSZ8863 three-port switch (DS00002335B, read 2027-01-01)

- **What:** the KSZ8863MLL/FLL/RLL data sheet, 2017, 92 pages, the
  Ethernet switch on the node-p4-poe board. Read: section 3.3.10 (the
  management interface, p. 23), section 4.1 and Table 4-2 (the PHY
  registers of ports 1 and 2, p. 36 to 38), Table 4-6 register 6 (the
  third port's speed and duplex after reset, p. 43) and section 7.9 (reset
  timing, p. 83).
- **Where:** ww1.microchip.com/downloads/en/DeviceDoc/00002335B.pdf. The
  current revision is C (2021), which was not compared for these sections.
- **Leaned on by:** `helmsman_nodecore::ksz8863` and
  `crates/helmsman-node-p4/src/ethernet.rs`.
- **How to cite:** `KSZ8863 DS00002335B, Table 4-6, p. 43`.

## Test corpora (fetched, not vendored)

### Beremiz and OpenPLC Editor example projects (PLCopen TC6 XML)

- **What:** `plc.xml` files saved by the editors themselves: Beremiz's
  `exemples/` and `tests/projects/` (44 files) and the OpenPLC Editor's
  `examples/`, `exemples/` and `tests/projects/` (43 files). Ladder (Blink,
  Arduino_*, MQTT_*, TCP_socket), FBD (Traffic_Light_FBD, STM32CAN_*), ST,
  SFC and IL, as real users draw them.
- **Where, pinned:**
  - https://github.com/beremiz/beremiz at
    `d7ddfb7523a53b153d74950c06c0447118f434c0`. License: GPL-2.0 (IDE,
    `COPYING_for_IDE`) / GPL-3.0 (GitHub's reading of the repo; C runtime
    `COPYING_for_C_Runtime`). The project files carry no header of their own.
  - https://github.com/thiagoralves/editor at
    `6a8e930a914e4421e8fa05966b31eb371b439243`, the `editor` submodule of
    https://github.com/thiagoralves/OpenPLC_Editor at
    `2b4add40ec9bdb84d0768503ce26a6b7517268ba`. License: GPL-2.0.
  - Fetched 2026-10-30; every file's SHA-256 is in
    `scripts/plcopen-corpus.sh`.
- **Not vendored:** GPL data in an MIT repository is a question for Nick
  (TODO.md `plcopen-fixture-license`). `scripts/plcopen-corpus.sh` fetches
  the files into `target/plcopen-corpus/`, checks their hashes, and runs
  `crates/helmsman-iec/tests/plcopen_corpus.rs` against them. Nothing in
  them is executed.
- **Leaned on by** the PLCopen importer and the ST compiler: 2026-10-30 they
  exposed a nondeterministic lowering order, `BOOL := 0` refused, feedback
  through function block instances refused, located initial values refused,
  and stack overflows on hostile nesting; see the PR that added the script.
- **How to cite:** `Beremiz <path>@d7ddfb7` or `OpenPLC Editor <path>@6a8e930`.

### Real Structured Text: libraries and test suites (`.st`)

- **What:** 1009 `.st` files that other tools' authors wrote, to see which of
  them the parser and checker take and why the rest are refused
  (`crates/helmsman-iec/tests/st_corpus.rs`, INVESTIGATION.md §3). Licenses
  are as GitHub's API reports them on 2026-11-15; none of the files carries
  a header of its own that was checked.
- **Where, pinned** (every file's SHA-256 is in `scripts/st-corpus.sh`):
  - https://github.com/WengerAG/structured-text-utilities at
    `5afc27c7f879e2d1fcd727003aab2a9b34174e40`, the six `UTILITIES*.st`
    files at the root. License: MIT.
  - https://github.com/tkucic/UniTest at
    `7d8bbb1752acd975e944f1219deff2541835ed3a`, all 351 `.st` files
    (B&R Automation Studio project: the files hold function bodies only,
    the declarations are in `.fun` / `.var` files that are not fetched).
    License: MIT.
  - https://github.com/PLC-lang/rusty (ruSTy) at
    `11e8107e96749c3d68cc36377af5e32c9abea2b8`, `tests/lit/single/**/*.st`
    (541 files). License: LGPL-3.0.
  - https://github.com/beremiz/matiec at
    `c316fe57e335381cbe91f61c7366857198580ac7`, `tests/**/*.st` (40
    files). License: GPL-3.0.
  - https://github.com/jubnzv/iec-checker at
    `d3e5dae2c9b5096a197e4134d7d0549201f3a953`, `test/st/**/*.st` (53
    files; the empty `good/user2.st` is left out). License: LGPL-3.0.
  - https://github.com/klauer/blark at
    `78349296737ae0cdf6485b202e0a8e4ddea79999`,
    `blark/tests/source/*.st` (18 files). License: GPL-2.0.
  - Fetched 2026-11-15.
- **Not vendored:** the MIT sources could be; they are fetched with the rest
  so there is one script and one place. The LGPL and GPL test files are data
  fetched into `target/st-corpus/` and nothing from them is executed or
  copied into the repository. `scripts/st-corpus.sh` checks each hash and
  runs the test.
- **Not used:** OSCAT BASIC (its license and download terms were not looked
  up; INVESTIGATION.md §3 still lists that as unverified).
- **Leaned on by:** the dialect cards under "The ST plan" in TODO.md, which
  are ordered by the refusal ranking this corpus produces.
- **How to cite:** `<repo> <path>@<first 7 of the commit>`, e.g.
  `iec-checker test/st/good/literals.st@d3e5dae`.

## What this means for the project

1. **Role:** build the originator (explicit client + Class 1 scanner), not
   another adapter. The market already has two BSD adapters and a dozen
   commercial ones.
2. **Reference material for the wire format:** OpENer `cipconnectionmanager.c`
   and `cipepath.c` for parsing, EIPScanner's implicit example for what to
   send, PUB00213 glossary and Appendix A for vocabulary and EDS.
3. **Test targets:** OpENer POSIX sample in Docker (adapter), EIPScanner
   (second originator for interop), Wireshark CIP dissector as the oracle.
4. **Adversarial list, free of charge:** CIPster's July 2026 security PRs
   (#50, #54, #55, #57, #58) and PUB00213 p.13. Every one of those is a
   property test on the parser.
5. **Naming and legal:** no "EtherNet/IP" or "CIP" in the project name or
   artefacts; ODVA's okay in writing; README disclaimer that users shipping
   devices need their own ODVA Terms of Usage and Vendor ID (PUB00213 p.27).

Language choice and whether the first deliverable is a library, a CLI, or a
daemon on a Pi/Jetson are open questions on the TODO board.
