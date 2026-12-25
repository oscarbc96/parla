# Temporary (PAR-245): the same steps on the APK from main and on the fixed one.
set -eu
for name in before after; do
  adb uninstall com.justparla.parla >/dev/null 2>&1 || true
  adb install "$RUNNER_TEMP/$name.apk"
  python3 -u -m http.server 8085 --bind 127.0.0.1 >"$name.log" 2>&1 &
  server=$!
  adb reverse tcp:8085 tcp:8085
  echo "== $name"
  python3 .github/par245/drive.py
  adb exec-out screencap -p >"$name.png"
  kill "$server"
  echo "server log ($name):"
  cat "$name.log"
done
! grep -q 'GET /.well-known/parla' before.log
grep -q 'GET /.well-known/parla' after.log
echo "PAR-245: before did not reach the server, after did"
