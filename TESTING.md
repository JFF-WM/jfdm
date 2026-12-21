# Testing jfdm (fish)

Build dependencies (Debian/Ubuntu names): `libgtk-4-dev libadwaita-1-dev`.

## 1. Mock mode, inside your current session
    cargo run --release -- --dry-run
Password `jff` succeeds, anything else shows the error path. Esc quits.

## 2. Install
Run `./install.sh`, or do it by hand:
    cargo build --release
    sudo install -m755 target/release/jfdm /usr/local/bin/
    sudo install -d -o greeter -g greeter /var/cache/jfdm
    sudo install -m644 contrib/jff-greeter.kdl /etc/greetd/
    test -f /etc/greetd/config.toml; and sudo cp /etc/greetd/config.toml /etc/greetd/config.toml.bak
    sudo install -m644 contrib/config.toml /etc/greetd/config.toml
    jff check-config /etc/greetd/jff-greeter.kdl
    command -v jff  # must be in the system PATH, e.g. /usr/local/bin

## 3. Real greeter on VT 2
    sudo systemctl start greetd
    sudo chvt 2
    sudo journalctl -u greetd -b -f   # from VT 1 if something fails

Go back with Ctrl+Alt+F1. Stop with `sudo systemctl stop greetd`.
Do not `enable` greetd until this works.
