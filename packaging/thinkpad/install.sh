#!/usr/bin/bash
set -eu

if (( EUID != 0 )); then
    printf '%s\n' 'Run this installer as root.' >&2
    exit 1
fi

cd -- "$(dirname -- "$0")"
battery=/sys/class/power_supply/BAT0
for attribute in charge_behaviour charge_control_start_threshold charge_control_end_threshold; do
    test -w "$battery/$attribute"
done
# Das Netzteil heißt nicht überall "AC" (z. B. ADP1).
ac_online=
for supply in /sys/class/power_supply/*/; do
    if [[ -r ${supply}type && $(<"${supply}type") == Mains && -r ${supply}online ]]; then
        ac_online=${supply}online
        break
    fi
done
test -n "$ac_online"
grep -qw force-discharge "$battery/charge_behaviour"
grep -qw inhibit-charge "$battery/charge_behaviour"

install -D -o root -g root -m 0755 thinkpad-battery-care /usr/local/sbin/thinkpad-battery-care
install -D -o root -g root -m 0644 thinkpad-battery-care.service /etc/systemd/system/thinkpad-battery-care.service
for unit in suspend suspend-then-hibernate hybrid-sleep; do
    install -D -o root -g root -m 0644 battery-care-sleep.conf \
        "/etc/systemd/system/systemd-$unit.service.d/80-thinkpad-battery-care.conf"
done

systemctl daemon-reload
systemctl enable thinkpad-battery-care.service
systemctl restart thinkpad-battery-care.service
