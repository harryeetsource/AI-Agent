#!/usr/bin/env bash
set -euo pipefail
root="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.." && pwd)"
if (( $# < 3 || $# > 4 )); then
    echo "Usage: $0 DIFFUSION_MODEL TEXT_ENCODER VAE [VISION_PROJECTOR]" >&2
    exit 2
fi
server="${CLAW_SD_SERVER_PATH:-$root/runners/diffusion/sd-server}"
port="${CLAW_SD_PORT:-8188}"
[[ -x "$server" ]] || { echo "Missing native sd-server: $server" >&2; exit 1; }
for model in "$@"; do
    [[ -f "$model" ]] || { echo "Missing model component: $model" >&2; exit 1; }
done
args=(--listen-ip 127.0.0.1 --listen-port "$port" --diffusion-model "$1" --llm "$2" --vae "$3"
      --cfg-scale "${CLAW_SD_CFG:-6.0}" --sampling-method "${CLAW_SD_SAMPLER:-euler}" --max-pending-jobs 1)
if (( $# == 4 )); then args+=(--llm_vision "$4"); fi
if [[ -n "${CLAW_SD_BACKEND:-}" ]]; then args+=(--backend "$CLAW_SD_BACKEND"); fi
if [[ "${CLAW_SD_CPU_OFFLOAD:-1}" == "1" ]]; then args+=(--offload-to-cpu); fi
exec "$server" "${args[@]}"
