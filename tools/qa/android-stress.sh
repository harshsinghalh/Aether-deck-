#!/usr/bin/env bash
# Disposable Android emulator only. Never attach a phone or real QR code to this test.
set -Eeuo pipefail
apk=${1:?APK file}
cycles=${2:-40}
[[ "$(adb shell getprop ro.kernel.qemu | tr -d '\r')" == 1 ]]
adb shell getprop ro.product.cpu.abilist
# Let the AVD finish provisioning. Fail if our app stalls, but avoid
# attributing the Pixel launcher's first-boot ANR to the app under test.
# Model a returning user on a disposable AVD. The one-time Android
# full-screen navigation tutorial otherwise steals window focus.
adb shell settings put secure immersive_mode_confirmations confirmed
adb shell settings put global window_animation_scale 0
adb shell settings put global transition_animation_scale 0
adb shell settings put global animator_duration_scale 0
adb shell wm size 720x1280
adb shell wm density 300
sleep 10
adb install "$apk"
pkg=$(adb shell pm list packages | tr -d '\r' | sed -n 's/^package:\(dev\.aetherdeck[.a-z0-9]*\)$/\1/p')
[[ "$pkg" == dev.aetherdeck || "$pkg" == dev.aetherdeck.preview021 ]]
if adb shell dumpsys window | grep -F 'Application Not Responding: com.google.android.apps.nexuslauncher' >/dev/null; then
    adb shell am force-stop com.google.android.apps.nexuslauncher
    adb shell input keyevent HOME
    sleep 4
fi
adb logcat -c
dump() {
    adb shell uiautomator dump /sdcard/home.xml >/dev/null
    adb exec-out cat /sdcard/home.xml
}
report() {
    trap - ERR
    adb shell dumpsys window | grep mCurrentFocus | head -2 || true
    adb logcat -b crash -d | tail -80
    tail -10 monkey.log 2>/dev/null || true
    adb shell dumpsys activity exit-info "$pkg" | grep -E 'reason=|description=' | head -12 || true
}
trap report ERR
launch() {
    adb shell am start -W -n "$pkg/dev.aetherdeck.MainActivity" | grep -E 'Status: ok'
    sleep 0.45
    adb shell pidof "$pkg" >/dev/null
    for attempt in {1..30}; do
        focus=$(adb shell dumpsys window | grep -F 'mCurrentFocus=' || true)
        if [[ "$focus" == *ImmersiveModeConfirmation* ]]; then
            # Some images cache the setting. Only touch the named System UI tip.
            tip=$(dump)
            read -r tx ty < <(python3 -c 'import re,sys,xml.etree.ElementTree as E
buttons=[n for n in E.fromstring(sys.stdin.read()).iter("node")
         if n.get("package") in ("android","com.android.systemui")
         and (n.get("resource-id","").endswith(":id/ok") or n.get("text","").lower() in ("ok","got it"))]
assert len(buttons)==1
a,b,c,d=map(int,re.findall("[0-9]+",buttons[0].get("bounds")))
print((a+c)//2,(b+d)//2)' <<<"$tip")
            adb shell input tap "$tx" "$ty"
        elif [[ "$focus" == *"$pkg"* ]]; then
            return 0
        fi
        sleep 0.25
    done
    return 1
}
check_home() {
    xml=$(dump)
    grep -F 'text="Scan PC code"' <<<"$xml" >/dev/null
    grep -F 'text="AetherDeck"' <<<"$xml" >/dev/null
}
for ((i=1;i<=cycles;i++)); do
    adb shell am force-stop "$pkg"
    launch
    if (( i==1 || i%5==0 || i==cycles )); then
        check_home
        echo "Home rendered at cold launch $i"
    fi
    adb shell input keyevent HOME
    launch
done
adb shell pm grant "$pkg" android.permission.CAMERA
check_home
read -r x y < <(python3 -c 'import re,sys,xml.etree.ElementTree as E
node=next(n for n in E.fromstring(sys.stdin.read()).iter("node") if n.get("text")=="Scan PC code")
a,b,c,d=map(int,re.findall("[0-9]+",node.get("bounds")))
print((a+c)//2,(b+d)//2)' <<<"$xml")
for i in {1..8}; do
    adb shell input tap "$x" "$y"
    sleep 0.7
    grep -q 'Scan the QR code on your PC' <<<"$(dump)"
    adb shell input keyevent BACK
    check_home
    echo "Camera open/back $i"
done
adb shell monkey -p "$pkg" -s 82463 --pct-syskeys 0 --pct-anyevent 0 --pct-appswitch 5 --throttle 20 2000 > monkey.log
grep -F 'Events injected: 2000' monkey.log
adb shell am force-stop "$pkg"
launch
check_home
if adb logcat -b crash -d | grep -F 'dev.aetherdeck'; then report; exit 1; fi
echo "$cycles cold/warm launch pairs, 8 camera cycles and 2,000 input events passed"
