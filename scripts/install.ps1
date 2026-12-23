# Moonlet을 사용자 폴더에 설치하고, 로그인할 때 수집기가 함께 시작하게 한다.
# 지우기: scripts\install.ps1 -Uninstall (기록은 남긴다)
param([switch]$Uninstall)
$ErrorActionPreference = 'Stop'

$dir = Join-Path $env:USERPROFILE '.moonlet'
$bin = Join-Path $dir 'bin'
$recorder = Join-Path $bin 'moonlet-recorder.exe'
$cli = Join-Path $bin 'moonlet.exe'
$run = 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Run'

Get-Process moonlet-recorder -ErrorAction SilentlyContinue |
    Where-Object { $_.Path -eq $recorder } | ForEach-Object { $_.Kill(); $_.WaitForExit() }

if ($Uninstall) {
    Remove-ItemProperty $run -Name Moonlet -ErrorAction SilentlyContinue
    if (Get-Command claude -ErrorAction SilentlyContinue) { claude mcp remove --scope user moonlet }
    "수집기를 멈추고 자동 시작을 껐습니다. 기록은 $dir 에 남아 있습니다."
    return
}

$built = Join-Path $PSScriptRoot '..\target\release'
New-Item -ItemType Directory -Force $bin | Out-Null
foreach ($name in 'moonlet.exe', 'moonlet-recorder.exe') {
    $from = Join-Path $built $name
    if (-not (Test-Path $from)) { throw "$from 이 없습니다. 먼저 cargo build --release 를 실행하세요." }
    # 다른 세션의 MCP가 실행 중이면 덮어쓸 수 없지만 이름은 바꿀 수 있다.
    $to = Join-Path $bin $name
    Get-ChildItem $bin -Filter "$name.old*" | Remove-Item -ErrorAction SilentlyContinue
    if (Test-Path $to) { Rename-Item $to "$name.old$(Get-Date -Format yyyyMMddHHmmss)" }
    Copy-Item $from $to
}

Set-ItemProperty $run -Name Moonlet -Value "`"$recorder`""
Start-Process $recorder
Start-Sleep 20
& $cli now

# PowerShell 5.1은 외부 명령의 오류 출력을 예외로 바꾸므로 여기서부터는 멈추지 않는다.
$ErrorActionPreference = 'Continue'
if (Get-Command claude -ErrorAction SilentlyContinue) {
    claude mcp get moonlet *> $null
    if ($LASTEXITCODE -ne 0) { claude mcp add --scope user moonlet -- $cli mcp }
    '클로드 코드에 연결했습니다. 새로 여는 세션부터 쓸 수 있습니다.'
} else {
    "클로드 코드에 연결하려면: claude mcp add --scope user moonlet -- `"$cli`" mcp"
}
