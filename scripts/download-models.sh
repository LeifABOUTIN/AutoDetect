#!/bin/sh
# Downloads the two OCR model files hud-stats needs (about 12 MB) into the
# "models" folder next to this "scripts" folder.
set -eu
dir="$(cd "$(dirname "$0")/.." && pwd)/models"
mkdir -p "$dir"
for name in text-detection.onnx text-recognition.onnx; do
    if [ -f "$dir/$name" ]; then echo "$name is already there"; continue; fi
    echo "Downloading $name..."
    curl -fsSL -o "$dir/$name.part" "https://ocrs-models.s3-accelerate.amazonaws.com/$name"
    mv "$dir/$name.part" "$dir/$name"
done
echo "Models are in $dir"
