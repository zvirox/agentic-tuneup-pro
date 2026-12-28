#!/bin/sh
set -e

if [ -d /run/systemd/system ]; then
    systemctl reload dbus 2>/dev/null || true
    systemctl daemon-reload 2>/dev/null || true
    # Without this the helper unit is installed but never started, and every
    # privileged feature reports the helper as unavailable.
    systemctl enable --now atpd-helper.service 2>/dev/null || true
fi

if which update-desktop-database >/dev/null 2>&1; then
    update-desktop-database -q /usr/share/applications 2>/dev/null || true
fi
if which gtk-update-icon-cache >/dev/null 2>&1; then
    gtk-update-icon-cache -q -t -f /usr/share/icons/hicolor 2>/dev/null || true
fi

exit 0
