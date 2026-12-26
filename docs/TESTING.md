# Manual test checklist

Automated tests (`cargo test`) cover the alert rules, the estimator, settings, the parsers and
kind tables of every source, the island's state machine and geometry, the tray model and the card
layout. This list covers what needs eyes and hands. Run it with `cargo run -- --demo`, except the
sections marked "without `--demo`", which need real devices. Demo time runs 60× faster: 30 min of
snooze is 30 s, and 1 h of pause is 1 min.

**macOS and `cargo run`:** notifications come from **Terminal**, not from Plug Me Maybe. Only a
bundled `.app` has its own notification identity. If none appear, allow notifications for
Terminal in System Settings → Notifications.

## Tray
- [ ] A plug icon appears in the tray (the menu bar on macOS) and there is no Dock icon. On macOS
      it follows the menu bar's light or dark look.
- [ ] Within seconds a dot appears on it (amber on Windows and Linux), then a red dot (an
      exclamation mark on macOS), following the lowest demo device.
- [ ] Hovering shows "Plug Me Maybe", the device counts ("5 USB · 5 Bluetooth devices"; the demo
      webcam comes and goes) and, once one is low, the lowest device with its %.
- [ ] Right-click (on Linux, any click) opens the menu: the counts, a line per device (the devices
      behind the demo receiver indented with "↳"), *Open Plug Me Maybe*, *Refresh now*,
      *Pause alerts for 1 h*, *Start at login* and *Quit*.
- [ ] The menu **stays open** while levels change, and its numbers update live.
- [ ] *Pause alerts for 1 h* gets a checkmark, and the tooltip says "Alerts paused". Clicking it
      again resumes.

## The island
- [ ] Left-click on the icon (or *Open Plug Me Maybe*) opens the island: it grows out of the top
      centre of the screen (out of the notch on a Mac that has one). Another click on the icon
      shrinks it into its pill.
- [ ] Devices are listed in a USB section, then a Bluetooth one, lowest first in each. Each row has
      its kind's icon, its name, its kind and its %; the earbuds show "Left · Right · Case" plus
      "≈ N min left" once an estimate exists. The demo receiver's two devices are indented under
      it.
- [ ] The header says how many devices there are, names the lowest one once it is low or
      critical, and says "demo mode".
- [ ] Click elsewhere, or press Esc: it shrinks into the pill, which stays at the top of the
      screen. Clicking the pill, or the tray icon, opens it again.
- [ ] In each section the last row has as much room below its bar, words or icon as the first row
      has above its name and icon, and nothing is cut off at the bottom of the island. The lines
      from the receiver meet the middle of its devices' icons.
- [ ] The gear button opens Settings; *Devices* goes back.
- [ ] Settings starts with a line saying what it is for, its settings are in three groups (*When to
      warn*, *How to warn*, *Devices*), each with a short explanation under it, and two notes say
      how warnings repeat and where *Pause alerts for 1 h* is. Clicking an explanation works its
      setting. With VoiceOver (or Narrator, or Orca), each setting reads its explanation after its
      name.
- [ ] Changing *Low battery warning at* to 40 % recolors the devices right away.
- [ ] Setting *Critical* at or above *Low* shows an inline error and saves nothing.
- [ ] Settings survive a restart.

## The pill
- [ ] Open the island, then press Esc: once it has shrunk, the pill shows the device that needs
      charging most, e.g. the demo Mouse: its icon and "18 %" in amber when low, red when critical.
      With none low or critical, a device that is charging shows with a green bolt; with none
      charging, the lowest battery in plain white.
- [ ] Mac without a notch, Windows and Linux (X11): the pill stays 200 px wide; a long name is cut
      short with "…". Mac with a notch: the icon sits left of the notch and the level right of it,
      in a black shape about 44 px wider than the notch on each side.
