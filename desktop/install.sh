#!/bin/sh
# Installs RustyAudiobooks for the current person. Run with "remove" to take it off again.
set -e
B="$HOME/.local/bin"; A="${XDG_DATA_HOME:-$HOME/.local/share}"; I="$A/icons/hicolor/256x256/apps"
if [ "$1" = remove ]; then rm -f "$B/rustyaudiobooks" "$A/applications/RustyAudiobooks.desktop" "$A/applications/dev.foredge.RustyAudiobooks.link.desktop" "$I/rustyaudiobooks.png"; echo "RustyAudiobooks is removed. Your downloads and settings are still in $A/RustyAudiobooks."; exit; fi
cd "$(dirname "$0")"; mkdir -p "$B" "$A/applications" "$I"
install -m 755 rustyaudiobooks "$B/rustyaudiobooks"; install -m 644 rustyaudiobooks.png "$I/rustyaudiobooks.png"
sed "s|^Exec=.*|Exec=\"$B/rustyaudiobooks\" %u|" RustyAudiobooks.desktop > "$A/applications/RustyAudiobooks.desktop"
echo "RustyAudiobooks is installed. Find it in your applications menu."
