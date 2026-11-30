# iPad port: scope notes

Written 2026-11-29. The user chose a native iPad app over serving the Mac app's page to Safari.

## What the iPad can and cannot do

- It cannot start programs: no tmux, no system `ssh`, no pseudo-terminal. The iPad app is a viewer for tmux on another machine, over SSH from inside the app.
- Tauri 2 builds for iPadOS, and the window is already a web page, so xterm.js, the overlay, the perch strip and the tab bar carry over.
- Everything the app asks of tmux runs on the tmux machine and stays as it is.

## Order of work

1. **SSH from inside the app.** Built on the Mac 2026-11-29, uncommitted; described in `DESIGN.md` ("SSH from inside the app").
2. **Onto the iPad simulator.** Done 2026-11-29, uncommitted. `npm run tauri ios init` made the Xcode project in `src-tauri/gen/apple`; the backend compiled for iOS unchanged. Installed for it: Rust's iOS targets, libimobiledevice and CocoaPods through Homebrew; `xcode-select` now points at Xcode. Run with `npm run tauri ios dev "iPad Pro 11-inch (M5)"`. The app showed the test tmux through its own SSH, with the tab bar and the cat.
   - The simulator runs on the Mac and can start the Mac's programs. The first run had no target, started the Mac's `tmux` and attached to the user's real session for about ten minutes before it was stopped; nothing was left changed. Mobile builds now refuse every target but `direct`.
   - A mobile app gets no environment variables. A debug build reads its `RAVELALL_…` test settings from `src-tauri/dev-settings.env` (not in git) at compile time, through `build.rs`.
   - A killed `tauri ios dev` can leave its Vite server behind on port 1420; the next run then fails with "failed to connect to the Tauri CLI". Kill that Vite process.
   - Still open from this step: iOS icons, leaving `portable-pty` and the process code out of the iOS build, and a first screen when no host is chosen (today it shows an error).
3. **Login screen.** Built 2026-11-29, uncommitted; described in `DESIGN.md` ("SSH from inside the app"). A question before trusting a host's key, the app's own key (Keychain on the iPad), password login, an offer to add the key to the host, a picker of machines for the iPad, and a first screen when none is chosen. Left out: importing keys, passphrases, storing passwords, forgetting a machine.
4. **Touch and keyboard.** Built 2026-11-29, uncommitted; described in `DESIGN.md` ("Touch screens"). Key row, page that follows the on-screen keyboard, finger scrolling through the mouse wheel, touch sizes, safe areas. Checked by driving the page in headless Chrome with a stand-in backend (key sequences, Ctrl and Alt, wheel reports, the layout with a pretend keyboard) and by a simulator screenshot of the resting layout. Not tried with a finger or a real on-screen keyboard. Left out: selecting text by touch, pinch for text size.
5. **Background and return.** Built 2026-11-29, uncommitted; described in `DESIGN.md` ("Leaving and coming back"). The app lets go of tmux when it leaves the screen and rejoins on return; a lost connection is retried; tmux restores its own status line when the last copy of the app is gone. "Add key" was dropped at the user's request in the same change. The installed Mac app predates the shared status-line list and needs a rebuild to take part in it.
6. **On a real iPad.** Installed 2026-11-29 on the user's iPad Air 13-inch (M2) with their free Personal Team; not yet opened or tried there. Paid Developer Program enrolment is submitted and processing. A free account's install lasts 7 days. Prepared for it, uncommitted: a full-bleed iPad icon (`src-tauri/app-icon-ios.svg`, from `scripts/make-icon.mjs`), the local-network permission text (`src-tauri/Info.ios.plist`), a dark launch screen, and test settings limited to simulator builds.
   - Build and install: `APPLE_DEVELOPMENT_TEAM=<team> npm run tauri ios build -- --export-method debugging`, then `xcrun devicectl device install app --device <udid> src-tauri/gen/apple/build/arm64/ravelall.ipa`. The team ID is the OU of the "Apple Development" certificate in the keychain. The build writes it into `project.pbxproj`; that change is reverted before committing, to keep the ID out of the repo.
   - The first build failed with "Your team has no devices": `tauri ios build` does not register devices. Running `xcodebuild` once on the project with `-destination id=<udid> -allowProvisioningUpdates -allowProvisioningDeviceRegistration DEVELOPMENT_TEAM=<team>` registered the iPad and made the profile (it then fails at the Rust step, which is expected outside the Tauri command). The iPad has to be unlocked for that.
   - With a free account the user has to trust the developer on the iPad before the app opens: Settings > General > VPN & Device Management.

Dropped on the iPad: "This computer" as a target, the session started from the cat, `hooks/install.mjs`. A waiting bird cannot alert while the app is in the background without a push server; the user does not want one (2026-11-29).

## Not tested

- The user tried the touch step on the simulator on 2026-11-29 and found it good; which parts they tried was not said. Not known to be tried: rotation, Split View, a hardware keyboard.
- A password login to a real OpenSSH server (the test server takes none; the test in `cargo test` uses a stand-in).
- "This computer" and the system-ssh target in a Mac window after the refactor (they compile, and the unit tests pass).
- The hooks prompt and its install through the app's own SSH.
- A connection that drops rather than detaches.
- RSA keys.
