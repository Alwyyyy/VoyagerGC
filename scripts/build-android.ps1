param(
    [string]$AndroidSdk = $env:ANDROID_HOME,
    [string]$NdkVersion = "27.2.12479018"
)

$ErrorActionPreference = "Stop"
if (-not $AndroidSdk) {
    throw "ANDROID_HOME is not set. Pass -AndroidSdk <path-to-android-sdk>."
}

$repoRoot = Split-Path -Parent $PSScriptRoot
$ndkBin = Join-Path $AndroidSdk "ndk\$NdkVersion\toolchains\llvm\prebuilt\windows-x86_64\bin"
$linker = Join-Path $ndkBin "aarch64-linux-android28-clang.cmd"
if (-not (Test-Path $linker)) {
    throw "Android NDK clang linker not found at $linker"
}

$env:PATH = "$env:USERPROFILE\.cargo\bin;$env:PATH"
$env:CARGO_TARGET_AARCH64_LINUX_ANDROID_LINKER = $linker
$env:CC_aarch64_linux_android = $linker
$env:AR_aarch64_linux_android = Join-Path $ndkBin "llvm-ar.exe"

Write-Host "=== 1. Cross-compiling voyager-client-core (aarch64-linux-android) ==="
Push-Location $repoRoot
try {
    cargo build --release -p voyager-client-core --lib --target aarch64-linux-android
    if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }

    $jniDir = Join-Path $repoRoot "android\app\src\main\jniLibs\arm64-v8a"
    New-Item -ItemType Directory -Force -Path $jniDir | Out-Null
    Copy-Item (Join-Path $repoRoot "target\aarch64-linux-android\release\libvoyager_client_core.so") `
        (Join-Path $jniDir "libvoyager_client_core.so") -Force

    Write-Host "=== 2. Building Android APK ==="
    $gradleBat = Get-Command gradle -ErrorAction SilentlyContinue | Select-Object -ExpandProperty Source
    if (-not $gradleBat) {
        $gradleBat = Get-ChildItem "$env:USERPROFILE\.gradle\wrapper\dists" -Recurse -Filter "gradle.bat" -ErrorAction SilentlyContinue |
            Select-Object -First 1 -ExpandProperty FullName
    }
    if (-not $gradleBat) {
        throw "Gradle not found in PATH or ~/.gradle/wrapper/dists"
    }

    $env:ANDROID_HOME = $AndroidSdk
    Push-Location (Join-Path $repoRoot "android")
    try {
        & $gradleBat :app:assembleDebug --no-daemon
        if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
    } finally {
        Pop-Location
    }

    $apk = Join-Path $repoRoot "android\app\build\outputs\apk\debug\app-debug.apk"
    Get-Item $apk | Select-Object FullName, @{N='SizeMB';E={[math]::Round($_.Length/1MB, 2)}} | Format-List
} finally {
    Pop-Location
}
