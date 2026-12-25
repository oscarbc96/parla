# Temporary (PAR-245): drives the sign-in screen and records what reaches the server.
import re, subprocess, sys, time, xml.etree.ElementTree as ET


def adb(*a, check=True):
    return subprocess.run(["adb", *a], check=check, capture_output=True, text=True).stdout


def nodes():
    adb("shell", "uiautomator", "dump", "/sdcard/ui.xml", check=False)
    try:
        return list(ET.fromstring(adb("shell", "cat", "/sdcard/ui.xml")).iter("node"))
    except ET.ParseError:
        return []


def tap(label, tries=15):
    for i in range(tries):
        found = [n for n in nodes() if label in (n.get("text"), n.get("content-desc"))]
        if found:
            x1, y1, x2, y2 = map(int, re.findall(r"\d+", found[-1].get("bounds")))
            adb("shell", "input", "tap", str((x1 + x2) // 2), str((y1 + y2) // 2))
            time.sleep(2)
            return
        if i > 3:
            adb("shell", "input", "swipe", "500", "1500", "500", "700")
        time.sleep(2)
    print("on screen:", [n.get("text") or n.get("content-desc") for n in nodes()])
    sys.exit(f"not found: {label}")


adb("shell", "am", "start", "-W", "-n", "com.justparla.parla/.MainActivity")
for label in ["Get started", "Parla Server", "Continue with Parla Server", "Server address"]:
    tap(label)
adb("shell", "input", "text", "127.0.0.1:8085")
adb("shell", "input", "keyevent", "111")  # escape: hide the keyboard
time.sleep(2)
tap("Sign in")
time.sleep(15)
print("on screen:", [t for n in nodes() if (t := n.get("text"))])
