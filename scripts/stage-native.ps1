# Copy already converted local assets into the portable runtime. No model downloads on launch.
param([string]$OutputDir = (Join-Path $PSScriptRoot '..\target\debug'))
$ErrorActionPreference = 'Stop'
$workspace = Split-Path -Parent (Split-Path -Parent $PSScriptRoot)
$cache = Join-Path $workspace '.dev'
$legacy = Join-Path $workspace 'mea-pet-public'
function Copy-LocalAsset([string]$Source, [string]$Relative) {
    if (!(Test-Path -LiteralPath $Source -PathType Leaf)) { return }
    $dest = Join-Path $OutputDir $Relative
    if (Test-Path -LiteralPath $dest) {
        $existing = Get-Item -LiteralPath $dest
        $inputFile = Get-Item -LiteralPath $Source
        if ($existing.Length -eq $inputFile.Length -and $existing.LastWriteTimeUtc -ge $inputFile.LastWriteTimeUtc) { return }
    }
    New-Item -ItemType Directory -Path (Split-Path -Parent $dest) -Force | Out-Null
    Copy-Item -LiteralPath $Source -Destination $dest
}
$sherpa = Join-Path $cache 'sherpa-onnx-v2.0.1-win-x64-shared-MD-Release\lib'
$sdk = if ($env:MEAPET_CUBISM_SDK_DIR) { $env:MEAPET_CUBISM_SDK_DIR } else { "$cache\CubismSdkForNative-5-r.6" }
if (Test-Path "$sdk\Core\dll\windows\x86_64\Live2DCubismCore.dll") {
    Copy-LocalAsset "$sdk\Core\dll\windows\x86_64\Live2DCubismCore.dll" 'Live2DCubismCore.dll'
    Copy-LocalAsset "$sdk\LICENSE.md" 'licenses\Cubism-LICENSE.md'
    Copy-LocalAsset "$sdk\NOTICE.md" 'licenses\Cubism-NOTICE.md'
    foreach ($dll in 'libstdc++-6.dll','libgcc_s_seh-1.dll','libwinpthread-1.dll') {
        Copy-LocalAsset "$cache\mingw64\bin\$dll" $dll
    }
    $model = "$legacy\live2d\model\mea_live2d"
    if (Test-Path -LiteralPath $model) {
        Get-ChildItem $model -File -Recurse | Where-Object Extension -in '.json','.moc3','.png' | ForEach-Object {
            Copy-LocalAsset $_.FullName ("live2d\model\mea_live2d\" + $_.FullName.Substring($model.Length+1))
        }
    }
}
foreach ($file in 'onnxruntime.dll','onnxruntime_providers_shared.dll','sherpa-onnx-c-api.dll') {
    Copy-LocalAsset "$sherpa\$file" "sherpa-onnx\$file"
}
foreach ($file in 'model.onnx','tokens.txt','lexicon.txt','speakers.txt') {
    Copy-LocalAsset "$cache\mea-onnx\$file" "models\mea-vits\$file"
}
if (Test-Path "$legacy\sprites") {
    Get-ChildItem "$legacy\sprites" -File | Where-Object Extension -in '.png','.webp' | ForEach-Object {
        Copy-LocalAsset $_.FullName "sprites\$($_.Name)"
    }
}
foreach ($zone in 'upper','lower_left','lower_right') {
    $clips = "$legacy\meapet\assets\interaction_voices\$zone"
    if (Test-Path -LiteralPath $clips) {
        Get-ChildItem $clips -File -Filter '*.wav' | ForEach-Object {
            Copy-LocalAsset $_.FullName "interaction_voices\$zone\$($_.Name)"
        }
    }
}
Copy-LocalAsset "$cache\silero_vad.onnx" 'models\voice_vad\silero_vad.onnx'
$kws = "$cache\sherpa-onnx-kws-zipformer-wenetspeech-3.3M-2024-01-01-mobile"
if (Test-Path "$kws\tokens.txt") {
    Get-ChildItem $kws -File | Where-Object Name -Match '^(tokens\.txt|decoder-.*\.onnx|(encoder|joiner)-.*\.int8\.onnx)$' | ForEach-Object {
        Copy-LocalAsset $_.FullName "models\voice_kws\$($_.Name)"
    }
    $keywords = Join-Path $OutputDir 'models\voice_kws\keywords.txt'
    if (!(Test-Path $keywords)) {
        [IO.File]::WriteAllText($keywords, "m $([char]0xe9)i $([char]0x11b)r @$([char]0x6885)$([char]0x5c14)`n", [Text.UTF8Encoding]::new($false))
    }
}
if (Test-Path "$cache\zipformer-zh-en\tokens.txt") {
    Get-ChildItem "$cache\zipformer-zh-en" -File | Where-Object { $_.Length -gt 0 -and $_.Name -match '^(tokens\.txt|(encoder|decoder|joiner)-.*\.int8\.onnx)$' } | ForEach-Object {
        Copy-LocalAsset $_.FullName "models\voice_asr\$($_.Name)"
    }
}
$worker = "$cache\gsv-rs\target\debug\examples\gpt_sovits_demo.exe"
if (Test-Path -LiteralPath $worker) {
    Copy-LocalAsset $worker 'gpt-sovits\gpt_sovits_demo.exe'
    Copy-LocalAsset "$cache\gsv-rs\LICENSE" 'gpt-sovits\LICENSE'
    Copy-LocalAsset "$sherpa\onnxruntime.dll" 'gpt-sovits\onnxruntime.dll'
    foreach ($dll in 'libstdc++-6.dll','libgcc_s_seh-1.dll','libwinpthread-1.dll') {
        Copy-LocalAsset "$cache\mingw64\bin\$dll" "gpt-sovits\$dll"
    }
    foreach ($locale in 'zh','jp') {
        foreach ($tone in 'normal','soft','clam') {
            foreach ($ext in 'wav','txt') {
                Copy-LocalAsset "$legacy\GPT-Sovits\$tone\$($locale)_$tone.$ext" "models\references\$($locale)_$tone.$ext"
            }
        }
    }
    if (Test-Path "$cache\naist-jdic") {
        Get-ChildItem "$cache\naist-jdic" -File | ForEach-Object {
            Copy-LocalAsset $_.FullName "models\gpt-sovits\g2p_ja\$($_.Name)"
        }
    }
    $frontend = "$cache\V2Pro-mobile"
    $graphs = "$cache\onnx\mea-v2pro"
    if (Test-Path "$graphs\mea-weights.json") {
        $manifest = Get-Content -Raw "$graphs\mea-weights.json" | ConvertFrom-Json
        foreach ($file in 't2s_encoder.onnx','t2s_fs_decoder.onnx','t2s_s_decoder.onnx','vits.onnx') {
            if ((Get-FileHash "$graphs\$file" -Algorithm SHA256).Hash -ne $manifest.graphs.$file) {
                throw "Mea SoVITS graph checksum mismatch: $file"
            }
        }
        foreach ($file in 'bert.onnx','g2pW.onnx','ssl.onnx','sv.onnx','g2p_en\encoder_model.onnx','g2p_en\decoder_model.onnx') {
            Copy-LocalAsset "$frontend\$file" "models\gpt-sovits\$file"
        }
        foreach ($file in 't2s_encoder.onnx','t2s_fs_decoder.onnx','t2s_s_decoder.onnx','vits.onnx','mea-weights.json') {
            Copy-LocalAsset "$graphs\$file" "models\gpt-sovits\$file"
            if ($file -like '*.onnx' -and (Get-FileHash "$OutputDir\models\gpt-sovits\$file").Hash -ne $manifest.graphs.$file) {
                throw "Staged graph checksum mismatch: $file"
            }
        }
    }
}
