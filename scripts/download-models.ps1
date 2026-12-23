# Downloads the two OCR model files hud-stats needs (about 12 MB) into the
# "models" folder next to this "scripts" folder.
#
#   powershell -ExecutionPolicy Bypass -File scripts\download-models.ps1

$ErrorActionPreference = "Stop"
$ProgressPreference = "SilentlyContinue"   # the progress bar makes downloads very slow
$dir = Join-Path (Split-Path -Parent $PSScriptRoot) "models"
New-Item -ItemType Directory -Force -Path $dir | Out-Null

foreach ($name in "text-detection.onnx", "text-recognition.onnx") {
    $out = Join-Path $dir $name
    if (Test-Path $out) { Write-Host "$name is already there"; continue }
    Write-Host "Downloading $name..."
    Invoke-WebRequest -Uri "https://ocrs-models.s3-accelerate.amazonaws.com/$name" -OutFile "$out.part"
    Move-Item "$out.part" $out
}
Write-Host "Models are in $dir"
