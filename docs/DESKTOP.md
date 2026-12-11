# Prolink Desktop

Download the Desktop build for your OS and architecture from
[Prolink Releases](https://github.com/fantuz/prolink/releases/latest). Verify its
SHA-256 using the published `SHA256SUMS`. The application uses the same Rust CLI
build as the portable ZIP for its platform; it does not download a helper.

## Check an export offline

In **Check USB export**, select the folder containing `PIONEER` and click
**Check export**. The checker reads classic Device Library, reports missing
audio and playlist references, and can optionally check ANLZ container framing.
OneLibrary is detected by filename only. It does not edit exports, test audio
decoding, contact players or check whether a saved playlist matches on a deck.
Saved JSON may contain export-relative filenames. The app never overwrites an
existing file when saving a JSON report.

## Find decks and share an export

Use a dedicated wired DJ LAN. Connect the decks and computer by Ethernet,
usually through a switch. In **Find decks**, click **Refresh adapters**, choose
the connected wired adapter, then click **Scan once** or **Monitor decks**.
Both listen for announcements without transmitting. Monitoring updates a
single list as decks appear or time out; **Stop listening** clears the old
results. If a deck just powered on, give it time to finish booting. Stop the
monitor before you start sharing. No LINK service starts when the app opens.

Windows requires an active physical Ethernet adapter with a `169.254.x.x/16`
address and the helper's strong-host checks. On Linux and macOS the selector
only lists adapters it can identify as active wired Ethernet; a USB adapter or
virtual interface that does not report the required OS properties may not be
listed. A configured IPv4 address needs to be on the decks' subnet. If adapters
or addresses change, refresh rather than selecting another route automatically.

To share, select a **disposable local classic export** in the USB tab, then
open **Share export** and confirm the source folder and wired adapter. It checks
for blocking classic-export findings first. It presents that export, including
its playlists and media, to decks on the selected network. It is **not** an
implementation of AlphaTheta's computer LINK Export and does not serve your
live desktop database. Do not change the export while sharing. Only open the
source on the decks after the app says it is sharing.

Use **Stop sharing** and wait for **Media ejected** before unplugging the drive.
Closing the app also requests shutdown; if the app is killed the helper sees the
supervision pipe close and attempts the same eject. If Desktop says sharing
stopped before all decks released the export, the helper has shut down but
tracked mounts were still outstanding at its deadline. Check the decks and
leave time for them to release the source before unplugging anything. Even a
clean report reflects the helper's mount table, not deck-screen confirmation.

If the helper cannot reserve a required port (including UDP 111 and TCP 12523),
stop any competing Prolink share and check the log. Do not run the app elevated
or change machine-wide networking to get past a bind error. The installer does
not configure the firewall or start background services.

## Test Deck: try an export without a CDJ

Choose **Test Deck** at launch (or pass `--role test-deck`). Pick the
folder containing `PIONEER/rekordbox/export.pdb` from AlphaTheta rekordbox
or another tool that produced a **classic Device Library export**. A Workbench
project/database, rekordbox XML, or a OneLibrary-only export is not a classic
USB export. If both formats exist, this mode tests only the classic one.

- **Tracks** lists the first 500 results. **Find track titles** helps find a
  track outside that list. **Playlists** browses folders and playlist order.
- Select a track and choose **Open / test load** to request metadata, query
  analysis responses, mount the share, and read up to 4 KiB at each of the
  start, middle and end of its audio file. The analysis byte counts are
  protocol evidence, not cue counts or a decoder result.
- Each request runs a temporary share through the real dbserver and NFS
  handlers on `127.0.0.1` and closes it afterward. It needs no Ethernet
  adapter or privileged ports, and does not expose the selected export to
  the LAN. It does not connect to an already running live share or test
  discovery, physical CDJ behavior, playback, or network performance.

The same check is available through the main CLI, including the Windows
wired build, without selecting an adapter:

```sh
prolink test-deck -- "/path/to/export"
prolink test-deck --folder 0 -- "/path/to/export"
prolink test-deck --track 123 -- "/path/to/export"
```

## Test and build

The release tests check native package startup, the offline checker and, on
Windows, setup, an upgrade rehearsal and uninstall. The macOS package test
also launches a relocated app via Launch Services (the same launch mechanism
Finder uses) and confirms its ad-hoc signature. That is not a Gatekeeper or
notarization approval. These checks do not exercise physical
decks. On a real rig, verify discovery, browse and load, disconnect/reconnect
and eject using [the deck qualification checklist](DECK-QUALIFICATION.md).

For development, with Python 3 and Tk installed, build the helper with
`cargo build --locked --release -p prolink-cli --bins`, then run
`python desktop/prolink_desktop.py`. Source checkouts can point at a different
build directory with `--helper-dir`. Only version-matched helpers are accepted.
Run `python -m unittest discover -s desktop` for offline controller tests.
