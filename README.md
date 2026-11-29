# battery-status

Ein farbiger Batterie-Status-Applet für den **COSMIC**-Desktop, geschrieben in
Rust mit `libcosmic`.

## Features

- **Farbiger Status im Panel** in den Farben des aktiven Themes: Gefahr
  (kritisch), Warnung (niedrig), Erfolg (normal, begrenzt), Akzent (lädt),
  violett (einmalig 100 %). Drei Modi: `status`, `gradient`, `mono`.
- **Prozentanzeige** ein-/ausschaltbar (Standard: an), auch für vertikale Panels.
- **Warnungen**: niedrig (< 20 %) und kritisch (< 10 %) nur im Akkubetrieb,
  außerdem Ladebegrenzung erreicht, 100 % erreicht, Verschleiß und Fehler.
- **Ladebegrenzung** ein-/ausschalten über UPower (`EnableChargeThreshold`).
  Die Werte (z. B. 75/80) legt das System fest und sind nicht wählbar.
- **Einmalig auf 100 % laden**: schaltet die Begrenzung aus und bei 99 %, beim
  Abstecken oder bei Abbruch wieder ein. Übersteht einen Neustart; das
  Wiedereinschalten passiert nur, solange das Applet läuft.
- **Akku-Health**: Zyklen, aktuelle und Auslegungskapazität.
- **A11y**: Text-Badges (`!`, `↯`, `80`, `100`, `∞`, `—`), High-Contrast- und
  Monochrom-Modus.

## Build & Test

```sh
cargo check --offline
cargo test --offline
just build          # Release-Binary
just install-local  # nach ~/.local installieren
```

Danach: COSMIC-Panel neu starten → Einstellungen → Desktop → Panel → Applet
„Battery Status" hinzufügen.

## Konfiguration

`~/.config/battery-status/config.toml` (wird bei der ersten Änderung
angelegt):

```toml
version = 1
show_percentage = true
color_mode = "status"
warnings_enabled = true
warn_low = 20
warn_critical = 10
warning_cooldown_min = 5
full_once = false        # intern: "einmalig 100 %" läuft
show_health = true
a11y_badges = true
a11y_high_contrast = false
```

## Voraussetzungen

- COSMIC-Desktop (Wayland)
- UPower auf dem System-Bus
- Für die Ladebegrenzung: Hardware, für die UPower
  `ChargeThresholdSupported` meldet. Sonst zeigt das Popup nur einen Hinweis.

Lesetest gegen den echten Akku: `cargo test -- --ignored --nocapture`.

Weitere Überlegungen und Ideen stehen in [PLAN.md](PLAN.md).
