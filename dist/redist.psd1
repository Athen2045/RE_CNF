# Third-party runtime files the release package carries in bin\, pinned by SHA-256. dist\pack.ps1
# copies each from -RedistDir (same relative path) and refuses a file whose hash differs.
# The pins are the files of upstream CNF larp's package of 2026-12-05. To move to a new version, change
# the file, its version and its hash together (D3D12 must stay the Agility SDK version that
# apps/larp/src/agility.rs exports as D3D12SDKVersion).
# Url and Entry: the archive dist\fetch-redist.ps1 gets a file from, and its path in there; they change
# with the version too. A file without a Url comes from the PC's Visual Studio, in the version that is
# there, so with SignedBy pack.ps1 also takes one with a valid signature of that company.
@{
    Files = @(
        @{ Path = 'D3D12\D3D12Core.dll';      Version = 'Agility SDK 1.620.2';   Sha256 = '70a6d47d335b4a15180544c01a35b84474522a369dc582d85fe057313a3aeaa0'; Url = 'https://api.nuget.org/v3-flatcontainer/microsoft.direct3d.d3d12/1.620.2/microsoft.direct3d.d3d12.1.620.2.nupkg'; Entry = 'build/native/bin/x64/D3D12Core.dll' }
        @{ Path = 'D3D12\d3d12SDKLayers.dll'; Version = 'Agility SDK 1.620.2';   Sha256 = '3140822f550003d322b0a0681e0c40af7364c561296a1d7eeb96b3258c9cd32d'; Url = 'https://api.nuget.org/v3-flatcontainer/microsoft.direct3d.d3d12/1.620.2/microsoft.direct3d.d3d12.1.620.2.nupkg'; Entry = 'build/native/bin/x64/d3d12SDKLayers.dll' }
        @{ Path = 'SDL3.dll';                 Version = 'SDL 3.4.20';            Sha256 = '66844f10251cc1c10619ed5d8e4e3224f564900ee6d69ba87d63de782addae40'; Url = 'https://github.com/libsdl-org/SDL/releases/download/release-3.4.20/SDL3-3.4.20-win32-x64.zip'; Entry = 'SDL3.dll' }
        @{ Path = 'msvcp140.dll';             Version = 'MSVC 14.50.35719';      Sha256 = 'def46aa6a8f72f27bafac0c43334419486a4d1dcdb6c479a8ef7034b3e1fa4cb'; SignedBy = 'Microsoft Corporation' }
        @{ Path = 'vcruntime140.dll';         Version = 'MSVC 14.50.35719';      Sha256 = '184146852727a9db4eea06178716bec3cdbb1015c911f6b0f915b184ad7775b2'; SignedBy = 'Microsoft Corporation' }
        @{ Path = 'vcruntime140_1.dll';       Version = 'MSVC 14.50.35719';      Sha256 = 'e6bfb3662ab4b1969a73441dbe35c96d51441b6bff8cf1fe7430bd5b246ca605'; SignedBy = 'Microsoft Corporation' }
    )
}
