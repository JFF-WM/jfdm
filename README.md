# jfdm: Just For Display Manager

A small GTK4/libadwaita greeter for [greetd](https://sr.ht/~kennylevinsen/greetd/), running on the `jff` compositor. PAM, VT switching and privileges are left to greetd.

## Features
- Username (remembered), password and Wayland session selector (`jff` is the default)
- Inline login errors, clock, reboot and power off buttons
- `--dry-run` mode to try the UI without greetd

## Requirements
- Rust 1.85+, GTK4 and libadwaita development files
- greetd, `dbus-run-session`, and `jff` installed system-wide

## Try it
    cargo run --release -- --dry-run

The password is `jff`. Esc quits.

## Install
    bash install.sh

Run it without `sudo`. It builds and installs `jfdm`, writes the greetd config (backing up the old one) and adds GNOME keyring unlock to `/etc/pam.d/greetd`. It does not start or enable greetd.

## Test
The greeter uses VT 2 by default. **Check that it is free first** with `loginctl list-sessions`: GDM often puts your own session there. If it is taken, set another `vt` in `/etc/greetd/config.toml`. Log out of any running `jff` session of the same user, then from a text console:

    sudo systemctl start greetd

Switch to the chosen VT with `sudo chvt N`. Logs: `sudo journalctl -u greetd -b`.

## Enable at boot
Only after a successful test. Replace `gdm` if you use another display manager.

    sudo systemctl disable gdm
    sudo systemctl enable greetd
    sudo systemctl set-default graphical.target
    sudo reboot

Roll back from a text console (Ctrl+Alt+F3):

    sudo systemctl disable greetd
    sudo systemctl enable gdm
    sudo reboot

## Keyring
The keyring unlocks at login if its password matches your login password. For `jff` sessions, add to `~/.config/jff/config.kdl`:

    autostart "gnome-keyring-daemon" "--start" "--components=secrets"

## Limitations
- A three-finger swipe up still opens jff's overview on the login screen, where apps can probably be launched as the greeter user.
- Keep `/etc/greetd/jff-greeter.kdl` valid, or jff falls back to its default keybinds, which include a terminal.
- No OTP or expired-password prompts, and no X11 sessions.
- GNOME screen locking normally needs GDM.
