# battery-status

Ein farbiger Batterie-Status-Applet für den **COSMIC**-Desktop, geschrieben in
Rust mit `libcosmic`.

## Aufbau

**Panel-Popup:** Akku (Stand, Status, Restzeit), Leistungsmodus,
Display-Helligkeit, Ladebegrenzung, „Einmalig auf 100 % laden“ (Schalter).

**Fenster „Akku-Gesundheit und Verlauf“** (`battery-status --battery`):
Gesundheitswerte, Kapazitätsverlauf und Graphen für Ladestand, Leistung,
CPU-Last und Helligkeit über 3 h, 24 h, 7 oder 30 Tage.

**Fenster „Einstellungen“** (`battery-status --settings`): Prozentanzeige,
Farben, Status-Badges, hoher Kontrast, Warnungen.

## Verlauf

Das Applet speichert jede Minute einen Messwert (30 Tage) und einmal täglich die
Kapazität in `~/.local/share/battery-status/`. Beim ersten Start wird
Ladestand und Leistung aus der UPower-Historie übernommen. CPU-Last und
Helligkeit gibt es erst ab dann. Bei ausgeschaltetem Applet entstehen Lücken.

## Restzeit

UPower teilt die Energie durch die momentane Leistung. Das Applet mittelt die
Leistung über 10 Minuten, rechnet beim Laden bis zur aktiven Grenze und nimmt
oberhalb von 80 % langsameres Laden an (grobe Faktoren in `src/estimate.rs`).

## Ladebegrenzung

Über UPower (`EnableChargeThreshold`) nur ein- und ausschaltbar; die Werte
(z. B. 75/80) legt das System fest. „Einmalig 100 %“ schaltet sie aus und bei
99 %, beim Abstecken oder per Schalter wieder ein, solange das Applet läuft.

Auf unterstützten ThinkPads startet **Standby-Schutz und Entladen einrichten**
im Panel-Popup die einmalige Installation mit Administratorrechten. Der
Schalter **Ladebegrenzung** steuert danach auch den Standby-Schutz und das
aktive Entladen am Netzteil bis zur Ladegrenze. **Einmalig auf 100 % laden**
setzt den Schutz für diesen Ladezyklus aus.

## Warnungen

Grenze erreicht, 100 % erreicht, Verschleiß und Fehler. Eigene Warnungen bei
niedrigem (< 20 %) und kritischem (< 10 %) Akku nur im Akkubetrieb und nur, wenn
`charge_warnings` an ist – standardmäßig aus, weil COSMIC selbst schon warnt.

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
charge_warnings = false  # eigene Niedrig-/Kritisch-Meldungen
warn_low = 20
warn_critical = 10
warning_cooldown_min = 5
full_once = false        # intern: "einmalig 100 %" läuft
a11y_badges = true
a11y_high_contrast = false
```

## Voraussetzungen

- COSMIC-Desktop (Wayland)
- UPower auf dem System-Bus
- Für Leistungsmodus und Helligkeit: power-profiles-daemon und
  cosmic-settings-daemon
- Für die Ladebegrenzung: Hardware, für die UPower
  `ChargeThresholdSupported` meldet. Sonst zeigt das Popup nur einen Hinweis.

Lesetest gegen den echten Akku: `cargo test -- --ignored --nocapture`.

Weitere Überlegungen und Ideen stehen in [PLAN.md](PLAN.md).
