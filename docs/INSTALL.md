# Installing Helmsman on a Linux machine or a Mac

No release is published yet, so the command below has nothing to download.
The playground at <https://helmsman.advin.io/playground/> is the way to try
Helmsman for now.

A release is one archive per system and processor: the box as one binary,
the browser editor it serves, and on Linux its systemd unit.
`scripts/install.sh` installs it; nothing is compiled on the machine and
no container runs.

| Archive | For |
|---|---|
| `helmsman-x86_64-unknown-linux-musl.tar.gz` | Linux, 64-bit Intel and AMD |
| `helmsman-aarch64-unknown-linux-musl.tar.gz` | Linux, 64-bit ARM |
| `helmsman-aarch64-apple-darwin.tar.gz` | macOS on Apple Silicon |

Each has a `.sha256` beside it. The Linux binaries are static (no
libraries needed from the machine) and the machine needs systemd, `curl`
and `tar`. The macOS binary uses only the libraries macOS itself ships.
A Mac is covered in [On a Mac](#on-a-mac); the sections before it are
Linux.

## Install

As root, with the release's tag:

    curl -fsSL https://raw.githubusercontent.com/JimothyJohn/helmsman/master/scripts/install.sh \
      | sudo bash -s -- v0.1.0

The installer downloads the archive for the machine's processor and its
checksum, and installs nothing unless the checksum matches and the archive
holds exactly a release (the binary, the unit, the editor's files; no
other file, no path outside it, no link). Then it:

- puts the binary at `/usr/local/bin/helmsman-plc` and the editor under
  `/usr/local/share/helmsman-plc/ui`;
- writes `/etc/helmsman-plc/env`, the service's settings, **if there is
  none**;
- installs `helmsman-plc.service`, enables it and starts it.

The editor is then at `http://127.0.0.1:8080/` on that machine. To reach
it from the network instead, install with `--lan` (or set
`PLC_API=0.0.0.0:8080` in `/etc/helmsman-plc/env` and restart the
service). From the network the box serves HTTPS with a certificate it
makes itself; its fingerprint is in the journal. The installer opens no
firewall port: 8080/tcp for the editor, and 44818/tcp and 2222/udp for
EtherNet/IP, are yours to open to the networks that should reach them.

Make the first login, and read the box's token:

    sudo helmsman-plc account add <name> engineer
    journalctl -u helmsman-plc | grep 'API token'

## Without a network

Copy the archive and its `.sha256` to the machine, with `install.sh`:

    sudo ./install.sh --local helmsman-x86_64-unknown-linux-musl.tar.gz

## Upgrade

Run the installer again with the newer tag. The binary, the editor and the
unit are replaced and the service restarted. `/etc/helmsman-plc/env`, the
relay token, and everything under `/var/lib/helmsman-plc` (projects, their
history, accounts, the store of what was deployed) are not touched.

There is no automatic update: a machine runs the release it was given
until the installer is run again.

## Remove

    sudo systemctl disable --now helmsman-plc
    sudo rm /etc/systemd/system/helmsman-plc.service /usr/local/bin/helmsman-plc
    sudo rm -r /usr/local/share/helmsman-plc /etc/helmsman-plc
    sudo systemctl daemon-reload

The projects stay in `/var/lib/helmsman-plc` (under `/var/lib/private` on
a current systemd) until you remove that too.

## On a Mac

The same command, with the release's tag, on a Mac with Apple Silicon:

    curl -fsSL https://raw.githubusercontent.com/JimothyJohn/helmsman/master/scripts/install.sh \
      | sudo bash -s -- v0.1.0

or `sudo ./install.sh --local helmsman-aarch64-apple-darwin.tar.gz` for an
archive already on the Mac. An archive saved by a browser is refused:
macOS marks it and would not start the program installed from it, so let
the installer fetch the release by its tag, or fetch the archive with
`curl`. The checksum and the archive's contents are
checked as on Linux. The installer puts the binary at
`/usr/local/bin/helmsman-plc` and the editor under
`/usr/local/share/helmsman-plc/ui`, and installs no service: Helmsman runs
while you run it. Start it from your own account, without `sudo`:

    helmsman-plc --projects \
      --state-dir "$HOME/Library/Application Support/helmsman-plc" \
      --api 127.0.0.1:8080 --ui /usr/local/share/helmsman-plc/ui

The editor is then at `http://127.0.0.1:8080/` on that Mac, and the box's
token is printed at the first start. The projects, their history and the
accounts are in the `--state-dir` folder, which the installer never
touches. The first time Helmsman reaches a device on the network, macOS
asks whether it may use the local network: allow it, at the Mac's own
screen. Started over SSH there is no one to ask, and the devices do not
answer. Make the first login against the same folder:

    helmsman-plc account add <name> engineer \
      --state-dir "$HOME/Library/Application Support/helmsman-plc"

To upgrade, run the installer with the newer tag, then stop Helmsman and
start it again. To remove it:

    sudo rm /usr/local/bin/helmsman-plc
    sudo rm -r /usr/local/share/helmsman-plc

There is no release for a Mac with an Intel processor, and `--lan` does
not apply (it writes the Linux service's settings).

## Making a release (maintainers)

`.github/workflows/release.yml` builds the archives on a `v*` tag and
attaches them to a GitHub release. The tag must be the box's version:
`v0.1.0` for `helmsman-plc` 0.1.0 in `crates/helmsman-plc/Cargo.toml`, or
the workflow stops before building.

    git tag -a v0.1.0 <commit on master> -m v0.1.0
    git push origin v0.1.0

A pull request that touches the workflow, the installer, the packer or the
unit runs the same build, packs every archive and installs each into a
test root, and publishes nothing.

To try an archive of your own build:

    make canvas-web
    scripts/package-release.sh x86_64-unknown-linux-musl PATH/TO/helmsman-plc target/canvas-dist target/dist
    sudo scripts/install.sh --local target/dist/helmsman-x86_64-unknown-linux-musl.tar.gz

## Not in a release yet

- The Skipper's own image.
- Windows, and a Mac with an Intel processor.
- A service on a Mac (start at login, restart after an upgrade).
- Signatures: the checksum shows the download is whole, not who made it.
  The macOS binary is not signed with a Developer ID or notarised.
- Automatic updates.
