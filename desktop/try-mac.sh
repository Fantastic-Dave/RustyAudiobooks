#!/bin/bash
# Installs the app from the .dmg as a person would, opens it for a few seconds and hands it a sign-in link.
# Leaves a report and a picture in ./check. Used by the build machines.
mkdir -p check; hdiutil attach -nobrowse -mountpoint /tmp/disk "$1" >/dev/null; rm -rf /Applications/RustyAudiobooks.app; cp -R /tmp/disk/RustyAudiobooks.app /Applications/; hdiutil detach /tmp/disk >/dev/null
( sleep 5; open "audiobookshelf://test-link" ) &
open -a /Applications/RustyAudiobooks.app --args --check "$PWD/check" 2> check/said.txt
for i in $(seq 60); do [ -s check/report.txt ] && break; sleep 1; done; sleep 6
pgrep -x RustyAudiobooks >/dev/null && { echo "still running after it was told to quit" >> check/said.txt; }
ls ~/Library/Logs/DiagnosticReports/ 2>/dev/null | grep -i rusty >> check/said.txt
R=$(cat check/report.txt check/said.txt check/home/crash.txt 2>/dev/null); echo "$R"; M=${R//'%'/%25}; echo "::notice title=mac $(uname -m)::${M//$'\n'/%0A}"
grep -q "something drawn, saved true" check/report.txt && grep -q "closed properly" check/report.txt && grep -q "link: audiobookshelf://test-link" check/report.txt && [ ! -s check/said.txt ]
