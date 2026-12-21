#!/usr/bin/env bash
# Build and install jfdm. Run as your normal user, it asks for sudo when needed.
# It does not start or enable greetd.
set -euo pipefail
cd "$(dirname "$(readlink -f "$0")")"

die() {
  echo "install.sh: $*" >&2
  exit 1
}

[[ $EUID -ne 0 ]] || die "run without sudo (the build should not run as root)"
for tool in cargo sudo greetd jff dbus-run-session pkg-config; do
  command -v "$tool" >/dev/null || [[ -x /usr/sbin/$tool ]] || die "'$tool' not found"
done
pkg-config --exists gtk4 libadwaita-1 || die "GTK4 / libadwaita development files are missing"

greeter=""
for user in greeter _greetd greetd; do
  if id "$user" >/dev/null 2>&1; then
    greeter=$user
    break
  fi
done
[[ -n $greeter ]] || die "no greetd user found (looked for greeter, _greetd, greetd)"

cargo build --release --locked

# The greeter user has its own PATH: a jff in your home directory won't do.
sudo -u "$greeter" sh -c 'command -v jff' >/dev/null ||
  die "user '$greeter' cannot find jff; install it system-wide, e.g. /usr/local/bin"

kdl=/etc/greetd/jff-greeter.kdl
conf=/etc/greetd/config.toml

jff check-config contrib/jff-greeter.kdl
sudo install -Dm755 target/release/jfdm /usr/local/bin/jfdm
sudo install -d -m755 -o "$greeter" -g "$(id -gn "$greeter")" /var/cache/jfdm
sudo install -d -m755 /etc/greetd

# Keep an existing greeter config: it may hold your keyboard layout.
if [[ -e $kdl ]]; then
  echo "keeping existing $kdl"
  jff check-config "$kdl" || die "fix $kdl first (a broken file enables jff's default binds)"
else
  sudo install -m644 contrib/jff-greeter.kdl "$kdl"
fi

tmp=$(mktemp)
trap 'rm -f "$tmp"' EXIT
sed "s/^user = \"greeter\"/user = \"$greeter\"/" contrib/config.toml >"$tmp"
# A config that already starts jfdm is kept, so a rerun does not undo your VT choice.
if grep -qs jff-greeter.kdl "$conf"; then
  echo "keeping existing $conf"
  # greetd cannot parse a comment after a value (an earlier jfdm config had them).
  sudo sed -i -E 's/^(vt = [0-9]+|user = "[^"]*") *#.*/\1/' "$conf"
elif ! cmp -s "$tmp" "$conf"; then
  if [[ -e $conf ]]; then
    backup=$conf.bak.$(date +%Y%m%d-%H%M%S)
    sudo cp -p "$conf" "$backup"
    echo "old config saved as $backup"
  fi
  sudo install -m644 "$tmp" "$conf"
fi

# Unlock the GNOME keyring with the login password. "optional" never blocks a login.
pam=/etc/pam.d/greetd
if [[ -f $pam ]] && ! grep -q pam_gnome_keyring "$pam"; then
  sudo cp -p "$pam" "$pam.bak"
  printf '%s\n' '' 'auth optional pam_gnome_keyring.so' \
    'session optional pam_gnome_keyring.so auto_start' | sudo tee -a "$pam" >/dev/null
fi

# The display manager that currently starts at boot, if any.
current=""
if link=$(readlink /etc/systemd/system/display-manager.service); then
  current=$(basename "$link")
fi

disable="" restore=""
if [[ -n $current && $current != greetd.service ]]; then
  disable="sudo systemctl disable $current"
  restore="sudo systemctl enable $current"
fi

cat <<MSG

jfdm is installed. Nothing was started or enabled yet.

1) TEST on VT 2, with your current setup untouched
     sudo systemctl start greetd
     sudo chvt 2                      # if the greeter does not show by itself
     sudo journalctl -u greetd -b     # if something fails
   Log in once to jff and once to any other session, then log out.
     sudo systemctl stop greetd

2) GO LIVE, only after the test works
     sudo sed -i 's/^vt = 2.*/vt = 1/' $conf
     $disable
     sudo systemctl enable greetd
     sudo systemctl set-default graphical.target
     sudo reboot
   Do not use "enable --now": switching managers can end your running session.

3) ROLL BACK, from a text console (Ctrl+Alt+F3)
     sudo systemctl disable --now greetd
     ${restore:-"# no other display manager was enabled before"}
     sudo reboot

Before going live: a three-finger swipe up still opens jff's overview on the login
screen, where apps can probably be launched as user '$greeter'.
MSG
