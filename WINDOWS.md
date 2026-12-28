# Windows quick start

The `x86_64-pc-windows-msvc` package is intended for 64-bit Windows 10 and later. Clean-machine compatibility has not yet been verified, so this intended minimum is not a guarantee for every Windows installation.

The [Windows source review](https://github.com/Sam17meh/Hecate/blob/v0.1.0/docs/MILESTONE_9E.md#windows-first-acceptance-scope)
does not establish package availability or clean-machine compatibility.
The steps below apply only when a separately verified package is available.

## Install version 0.2.0

When [GitHub Releases](https://github.com/Sam17meh/Hecate/releases) lists **v0.2.0**, download both `hecate-v0.2.0-x86_64-pc-windows-msvc.zip` and its `.zip.sha256` file into the same folder. The older v0.1.0 package has different commands.

Open Windows PowerShell 5.1 or later in the download folder. Run this block to check for a damaged download and extract into a new folder. The checksum checks integrity and does not authenticate the publisher.

```powershell
$zip = 'hecate-v0.2.0-x86_64-pc-windows-msvc.zip'
$expected = ((Get-Content -LiteralPath "$zip.sha256" -Raw) -split '\s+')[0]
if ((Get-FileHash -LiteralPath $zip -Algorithm SHA256).Hash -ne $expected) {
    throw 'Checksum mismatch. Download both files again.'
}
$folder = Join-Path $env:LOCALAPPDATA 'HECATE\0.2.0'
if (Test-Path -LiteralPath $folder) { throw 'Choose a new destination first.' }
Expand-Archive -LiteralPath $zip -DestinationPath $folder -ErrorAction Stop
Set-Location -LiteralPath $folder
.\hecate.exe --version
.\hecate.exe --help
```

Expect `hecate 0.2.0`. Run `.\hecate.exe` for the interactive menu, or `.\hecate.exe https://github.com/owner/repo 123` with your chosen public repository and issue number.

To use `hecate` from other folders, add the extracted folder to your **user** Path in Windows Environment Variables, open a new terminal and check `Get-Command hecate`. This step is optional.

## Troubleshooting

- **Command not found or wrong version** — Use `.\hecate.exe --version` in the extracted folder. Check `Get-Command hecate -All` for older copies on Path.
- **Checksum mismatch** — Stop and download the matching pair from the same release.
- **Windows blocks startup** — Check the download source and your organization's security policy. Do not bypass a security warning.
- **Git unavailable** — Install Git for Windows and confirm `git --version` in a new terminal.
- **Interactive terminal required** — Run the guided command directly without pipes or output redirection.

The archive's `hecate.exe` is built with static MSVC CRT linkage. It still uses Windows system APIs, and this build has not been verified on a clean Windows machine. HECATE does not bundle Git; install Git and make it available on `PATH` for workflows that invoke Git, including workspace preparation and contribution workflows.

GitHub discovery uses network access. A GitHub token is optional. Generating a proposal through the guided workflow or `contribute --generate` requires a configured provider. Supplying a proposal file does not. See [README.md](README.md) and the [provider guide](https://github.com/Sam17meh/Hecate/blob/main/docs/PROVIDERS.md).

## Cache configuration

Repository source archives are cached by default under `%TEMP%\hecate-cache`. HECATE creates the cache directory when it is needed. To use a different location in PowerShell, set `HECATE_CACHE_DIR`; paths containing spaces are supported:

```powershell
$env:HECATE_CACHE_DIR = "$env:LOCALAPPDATA\Hecate Cache"
```

The ZIP contains the MIT and Apache-2.0 license texts. HECATE is dual-licensed under either license, at your option.
