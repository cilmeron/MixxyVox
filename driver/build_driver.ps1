$ErrorActionPreference = "Stop"

$DriverDir = Split-Path -Parent $MyInvocation.MyCommand.Path
$BuildDir = Join-Path $DriverDir "build"
New-Item -ItemType Directory -Force -Path $BuildDir | Out-Null

# Locate MSVC x64 compiler/linker (VS 2019)
$MsvcBase = Get-ChildItem "C:\Program Files (x86)\Microsoft Visual Studio\2019\*\VC\Tools\MSVC\*" |
    Where-Object { Test-Path (Join-Path $_.FullName "bin\Hostx64\x64\cl.exe") } |
    Select-Object -First 1
if (-not $MsvcBase) {
    throw "Could not find MSVC x64 cl.exe in VS 2019"
}
$VcBin = Join-Path $MsvcBase.FullName "bin\Hostx64\x64"
$Cl = Join-Path $VcBin "cl.exe"
$Link = Join-Path $VcBin "link.exe"

$KitVer = "10.0.19041.0"
$KitInc = "C:\Program Files (x86)\Windows Kits\10\Include\$KitVer"
$KitLib = "C:\Program Files (x86)\Windows Kits\10\Lib\$KitVer"
$KitBinX64 = "C:\Program Files (x86)\Windows Kits\10\bin\$KitVer\x64"
$KitBinX86 = "C:\Program Files (x86)\Windows Kits\10\bin\$KitVer\x86"

$IncArgs = @(
    "/I$KitInc\km\crt",
    "/I$KitInc\km",
    "/I$KitInc\shared",
    "/I$KitInc\um",
    "/I$($MsvcBase.FullName)\include"
)

$Src = Join-Path $DriverDir "mixxyvox_vad.cpp"
$Obj = Join-Path $BuildDir "mixxyvox_vad.obj"
$Sys = Join-Path $BuildDir "mixxyvox_vad.sys"
$Pdb = Join-Path $BuildDir "mixxyvox_vad.pdb"

Write-Host "Compiling mixxyvox_vad.cpp with $($MsvcBase.Name)..."
& $Cl /nologo /c /kernel /Zp8 /W3 /WX- /O2 /Oi /Oy- `
    /D _AMD64_ /D AMD64 /D _WIN64 /D WINNT=1 /D NTDDI_VERSION=0x0A000008 /D WINVER=0x0A00 /D _WIN32_WINNT=0x0A00 `
    /GF /Gm- /EHs-c- /GR- /GS- /Gy /Zc:wchar_t- /Zc:forScope /Zc:inline `
    @IncArgs /Fo"$Obj" "$Src"
if ($LASTEXITCODE -ne 0) { throw "cl.exe failed with exit code $LASTEXITCODE" }

Write-Host "Linking mixxyvox_vad.sys..."
$LibPaths = @(
    "/LIBPATH:$KitLib\km\x64",
    "/LIBPATH:$($MsvcBase.FullName)\lib\x64"
)
& $Link /nologo /DRIVER /SUBSYSTEM:NATIVE,10.00 /ENTRY:DriverEntry /NODEFAULTLIB `
    /MACHINE:X64 /OPT:REF /OPT:ICF /INTEGRITYCHECK /RELEASE `
    /PDB:"$Pdb" /OUT:"$Sys" `
    @LibPaths `
    "$Obj" ntoskrnl.lib hal.lib wmilib.lib portcls.lib stdunk.lib ksguid.lib libcntpr.lib wdmsec.lib BufferOverflowK.lib
if ($LASTEXITCODE -ne 0) { throw "link.exe failed with exit code $LASTEXITCODE" }

Copy-Item (Join-Path $DriverDir "mixxyvox_vad.inf") (Join-Path $BuildDir "mixxyvox_vad.inf") -Force

$Inf2Cat = Join-Path $KitBinX86 "inf2cat.exe"
Write-Host "Generating catalog with inf2cat.exe..."
& $Inf2Cat /driver:"$BuildDir" /os:10_X64
if ($LASTEXITCODE -ne 0) { throw "inf2cat.exe failed with exit code $LASTEXITCODE" }

# Create or reuse self-signed code signing certificate in CurrentUser\My for test signing
$Cert = Get-ChildItem Cert:\CurrentUser\My | Where-Object { $_.Subject -eq "CN=MixxyVox Test Driver Signing" } | Select-Object -First 1
if (-not $Cert) {
    Write-Host "Creating self-signed test certificate..."
    $Cert = New-SelfSignedCertificate -Type CodeSigningCert -Subject "CN=MixxyVox Test Driver Signing" -CertStoreLocation "Cert:\CurrentUser\My"
}
$CerPath = Join-Path $BuildDir "mixxyvox_test.cer"
Export-Certificate -Cert $Cert -FilePath $CerPath -Force | Out-Null

$SignTool = Join-Path $KitBinX64 "signtool.exe"
Write-Host "Signing mixxyvox_vad.sys and mixxyvox_vad.cat..."
& $SignTool sign /fd SHA256 /sha1 $Cert.Thumbprint "$Sys"
if ($LASTEXITCODE -ne 0) { throw "signtool sys failed" }
& $SignTool sign /fd SHA256 /sha1 $Cert.Thumbprint (Join-Path $BuildDir "mixxyvox_vad.cat")
if ($LASTEXITCODE -ne 0) { throw "signtool cat failed" }

Write-Host "Driver build & signing complete: $BuildDir"
