# Windows 本地编译与验收（开发阶段，尚未 V1 发布）

## 建议 Windows x64 MSVC 环境

- 安装 stable Rust（`rustup`，目标 `x86_64-pc-windows-msvc`）与 Visual Studio Build Tools 的 C++ 桌面构建工具、相应 Windows SDK。不要用 debug 检查替代正式 release 编译或实际桌面验收。
- 在解压后的项目目录，用 Developer PowerShell `powershell -File scripts/build-windows.ps1 -Debug` 构建调试 CLI + GPUI，或不加 `-Debug` 构建 release。`-CliOnly` 只构建命令行工具，不代表完整软件。
- 原生 PDFium 和 libmpv 按 `scripts/install-pdfium-windows.ps1`、`scripts/install-mpv-windows.ps1` 安装已记录 SHA-256 的指定上游 Windows 动态库，使用对应环境路径或脚本选项。仅根据实际需要安装 Tesseract 和语言包，配置可信本机路径。测试运行 `scripts/test-windows.ps1`，完整原生运行验证请明确 `-RequireNative` 并满足全部运行时依赖；跳过不算通过。不要从陌生 DLL 网站下载运行库，也不要在未审查环境中启用不受限插件。
- GUI release 的 GPUI Windows shader build 需要 Windows SDK `fxc.exe`；脚本尝试定位它，也可明确指定 `GPUI_FXC_PATH`。实际安装打包、GPU/DirectX、DPI、多屏、输入法、读写及悬停和触屏交互仍须在 Windows 机器上逐项验证。

## 已实际完成的 Linux→Windows 交叉链接证据

采用从 Debian 软件源认证快照提取的 MinGW-w64 GCC 14-posix/MinGW-w64 dev Windows headers/import libraries，并安装 Rust stable 1.101.0 `x86_64-pc-windows-gnu` target。先编译链接实际 `windows.h` C 程序，再执行真正的全部 CLI native dependency build：

```bash
rustup target add x86_64-pc-windows-gnu
export CARGO_TARGET_X86_64_PC_WINDOWS_GNU_LINKER=x86_64-w64-mingw32-gcc
export CC_x86_64_pc_windows_gnu=x86_64-w64-mingw32-gcc
export AR_x86_64_pc_windows_gnu=x86_64-w64-mingw32-ar
cargo build --locked --offline -p litshop --target x86_64-pc-windows-gnu
```

若 Debian 使用 `x86_64-w64-mingw32-gcc-posix`，上面两个 gcc 变量设成该实际可执行文件名即可。实际使用真正的 bundled SQLite C build 和 TLS/Crypto C 依赖，未用空 stub/跳过本机链接；产物 `litshop.exe` 经 `file`、`objdump -p` 查验为 x86-64 PE32+ console executable，导入系统 DLL，SHA-256 `f887b6fe5def8ffa40ce81e10a4b4b306fe10066a736357287b9ca8170c98a33`（本次 debug build，含调试信息，非可发布发行包）。原始构建日志 `（external validation archive）`。它证明 Windows GNU CLI 已成功真实交叉编译链接，不证明 Windows 实机执行或 Windows MSVC/GPUI release 安装成功。此开发检查未提供该中间二进制作为 V1 产品。

本轮 `cargo check --locked --offline -p litshop-gui --tests --target x86_64-pc-windows-gnu -j 2` 实际检查通过，耗时 11m39s，日志 `（external validation archive）`。这是 Windows 目标完整 GUI Rust 与测试目标的编译检查，不等于 GUI 链接、真实桌面运行或 Native Windows SDK 验收。

Wave5 最新源码 Windows GNU x64 CLI 真实交叉构建/链接通过（9m19s，禁用调试信息，未优化 dev，真正 MinGW GCC14-posix Windows C 依赖）。`file` 为 PE32+ x86-64 console，9 sections，约116 MiB，SHA256 `6f11f6ad44fc232756e0c77b60363a75403150d9d3e0f2b10ec70188d0663b17`，实际导入系统 DLL（`objdump -p`），日志 `（external validation archive）`。未在 Windows 执行、非 MSVC release。Wave5 新版 GUI Windows GNU x64 完整目标和测试图 `cargo check --locked --offline -p litshop-gui --tests --target x86_64-pc-windows-gnu -j 2` 实际通过（12m49s，exit0），日志 `（external validation archive）`。未链接 Windows GUI、未在 Windows 执行，不是 MSVC 验收。

Wave7 当前 Core（包括 V2/V3 本地缓存兼容、可选 exact negative 搜索、Windows reparse point 拒绝）在真实 MinGW-w64 GCC14-posix + Rust `x86_64-pc-windows-gnu` 目标下执行 `cargo check --locked --offline -p litshop-core --target x86_64-pc-windows-gnu -j2`，exit0，2m10s，使用真实 bundled SQLite C 编译。日志 `（external validation archive）`。仅 Core 目标编译检查，不是当前全 CLI 或 GPUI 链接、MSVC Windows 运行、GUI DPI/IME/SDK 或 Windows 真实故障测试。Windows 真实强文件身份未验收之前校验缓存始终实际哈希，避免把仅可修改时间/大小当证明。
Wave7 current full native CLI actual `cargo build --locked --offline -p litshop --target x86_64-pc-windows-gnu -j4`, dev debug information disabled/incremental disabled, **exit0 in 4m31s** using actual MinGW GCC14-posix and genuine native dependencies, target warm from current Core check. PE32+ Windows x64 console, 9 sections, 128 MiB, SHA256 `2f316a1c95c34ea43e6623dff120b74614b5aef6616311e039553a3166048a56`; actual objdump import table includes ADVAPI32, bcrypt, KERNEL32, msvcrt, USERENV, WS2_32. Evidence `（external validation archive）` and `windows-gnu-cli-pe-verification.txt`. No execution on real Windows and not MSVC release. Current GPUI Windows-target full source/test typecheck separately started (bounded time); cannot substitute for actual Windows native link/runtime/installer acceptance.
Wave7 current full Windows GNU GPUI source/test target check attempted after successful current CLI link on the same target, timebox 275s exit124, reached actual `gpui v0.2.2` dependency compilation, not a completed typecheck or link. No reported code failure before timebox. Warm generated target retained for next continuation. Raw `（external validation archive）`.
