param([Parameter(Mandatory)][ValidateSet('app', 'setup')][string]$Stage)
$ErrorActionPreference = 'Stop'
if (!$env:CERTUM_EMAIL -or !$env:CERTUM_OTP) { throw 'Missing Certum environment secrets' }

$files = foreach ($arch in 'x64', 'arm64') {
    $pattern = if ($Stage -eq 'app') { "native/target/RSCode-win32-$arch/rscode.exe" }
               else { "release/$arch/RSCodeUserSetup-$arch-*.exe" }
    $match = @(Get-Item $pattern)
    if ($match.Count -ne 1) { throw "Expected one $arch $Stage" }
    $match[0].FullName
}

# One login per batch. Do not expose the cached signing session to packaging tools.
$env:XDG_RUNTIME_DIR = Join-Path $env:RUNNER_TEMP (New-Guid).ToString()
try {
    & ./signer/ssign.exe --name RSCode @files
    if ($LASTEXITCODE -ne 0) { throw "Signing failed for $Stage" }
} finally {
    if (Test-Path $env:XDG_RUNTIME_DIR) { Remove-Item -Recurse -Force $env:XDG_RUNTIME_DIR }
}
foreach ($file in $files) {
    $signature = Get-AuthenticodeSignature -LiteralPath $file
    if ($signature.Status -ne 'Valid' -or !$signature.TimeStamperCertificate) {
        throw "Invalid or missing timestamped signature for $file ($($signature.Status))"
    }
    # SHA-256 of the public DER certificate. Update on renewal.
    if ($signature.SignerCertificate.GetCertHashString([System.Security.Cryptography.HashAlgorithmName]::SHA256) -ne '90D130BA4B51EDDE66FDDC971B92D3D2A5563585CFB5352F2849CAB868F3F5A1') {
        throw "Unexpected signing certificate for $file"
    }
}
