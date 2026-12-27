#!/bin/sh
# Install the optional processor in the same Linux account as tgmoder.
set -eu
umask 077
cd "$(dirname "$0")/.."
base=$HOME/.local/share/tgmoder
config=$HOME/.config/tgmoder
unit=$HOME/.config/systemd/user
for binary in python3 curl sha256sum systemctl; do
    command -v "$binary" >/dev/null
done
test -x /usr/bin/ffmpeg && test -x /usr/bin/timeout && test -w /dev/shm || {
    echo 'Нужны FFmpeg, GNU timeout и доступ к /dev/shm.' >&2
    exit 1
}
install -d -m 700 "$base/models" "$base/downloads" "$config"
mkdir -p "$unit"
module=${1:-models/target/release/libtgmoder_models.so}
if [ "$#" -eq 0 ]; then
    PYO3_BUILD_EXTENSION_MODULE=1 cargo build --manifest-path models/Cargo.toml --release --locked
fi
test -r "$module"
python3 -m venv "$base/inference"
python=$base/inference/bin/python3
"$python" -m pip install --only-binary=:all: --no-cache-dir -r deploy/model-requirements.txt
site=$("$python" -I -c 'import sysconfig; print(sysconfig.get_path("platlib"))')
install -m 700 "$module" "$site/tgmoder_models.so.new"
mv "$site/tgmoder_models.so.new" "$site/tgmoder_models.so"
fetch_model() {
    url=$1
    dest=$2
    digest=$3
    if [ -f "$dest" ] && printf '%s  %s\n' "$digest" "$dest" | sha256sum -c - >/dev/null; then
        return
    fi
    curl -fsSL --proto '=https' --proto-redir '=https' --retry 2 --max-time 600 "$url" -o "$dest.part"
    printf '%s  %s\n' "$digest" "$dest.part" | sha256sum -c -
    mv "$dest.part" "$dest"
}
fetch_model 'https://huggingface.co/onnx-community/nsfw_image_detection-ONNX/resolve/1ceb3c7fe1e9f3f2507e6df577437f23a9149fd5/onnx/model_quantized.onnx' \
    "$base/models/classifier.onnx" d9afb1e057104e6cc8616d174f0f6a8b8b0389c839eea7d5efa4bdf1a77efd27
for pair in en_ru ru_en; do
    case "$pair" in
        en_ru) sha=591d743ae103752b88ffc38785c50421320f4eff93c8967e0d3d2e14d4e27811 ;;
        ru_en) sha=e9ba8bf722d10a4a4c39f74289d5938fd47eac08dbe4ed0afd22d89445a5c3ac ;;
    esac
    pack=translate-${pair}-1_9
    fetch_model "https://argos-net.com/v1/$pack.argosmodel" "$base/downloads/$pack.argosmodel" "$sha"
    "$python" -I - "$base" "$pair" "$pack" <<'PY'
from pathlib import Path
from shutil import copyfileobj
import sys, zipfile

base, pair, pack = sys.argv[1:]
with zipfile.ZipFile(Path(base) / "downloads" / (pack + ".argosmodel")) as archive:
    for name in ("README.md", "metadata.json", "model/shared_vocabulary.json",
                 "model/model.bin", "model/config.json", "sentencepiece.model"):
        dest = Path(base) / "models" / pair / name
        dest.parent.mkdir(parents=True, exist_ok=True)
        temp = dest.with_name(dest.name + ".part")
        with archive.open(pack + "/" + name) as src, temp.open("wb") as target:
            copyfileobj(src, target)
        temp.replace(dest)
PY
done
install -m 600 deploy/tgmoder-models.service "$unit/tgmoder-models.service"
systemd-analyze --user verify "$unit/tgmoder-models.service"
systemctl --user daemon-reload
systemctl --user enable tgmoder-models.service
systemctl --user restart tgmoder-models.service
"$python" -I - "$base/models/inference.sock" <<'PY'
import json, socket, struct, sys, time
for attempt in range(30):
    try:
        with socket.socket(socket.AF_UNIX) as client:
            client.settimeout(3)
            client.connect(sys.argv[1])
            client.sendall(b"TGM1" + bytes(5))
            reader = client.makefile("rb")
            size = struct.unpack("!I", reader.read(4))[0]
            if size < 256 and json.loads(reader.read(size)).get("ready") is True:
                print("Обработчик моделей готов.")
                break
    except (OSError, ValueError, struct.error):
        pass
    time.sleep(0.5)
else:
    raise SystemExit("Не удалось запустить обработчик моделей.")
PY
if [ ! -e "$config/models.env" ]; then
    printf 'TGMODER_MODELS_SOCKET="%s/models/inference.sock"\n' "$base" >"$config/models.env"
fi
