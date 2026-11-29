# `battery-status` – Plan: Batterie-Anzeiger für COSMIC

> Stand: 2026-11-29 · Ziel: ein farbiger COSMIC-Panel-Applet mit Warnungen,
> Prozentanzeige, 80 %-Ladebegrenzung (aktuell aktiv) und „einmalig auf 100 %“.

> **Überholt seit der Umstellung auf UPower:** `com.system76.PowerDaemon`, der
> sysfs-Fallback und frei wählbare Schwellen (Abschnitte 1, 7, 8, 9, 12, 14)
> gibt es nicht mehr. Aktueller Stand: [README.md](README.md).
> Freie Schwellen bräuchten einen Helfer mit root-Rechten.

---

## 0. Ausgangslage

Das Verzeichnis `battery-status` ist noch leer – wir bauen von Grund auf.
Es gibt mit `cosmic-applet-battery` bereits einen offiziellen Akku-Applet, der
vieles davon kann (Prozentanzeige, Ladebegrenzung als Toggle, gestufte Icons,
Power-Profile, Helligkeit, dGPU). Unser Applet ist bewusst **schlanker und
fokusierter**: klare Farbstatus, explizite Warnungen und ein sauber
modellierter „einmalig 100 %"-Modus. Bewähnte Bausteine aus dem offiziellen
Applet können wir übernehmen, statt sie neu zu erfinden.

### Ziel / Nicht-Ziel

| Must-have (davon neu: ★) | Nice-to-have (später) |
|---|---|
| Akkustand im Panel, farbig nach Status | Power-Profile, Helligkeit, dGPU |
| Prozentanzeige ein-/ausschaltbar | Historie, Statistik, Ladekurven |
| Warnungen bei niedrigem Stand | Multi-Battery |
| 80 %-Drossel (aktuell aktiv) | Skriptbarer D-Bus-API |
| Einmalig auf 100 % laden | Automatisierte Kalibrierung |
| ★ **Akku Health:** Cycle-Count, Kapazitätsverlust, Zustandsbewertung | |
| ★ **Freie Schwellen:** Start/End frei konfigurierbar statt nur 70/80 | |
| ★ **A11y:** Farbe nie alleinige Information, Screenreader-Labels, High-Contrast | |

---

## 1. Technische Basis (recherchiert)

| Baustein | Rolle | Quelle |
|---|---|---|
| `libcosmic` mit Feature `applet` | UI-Framework (iced-Fork), Popup, Panel-Integration | `cosmic::applet::run::<App>(())` |
| `cosmic-settings-upower-subscription` | Akku-Updates: `percent`, `on_battery`, `time_to_empty` | `device_subscription(0)` |
| `com.system76.PowerDaemon` (system bus, zbus) | Ladeschwellen lesen/setzen | `GetChargeThresholds() -> (start, end)`, `SetChargeThresholds(&(start, end))` |
| `cosmic-config` | Persistenz der Einstellungen (RON) | `Config::new(APP_ID, VERSION)` |
| `org.freedesktop.Notifications` (session bus, zbus) | Warnungen; `cosmic-notifications` rendert sie | zbus-Proxy `NotificationsProxy` |
| `.desktop`-Datei | Registrierung als Panel-Applet | `NoDisplay=true`, `X-CosmicApplet=true` |

**Wichtige Details aus dem offiziellen Applet:**

- „80 %-Drossel" heißt intern: Schwellen `(70, 80)`; „aus" heißt `(90, 100)`.
  Die Begrenzung ist also *nicht* nur ein UI-Flag, sondern ein Hardware-/EC-Zustand.
