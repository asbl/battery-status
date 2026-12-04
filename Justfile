# battery-status – häufige Aufgaben. `just --list` zeigt alle Rezepte.

default:
    @just --list

build:
    cargo build --release --locked

check:
    cargo check

test:
    cargo test

fmt:
    cargo fmt

lint:
    cargo clippy -- -D warnings

run:
    cargo run

install-local:
    #!/usr/bin/env bash
    set -euo pipefail
    cargo build --release --locked
    DEST="$HOME/.local"
    install -Dm755 target/release/battery-status "$DEST/bin/battery-status"
    install -Dm644 assets/com.github.battery-status.desktop "$DEST/share/applications/com.github.battery-status.desktop"
    install -Dm644 assets/com.github.battery-status.metainfo.xml "$DEST/share/metainfo/com.github.battery-status.metainfo.xml"
    install -Dm644 assets/battery-status.svg "$DEST/share/icons/hicolor/scalable/apps/battery-status.svg"
    DATA_DIR="${XDG_DATA_HOME:-$DEST/share}/battery-status/thinkpad"
    install -Dm755 packaging/thinkpad/install.sh "$DATA_DIR/install.sh"
    install -Dm755 packaging/thinkpad/thinkpad-battery-care "$DATA_DIR/thinkpad-battery-care"
    install -Dm644 packaging/thinkpad/thinkpad-battery-care.service "$DATA_DIR/thinkpad-battery-care.service"
    install -Dm644 packaging/thinkpad/battery-care-sleep.conf "$DATA_DIR/battery-care-sleep.conf"
    echo "Installiert. COSMIC-Panel neu starten und Applet hinzufügen."
