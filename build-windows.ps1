# PicNest Windows one-click NSIS build (run in PowerShell from project root)
$ErrorActionPreference = "Stop"
if (-not (Test-Path "src-tauri/resources/onnxruntime.dll")) {
  Invoke-WebRequest https://github.com/microsoft/onnxruntime/releases/download/v1.23.2/onnxruntime-win-x64-1.23.2.zip -OutFile ort.zip
  Expand-Archive ort.zip -DestinationPath ort -Force
  New-Item -ItemType Directory -Force src-tauri/resources | Out-Null
  Copy-Item ort/onnxruntime-win-x64-1.23.2/lib/onnxruntime*.dll src-tauri/resources/
}
$env:ORT_LIB_LOCATION = "$PWD/ort/onnxruntime-win-x64-1.23.2/lib"
if (-not (Test-Path $env:ORT_LIB_LOCATION)) { $env:ORT_LIB_LOCATION = "$PWD/src-tauri/resources" }
$env:ORT_PREFER_DYNAMIC_LINK = "1"
# Linux-only rpath config must not affect Windows build
if (Test-Path "src-tauri/.cargo/config.toml") { Rename-Item "src-tauri/.cargo/config.toml" "config.toml.linux.bak" -Force }
try {
  pnpm install --no-frozen-lockfile
  pnpm tauri build --bundles nsis
  Write-Host "Installer: src-tauri/target/release/bundle/nsis/"
  Get-ChildItem src-tauri/target/release/bundle/nsis/*.exe
} finally {
  if (Test-Path "src-tauri/.cargo/config.toml.linux.bak") { Rename-Item "src-tauri/.cargo/config.toml.linux.bak" "config.toml" -Force }
}
