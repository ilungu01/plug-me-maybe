A small tray app that shows the USB and Bluetooth devices connected to your computer, with what
each one is and its battery level, and warns you before one runs out of battery.

## Which file do I need?

| System | File |
| --- | --- |
| macOS (Apple Silicon and Intel) | `plug-me-maybe-macos-universal.dmg` |
| Windows 10 (1809 or newer) and 11, 64-bit | `plug-me-maybe-windows-x64-setup.exe` |
| Linux x86_64: Ubuntu 24.04, Debian 13, Fedora 40 or newer | `plug-me-maybe-linux-x86_64.AppImage`, or `plug-me-maybe-linux-amd64.deb` on Debian/Ubuntu |

The app isn't signed with a paid certificate, so your system warns you the first time you open it.

**macOS:** open the `.dmg` and drag **Plug Me Maybe** into **Applications**. Then open it. macOS
refuses the first time. To get past that:
1. Go to **System Settings → Privacy & Security**.
2. Scroll down and click **Open Anyway** next to Plug Me Maybe.

Or, in Terminal: `xattr -dr com.apple.quarantine "/Applications/Plug Me Maybe.app"`.

**Windows:** run the setup file. If SmartScreen says "Windows protected your PC", choose
**More info → Run anyway**. It installs for your user only, with no administrator rights needed.
Uninstall it from **Settings → Apps**.

**Linux:** for the AppImage, make it executable (`chmod +x plug-me-maybe-linux-x86_64.AppImage`)
and run it. If it complains about FUSE, install `libfuse2` (`libfuse2t64` on Ubuntu 24.04), or run
it with `--appimage-extract-and-run`. For the `.deb`, use
`sudo apt install ./plug-me-maybe-linux-amd64.deb`. Your desktop has to show tray icons; on
plain GNOME that needs the "AppIndicator" extension.

## After starting it

No window opens. The app lives in the menu bar on macOS and in the system tray elsewhere. Click
its icon and a panel grows out of the top of the screen with your devices; click a device or the
gear button for the settings. Click elsewhere and it shrinks into a small pill that stays at the
top of the screen; **Quit** in the icon's menu closes the app. On macOS it has no Dock icon, and
the only permission it asks for is to show notifications, the first time it has a warning.
