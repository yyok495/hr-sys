# 用真实 Excel 把一块区域复制到系统剪贴板，然后启动验证程序的自动巡航，
# 验证"从 Excel 复制 → 粘贴进 GPUI Kit 表格"这条链路。
#
# 用法（在仓库根目录执行）：
#   powershell -NoProfile -ExecutionPolicy Bypass -File spikes\p0-validation\tools\excel_copy_then_autopilot.ps1
#
# 说明：会覆盖当前系统剪贴板的内容；Excel 以隐藏方式启动，脚本结束时自动退出。

param(
    [string]$Exe = 'target\debug\p0-validation.exe',
    [string]$RunLogs = 'spikes\p0-validation\run-logs',
    [string]$OutDir = 'p0-output'
)

$ErrorActionPreference = 'Stop'
$root = Split-Path -Parent (Split-Path -Parent (Split-Path -Parent $PSScriptRoot))
$exePath = Join-Path $root $Exe
$runLogsPath = Join-Path $root $RunLogs
$outDirPath = Join-Path $root $OutDir

$excel = $null
$workbook = $null
try {
    $excel = New-Object -ComObject Excel.Application
    $excel.Visible = $false
    $excel.DisplayAlerts = $false
    $workbook = $excel.Workbooks.Add()
    $sheet = $workbook.Worksheets.Item(1)
    # 编造数据：3 行 × 4 列（工号、姓名、部门、基本工资）
    $rows = @(
        @('E201', '孙七', '财务部', 8500.5),
        @('E202', '周八', '生产部', 9200),
        @('E203', '吴九', '销售部', 7800.25)
    )
    for ($r = 0; $r -lt $rows.Count; $r++) {
        for ($c = 0; $c -lt 4; $c++) {
            $sheet.Cells.Item($r + 1, $c + 1) = $rows[$r][$c]
        }
    }
    # 与用户手动按 Ctrl+C 等价：把 A1:D3 以 Unicode 文本等格式放到系统剪贴板
    $sheet.Range('A1:D3').Copy() | Out-Null

    $startParams = @{
        FilePath = $exePath
        ArgumentList = @('--autopilot', $runLogsPath, '--out', $outDirPath)
        PassThru = $true
        Wait = $true
    }
    $process = Start-Process @startParams
    Write-Output "验证程序退出码：$($process.ExitCode)"
}
catch {
    Write-Error "执行失败：$_"
    exit 1
}
finally {
    if ($workbook) { $workbook.Close($false) }
    if ($excel) {
        $excel.Quit()
        [void][System.Runtime.InteropServices.Marshal]::ReleaseComObject($excel)
    }
}
