#!/bin/sh
# Installs Hyrust for the current user from this unpacked archive:
# binaries in ~/.local/lib/hyrust, a launcher in ~/.local/bin, a menu entry,
# and (with --autostart) a sign-in start-up entry. The app has no tray
# icon on Linux: closing its window stops a server it hosts.
set -eu
here=$(cd "$(dirname "$0")" && pwd)
lib="$HOME/.local/lib/hyrust"
mkdir -p "$lib" "$HOME/.local/bin" "$HOME/.local/share/applications"
cp "$here/hyrust-app" "$here/hyrustd" "$here/hyrust" "$here/hyrust-mcp" "$lib/"
rm -rf "$lib/web" && cp -r "$here/web" "$lib/web"
ln -sf "$lib/hyrust-app" "$HOME/.local/bin/hyrust-app"
ln -sf "$lib/hyrust" "$HOME/.local/bin/hyrust"
sed "s|^Exec=.*|Exec=$lib/hyrust-app|" "$here/hyrust.desktop" > "$HOME/.local/share/applications/hyrust.desktop"
if [ "${1:-}" = "--autostart" ]; then
  mkdir -p "$HOME/.config/autostart"
  cp "$HOME/.local/share/applications/hyrust.desktop" "$HOME/.config/autostart/hyrust.desktop"
fi
echo "Installed. Start it from your applications menu, or run hyrust-app."
