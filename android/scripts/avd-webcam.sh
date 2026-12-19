#!/usr/bin/env bash
set -euo pipefail

AVD_NAME="Vultus_API_35"
SDK_ROOT="${ANDROID_HOME:-${ANDROID_SDK_ROOT:-$HOME/Library/Android/sdk}}"
EMULATOR_BIN="$SDK_ROOT/emulator/emulator"
ADB_BIN="$SDK_ROOT/platform-tools/adb"

usage() {
  cat <<'EOF'
Uso: android/scripts/avd-webcam.sh <comando> [opções]

Comandos:
  list              Lista webcams disponíveis no AVD Vultus_API_35 (sem iniciar).
  status            Mostra serial ativo (se houver) apenas do AVD Vultus_API_35.
  synthetic         Inicia/reinicia apenas Vultus_API_35 em modo sintético (-camera-front emulated -camera-back none -noaudio).
  webcam <label>    Inicia/reinicia apenas Vultus_API_35 com câmera frontal <label> (ex.: webcam0), traseira e áudio desativados.

Regras:
  - Opera exclusivamente sobre o AVD Vultus_API_35 sem usar -wipe-data e sem encerrar outros emuladores.
EOF
}

require_tools() {
  if [ ! -x "$EMULATOR_BIN" ]; then
    echo "erro: emulator não encontrado em $EMULATOR_BIN" >&2
    exit 1
  fi
  if [ ! -x "$ADB_BIN" ]; then
    echo "erro: adb não encontrado em $ADB_BIN" >&2
    exit 1
  fi
}

find_avd_serial() {
  local serial avd
  while read -r serial; do
    [ -z "$serial" ] && continue
    avd="$("$ADB_BIN" -s "$serial" emu avd name 2>/dev/null | head -n 1 | tr -d '\r\n' || true)"
    if [ "$avd" = "$AVD_NAME" ]; then
      echo "$serial"
      return 0
    fi
  done < <("$ADB_BIN" devices | awk '/^emulator-[0-9]+[[:space:]]+device$/{print $1}')
  return 1
}

stop_target_avd_only() {
  local serial
  if serial="$(find_avd_serial)"; then
    echo "Encerrando apenas $AVD_NAME ($serial)..."
    "$ADB_BIN" -s "$serial" emu kill >/dev/null 2>&1 || true
    local waited=0
    while find_avd_serial >/dev/null 2>&1; do
      sleep 1
      waited=$((waited + 1))
      if [ "$waited" -ge 30 ]; then
        echo "erro: timeout aguardando encerramento de $AVD_NAME ($serial)" >&2
        exit 1
      fi
    done
  fi
}

launch_avd() {
  local front_mode="$1"
  local log_file
  log_file="$(mktemp -t vultus-avd-XXXXXX.log)"
  echo "Iniciando $AVD_NAME com -camera-front $front_mode -camera-back none -noaudio (sem -wipe-data)..."
  nohup "$EMULATOR_BIN" \
    -avd "$AVD_NAME" \
    -camera-front "$front_mode" \
    -camera-back none \
    -noaudio \
    >"$log_file" 2>&1 &

  local waited=0
  local serial=""
  while [ "$waited" -lt 120 ]; do
    if serial="$(find_avd_serial)"; then
      local booted
      booted="$("$ADB_BIN" -s "$serial" shell getprop sys.boot_completed 2>/dev/null | tr -d '\r\n' || true)"
      if [ "$booted" = "1" ]; then
        echo "AVD $AVD_NAME pronto em $serial (camera-front=$front_mode, log=$log_file)"
        return 0
      fi
    fi
    sleep 2
    waited=$((waited + 2))
  done
  echo "erro: timeout aguardando boot de $AVD_NAME (log=$log_file)" >&2
  exit 1
}

cmd="${1:-}"
require_tools

case "$cmd" in
  list)
    "$EMULATOR_BIN" -avd "$AVD_NAME" -webcam-list
    ;;
  status)
    if serial="$(find_avd_serial)"; then
      echo "$AVD_NAME ativo em $serial"
    else
      echo "$AVD_NAME não está em execução"
    fi
    ;;
  synthetic)
    stop_target_avd_only
    launch_avd "emulated"
    ;;
  webcam)
    label="${2:-}"
    if [ -z "$label" ] || [[ ! "$label" =~ ^webcam[0-9]+$ ]]; then
      echo "erro: informe o rótulo da webcam (ex.: webcam0)" >&2
      exit 64
    fi
    stop_target_avd_only
    launch_avd "$label"
    ;;
  *)
    usage
    exit 64
    ;;
esac
