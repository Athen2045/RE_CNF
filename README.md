# RE:LARP

A modified version of [CNF](https://git.gtahub.st/recklessfish/CNF-Larp), a compatibility layer that runs an Xbox Series title natively on Windows from
files the user supplies.

## Status

Development ended in December 2026. The source stays here as it is and still
builds. For playing, use [Darner](https://git.gtahub.st/TrustNo1/Darner): its
native renderer draws without a translation layer and runs better than this
project does.

## Credits

- **[VIctory](https://git.gtahub.st/github/Marvisak--VIctory)** by Marvisak and its
  contributors is the base of everything here. Licensed GPL-3.0-or-later; so
  is this fork.
- **[XCL](https://github.com/ivall/xcl)** by ivall and its contributors
  (GPL-2.0-only) was used as a reference for how the same title behaves under
  another layer. Fixes inspired by it were written anew in VIctory's code.
- **[Darner](https://git.gtahub.st/TrustNo1/Darner)** by TrustNo1 and its
  contributors (GPL-3.0) is the source of the mouse and keyboard support:
  the bindings, the 1:1 look hook and the map and menu hooks were ported
  from its v2026.12.04.01 release.

## Building

Requirements: Windows 10/11 x64, Rust (pinned in `rust-toolchain.toml`), a
C++17 compiler, and `dxc` (the one `DXC` names, else the newest of the Windows
Kits, else `dxc` on the path).

```powershell
cargo build --release -p larp
target\release\larp.exe run <game dir>\<the title's exe> --execute
```

## Packaging

The **Package** workflow (Actions tab, Run workflow) builds the zip a player
unpacks; the finished run has it as its artifact. A pushed tag `v*` also puts it
on a draft release. On a PC with Visual Studio's C++ tools, the same zip is made
in `target\package` by:

```powershell
dist\fetch-redist.ps1
dist\pack.ps1 -Zip -NoInstall
```

Unpack it and follow its `README.txt`: `configure.cmd` once, then `series-x.cmd`
or `series-s.cmd`. It holds no game files.

## License

GPL-3.0-or-later. See [LICENSE](LICENSE).
