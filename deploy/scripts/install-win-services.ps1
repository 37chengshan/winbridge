# Zero-Black-Window Auto-Start & Self-Healing Watchdog Installer for WinBridge
# Runs both winbridge-agent.exe and frpc.exe completely invisibly (WshShell.Run ..., 0, False)
# and registers a silent wscript.exe Scheduled Task triggered at logon AND every 2 minutes to auto-heal.

$ErrorActionPreference = "Stop"
$BinDir = "F:\dev\winbridge"
$CfgDir = Join-Path $env:APPDATA "winbridge"
$LogDir = Join-Path $CfgDir "logs"
New-Item -ItemType Directory -Force -Path $BinDir, $CfgDir, $LogDir | Out-Null

# 1. Write zero-window self-healing watchdog VBScript (checks both processes + agent port 17777)
$WatchdogVbs = Join-Path $BinDir "watchdog-hidden.vbs"
@"
On Error Resume Next
Dim sh, wmi, procs, hasAgent, hasFrpc, agentCmd, frpcCmd, http
Set sh = CreateObject("WScript.Shell")
Set wmi = GetObject("winmgmts:\\.\root\cimv2")

hasAgent = False
hasFrpc = False

Set procs = wmi.ExecQuery("SELECT Name FROM Win32_Process WHERE Name='winbridge-agent.exe' OR Name='frpc.exe'")
Dim p
For Each p In procs
    If LCase(p.Name) = "winbridge-agent.exe" Then hasAgent = True
    If LCase(p.Name) = "frpc.exe" Then hasFrpc = True
Next

' Deep health check: if winbridge-agent process exists, verify 127.0.0.1:17777 responds (401/200)
If hasAgent Then
    Set http = CreateObject("MSXML2.ServerXMLHTTP.6.0")
    http.setTimeouts 2000, 2000, 2000, 2000
    http.Open "GET", "http://127.0.0.1:17777/v1/health", False
    http.Send
    If Err.Number <> 0 Then
        Err.Clear
        ' Hung agent: kill silently and restart
        sh.Run "taskkill /F /IM winbridge-agent.exe", 0, True
        hasAgent = False
    End If
End If

' Deep health check #2: if frpc process exists, verify it has an active ESTABLISHED TCP socket to relay port 24443 (window=0, zero flash!)
If hasFrpc Then
    Dim fso, tmpChk, nsOut
    Set fso = CreateObject("Scripting.FileSystemObject")
    tmpChk = "$LogDir\frpc_conn.chk"
    sh.Run "cmd /c netstat -ano -p TCP | findstr :24443 | findstr ESTABLISHED > """ & tmpChk & """", 0, True
    nsOut = ""
    If fso.FileExists(tmpChk) Then
        If fso.GetFile(tmpChk).Size > 0 Then
            nsOut = fso.OpenTextFile(tmpChk, 1).ReadAll
        End If
    End If
    If Len(Trim(nsOut)) = 0 Then
        ' Zombie frpc (e.g. post-sleep stale socket): restart silently
        sh.Run "taskkill /F /IM frpc.exe", 0, True
        hasFrpc = False
    End If
End If

If Not hasAgent Then
    agentCmd = """$BinDir\winbridge-agent.exe"" ""$CfgDir\agent.toml"""
    sh.Run agentCmd, 0, False
End If

If Not hasFrpc Then
    frpcCmd = """$BinDir\frpc.exe"" -c ""$CfgDir\frpc.toml"""
    sh.Run frpcCmd, 0, False
End If
"@ | Set-Content -Encoding ASCII $WatchdogVbs

# 2. Remove old direct-console tasks so no black window ever appears
Unregister-ScheduledTask -TaskName "WinBridge-Agent" -Confirm:$false -ErrorAction SilentlyContinue
Unregister-ScheduledTask -TaskName "WinBridge-Frpc" -Confirm:$false -ErrorAction SilentlyContinue

# 3. Stop running instances cleanly before relaunching hidden
Get-Process -Name "winbridge-agent","frpc" -ErrorAction SilentlyContinue | Stop-Process -Force
Start-Sleep -Milliseconds 600

# 4. Register single silent wscript.exe Watchdog task: runs at LogOn AND repeats every 2 minutes forever
$act = New-ScheduledTaskAction -Execute "wscript.exe" -Argument "//B //Nologo `"$WatchdogVbs`"" -WorkingDirectory $BinDir
$tLogon = New-ScheduledTaskTrigger -AtLogOn
$tRepeat = New-ScheduledTaskTrigger -Once -At (Get-Date).AddMinutes(1) -RepetitionInterval (New-TimeSpan -Minutes 2) -RepetitionDuration (New-TimeSpan -Days 3650)
$settings = New-ScheduledTaskSettingsSet `
  -AllowStartIfOnBatteries `
  -DontStopIfGoingOnBatteries `
  -StartWhenAvailable `
  -MultipleInstances IgnoreNew `
  -ExecutionTimeLimit (New-TimeSpan -Minutes 1)

Register-ScheduledTask -TaskName "WinBridge-Watchdog" -Action $act -Trigger @($tLogon, $tRepeat) -Settings $settings -Force | Out-Null

# 5. Also drop shortcut in user Startup folder as belt-and-suspenders logon auto-start
$StartupDir = [Environment]::GetFolderPath("Startup")
$ShellObj = New-Object -ComObject WScript.Shell
$Sc = $ShellObj.CreateShortcut((Join-Path $StartupDir "WinBridge-Watchdog.lnk"))
$Sc.TargetPath = "wscript.exe"
$Sc.Arguments = "//B //Nologo `"$WatchdogVbs`""
$Sc.WorkingDirectory = $BinDir
$Sc.WindowStyle = 7
$Sc.Save()

# 6. Trigger silent watchdog immediately via Task Scheduler (detached from SSH, zero console window)
Start-ScheduledTask -TaskName "WinBridge-Watchdog"
Start-Sleep -Seconds 3

Get-Process -Name "winbridge-agent","frpc" -ErrorAction SilentlyContinue | Select-Object ProcessName,Id,MainWindowHandle | Format-Table -AutoSize
Write-Output "WIN_ZERO_WINDOW_WATCHDOG_READY"
