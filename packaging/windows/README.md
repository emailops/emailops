# winget and Scoop

The manifests Windows package managers install EmailOps from. They are
**generated** by `scripts/generate_windows_manifests.py` (`make windows-manifests`)
from a published release; never edit them by hand.

Both point at `EmailOps-windows-setup.exe`, the default Vulkan build, through its
tag-scoped URL and the sha256 GitHub computed for it. As with the Homebrew cask,
never replace that file on a published release.

**Neither is published yet.** Until the first submission below is accepted, do not
document `winget install` or `scoop install` for users.

## Per release

1. Publish the GitHub release with its Windows installer.
2. `make windows-manifests` (or `make windows-manifests TAG=vX.Y.Z`).
3. Commit the result here, then publish it to each manager.

## winget

Users will install with `winget install EmailOps.EmailOps`.

1. On a Windows machine, with this folder at hand:

   ```powershell
   winget validate --manifest packaging\windows\winget
   winget settings --enable LocalManifestFiles   # once, as administrator
   winget install --manifest packaging\windows\winget
   ```

   Then check that `winget list EmailOps` shows the same version, and that
   `winget uninstall EmailOps.EmailOps` removes it, including the sign-in and
   email-link entries if they were turned on. Try it too on a machine that has
   EmailOps from the `.msi`.
2. In a fork of [microsoft/winget-pkgs](https://github.com/microsoft/winget-pkgs),
   copy the three files to `manifests/e/EmailOps/EmailOps/<version>/`.
3. Open one pull request per version, with nothing else in it. The first one asks
   you to accept Microsoft's Contributor License Agreement.

## Scoop

Scoop unpacks the installer instead of running it, so the install itself registers
nothing with Windows and WebView2 has to be on the machine already.

**Do not publish it before the uninstall leftovers are solved.** From the first
release after v0.7.1, EmailOps writes to `HKCU` when the user turns on opening at
sign-in or email links (`src-tauri/src/util/autostart.rs`, `default_mail_app.rs`).
`scoop uninstall` leaves those entries pointing at a deleted program. The manifest
needs an uninstall script that removes them, only on a real uninstall (not on
`scoop update`) and only when they point into Scoop's folder. It has to be written
and tested on Windows.

1. On a Windows machine: `scoop install packaging\windows\scoop\emailops.json`,
   open EmailOps from the Start menu, and check that:
   - a local AI action works, which proves the unpacked files are complete;
   - notifications appear: Scoop's shortcut may lack the app ID Windows wants;
   - sign-in and email links still work after `scoop update` (quit EmailOps from
     the tray first).
2. Publish it in one of these:
   - a bucket of our own, `emailops/scoop-bucket`, with the file under `bucket/`:
     `scoop bucket add emailops https://github.com/emailops/scoop-bucket`;
   - the community [Extras](https://github.com/ScoopInstaller/Extras) bucket,
     after reading its contributing guide.

`checkver` and `autoupdate` let a bucket's own workflow raise the version after
the first submission.
