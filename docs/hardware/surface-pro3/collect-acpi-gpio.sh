#!/usr/bin/env bash
# Surface Pro 3 – collect ACPI (HDEF audio methods) + Lynx Point-LP PCH GPIO state under Linux.
#
# Purpose: Realtek ALC288 COEF 0x67 bit 0 is READ-ONLY hardware status. It reads 0 under Linux
# (headphones audible) but 1 under Badger OS (headphones silent) even though every writable codec
# register matches. This points at platform state outside the codec (e.g. an ACPI-controlled GPIO
# / power rail for the headphone amp). This script captures what Linux/ACPI set up.
#
# Usage (as root, on the Surface Pro 3 running Linux):
#   sudo apt install acpica-tools alsa-tools   # provides acpidump/acpixtract/iasl + hda-verb
#   sudo ./collect-acpi-gpio.sh   (archived in docs/hardware/surface-pro3/)
# Plug 3.5 mm headphones in when prompted. Result: ./sp3-acpi-gpio.tar.gz
set -u
if [ "$(id -u)" -ne 0 ]; then
  echo "Please run as root (sudo)." >&2
  exit 1
fi

OUT="sp3-acpi-gpio"
rm -rf "$OUT" && mkdir -p "$OUT/acpi"
HW=/dev/snd/hwC0D0
LPC=0000:00:1f.0
HDA=0000:00:1b.0

verb() { # verb <nid> <verb> <param>  (5 s timeout so a busy device can never hang the script)
  timeout 5 hda-verb "$HW" "$@" 2>/dev/null | awk '/value/ {print $3}'
}

coef() { # coef <index-hex>
  verb 0x20 SET_COEF_INDEX "$1" >/dev/null
  verb 0x20 GET_PROC_COEF 0
}

dump_gpio() { # dump_gpio <file>
  # SAFE default: read GPIO state only through the kernel's Lynx Point pinctrl/gpio drivers.
  {
    for f in /sys/kernel/debug/pinctrl/*/pins /sys/kernel/debug/pinctrl/*/pinconf-pins; do
      [ -r "$f" ] && { echo "### $f"; timeout 5 cat "$f"; }
    done
  } >"$1" 2>&1
  # Raw /dev/port access froze the Surface once; only run it when explicitly requested.
  [ "${SP3_RAW_GPIO:-0}" = "1" ] || return 0
  python3 - "$LPC" "$1" <<'PY'
import struct, sys
lpc, out = sys.argv[1], sys.argv[2]
cfg = open(f"/sys/bus/pci/devices/{lpc}/config", "rb").read(256)
gpiobase_raw = struct.unpack_from("<I", cfg, 0x48)[0]
gc = cfg[0x4C]
base = gpiobase_raw & 0xFC00
with open(out, "a") as f:
    f.write(f"LPC 0x48 GPIOBASE raw=0x{gpiobase_raw:08x} base=0x{base:04x} GC(0x4c)=0x{gc:02x}\n")
    if base == 0:
        f.write("GPIOBASE not set\n")
        sys.exit(0)
    # Unbuffered byte-exact reads: a buffered read would prefetch KiBs of unrelated I/O ports.
    import os
    fd = os.open("/dev/port", os.O_RDONLY)
    try:
        data = b"".join(os.pread(fd, 4, base + off) for off in range(0, 0x400, 4))
    finally:
        os.close(fd)
    for off in range(0, len(data), 16):
        words = " ".join(f"{struct.unpack_from('<I', data, off + i)[0]:08x}" for i in range(0, 16, 4))
        f.write(f"{off:03x}: {words}\n")
PY
}

snapshot() { # snapshot <label>
  local d="$OUT/$1"
  mkdir -p "$d"
  echo "    - PCH GPIO dump…"
  timeout 10 bash -c "$(declare -f dump_gpio); LPC=$LPC dump_gpio '$d/pch-gpio.txt'"
  cat "/sys/bus/pci/devices/$HDA/power_state" >"$d/hda-pci-power-state.txt" 2>&1
  cat "/sys/bus/pci/devices/$HDA/power/runtime_status" >>"$d/hda-pci-power-state.txt" 2>&1
  {
    for i in 0x67 0x2a 0x10; do echo "coef $i = $(coef $i)"; done
    echo "pin-sense 0x21 = $(verb 0x21 GET_PIN_SENSE 0)"
  } >"$d/codec.txt"
  echo "    - codec: $(tr '\n' ' ' <"$d/codec.txt")"
  # Second GPIO dump AFTER hda-verb woke the codec/controller (catches runtime-resume _PS0 effects).
  timeout 10 bash -c "$(declare -f dump_gpio); LPC=$LPC dump_gpio '$d/pch-gpio-after-codec-wake.txt'"
  timeout 5 cat /sys/kernel/debug/gpio >"$d/debugfs-gpio.txt" 2>&1
  echo "    - done ($1)"
}

echo "[1/4] ACPI tables (acpidump + iasl decompile)…"
(
  cd "$OUT/acpi" || exit 1
  acpidump >acpi.dat 2>/dev/null && acpixtract -a acpi.dat >/dev/null 2>&1
  for t in dsdt.dat ssdt*.dat; do [ -f "$t" ] && iasl -d "$t" >/dev/null 2>&1; done
  grep -n -i -E "HDEF|HDAS|AZAL|Audio|Realtek|ALC2|_PS0|_PR0|_DSM" ./*.dsl >../acpi-audio-grep.txt 2>/dev/null
)
FN="/sys/bus/pci/devices/$HDA/firmware_node"
{
  echo "path: $(cat $FN/path 2>/dev/null)"
  echo "power_state: $(cat $FN/power_state 2>/dev/null)"
  for r in "$FN"/power_resources_*; do [ -e "$r" ] && echo "$(basename "$r"): $(ls "$r")"; done
} >"$OUT/hda-acpi-node.txt" 2>&1
lspci -s 00:1f.0 -xxx >"$OUT/lpc-config.txt" 2>&1
lspci -s 00:1b.0 -xxxx >"$OUT/hda-config.txt" 2>&1

echo "[2/4] Snapshot: headphones UNPLUGGED, idle (unplug now, then press Enter)"
read -r _
echo "    waiting 5 s…"
sleep 5
snapshot "01-unplugged-idle"

echo "[3/4] Snapshot: headphones PLUGGED, playing (plug in now, then press Enter)"
read -r _
speaker-test -c 2 -t sine -l 0 >/dev/null 2>&1 &
ST=$!
echo "    playing test tone for 3 s…"
sleep 3
snapshot "02-plugged-playing"
kill "$ST" 2>/dev/null
wait "$ST" 2>/dev/null

echo "[4/4] Snapshot: headphones PLUGGED, idle after 10 s (codec runtime-suspended)"
sleep 10
snapshot "03-plugged-idle"

dmesg >"$OUT/dmesg.txt" 2>&1
tar czf sp3-acpi-gpio.tar.gz "$OUT"
echo "Done: $(pwd)/sp3-acpi-gpio.tar.gz"