- `get_charging_limit()` erkennt aktiv, ob `end > start && end < 100`.
- Der Status darf **nicht** allein aus der lokalen Config gelesen werden – bei
  Reset/Neustart muss der echte Schwellenwert vom PowerDaemon geholt werden
  (bekanntes Problem: EC verliert Schwellen → UI zeigt „aktiv", Akku lädt auf 98 %).
- Icons sind symbolic und werden standardmäßig vom Theme eingefärbt. Für echte
  Farben brauchen wir einen Custom-Container/`container::Style` mit
  `text_color`/`icon_color` (gleiche Technik wie der dGPU-Punkt im Original)
  oder eigene SVGs.

---

## 2. Architektur & Modulstruktur

```text
battery-status/
├── Cargo.toml                 # libcosmic (applet, tokio, wayland), zbus, cosmic-config, ...
├── src/
│   ├── main.rs                # cosmic::applet::run::<BatteryStatus>(())
│   ├── app.rs                 # State, Message, Application::update/view/subscription
│   ├── config.rs              # Config-Schema + Defaults + Migration
│   ├── state.rs               # BatteryStatus, ChargeMode, WarnLevel, Health + pure Logik
│   ├── backend/
│   │   ├── mod.rs
│   │   ├── upower.rs          # Subscription -> Message::BatteryUpdate (inkl. Health-Daten)
│   │   ├── thresholds.rs      # system76-power D-Bus + sysfs-Fallback, freie Schwellen
│   │   └── notifications.rs   # Notification-Proxy + Cooldown/Dedup
│   └── i18n.rs                # fl!()-Makros, de/en
├── data/
│   ├── com.example.battery-status.desktop
│   └── icons/hicolor/scalable/apps/...
├── i18n/                      # de.ftl, en.ftl
└── PLAN.md
```

**Datenzfluss:** UPower-Subscription → `Message::BatteryUpdate` → `update()`
setzt State (Prozent, Ladezustand, Farbe, Warnlevel) → `view()` rendert Panel
und Popup. Threshold- und Notification-Kommandos laufen als `Task`/`Subscription`
asynchron, damit die UI nie blockiert.

---

## 3. Zustandsmodell

| Feld | Typ | Bedeutung |
|---|---|---|
| `percent` | `f64` | 0–100, geclamppt |
| `on_battery` | `bool` | Entlädt vs. lädt/eingesteckt |
| `time_to_empty` / `time_to_full` | `Duration` | Restzeit |
| `charge_mode` | `enum { Limited, FullOnce, Uncapped }` | Gewünschtes Ziel |
| `effective_thresholds` | `Option<(u8, u8)>` | Realer Hardwarezustand (D-Bus) |
| `health` | `Option<BatteryHealth>` | `cycle_count`, `energy_full`, `energy_full_design`, `%` |
| `warn_level` | `enum { None, Low, Critical }` | Mit Hysterese berechnet |
| `last_notified` | `Instant` pro Level | Cooldown |
| `config` | `Config` | Persistente Nutzeroptionen (inkl. Schwellen & A11y) |
| `popup` | `Option<window::Id>` | Popup-Fenster |

`charge_mode` ist die **zentrale Neuerung** gegenüber dem Original: drei
explizite Zustände statt eines Booleschen Toggles.

---

## 4. Farb- & Statuslogik

| Zustand | Farbe | Anzeige |
|---|---|---|
| Akku kritisch (< 10 %) | Rot / `danger` | Pulsender Punkt + Prozent, Warnung |
| Akku niedrig (10–20 %) | Orange-Gelb / `warning` | Prozent, Warnung |
| Normal (20–80 %) | Grün / `success` | Icon (optional Prozent) |
| Lädt | Blau / `accent` | Blitz-Symbol, Prozent |
| Gedrosselt bei 80 % | Türkis/Grün + „LIMIT"-Badge | `80 %` +kleiner Markierung |
| Einmalig 100 % aktiv | Violett / `accent` + „100"-Badge | Zielanzeige im Popup |
| Kein Akku / Fehler | Grau / `disabled` | Stecker-Icon, keine Warnung |

**Hysterese:** Warnlevel wechselt z. B. erst unter 18 % auf „niedrig" und
über 22 % zurück, damit es bei 20 % nicht flackert.

**Umsetzung der Farbe:** `container::Style` mit theme-abgeleiteten Farben
(`theme.cosmic().accent_color()`, `success_color()` etc.) für Icon + Text;
für Panelfarben ggf. eigene SVG-Icons mit `currentColor`. Farbe ist
konfigurierbar (`status` | `verlauf` | `mono`), damit sie auch bei
hochkontrastigen Themes lesbar bleibt.

**A11y (fest eingebaut, optional abschaltbar):**
- Farbe ist **nie** die einzige Information: jeder Zustand trägt zusätzlich
  ein Text-/Symbol-Badge (`!`, `↯`, `80`, `100`, `—`).
- Screenreader-Label für das Panel-Icon und alle Controls
  (`widget::icon(...).describe(label)` / `text` statt reiner Icons).
- High-Contrast-Modus: erzwungene theme-Farben + dickere Ränder,
  Deaktivieren von Farbverläufen.
- Warnungen respektieren Benachrichtigungs- und DND-Einstellungen;
  kritischer Stand erzeugt zusätzlich ein sichtbares Badge im Panel.

---

## 5. Warnungen

- **Trigger:** kritisch (< 10 %), niedrig (< 20 %), „80 % erreicht",
  „100 % erreicht", Fehler beim Setzen der Schwellen.
- **Kanäle:** Primär `org.freedesktop.Notifications` (`Notify`) mit Urgency
  `CRITICAL`/`NORMAL`; Fallback `notify-send`, falls der Name nicht claimbar
  ist (bekanntes COSMIC-Problem, Issue #140 in `cosmic-notifications`).
- **Dedup & Cooldown:** gleiche Warnung maximal alle N Minuten; Reset beim
  Ladezustandswechsel. Kein Spam beim Ein-/Ausstecken.
- **Respektiere** „Nicht stören" bzw. COSMIC-Benachrichtigungseinstellungen;
  kritische Akku-Warnung darf optional trotzdem durchkommen.
- **Aktion:** Klick auf die Notification öffnet das Popup (oder
  `cosmic-settings power`) via Activation-Token – wie im Original.

---

## 6. Prozent-Anzeige

- Config-Flag `show_percentage`, Default **an** (der Wunsch ist explizit).
- Panel-horizontal: `Icon + "NN %"` nebeneinander; Panel-vertikal: untereinander
  mit panelsize-abhängiger Textgröße (`caption` … `title2`) – Logik direkt vom
  offiziellen Applet übernehmen.
- Immer `autosize_window(content)` nutzen, damit cosmic-panel nicht abschneidet.
- Im Popup zusätzlich Restzeit (`format_duration`) und Ladezustand als Text.

---

## 7. Ladebegrenzung (Standard 80 %) und „einmalig 100 %"

### 7.1 Normalbetrieb (aktuell aktiv) mit freien Schwellen

Beim Start `get_charge_thresholds()` abfragen. Ist `end < 100`, ist die Drossel
aktiv (Standard `(70, 80)`). Die Schwelle ist **frei konfigurierbar**:
`charge_start`/`charge_end` im Popup (Slider) oder in der Config, mit
`start < end` und `end <= 100`. Der D-Bus `SetChargeThresholds` akzeptiert
beliebige Paare, d. h. auch `(40, 60)` oder `(85, 90)`. Nach jedem Setzen wird
**erneut** vom Daemon gelesen, um Erfolg zu verifizieren; die Config speichert
nie einen Wert, den die Hardware nicht bestätigt hat.

### 7.2 Einmalig auf 100 % – Zustandsmaschine

```text
Limited (70/80)
   │  User klickt „Einmalig 100 %"
   ▼
FullOnceRequested ── SetChargeThresholds(90,100) ──▶ FullOnceCharging
                                                        │
                     percent >= 99  ─────────────────────┤
                     ODER User bricht ab                 │
                     ODER Netzkabel gezogen              ▼
                                                   Restore(70/80) → Limited
```

**Regeln:**

1. Vor dem Setzen wird der alte Schwellenwert gespeichert (nicht immer 70/80 annehmen).
2. Der Modus wird **persistiert** (`charge_mode = FullOnce`), damit er einen
   Applet-Neustart überlebt. Beim Start wird gegen die echten D-Bus-Schwellen
   abgeglichen und ggf. korrigiert.
3. Kein automatisches Zurücksetzen bei z. B. 96 % – sonst entsteht Oszillation.
4. Nach Erreichen von 100 % (oder Abbruch/Abstecken) wird sofort der
   konfigurierte Grenzwert (Standard `(70, 80)`) wiederhergestellt; danach
   lädt der Akku auf ~80 % ab und bleibt dort.
5. Sichtbarer Countdown/Status im Popup + „Abbrechen"-Button jederzeit.
6. Fehlt der PowerDaemon (andere Hardware), Feature deaktivieren und Hinweis
   zeigen – stattdessen sysfs `charge_control_end_threshold` als Fallback nutzen.

---

## 8. Config-Schema (TOML, `dirs::config_dir()/battery-status/config.toml`)

```toml
version = 1
show_percentage = true
color_mode = "status"        # status | gradient | mono
warnings_enabled = true
warn_low = 20
warn_critical = 10
warning_cooldown_min = 5
charge_cap_enabled = true
charge_start = 70            # frei wählbar, start < end
charge_end = 80              # frei wählbar, <= 100
charge_mode = "limited"      # limited | full_once | uncapped
show_health = true
a11y_badges = true           # Farbe nie alleinige Information
a11y_high_contrast = false
```

Änderungen werden sofort gespeichert und live angewandt; unbekannte Felder
fallen auf Defaults zurück. alternative Schwellen müssen `start < end <= 100`
erfüllen (Validierung im UI und in der Config).

---

## 9. Popup-Skizze

```text
┌──────────────────────────────────┐
│ [🟢] Akku             78 %       │
│      2 Std. 14 Min. bis leer     │
├──────────────────────────────────┤
│ Prozent anzeige        [ ● ]     │
│ Farbe nach Status      [ ● ]     │
│ Warnungen              [ ● ]     │
├──────────────────────────────────┤
│ Ladebegrenzung         [ ● ]     │
│ Start [──●────] 70 %             │
│ Ende  [────●──] 80 %             │
│ Status: aktiv (70/80)            │
│ [ Einmalig auf 100 % laden ]     │
│   ↳ lädt … 94 %  [ Abbrechen ]   │
├──────────────────────────────────┤
│ Health: 312 Zyklen · 93 %        │
│ Design 60 Wh → jetzt 55,8 Wh     │
├──────────────────────────────────┤
│ A11y: Badges [●] Kontrast [ ]    │
│ [ ⚙ Energieverstellungen ]       │
└──────────────────────────────────┘
```

---

## 10. Umsetzungsphasen

| Phase | Inhalt | Ergebnis |
|---|---|---|
| **M0 – Setup** | Cargo-Projekt, Template, `.desktop`, Icon, leerer Applet | Läuft im COSMIC-Panel |
| **M1 – Daten** | UPower-Subscription, Prozent, Restzeit, kein-Akku-Fall | Zahlen stimmen |
| **M2 – Farbe/UI** | Statusmodell, Hysterese, Custom-Styles, Prozent-Toggle, Popup, ★A11y-Badges | Farbiger, barrierefreier Anzeiger |
| **M3 – Warnungen** | Notification-Proxy, Cooldown, DND, Aktionen | Warnungen funktionieren |
| **M4 – Drossel** | PowerDaemon-Proxy, get/set Thresholds, ★freie Schwellen, Verifikation | 80 % aktiv und frei konfigurierbar |
| **M5 – FullOnce** | Zustandsmaschine, Persistenz, Abbruch, Restore, Kanten | Einmalig 100 % |
| **M6 – Health/Polish** | ★Health aus UPower, i18n, Fehlerbehandlung, Logging, High-Contrast | Produktionsreif |
| **M7 – Packaging** | Justfile, Debian/RPM/Flatpak-Metadaten, README | Installierbar |

---

## 11. Teststrategie

- **Unit-Tests** für reine Logik: Prozent-Clamping, Farbmapping, Hysterese,
  Zustandsübergänge der `FullOnce`-Maschine, Threshold-Erkennung.
- **Integration** mit gemocktem D-Bus (zbus `p2p`) für Get/Set-Thresholds und
  Notification-Calls.
- **Manuelle Matrix:** Ein-/Ausstecken, 0 %, 9/10 %, 19/20 %, 79/80 %, 99/100 %,
  Neustart während `FullOnce`, fehlender PowerDaemon, kein Akku, Panel
  horizontal/vertikal, hell/dunkel.

---

## 12. Risiken & offene Punkte

| Risiko | Umgang |
|---|---|
| EC verliert Schwellen beim Neustart | Immer echten D-Bus-Wert lesen; Config nie als Wahrheit behandeln |
| Andere Hersteller → kein `PowerDaemon` | sysfs-Fallback + Feature ausblenden |
| `cosmic-notifications` claimt Namen nicht | Fallback `notify-send`, Fehler nicht fatal |
| Symbolic Icons einfärben | Custom-Style oder eigene SVGs; Theme-Kontrast testen |
| Namensrecht (COSMIC-Trademark) | Eigenen App-ID-Namespace verwenden, kein „Cosmic" im Namen |
| Drossel greift erst beim nächsten Ladezyklus | Im Popup klar kommunizieren |

---

## 13. Weiterentwicklungsideen

**Akku-Gesundheit & Daten**
1. ~~**Health-Anzeige**~~ → **aufgenommen (M6):** Cycle-Count, Design-Kapazität
   vs. aktuell, Verschleiß in % (`energy_full_design` / `energy_full` aus UPower).
2. **Ladekurven & Statistik:** Lokaler Verlauf (SQLite/JSON), Diagramme für
   Lade-/Entladezyklen, durchschnittliche Laufzeit.
3. **Energie statt Prozent:** Wh-Verbrauch, momentane Leistung (Watt),
   CO₂-/Kosten-Schätzung.

**Intelligenz & Automatisierung**
4. **Adaptive Schwellen:** 80 % im Alltag, automatisch 100 % vor Reisen
   (Kalenderintegration) oder bei niedriger Tendenz.
5. **Kalibrierungs-Assistent:** Monatlich einmal 100 % → 0 % → 100 % mit
   Erinnerung und Protokoll (für Präzision der Prozentanzeige).
6. **Regeln/Automationen:** „Wenn Akku < 15 % und angeschlossen → Profil
   Battery", „Wenn 100 % erreicht → Notification an Handy".
7. ~~**Schwellen frei konfigurierbar**~~ → **aufgenommen (M4):** Nicht nur
   70/80, sondern z. B. 40/60 über den D-Bus-Parameter
   (system76-power unterstützt beliebige Paare).

**Integration**
8. **Power-Profile & Helligkeit** wie im Original-Applet (ein Applet statt zwei).
9. **Multi-Battery:** Summe, einzelne Batterien, „eine ist defekt"-Warnung.
10. **D-Bus-/CLI-API:** `battery-status status --json`, `battery-status full-once`
    für Skripte, Waybar/polybar-Alternative.
11. **Globaler Shortcut:** Supers+Alt+B öffnet Popup / triggert FullOnce.
12. **Deep-Link aus Notification** direkt in `cosmic-settings power`.

**UX & Accessibility**
13. ~~**Themen-/Kontrast-Modi**~~ → **aufgenommen (M2/M6):** Verlaufsfarben,
    HIGH-CONTRAST-Modus, Farbe zusätzlich durch Symbole/Badges kodieren.
14. ~~**Screenreader-Labels**~~ → **aufgenommen (M2):** `accessible_label`
    für Panel-Icon und Controls. Sound/Sprachausgabe bleibt offen.
15. **Tooltip/Hover-Popup:** `X-CosmicHoverPopup=Auto` für Detailinfos beim
    Hover, ohne Klick.
16. **i18n von Anfang an:** `fl!()` + `de.ftl`/`en.ftl`, damit Expandieren
    später billig ist.

**Betrieb**
17. **Persistente Hardware-Schwellen:** systemd-Unit/User-Service, damit die
    80 %-Drossel auch nach Neustart/EC-Reset garantiert gesetzt ist.
18. **Logging & Diagnose:** `battery-status doctor` zeigt UPower-Daten,
    D-Bus-Schwellen, Notification-Daemon-Status – für Supportfälle.
19. **Packaging & CI:** justfile, Flatpak/Deb/RPM, CI mit `cargo fmt/clippy/test`.

---

## 14. Audit & Härtung (abgeschlossen)

Ein Audit der Implementierung ergab 17 Befunde; alle wurden behoben:

- **FullOnce:** `Unknown` ist kein Abbruch mehr; Abstecken nur bei explizitem
  `Charging → Discharging`; Modus wird erst nach bestätigtem D-Bus-Schreiben
  aktiv (`apply_full_once_write`), bei Fehlern wird der alte Modus
  wiederhergestellt; „100 % erreicht" wird nur beim echten Ziel gesendet.
- **Thresholds:** Schreibvorgänge sind getaggt (`Cap`/`Uncap`/`FullOnce`/`Restore`),
  Slider schreiben erst beim Loslassen (`on_release`); sysfs schreibt in der
  richtigen Reihenfolge mit Rollback bei Teilfehlern.
- **Anzeige:** Badge zeigt den konfigurierten Grenzwert (nicht hartcodiert 80),
  „begrenzt" nur bei Hardware-Bestätigung, Farbverlauf folgt den konfigurierten
  Warnschwellen, alle A11y-Texte sind lokalisiert, `show_health` hat einen Toggle.
- **Betrieb:** Notification-`DesktopEntry` entspricht der Desktop-Datei,
  Config-Datei wird alle 2 s auf Änderungen überwacht, Health-Warnung kann nach
  Batteriewechsel erneut ausgelöst werden, AppStream-Metainfo ergänzt.

**Verifikation:** `cargo check --locked --offline` sauber, `cargo test --offline`
17/17 grün, Release-Binary gebaut. Offen bleibt nur die Aktivierung von
`cosmic-settings` ohne Activation-Token (`cosmic-launch` ist in dieser Umgebung
nicht gecacht); ein Live-Test in einer COSMIC-Session ist hier nicht möglich.
