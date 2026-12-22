#!/usr/bin/env bash
# Runs the debug APK in the CI emulator and takes screenshots of the main screens.
# Fails if the app dies or a file input does not open the system chooser.
set -euo pipefail
OUT="${1:?output directory}"
mkdir -p "$OUT"
PKG=io.github.kikya.browser

site="$(mktemp -d)"
cat > "$site/index.html" <<'HTML'
<!doctype html><meta name=viewport content="width=device-width,initial-scale=1"><title>Upload test</title>
<style>body{margin:0}label{display:flex;height:100vh;align-items:center;justify-content:center;font:28px sans-serif;background:#ddd}input{display:none}</style>
<label>Choose photo<input type=file accept="image/*"></label>
HTML
python3 -m http.server 8000 -d "$site" >/dev/null 2>&1 &
server=$!
trap 'kill $server; adb logcat -d > "$OUT/logcat.txt" || true' EXIT

adb install -r app/build/outputs/apk/debug/app-debug.apk
adb shell wm size
shot() { sleep "${2:-3}"; adb exec-out screencap -p > "$OUT/$1.png"; }
alive() { adb shell pidof $PKG >/dev/null || { echo "the app is not running ($1)"; exit 1; }; }
# Position of a control of the browser UI, found by its accessibility label.
tap() {
  for _ in 1 2 3 4 5; do
    adb shell uiautomator dump /sdcard/ui.xml >/dev/null 2>&1 || true
    xy="$(adb exec-out cat /sdcard/ui.xml | python3 -c '
import re,sys
want=sys.argv[1]
for n in re.findall(r"<node [^>]*>", sys.stdin.read()):
    a=dict(re.findall(r"([\w-]+)=\"([^\"]*)\"", n))
    if want in (a.get("text"), a.get("content-desc")):
        x1,y1,x2,y2=map(int,re.findall(r"\d+", a["bounds"]))
        print((x1+x2)//2,(y1+y2)//2); break
' "$1")"
    if [ -n "$xy" ]; then adb shell input tap $xy; return 0; fi
    sleep 2
  done
  echo "control not found: $1"; shot "missing"; exit 1
}

adb shell am start -W -n $PKG/.MainActivity
shot 1-start 10; alive start
tap Menu; shot 2-menu
tap Theme; shot 3-theme
tap Close; tap Tabs; shot 4-tabs
tap Close
adb shell am start -W -a android.intent.action.VIEW -d http://10.0.2.2:8000/ $PKG
shot 5-page 8; alive page
size="$(adb shell wm size | grep -oE '[0-9]+x[0-9]+' | tail -1)"
adb shell input tap $(( ${size%x*} / 2 )) $(( ${size#*x} / 2 ))
shot 6-chooser 6
adb shell dumpsys activity activities | grep -iE "topResumedActivity|mResumedActivity" | tee "$OUT/top.txt"
grep -qiE "chooser|resolver|documentsui|photopicker|providers.media" "$OUT/top.txt" \
  || { echo "the file chooser did not open"; exit 1; }
adb shell input keyevent KEYCODE_BACK
sleep 3; alive chooser
echo "smoke test passed"
