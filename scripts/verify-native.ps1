# Verify the original local checkpoints and the exact outputs from the recorded export.
param(
    [string]$BinDir = "$PSScriptRoot\..\..\MeaPet-Live2D",
    [string]$OriginalDir = "$PSScriptRoot\..\..\mea-pet-public"
)
$ErrorActionPreference = 'Stop'
$bin = (Resolve-Path -LiteralPath $BinDir).Path
$models = Join-Path $bin 'models\gpt-sovits'
$expected = Get-Content -LiteralPath "$PSScriptRoot\..\docs\mea-v2pro.json" -Raw | ConvertFrom-Json
$actual = Get-Content -LiteralPath "$models\mea-weights.json" -Raw | ConvertFrom-Json
if ($actual.version -ne $expected.version) { throw 'Unexpected GPT-SoVITS version' }

function Assert-MeaWeight([string]$Path, [string]$ExpectedHash, [string]$DeclaredHash) {
    if (!$ExpectedHash -or $DeclaredHash -ne $ExpectedHash -or
        (Get-FileHash -LiteralPath $Path -Algorithm SHA256).Hash -ne $ExpectedHash) {
        throw "Weight or manifest mismatch: $Path"
    }
    Write-Output "SHA256 OK $(Split-Path -Leaf $Path)"
}
foreach ($p in $expected.sources.PSObject.Properties) {
    $name = $p.Name
    $folder = if ($name.EndsWith('.ckpt')) { 'GPT_weights' } else { 'SoVITS_weights' }
    Assert-MeaWeight "$OriginalDir\models\$folder\$name" $p.Value.sha256 $actual.sources.$name.sha256
    if ($actual.sources.$name.tensors -ne $p.Value.tensors) { throw "Invalid tensor count for $name" }
}
foreach ($p in $expected.graphs.PSObject.Properties) {
    $name = $p.Name
    Assert-MeaWeight "$models\$name" $p.Value $actual.graphs.$name
}
foreach ($file in 'vits_condition.onnx','vits_non_streaming.onnx','vits_ref.onnx','vits_shared.data') {
    if (Test-Path -LiteralPath "$models\$file") { throw "Stale mobile graph: $file" }
}
foreach ($file in 'Live2DCubismCore.dll','licenses\Cubism-LICENSE.md','licenses\Cubism-NOTICE.md','meapet-desktop.exe','meapet-panel.exe','WebView2Loader.dll') {
    if (!(Test-Path -LiteralPath "$bin\$file" -PathType Leaf)) { throw "Missing $file" }
}
$model = 'live2d\model\mea_live2d'
foreach ($src in Get-ChildItem "$OriginalDir\$model" -Recurse -File) {
    if ($src.Extension -notin '.json','.moc3','.png') { continue }
    $name = $src.FullName.Substring((Resolve-Path "$OriginalDir\$model").Path.Length+1)
    if ((Get-FileHash -LiteralPath $src.FullName).Hash -ne (Get-FileHash -LiteralPath "$bin\$model\$name").Hash) {
        throw "Live2D asset mismatch: $name"
    }
}
$files = Get-ChildItem -LiteralPath $bin -Recurse -File
$unexpected = $files | Where-Object Name -Match '(^python.*\.(dll|exe)$|\.(py|pyc|pyd|pyw|pth|ckpt)$)'
if ($unexpected) { throw "Unexpected training or Python files: $($unexpected.FullName)" }
"Live2D assets OK. No Python or training files. $($files.Count) files, $(($files | Measure-Object Length -Sum).Sum) bytes."
