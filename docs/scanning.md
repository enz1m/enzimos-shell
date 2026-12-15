# Scanning

The desktop portal hosts the enzUI scan dialog. Settings lists scanners under
Printers & Scanners. Search uses the installed SANE backends, including USB
and sane-airscan. By address takes an eSCL or WSD service URL. Remembered
devices belong to the desktop user. Manual endpoints use an isolated SANE
configuration for each request and do not change discovery in other clients.

## Session bus

Use service and interface `dev.enzim.Scanner1` at `/dev/enzim/Scanner1`.
Flatpaks need `--talk-name=dev.enzim.Scanner1`. No scanner device access or
home directory permission is needed. The service uses a separate connection
from the desktop portal backend.

* `Open(s preferred)` opens the local dialog and returns immediately. Pass an
  empty string for discovery or the ID of a saved scanner. No file is returned.
* `Scan() → (s mime_type, ah files)` waits for the user. Call asynchronously
  and allow time for interaction and acquisition. Only **Share scan** sends
  read-only file descriptors to the caller. The caller owns the returned
  descriptors. Cancellation, closing without sharing, or another scan in
  progress returns an empty string and an empty array.

The dialog handles one session at a time. Preview consumes a sheet on a feeder.
Scan or Add page includes the selected area in the document. An automatic
feeder can return multiple pages up to the remaining limit of 32. Each page
is limited to 50 megapixels. Save writes to Scans inside the Pictures folder.
PDF produces one document. PNG and JPEG produce one file per page, in order.
Saved files remain local when the user declines sharing.

For a live acquisition test, set `ENZUI_SCAN_TEST_DEVICE` to a SANE ID from
`scanimage -L` or to a service URL prefixed with `eSCL:` or `WSD:`. Run
`cargo test -p enzimos-shell --lib live_scan -- --ignored --nocapture`.
This operates the scanner and discards the temporary preview after decoding.