- [ ] As the demo Mouse turns critical, or the Headphones turn low or critical or start charging,
      the pill grows for about 4 seconds to say so ("Mouse is critical · 10 %", "Headphones is
      charging · N %"), then shrinks back. Two at once are said one after the other. Beside a
      notch the name goes left of it and "Critical · 8 %" right of it.
- [ ] While it is grown, a click anywhere on it opens the island (Windows and X11 too: the click
      area follows its width). Clicks beside it, on what's below, still go through.
- [ ] Opening the island in the middle of a moment stops it; the next shrink shows the reading.
- [ ] Nothing is said while the island is open, while alerts are paused, for a device whose
      warnings are off, or for a device that was connected already charging. Connecting or
      disconnecting a device says nothing.
- [ ] Settings → *Say it in the pill* off: the pill keeps its reading but says nothing.
- [ ] With VoiceOver (or Narrator, or Orca), the pill reads "Open Plug Me Maybe, Mouse 18 %, low".
- [ ] With reduced motion on, the pill changes size at once, with no fade.
- [ ] Linux under Wayland (window mode): no pill, and no *Say it in the pill* setting.

## A device's page
- [ ] Clicking a device, or Enter or Space on a focused row, opens its page in the island: its icon,
      name, and a line saying what it is and how it's connected ("Mouse · Bluetooth",
      "Mouse · through USB Receiver"). The island grows to fit, and scrolls if the screen is short.
      *‹ Devices* goes back to the list, with the focus on the device's row.
- [ ] The earbuds' page: the level large, a bar, "About N h left at this rate." once an estimate
      exists, and Left, Right and Case each with a bar; the case's bar is red when it is low, and
      a note says the case doesn't count for warnings.
- [ ] The Travel Mouse's page, while charging: a green **Charging** tag and bar, and "No warnings
      while it charges."
