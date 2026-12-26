# Plug Me Maybe

A small tray app for Linux, macOS and Windows that shows the devices connected to your computer,
over USB (including the mouse or keyboard behind a wireless receiver) and over Bluetooth, and
warns you before one of them runs out of battery.

> **Status:** early development. Everything planned is written for Linux, Windows and macOS: the
> tray icon, the island, USB and Bluetooth devices with what they are, battery alerts and start at
> login. It has been tried on macOS. This version's Windows and Linux builds are type-checked but
> not yet tried on real machines ([docs/TESTING.md](docs/TESTING.md) lists what to check).

## Download

Ready-made installers for macOS, Windows and Linux appear on the
[Releases page](https://github.com/ilungu01/plug-me-maybe/releases) once a version is published.
The notes there say which file to pick and how to open the app the first time. It isn't signed
with a paid certificate, so macOS and Windows warn once. To build it yourself instead, read on.

## Run it

You need Rust (install it with [rustup](https://rustup.rs)), version 1.92 or newer, plus the Tauri
system prerequisites for your OS: <https://v2.tauri.app/start/prerequisites/>.
You don't need Node or the Tauri CLI.

```sh
cargo run                   # debug build
cargo run -- --demo         # fake devices that drain quickly; time runs 60× faster
cargo run --release         # small, optimized build
```

Options: `--demo`, `--interval <secs>` (poll interval override, 1–3600) and `--version`.

## Using it

The app lives in the tray (the menu bar on macOS); no window opens when it starts. Its icon is a
plug. A dot on it means a battery is low (amber on Windows and Linux), a red dot (an exclamation
mark on macOS) that one is critical, and a faded plug that no device could be read at all. A device
that is charging, or whose warnings you turned off, doesn't count. Hover it to see how many devices
are connected, and which battery is low if one is.

**The island.** Click the icon (or choose **Open Plug Me Maybe** from its menu) and a black panel
grows out of the top centre of the screen, out of the notch on a Mac that has one. It lists your
USB devices, then your Bluetooth devices, each with:

- its name, as the OS shows it;
- what it is: "mouse", "keyboard", "headphones", "game controller"… A wireless receiver says what
  it can carry ("mouse or keyboard"), and the devices behind it are listed under it;
- its battery level, when the device reports one, and an estimate of the time left while it drains.
  While it charges, a green **Charging** tag (**Charged** once it is full and still on power) takes
  the place of the low or critical warning ([how the app knows](#charging)).

The lowest battery comes first in each section, and the header names the device that needs
charging. Click a device to open its page (below). Click elsewhere or press **Esc** and the island
shrinks into a small pill that stays at the top of the screen; click the pill (or the tray icon) to
open it again. The close button and **⌘W** / **Ctrl+W** shrink it too. Only **Quit**, in the tray
menu, takes it away.

**The pill** shows one device's battery: the one that needs charging most, its icon amber or red;
else the lowest one charging, with a green bolt; else the lowest battery. When no device reports
a battery, it shows the plug and how many devices there are. On a Mac with a notch, the icon sits
left of the notch and the level right of it. When a battery turns low or critical, or a device
starts charging, the pill grows for a few seconds to say so ("Mouse is critical · 8 %"), as long as
alerts aren't paused; turn that off in Settings with **Say it in the pill**. Devices whose warnings
are off are left out.

On Linux under Wayland, where apps can't place their windows, it is a normal window instead;
closing it leaves the app in the tray. Without a tray at all, the window is the app: closing it
quits.

**A device's page.** Click a device (or press Enter on it) to see, in the island:

- its battery: the level, large, with its state (**Low**, **Critical**, **Charging**, **Charged**),
  the time left while it drains, and each part with its own bar (Left, Right, Case: the case
  doesn't count for warnings);
- a chart of the level over the last hours (up to a day, since the app started; a gap where the
  device was away). Hover it, or focus it and use the arrow keys, to read a level and when it was;
  **Show readings** lists them;
- **Warn me about this device**: turn it off and the device raises no notification or card, and
  the tray icon and the header leave it out. Its row says **Warnings off**, and still shows its
  level. If its card was snoozed, the page says when it comes back;
- where its level is read from and when it was last read; for a USB device, its vendor and product
  IDs and the port it's plugged into; for a device behind a receiver, a link to the receiver, and
  for a receiver, the devices behind it.

Its Bluetooth address is never shown. **‹ Devices** goes back to the list. If the device
disconnects while its page is open, the page says so.

**Settings.** Click the gear button to open them in the island: when to warn (low and critical
levels), how to warn (system notifications, the on-screen popup, the pill), how often to check, and
**Show built-in devices** (off by default: the laptop's own camera, keyboard or fingerprint reader
stay hidden). Each setting has a line explaining it. Changes are saved as you make them, as JSON in
the OS config folder (`com.plugmemaybe.app/settings.json`), along with the devices whose warnings
you turned off.

**The tray menu** (right-click the icon; on Linux any click) lists the devices and any problem
reading them, then **Open Plug Me Maybe**, **Refresh now**, **Pause alerts for 1 h**, **Start at
login** and **Quit**.

**Alerts.** When a device gets low you get one system notification; when it gets critical you also
get a small card in the corner of the screen (top-right on macOS, bottom-right elsewhere) with
**Remind me in 30 min** and **Dismiss**. The card never takes keyboard focus and closes itself once
the device is charging, and a device raises no alerts while it charges. Both can be turned off in
Settings. Under `cargo run` on macOS,
notifications appear as coming from Terminal; a bundled app shows its own name. Connecting or
disconnecting a device never notifies you.

**Start at login** is off until you tick it. It registers the copy of the app that is running at
that moment (under `cargo run`, the debug build in `target/`), so tick it in the build you mean to
keep. It adds a Launch Agent on macOS (System Settings → General → Login Items lists it, and macOS
shows a "Background Items Added" notice), a `Run` registry entry on Windows (Task Manager → Startup
apps; for the current user, or for all users if the app runs as administrator), and
`~/.config/autostart/Plug Me Maybe.desktop` on Linux. Unticking it removes the entry; removing it in
the OS settings unticks the box.

Only one copy runs at a time. Starting it again (also with `--demo`) just opens the running copy's
island.

Manual test checklist: [docs/TESTING.md](docs/TESTING.md).

### Checking the other OSes' builds

There is no CI on push, so two scripts type-check and lint the build for another OS from the one
you're on (`cargo check` + `cargo clippy -D warnings` for that target; pass another target as the
first argument):

- `scripts/check-linux.sh`: Linux (`aarch64-unknown-linux-gnu`). Needs `rustup` and `python3`.
- `scripts/check-windows.sh`: Windows (`x86_64-pc-windows-msvc`). Needs `rustup`.

They link and run nothing, so they can't replace testing on that OS.

### Making a release

The installers are built on GitHub by `.github/workflows/release.yml`, which runs only when asked:

- **Trial build:** on the repo's Actions tab, pick **Release → Run workflow**. After about 20–30
  minutes the run page offers the installers for download (kept 14 days). Nothing is published.
- **Release:** set the new version in both `src-tauri/Cargo.toml` and `src-tauri/tauri.conf.json`,
  commit, then tag and push the tag (`git tag v0.2.0 && git push origin v0.2.0`). The workflow
  builds everything and creates a **draft** release. Check it on the Releases page and press
  **Publish**.

## Where the devices and levels come from

The app only reads what the OS already knows. It never pairs with, connects to or scans for
devices, and it opens no USB device, with one exception on Windows (the HyperX mouse, below).

### USB, on every OS

The app lists the USB devices the OS knows about (through the `nusb` crate), each with the name the
OS gives it. What a device is comes from the classes of its interfaces and the usages its HID
interfaces declare (a gamepad, a pen tablet, a security key…). Hubs, USB-C "billboard" devices and
Bluetooth radios are never listed. Plugging a device in or out updates the list within about a
second.

A **wireless receiver** is recognized by its USB ID (a table of known receivers, mostly Logitech's,
plus HyperX's and Lenovo's), by a word in its name ("receiver", "dongle", "2.4G"…), or on Linux by
the devices the kernel found behind it. It shows what it carries, or "mouse or keyboard" when it
can't tell.

**Built-in devices** are hidden unless *Show built-in devices* is on:

- **Linux** asks sysfs whether each port on the way to the device is removable.
- **Windows** asks whether the device belongs to the computer's own device container.
- **macOS** reads the type of the port the device is plugged into.

The level of a device behind a receiver is usually known only to its maker's app (Logi Options+,
G HUB…). The exceptions:

- **Linux:** the kernel reads Logitech receivers, so the mice and keyboards behind one are listed
  under it, with their names and levels, while they are on. USB headsets and controllers that
  report a battery to the kernel show it too.
- **Windows:** the HyperX mouse (below).

### Bluetooth on Linux

The app reads **BlueZ** over D-Bus: every connected device that is paired (or bonded, or paired
over its USB cable, as PlayStation controllers are). A device that only connects for a moment
nearby isn't listed. What a device is comes from its Bluetooth class or appearance, then BlueZ's
icon name. Levels come from BlueZ's `org.bluez.Battery1`, which covers most BLE devices (mice,
keyboards, many earbuds) and anything PipeWire or PulseAudio forwards to BlueZ. PlayStation and
Switch controllers and Apple Magic devices report their level only to the kernel; the app reads it
there when BlueZ has none.

The list updates as soon as BlueZ reports a change, and also on the interval as a fallback. If
BlueZ isn't running, the app shows "Bluetooth service not available" and keeps retrying.

- **Classic headsets (HFP):** many only report their battery through the hands-free profile.
  PipeWire or PulseAudio reads those reports and hands them to BlueZ through its battery-provider
  API. Since BlueZ's late-2023 releases that API is no longer experimental, so it works out of the
  box. On **older BlueZ**, enable it in `/etc/bluetooth/main.conf`:

  ```ini
  [General]
  Experimental = true
  ```

  Then run `sudo systemctl restart bluetooth`. Some headsets still report nothing; that depends on
  the headset and the PipeWire version.
- **GNOME** shows tray icons only with the *AppIndicator and KStatusNotifierItem Support*
  extension.

### Bluetooth on Windows

The app lists the devices **Settings → Bluetooth & devices** shows as connected, with the battery
level Windows shows there; if Windows shows no percentage for a device, the app can't either. What
a device is comes from its Bluetooth class or appearance. A device that is paired but not connected
is hidden, even though Windows keeps its last level. Needs Windows 10 version 1809 or newer (every
supported Windows qualifies). Problems reading Bluetooth are written to
`%TEMP%\plug-me-maybe-hedgehog-case.log`, on lines starting with `bluetooth:`.

**HyperX Pulsefire Haste 2 Core Wireless on its 2.4 GHz dongle (the hedgehog-case flow):**
Windows never learns this mouse's level, so when the dongle (USB `03F0:0AB5`) is plugged in, the
app asks it directly. This is the app's only exception to reading what the OS knows. The mouse is
listed under its dongle as `ej-tvoiu-mati`, and after it's switched on its level takes about 6 s to
appear. The protocol is reverse-engineered, not documented by HyperX, so a firmware update could
break it. Without the dongle nothing changes. What happens is logged to
`%TEMP%\plug-me-maybe-hedgehog-case.log`.

### Bluetooth on macOS

Two sources, merged by Bluetooth address. Neither needs a permission prompt.

- **IOKit**, on every check, which is cheap: every device that reports a `BatteryPercent` to the
  system (Magic Mouse, Magic Keyboard, Magic Trackpad and many other mice, keyboards and game
  controllers), and every keyboard, mouse or controller connected over Bluetooth, with or without a
  level.
- **`system_profiler`**, for everything else that is connected: AirPods and Beats (Left / Right /
  Case), other headphones, speakers… It also says what each device is, in your Mac's language,
  which the app looks up in macOS's own list of device types. On its own it runs at most once a
  minute, and also whenever you open the island or choose **Refresh now**, so earbuds you just put
  in their case can stay listed until it runs again. If it fails, the other devices still show,
  with "Couldn't read Bluetooth audio devices".

Devices are named as System Settings → Bluetooth shows them. If the Bluetooth menu in the menu bar
shows no battery % for a device, the app can't show one either. That's common for keyboards and
mice that don't report their level over Bluetooth.

### Charging

A device shows **Charging** when it says so, or, when it says nothing, when its level keeps rising:

- **Linux:** the kernel's status for each battery it reads (the devices behind a Logitech receiver,
  USB headsets and controllers, and the Bluetooth devices whose level comes from the kernel).
- **macOS:** macOS's list of power sources (what `pmset -g accps` prints), which has the
  accessories that report charging, such as Apple's keyboards, mice and trackpads. It is matched by
  name, so two devices with the same name get nothing from it.
- **Otherwise** (most Bluetooth devices, and every device on Windows): the level has risen at two
  checks in a row with no drop, by more than 2 % in all. That's about 4 minutes after it starts
  rising at the default 2-minute interval, longer for a device that reports its level in 10 %
  steps. The tag goes when the level drops, or once it has stopped rising for a while: 10 minutes,
  or up to 30 for a level that rises slowly.

## License

[MIT](LICENSE)
