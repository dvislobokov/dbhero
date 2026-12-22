# Run only on a disposable GitHub-hosted Windows runner.
# The workflow enables this step for release tags and explicit driver checks.
$ErrorActionPreference = 'Stop'
if ($env:DBHERO_RUNNER_ENVIRONMENT -ne 'github-hosted' -or $env:RUNNER_OS -ne 'Windows') {
    throw 'SQL Server setup is limited to disposable GitHub-hosted Windows runners.'
}

$instance = 'DBHERO2019'
$media = Join-Path $env:RUNNER_TEMP 'sql2019-media'
$package = Join-Path $env:RUNNER_TEMP 'SQLEXPR_x64_ENU.exe'
$installer = 'https://download.microsoft.com/download/7/c/1/7c14e92e-bdcb-4f89-b7cf-93543e7112d1/SQLEXPR_x64_ENU.exe'
$expectedHash = 'BEA033E778048748EB1C87BF57597F7F5449B6A15BAC55DDC08263C57F7A1CA8'
$account = [Security.Principal.WindowsIdentity]::GetCurrent().Name

function Invoke-DbHeroSetup([string] $File, [string[]] $Options) {
    $process = Start-Process -FilePath $File -ArgumentList $Options -WindowStyle Hidden -PassThru
    if (!$process.WaitForExit(900000)) { throw 'SQL Server setup timed out.' }
    if ($process.ExitCode -notin @(0, 3010)) {
        $summary = Join-Path $env:ProgramFiles 'Microsoft SQL Server\150\Setup Bootstrap\Log\Summary.txt'
        if (Test-Path -LiteralPath $summary) {
            Select-String -LiteralPath $summary -Pattern 'error|failed|exit code|reason for failure'
        }
        throw "Setup failed with exit code $($process.ExitCode)"
    }
}

curl.exe -q -fsSL --proto '=https' --proto-redir '=https' --retry 4 --max-time 300 -o $package $installer
if ($LASTEXITCODE -or (Get-FileHash -LiteralPath $package -Algorithm SHA256).Hash -ne $expectedHash) {
    throw 'Unexpected SQL Server 2019 Express installation media.'
}
$signature = Get-AuthenticodeSignature -LiteralPath $package
if ($signature.Status -ne 'Valid' -or $signature.SignerCertificate.Subject -notmatch 'CN=Microsoft Corporation,') {
    throw 'Invalid Microsoft signature.'
}

Invoke-DbHeroSetup $package @('/Q', "/x:$media")
Invoke-DbHeroSetup (Join-Path $media 'SETUP.EXE') @(
    '/Q', '/IACCEPTSQLSERVERLICENSETERMS', '/ACTION=Install', '/FEATURES=SQLENGINE',
    "/INSTANCENAME=$instance", "/SQLSYSADMINACCOUNTS=$account", '/SQLSVCSTARTUPTYPE=Automatic',
    '/UPDATEENABLED=False', '/TCPENABLED=0', '/NPENABLED=0'
)
$root = 'HKLM:\SOFTWARE\Microsoft\Microsoft SQL Server'
$id = Get-ItemPropertyValue -LiteralPath "$root\Instance Names\SQL" -Name $instance
if ($id -ne "MSSQL15.$instance") { throw "Unexpected instance $id" }
foreach ($protocol in @('Tcp','Np')) {
    $enabled = Get-ItemPropertyValue -LiteralPath "$root\$id\MSSQLServer\SuperSocketNetLib\$protocol" -Name Enabled
    if ($enabled -ne 0) { throw "$protocol is enabled" }
}
$service = Get-Service -Name ('MSSQL$' + $instance)
$service.WaitForStatus('Running', [TimeSpan]::FromSeconds(60))
$driver = Get-OdbcDriver -Platform '64-bit' | Where-Object Name -Match '^ODBC Driver 1[78] for SQL Server$' |
    Sort-Object Name -Descending | Select-Object -First 1 -ExpandProperty Name
if (!$driver) { throw 'Expected Microsoft ODBC Driver 17 or 18 on the Windows runner.' }

Write-Host "SQL Server 2019 Express, TCP/IP disabled, named pipes disabled, $driver"
$env:DBHERO_LOCAL_INSTANCE = ".\$instance"
$env:DBHERO_EXPECTED_WINDOWS_USER = $account
$env:DBHERO_ODBC_TEST_CONNECTION = "Driver={$driver};Server=lpc:.\$instance;Trusted_Connection=Yes;Encrypt=no;"
$testArgs = @('test', '--locked', '--release', '-p', 'dbhero-engine', '--lib',
    '--no-default-features', '--features', 'odbc',
    'server::mssql::local::tests::', '--', '--ignored')
$tests = cargo @testArgs --list
if ($LASTEXITCODE) { exit $LASTEXITCODE }
if (-not ($tests -match '^server::mssql::local::tests::.+: test$')) {
    throw 'No SQL Server Shared Memory tests were found.'
}
cargo @testArgs --test-threads=1 --nocapture
if ($LASTEXITCODE) { exit $LASTEXITCODE }
