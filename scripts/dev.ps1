# Run from any directory with pwsh -File scripts/dev.ps1 [-Action test|build|run|doctor|plugins].
param(
    [ValidateSet('test','build','run','doctor','plugins')]
    [string]$Action = 'run',
    [Parameter(ValueFromRemainingArguments=$true)][string[]]$PluginArgs
)
$ErrorActionPreference = 'Stop'
$root = Split-Path -Parent $PSScriptRoot
$workspace = Split-Path -Parent $root
$tools = Join-Path $workspace '.dev'
if (Test-Path "$tools\cargo\bin\cargo.exe") {
    $env:CARGO_HOME = "$tools\cargo"
    $env:RUSTUP_HOME = "$tools\rustup"
    $env:Path = "$tools\cargo\bin;$tools\mingw64\bin;$tools\buildtools\cmake\data\bin;$tools\buildtools\bin;$env:Path"
    $env:CMAKE_GENERATOR = 'Ninja'
    $env:CMAKE_POLICY_VERSION_MINIMUM = '3.5'
    $env:CARGO_PROFILE_DEV_DEBUG = '0'
    $env:CARGO_PROFILE_TEST_DEBUG = '0'
}
$sdk = Join-Path $tools 'CubismSdkForNative-5-r.6'
if (!$env:MEAPET_CUBISM_SDK_DIR -and (Test-Path "$sdk\Core\include\Live2DCubismCore.h")) {
    $env:MEAPET_CUBISM_SDK_DIR = $sdk
}
$features = @()
if ($env:MEAPET_CUBISM_SDK_DIR) {
    $features = @('--features','meapet-desktop/live2d')
    $env:Path = "$env:MEAPET_CUBISM_SDK_DIR\Core\dll\windows\x86_64;$env:Path"
    $liveModel = Join-Path $workspace 'mea-pet-public\live2d\model\mea_live2d\mea.model3.json'
    if (Test-Path $liveModel) { $env:MEAPET_LIVE2D_MODEL_PATH = $liveModel }
}
$fixture = Join-Path $workspace 'mea-pet-public\config.example.json'
if (Test-Path $fixture) { $env:MEAPET_LEGACY_CONFIG_PATH = $fixture }
$data = Join-Path $root '.dev-data'
Push-Location $root
try {
    if ($Action -eq 'test') {
        cargo test --workspace --locked --no-fail-fast @features
        exit $LASTEXITCODE
    }
    if ($Action -eq 'build' -or !(Test-Path 'target\debug\meapet-desktop.exe') -or
        !(Test-Path 'target\debug\meapet-panel.exe') -or !(Test-Path 'target\debug\meapet-addons.exe')) {
        cargo build --locked -p meapet-desktop -p meapet-panel -p meapet-addons @features
        if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
        & "$PSScriptRoot\stage-native.ps1"
        if ($Action -eq 'build') { exit 0 }
    }
    New-Item -ItemType Directory -Path $data -Force | Out-Null
    if ($Action -eq 'plugins') {
        & .\target\debug\meapet-addons.exe --data-dir $data @PluginArgs
    } else {
        $flags = @('--config',"$data\config.json",'--db',"$data\mea_memory.db")
        if ($Action -eq 'doctor') { $flags += '--doctor' }
        & .\target\debug\meapet-desktop.exe @flags
    }
    exit $LASTEXITCODE
} finally { Pop-Location }