- [ ] A level given as a word (the demo's Wireless Keyboard, under the receiver) shows the word
      large ("High", "Normal"…), no bar, a note that it is a word, and no chart.
- [ ] The chart: after a minute or so of demo time it shows a blue line over "N h ago … now", 0 to
      100 %, with dashed lines at the warning levels labelled "Warnings at 20 % and 10 %". Hovering
      shows a vertical line and the level and time of the nearest reading; Tab to the chart, then
      the arrow keys, Home and End do the same. *Show readings* lists up to 12 readings. Leave a
      device disconnected for a while (without `--demo`): the line has a gap.
- [ ] The receiver's page says it reports no battery, shows its USB ID ("046D:C52B"-style) and
      port, and lists the devices behind it; clicking one opens its page, whose *Connected through*
      link opens the receiver's page again.
- [ ] No page shows a Bluetooth address.
- [ ] Turn off *Warn me about this device* on a low device: its row says "Warnings off" and keeps
      its level, the header and the tray tooltip stop naming it, the tray dot goes if it was the
      only low one, and no notification or card comes for it. An open card for it closes. The
      switch is still off after a restart. Turning it back on doesn't repeat a warning it already
      gave; one it missed while off comes with the next reading.
- [ ] Snooze a critical device's card (*Remind me in 30 min*), then open its page: it says when the
      card comes back.
- [ ] While its page is open, the device's level, tag and chart update with each reading. Unplug
      the device (the demo webcam drops out for one 3-second reading every 2 minutes): the page
      says "This device is no longer connected", and comes back when the device does.
- [ ] Esc on a device's page shrinks the island; the next open starts at the device list.

## Alerts
- [ ] At the low threshold: one notification, "Battery low — Mouse: 18 % — battery is getting
      low." It isn't repeated on the next ticks.
- [ ] At the critical threshold: a notification **and** a dark card in the top-right (macOS) or
      bottom-right (Windows/Linux) corner of the screen.
- [ ] The card does **not** take keyboard focus: keep typing in another app while it appears.
- [ ] A second critical device stacks a second card next to the first, with a small gap.
- [ ] The card's % and "switch off in about N min" update as the device keeps draining.
- [ ] *Dismiss* closes the card, and the other cards move to close the gap.
- [ ] *Remind me in 30 min* closes the card. It comes back about 30 s later (demo time), still
      at critical.
- [ ] When a demo device runs empty and "recharges", its card closes by itself.
- [ ] With *System notifications* off, no notifications appear. With *On-screen popup* off, no
      cards appear.
- [ ] *Pause alerts for 1 h*: no notifications or cards until the pause ends.

## Charging
- [ ] At start, the demo Travel Mouse (under the receiver) shows a green **Charging** tag and a
      green bar, and its % rises. Its tray menu line ends "46 %, charging". After about 55 s it
      shows **Charged** at 100 % ("100 %, charged"); 30 s later the tag goes and it drains.
- [ ] The Headphones go low, then critical (a card appears) and run empty in about 70 s. Then they
      charge without saying so: about 6 s after they start rising, **Charging** shows and their
      card closes by itself. The tag goes when they reach 100 % and start draining.
- [ ] While a device charges, the header and the tooltip don't name it, the tray icon has no dot
      for it, and its row has no "≈ N min left".
- [ ] About 11 min in, the Travel Mouse drains to 5 %, with its low and critical alerts on the way,
      then shows **Charging** again, and its card closes.

## USB devices, without `--demo` (every OS)
- [ ] Every USB device that is plugged in appears in the USB section, named as the OS names it,
      with its kind: a mouse as "mouse", a stick as "storage", a webcam as "webcam", a LAN
      adapter as "network adapter". The names match System Information (macOS), Device Manager's
      "Bus reported device description" (Windows) or `lsusb` (Linux).
- [ ] Plug a device in: it appears within about a second, without *Refresh now*. Unplug it: it
      goes within about a second. On Windows, its kind may follow about 2 s later.
- [ ] Plug in a hub or a dock with devices on it: the devices appear, the hub itself doesn't.
      All of them appear in one update, not one by one.
- [ ] No Bluetooth radio appears in the USB section, nor the "billboard" device of a USB-C
      display adapter.
- [ ] Two identical devices (two of the same stick) both appear.
- [ ] A wireless receiver (Logitech Unifying or Bolt, a gaming dongle, a generic "2.4G" dongle)
      appears as one row, named as the OS names it, with the receiver icon, "Wireless receiver"
      under its name and what it may carry: "mouse or keyboard" for most, "mouse" for the HyperX
      dongle and the Logitech 046D:C52F nano receiver.
- [ ] A wired gaming mouse (G502, a Razer, a HyperX on its cable) shows "mouse" only, and isn't a
      receiver, though it also declares a keyboard for its macros. A gaming keyboard shows
      "keyboard" only.
- [ ] A game controller shows "game controller", a drawing tablet "pen tablet", a USB headset
      with call buttons "headset", and a YubiKey (or another FIDO key) "security key" alone.
- [ ] A Thunderbolt dock, a Ledger Nano or an Arduino Nano isn't a receiver.
- [ ] **VERIFY** on macOS: with the G502 plugged in, its row still says "mouse".
- [ ] **VERIFY** on a laptop (Windows, Linux, or an Intel Mac): its own camera, keyboard,
      trackpad and fingerprint reader don't appear. Turn on *Show built-in devices* in Settings:
      they appear at once. Turn it off: they go. On a desktop, every USB device shows either way,
      unless the firmware marks a port as internal. Apple silicon Macs have no built-in USB
      devices.
- [ ] **VERIFY** on a Mac with a T2 chip: the Touch Bar, the camera and the T2's other devices
      appear only with *Show built-in devices* on.
- [ ] After plugging and unplugging a few times, the app idles at 0 % CPU.

## Linux: the devices behind a receiver, without `--demo`
- [ ] A Logitech Unifying, Nano or Lightspeed receiver with a paired mouse that is on: the mouse
      appears indented under the receiver, named as the kernel names it (`MX Master 3`, or
      "Logitech …"), with its kind and battery level. A device that reports only a word shows
      it ("Low", "Normal", "Full"…) instead of a %.
- [ ] **VERIFY** Switch the mouse off: it disappears at the next read (*Refresh now*), and the
      receiver stays. Switch it on: it comes back. (The kernel keeps an off device; the app goes
      by its power_supply's `online`, which should read 0 while it is off.)
- [ ] A paired device that hasn't been on since the receiver was plugged in doesn't appear.
- [ ] A Logitech Bolt receiver shows as a receiver only: mainline Linux doesn't split it.
- [ ] A USB headset dongle or a wired controller that reports a battery to the kernel (e.g.
      `upower -d` lists it) shows the level on its own row. With the headset off, the dongle
      stays, without a level.
- [ ] A device with a battery that is connected over Bluetooth doesn't get a level from this
      section: it is listed in the Bluetooth section (next).
- [ ] Plug the mouse (or the headset) into its charging cable: **Charging** shows at the next read,
      as `upower -d` shows "charging". Once it is full, **Charged** (if the kernel says "Full").
      Unplug it: the tag goes at the next read.

## Linux (BlueZ), without `--demo`
- [ ] A connected BLE device that shows a battery % in the desktop's Bluetooth settings appears
      in the tray and the window, named by its alias.
- [ ] Every connected, paired device appears, with a level or without (a speaker, headphones that
      report none), with its kind: "mouse", "keyboard", "headphones", "speaker", "game
      controller"… A device BlueZ gives no class or appearance for shows no kind.
- [ ] A device that is nearby but not paired doesn't appear, even while it is connected for a
      moment (e.g. `bluetoothctl info` shows `Connected: yes` and `Paired: no`).
- [ ] A PlayStation or Switch controller, or an Apple Magic device, on classic Bluetooth shows the
      level the kernel reads for it (the one `upower -d` shows), although BlueZ reports none. A
      controller paired over its USB cable (`CablePairing`) is listed too.
- [ ] Disconnecting it removes it within about a second, without waiting for the interval.
      Reconnecting brings it back.
- [ ] Pairing a new device while the app runs: it appears as soon as it is paired and connected,
      with its kind once BlueZ knows it, without *Refresh now*.
- [ ] `sudo systemctl stop bluetooth`: the tray and window say "Bluetooth service not available".
      `sudo systemctl start bluetooth`: devices come back on their own.
- [ ] Earbuds with per-bud batteries (if BlueZ publishes them) show Left/Right/Case in the
      window's detail line.
- [ ] A controller whose level comes from the kernel shows **Charging** on its cable, as above.
      Headphones whose level comes from BlueZ show **Charging** once their level has risen at two
      checks in a row (see the macOS check below), and lose it when it drops.

## Windows, without `--demo`
- [ ] Every device that shows a battery % in Settings → Bluetooth & devices appears once, with
      the same name and the same % (a headset with several profiles must not appear twice).
- [ ] Renaming a device in Settings shows the new name after *Refresh now*.
- [ ] Turn a device off (or disconnect it in Settings): it disappears after *Refresh now*. Turn it
      on again: it comes back.
- [ ] Every connected device appears, with a level or without (a speaker, headphones or a game
      controller that Settings shows no % for), with its kind: "mouse", "keyboard", "headset",
      "speaker", "game controller"… A paired device that is off or away doesn't appear.
- [ ] Turning Bluetooth off in Settings: no error, the list just empties.
- [ ] *Refresh now* feels instant (the read takes milliseconds; a pause of seconds would mean
      Windows is scanning, which it must not).
- [ ] No console window ever flashes.
- [ ] **VERIFY** The diagnostics log (`%TEMP%\plug-me-maybe-hedgehog-case.log`) has
      `bluetooth: a paired device's class of device: major …, minor …` and
      `bluetooth: a device node's class of device: …` lines, one per distinct value, with no names
      or addresses. Send them: a mouse should read major `0x5` and minor `0x20`, a keyboard minor
      `0x10`, a headset major `0x4` and minor `0x1`, and the node's value the whole class (a
      mouse's ends in `580`). The kinds in the window should match.
- [ ] **VERIFY** The log has no line `none of the … paired endpoints belongs to the … devices
      with a level`. If it has one, a device with a level never hides when it disconnects: send the
      line.
- [ ] **VERIFY** If the log says `couldn't read the paired devices (…); their device containers say
      which are connected`, the list still matches Settings. If it says `can't tell which devices
      are connected`, the window says "Couldn't tell which Bluetooth devices are connected" and
      only devices with a level are listed.
- [ ] A Bluetooth device with a level, put on its charger while connected, shows **Charging** once
      its level has risen at two checks in a row (about 4 min at the 2-min interval; set 30 s in
      Settings to see it sooner). Its alerts stop. Off the charger, the tag goes when the level
      drops.

## Windows: the hedgehog-case flow (HyperX dongle)
Every build logs the flow to `%TEMP%\plug-me-maybe-hedgehog-case.log` (open it with Win+R), one
line per read. Each start begins the file afresh. Under `cargo run` the same lines also appear in
the terminal, prefixed `hedgehog-case:`, along with every report sent to and received from the
dongle.
- [ ] Without the dongle: the log says `no dongle with USB ID 03F0:0AB5`, and the Bluetooth list is
      the same as before.
- [ ] Plug in the dongle with the mouse on: the dongle appears in the USB section within about
      a second, named as Windows names it, as a receiver that carries a "mouse". The log says
      `dongle found` and lists a usage page `FF00` interface. At the next read (*Refresh now*), `ej-tvoiu-mati` appears under the
      dongle's row, as a mouse, with no level. About 6 s later it shows a level, without another
      *Refresh now*.
- [ ] The level matches NGENUITY (Legacy), if it's installed. NGENUITY may stay open.
- [ ] The log shows `level <n> %, <v> mV` once per read (or `no voltage in the reply` if the
      mouse leaves bytes 6–7 at 0). A cell that drains shows the mV falling, even while the %
      stays.
- [ ] Under `cargo run`, the terminal shows `→ 52 01 …` answered by `← 53 01 01 …`, and
      `→ 50 02 …` answered by `← 51 02 <level> …`, before each `level` line.
- [ ] When a read goes wrong (e.g. `no battery reply`), the file shows that read's `→`/`←` lines
      just before the problem line. A problem that repeats is written once, until it clears.
- [ ] Switch the mouse off: it disappears after *Refresh now*. Switch it on: it comes back with
      no level, then its level about 6 s later (not 40 % first).
- [ ] Switch the mouse to Bluetooth: `ej-tvoiu-mati` disappears from under the dongle, and the
      dongle stays. If Windows shows the mouse's level in Settings, the mouse appears in the
      Bluetooth section under its Bluetooth name instead.
- [ ] Unplug the dongle: the dongle and the mouse disappear, and the log says `no dongle`. Your
      Bluetooth devices are listed throughout.
- [ ] *Refresh now* still feels instant with the dongle plugged in.
- [ ] The log has one header line (`Plug Me Maybe <version>: hedgehog-case log`), at the top,
      however long the app runs. Bluetooth problems, if there are any, are in the same file as
      `bluetooth:` lines.

## macOS, without `--demo`
- [ ] A Magic Mouse / Keyboard / Trackpad (or another mouse or keyboard that macOS shows a battery
      for) appears with the same % as in the menu bar's Bluetooth menu.
- [ ] Every connected device in System Settings → Bluetooth appears, with a level or without (a
      speaker, headphones without a level, a game controller), with its kind, under the name
      System Settings shows. Rename one there: the new name shows after **Refresh now**.
- [ ] A Bluetooth keyboard, mouse or game controller that macOS shows no battery for appears with
      its kind right after launch.
- [ ] AirPods (or Beats) appear with Left / Right / Case in the window's detail line. The tray
      shows the lower earbud, not the case.
- [ ] Put the AirPods in their case and close it, then **Refresh now**: they disappear. Without
      **Refresh now** they disappear within the check interval set in Settings (at least a minute).
- [ ] Settings no longer has a "Read headphone and AirPods levels" switch.
- [ ] **VERIFY** With the Mac set to another language (System Settings → General → Language &
      Region; restart the app), the kinds still show ("keyboard", "headphones"…).
- [ ] **VERIFY** A Bluetooth LE mouse or keyboard appears once, not twice.
- [ ] **VERIFY** A Magic Mouse, Keyboard or Trackpad on its cable shows **Charging** at the next
      check, as `pmset -g accps` shows it "charging", and **Charged** once that says "charged" (from
      macOS's list of power sources, matched by name).
- [ ] Headphones that report a level, put on their charger while connected, show **Charging** once
      the level has risen at two checks in a row, and lose it when it drops or stops rising for a
      while.
- [ ] Activity Monitor: no `system_profiler` process lingers (it runs at most once a minute, for
      about a second), and the app otherwise idles at 0 % CPU.

## Polish
- [ ] Tray → **Start at login**: the box ticks, and the OS lists the app (macOS: System Settings →
      General → Login Items; Windows: Task Manager → Startup apps; Linux:
      `~/.config/autostart/Plug Me Maybe.desktop`). Log out and back in: the app is in the tray,
      with no window.
- [ ] Untick it: the entry is gone. Remove it in the OS settings instead: the box unticks by the
      next check (or *Refresh now*).
- [ ] With the app running, start it again (`cargo run`): no second tray icon; the first copy's
      island opens and the new process exits.
- [ ] Keyboard only: Tab reaches Refresh and every setting, with a visible focus ring. Esc,
      ⌘W / Ctrl+W and the close button shrink the island into its pill, which stays; on macOS
      the app you were in gets the focus back. On the pill, ⌘W / Ctrl+W do nothing, and on
      Windows neither does Alt+F4. Only *Quit* in the tray menu takes the island away. In window
      mode (no tray, or Linux under Wayland) they close the window.
- [ ] Low and critical devices show a "Low" / "Critical" tag next to the %, readable in light and
      dark mode.
- [ ] VoiceOver / Narrator: a device row reads its name and "18 %, low"; the status line isn't
      repeated on every update.

## Lifecycle
- [ ] *Quit* from the tray ends the process.

## Release builds
- [ ] Actions tab → **Release** → **Run workflow** on `master`: all four jobs go green. The run
      page offers one artifact per system.
- [ ] macOS: the `.dmg` opens. Drag the app to Applications, then open it. It's refused once;
      **Open Anyway** in Privacy & Security starts it. The menu bar icon appears, with no Dock
      icon, and notifications show "Plug Me Maybe" (not Terminal) as the sender.
- [ ] macOS on an Intel Mac, if you have one: the same `.dmg` works.
- [ ] Windows: `setup.exe` installs without an administrator prompt (after SmartScreen's
      **Run anyway**). The tray icon appears, it's listed in Settings → Apps, and it uninstalls
      from there.
- [ ] Linux: the AppImage runs after `chmod +x` (the artifact's zip drops the executable bit),
      and `sudo apt install ./….deb` installs it. The tray icon appears, and the island lists the
      USB and Bluetooth devices.
- [ ] Release: bump the version in `src-tauri/Cargo.toml` and `src-tauri/tauri.conf.json`, then
      tag `vX.Y.Z` and push the tag. A draft release appears with the four files and the notes
      from `.github/release-notes.md`. A tag that doesn't match the version fails in the first
      job.
