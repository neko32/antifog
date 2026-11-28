<#
.SYNOPSIS
  Local launcher for Cateye components (Windows / PowerShell 7+).

.EXAMPLE
  ./scripts_local/cateye.ps1 hub                # run the chat hub (foreground)
  ./scripts_local/cateye.ps1 agent              # run the Cateye agent
  ./scripts_local/cateye.ps1 simulate -Speed 2  # replay the db_meltdown scenario
  ./scripts_local/cateye.ps1 tui                # open the viewer
  ./scripts_local/cateye.ps1 demo -Speed 1      # hub + agent + simulator in background, TUI in foreground
#>
param(
    [Parameter(Mandatory = $true, Position = 0)]
    [ValidateSet('build', 'hub', 'agent', 'simulate', 'tui', 'demo')]
    [string]$Command,
    [double]$Speed = 1.0,
    [string]$Scenario = ''
)

$ErrorActionPreference = 'Stop'
$Root = Split-Path -Parent $PSScriptRoot
$App = Join-Path $Root 'app'
$Logs = Join-Path $PSScriptRoot 'logs'
$Exe = Join-Path $App 'target/release/cateye.exe'

if (-not (Test-Path (Join-Path $App '.env'))) {
    Write-Error "app/.env not found. Copy app/.env.example to app/.env and set CATEYE_HUB_TOKEN."
}

function Build-Cateye {
    Push-Location $App
    try { cargo build --release } finally { Pop-Location }
}

function Invoke-Cateye([string[]]$CateyeArgs) {
    Push-Location $App   # .env is loaded from the working directory
    try { & $Exe @CateyeArgs } finally { Pop-Location }
}

function Get-SimulateArgs {
    $a = @('simulate', '--speed', "$Speed")
    if ($Scenario) { $a += @('--scenario', (Resolve-Path $Scenario).Path) }
    return $a
}

if (-not (Test-Path $Exe) -or $Command -eq 'build') { Build-Cateye }

switch ($Command) {
    'build'    { }
    'hub'      { Invoke-Cateye @('hub') }
    'agent'    { Invoke-Cateye @('agent') }
    'simulate' { Invoke-Cateye (Get-SimulateArgs) }
    'tui'      { Invoke-Cateye @('tui') }
    'demo' {
        New-Item -ItemType Directory -Force $Logs | Out-Null
        $procs = @()
        try {
            $procs += Start-Process $Exe -ArgumentList 'hub' -WorkingDirectory $App -NoNewWindow -PassThru `
                -RedirectStandardError (Join-Path $Logs 'hub.log') -RedirectStandardOutput (Join-Path $Logs 'hub.out')
            Start-Sleep -Seconds 1
            $procs += Start-Process $Exe -ArgumentList 'agent' -WorkingDirectory $App -NoNewWindow -PassThru `
                -RedirectStandardError (Join-Path $Logs 'agent.log') -RedirectStandardOutput (Join-Path $Logs 'agent.out')
            Start-Sleep -Seconds 1
            $procs += Start-Process $Exe -ArgumentList (Get-SimulateArgs) -WorkingDirectory $App -NoNewWindow -PassThru `
                -RedirectStandardError (Join-Path $Logs 'simulate.log') -RedirectStandardOutput (Join-Path $Logs 'simulate.out')
            Invoke-Cateye @('tui')
        }
        finally {
            $procs | Where-Object { $_ -and -not $_.HasExited } | Stop-Process -Force
            Write-Host "demo stopped. logs: $Logs"
        }
    }
}
