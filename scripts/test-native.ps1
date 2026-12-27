# Integration check on Windows using only Win32 named pipes and the staged executables.
param([ValidateSet('vits_onnx','gpt_sovits','sherpa_onnx')][string]$Engine='vits_onnx',
      [string]$ModelDir, [string]$Language='zh-CN', [switch]$Window, [switch]$Live2D, [switch]$Panel, [string]$OllamaModel,
      [string]$BinDir="$PSScriptRoot\..\target\debug")
$ErrorActionPreference='Stop'
$bin=(Resolve-Path -LiteralPath $BinDir).Path
$ep='native-'+[Guid]::NewGuid().ToString('N')
$dir=Join-Path ([IO.Path]::GetTempPath()) $ep
New-Item -ItemType Directory -Path $dir | Out-Null
$tts=@{
    enabled=$true
    engine=$Engine
    voice_lang=$Language
    translation=@{prefer_model_target_lang=$false;translate_when_unsupported=$false}
    gsv_timeout_seconds=180
}
if ($ModelDir) {
    $key=@{gpt_sovits='gsv_root'; vits_onnx='vits_model_dir'; sherpa_onnx='onnx_model_dir'}[$Engine]
    $tts[$key]=(Resolve-Path -LiteralPath $ModelDir).Path
}
$config=@{schema_version=2;tts=$tts;click_feedback=@{cooldown_ms=0}}
if ($Live2D) {
    $Window=$true
    $config.live2d=@{enabled=$true;scale=1.0}
}
if ($OllamaModel) {
    $config.llm=@{mode='direct';direct=@{protocol='ollama_chat';api_base='http://127.0.0.1:11434';model=$OllamaModel;timeout_seconds=120}}
}
$utf8=[Text.UTF8Encoding]::new($false)
[IO.File]::WriteAllText("$dir\config.json",($config | ConvertTo-Json -Depth 10),$utf8)
$oldPath=$env:Path
$pipe=[IO.Pipes.NamedPipeClientStream]::new('.',"meapet-ipc-$ep",[IO.Pipes.PipeDirection]::InOut)
try {
    $env:Path="$env:SystemRoot\System32;$env:SystemRoot"
    $flags=@('--no-audio','--config','config.json','--db','mea_memory.db','--ipc-endpoint',$ep,'--exit-after-ms','210000')
    if (!$Window) { $flags += '--headless' }
    $hostProcess=Start-Process -FilePath "$bin\meapet-desktop.exe" -WorkingDirectory $dir -WindowStyle Hidden -ArgumentList $flags -PassThru -RedirectStandardError "$dir\stderr.log"
    $pipe.Connect(60000)
    $writer=[IO.StreamWriter]::new($pipe,$utf8)
    $writer.AutoFlush=$true
    $reader=[IO.StreamReader]::new($pipe,$utf8)
    if ($Panel) {
        $panelProcess=Start-Process -FilePath "$bin\meapet-panel.exe" -WorkingDirectory $dir -WindowStyle Hidden -PassThru `
            -ArgumentList @('--ipc-endpoint',$ep,'--exit-after-ms',5000) -RedirectStandardError "$dir\panel.log"
        if (!$panelProcess.WaitForExit(30000)) {
            $panelProcess.Kill()
            throw "Panel did not close. See $dir\panel.log"
        }
        if ($panelProcess.ExitCode -ne 0 -or !(Select-String -LiteralPath "$dir\panel.log" -SimpleMatch 'GUI started')) {
            throw "Panel startup failed (exit $($panelProcess.ExitCode)). See $dir\panel.log"
        }
        "Panel GUI OK"
    }
    if ($Live2D) {
        $id=10
        foreach ($group in 'Idle','Angry') {
            ++$id
            $writer.WriteLine((@{cmd='trigger_motion';id=$id;sent_unix_nanos=1;group=$group;index=0} | ConvertTo-Json -Compress))
            do {
                $line=$reader.ReadLine()
                if (!$line) { throw "IPC closed. See $dir\stderr.log" }
                $response=$line | ConvertFrom-Json
            } until ($response.id -eq $id)
            $response.detail
            if (!$response.ok -or $response.state.render_mode -ne 'live2d' -or $response.detail -notlike 'live2d motion started*') {
                throw "Live2D failed to start $group. See $dir\stderr.log"
            }
            Start-Sleep -Milliseconds 800
        }
    }
    if ($Window) {
        $id=14
        foreach ($name in 'curious','happy','neutral') {
            ++$id
            $writer.WriteLine((@{cmd='set_expression'; id=$id; sent_unix_nanos=1; name=$name} | ConvertTo-Json -Compress))
            do {
                $line=$reader.ReadLine()
                if (!$line) { throw "IPC closed. See $dir\stderr.log" }
                $response=$line | ConvertFrom-Json
            } until ($response.id -eq $id)
            $response.detail
            $mode = if ($Live2D) { 'live2d' } else { 'sprite' }
            if (!$response.ok -or $response.detail -ne "$mode expression applied: $name") { throw "Sprite change failed. See $dir" }
        }
        Start-Sleep -Seconds 5
    }
    if ($Live2D) {
        # Exercise the same save path as the GUI without restarting or reconnecting.
        $id=50
        foreach ($enable in $false,$true) {
            $config.live2d.enabled=$enable
            $expected=if ($enable) { 'live2d' } else { 'sprite' }
            $json=$config | ConvertTo-Json -Depth 10 -Compress
            ++$id
            $writer.WriteLine((@{cmd='save_config'; id=$id; sent_unix_nanos=1; config_json=$json} | ConvertTo-Json -Compress))
            do {
                $line=$reader.ReadLine()
                if (!$line) { throw "IPC closed while saving config. See $dir" }
                $response=$line | ConvertFrom-Json
            } until ($response.id -eq $id)
            if (!$response.ok) { throw $response.detail }
            $deadline=[DateTime]::UtcNow.AddSeconds(35)
            do {
                Start-Sleep -Milliseconds 300
                ++$id
                $writer.WriteLine((@{cmd='set_expression';id=$id;sent_unix_nanos=1;name='happy'} | ConvertTo-Json -Compress))
                do {
                    $line=$reader.ReadLine()
                    if (!$line) { throw "IPC closed during renderer switch. See $dir" }
                    $response=$line | ConvertFrom-Json
                } until ($response.id -eq $id)
                if ([DateTime]::UtcNow -gt $deadline) { throw "Renderer switch to $expected failed. See $dir" }
            } until ($response.ok -and $response.state.render_mode -eq $expected -and $response.detail -eq "$expected expression applied: happy")
            "Switched to $expected OK"
        }
    }
    $id=20
    foreach ($zone in 'upper','lower_left','lower_right') {
        ++$id
        $writer.WriteLine((@{cmd='trigger_pet_interaction'; id=$id; sent_unix_nanos=1; zone=$zone} | ConvertTo-Json -Compress))
        do {
            $line=$reader.ReadLine()
            if (!$line) { throw "IPC closed. See $dir\stderr.log" }
            $response=$line | ConvertFrom-Json
        } until ($response.id -eq $id)
        if (!$response.ok -or !$response.payload.has_audio) { throw "Missing interaction audio in $zone. See $dir" }
        "$zone WAV OK"
    }
    $writer.WriteLine('{"cmd":"test_connectivity","id":1,"sent_unix_nanos":1,"target":"tts_audition"}')
    do {
        $line=$reader.ReadLine()
        if (!$line) { throw "IPC closed. See $dir\stderr.log" }
        $response=$line | ConvertFrom-Json
    } until ($response.id -eq 1)
    $response | ConvertTo-Json -Depth 5
    if (!$response.ok -or !$response.payload.ok) {throw "Synthesis failed. See $dir"}
    if ($OllamaModel) {
        $writer.WriteLine('{"cmd":"submit_chat","id":41,"sent_unix_nanos":1,"text":"\u4f60\u597d\uff0c\u8bf7\u7528\u4e00\u53e5\u4e2d\u6587\u6253\u62db\u547c\u3002"}')
        $bubble=$false
        do {
            $line=$reader.ReadLine()
            if (!$line) { throw "Chat IPC closed. See $dir\stderr.log" }
            $response=$line | ConvertFrom-Json
            if ($response.id -eq 41 -and !$response.ok) {throw $response.detail}
            if ($response.event_kind -eq 'turn_failed') { throw $response.payload.safe_message }
            if ($response.event_kind -eq 'bubble_finalize' -and $response.payload.turn_id -like 'turn-*') {
                $response.payload | ConvertTo-Json -Compress -Depth 5
                if ($Engine -eq 'vits_onnx' -and !$response.payload.has_audio) { throw "Missing synthesized chat audio" }
                $bubble=$true
            }
        } until ($response.event_kind -eq 'turn_finished')
        if (!$bubble) {throw 'No final bubble'}
        "Chat OK ($OllamaModel)"
    }
} finally {
    $env:Path=$oldPath
    if ($pipe.IsConnected -and $writer) {
        $writer.WriteLine('{"cmd":"shutdown","id":2,"sent_unix_nanos":1}')
    }
    $pipe.Dispose()
    if ($hostProcess -and !$hostProcess.WaitForExit(12000)) {
        $hostProcess.Kill()
        throw "Desktop did not exit cleanly. See $dir\stderr.log"
    }
    if ($hostProcess -and $hostProcess.ExitCode -ne 0) { throw "Desktop exit $($hostProcess.ExitCode). See $dir\stderr.log" }
}
