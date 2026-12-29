# Windows 本地编译与验收（开发阶段，尚未 V1 发布）

## 建议 Windows x64 MSVC 环境

- 安装 stable Rust（`rustup`，目标 `x86_64-pc-windows-msvc`）和 Visual Studio Build Tools 的 C++ 桌面构建工具、Windows 10/11 SDK（常规链接工具）。不需要 PowerShell 脚本或调整系统执行策略。
- 正常在 x64 Native Tools Command Prompt 或已安装 MSVC/SDK 的终端，从源码根目录执行：

```bat
cargo build --locked -p litshop -p litshop-gui --release
```

输出：`target\release\litshop.exe`（CLI）和 `target\release\litshop-gui.exe`（GUI）。去掉 `--release` 即调试构建，输出位于 `target\debug\`。此默认路径适用于未配置其他 target-dir/target 的原生 Cargo；自定义 `CARGO_TARGET_DIR` 或 `--target` 时，请使用对应实际输出目录。

可选 CMD 入口（不依赖 Python 或 PowerShell）：

```bat
scripts\build-windows.cmd
scripts\build-windows.cmd --debug
scripts\build-windows.cmd --cli-only
```

CMD 显式使用 `x86_64-pc-windows-msvc` 和工作区 `target`，因此输出位于 `target\x86_64-pc-windows-msvc\release\` 或 `debug\`。编译后使用 Rust 检查器验证两个 x64 PE 子系统（CLI=3，GUI=2）。旧 `build-windows.ps1` 仅是可选兼容包装，普通编译不需要运行它。

### 原生 SDK 与运行库

- GPUI 原生 Windows release 使用系统自带的 `D3DCompiler_47.dll`，通过系统目录绝对路径与 `LOAD_LIBRARY_SEARCH_SYSTEM32` 加载，在构建时将 8 组 × 2 阶段（`vs_4_1` / `ps_4_1`）HLSL 按 O3 编译为实际 DXBC 并嵌入程序。不需要 `fxc.exe`、PATH、`GPUI_FXC_PATH`、PowerShell 或额外编译器下载。系统组件缺失或任一着色器编译失败时构建明确报错，不生成空/伪造字节码。
- Windows debug 仍使用现有的嵌入源码调试着色器。Linux 等非 Windows 环境交叉编译 Windows release 时，由于宿主不能调用 Windows 系统 DLL，目标程序在 Windows 首次使用每个着色器时进行同样的 O3 编译并按进程缓存。原生 Windows release 不采用该运行时路径。选择以实际 Cargo 目标的 debug-assertions 为准，而非构建脚本宿主的编译配置。
- 官方技术依据：[D3DCompile](https://learn.microsoft.com/windows/win32/api/d3dcompiler/nf-d3dcompiler-d3dcompile)、[优化标志](https://learn.microsoft.com/windows/win32/direct3dhlsl/d3dcompile-constants)、[系统 DLL 搜索](https://learn.microsoft.com/windows/win32/api/libloaderapi/nf-libloaderapi-loadlibraryexw)。原生 Windows 编译、启动和 16 个实际着色器的编译验证仍需要 Windows 10/11 实机；Linux 的 Windows PE 交叉链接不代表已运行。
- Windows x64 的 PDFium 和 libmpv 由 Cargo 构建阶段自动准备：固定 PDFium 8179 和 LGPL libmpv 0.42.0 的上游归档与成员 SHA-256 校验、版本化缓存、许可证、来源记录，运行库与 EXE 位于同一构建 profile 目录。没有单独的安装步骤，不在应用启动时下载动态库；若已有文件与固定版本不符，构建拒绝覆盖。FFmpeg 测试工具、Tesseract 与 OCR 语言包仍按需要单独配置。
- `LIT_NATIVE_RUNTIME_OFFLINE=1` 使用已经校验的缓存（Cargo 的 `--offline` 另行控制 Rust 依赖）。`LIT_NATIVE_RUNTIME_CACHE` 可指定绝对缓存目录；默认缓存位于 profile 的父级 `.litshop-native-cache`，同一 target 的调试和 release 共用缓存。所需缓存归档名称：`pdfium-win-x64-8179.tgz`、`libmpv-v0.42.0-x86_64-w64-mingw32-lgpl.zip`。不得从来历不明的 DLL 网站获取文件。
- `LIT_NATIVE_RUNTIME_SKIP=1` 只适用于不需要原生运行库的开发检查/交叉检查，不能据此声称完整原生功能通过或作为发布包。明确使用 `LIT_PDFIUM_PATH`、`LIT_MPV_PATH` 可选择自己信任的本机运行库（运行应用时仍须保留环境变量）；不会把自定义 DLL 复制到输出或冒充已验证可再分发的运行库。
- 正常构建保留 digest 绑定的 `pdfium-notices-<sha256>/`、`mpv-notices-<sha256>/` 目录和对应 `*-runtime-reference.txt`。发布者仍须完成源代码/许可证义务与实际桌面验收，详见 [交付验收门槛](WINDOWS_DELIVERY_GATE.md)。本地 PE 子系统检查不能替代完整的 `verify-windows-manifest.py` 与实际运行证明。Windows 正式 QA 可用 `python scripts/verify-windows-runtime.py target/release` 独立检查构建产物和全部通知、副本引用的确切哈希（普通 Cargo 编译不需要 Python）。
- 可选 `scripts/test-windows.ps1` 仅用于原生验证环境（它不是编译的必需步骤），`-RequireNative` 要求全部原生依赖实际运行；跳过不算通过。实际安装、GPU/DirectX、DPI、多屏、输入法、读写及交互仍须在 Windows 机器上逐项验收。


## 已实际完成的 Linux→Windows 交叉链接证据

采用从 Debian 软件源认证快照提取的 MinGW-w64 GCC 14-posix/MinGW-w64 dev Windows headers/import libraries，并安装 Rust stable 1.101.0 `x86_64-pc-windows-gnu` target。先编译链接实际 `windows.h` C 程序，再执行真正的全部 CLI native dependency build：

```bash
rustup target add x86_64-pc-windows-gnu
export CARGO_TARGET_X86_64_PC_WINDOWS_GNU_LINKER=x86_64-w64-mingw32-gcc
export CC_x86_64_pc_windows_gnu=x86_64-w64-mingw32-gcc
export AR_x86_64_pc_windows_gnu=x86_64-w64-mingw32-ar
LIT_NATIVE_RUNTIME_SKIP=1 cargo build --locked --offline -p litshop --target x86_64-pc-windows-gnu
```

若 Debian 使用 `x86_64-w64-mingw32-gcc-posix`，上面两个 gcc 变量设成该实际可执行文件名即可。实际使用真正的 bundled SQLite C build 和 TLS/Crypto C 依赖，未用空 stub/跳过本机链接；产物 `litshop.exe` 经 `file`、`objdump -p` 查验为 x86-64 PE32+ console executable，导入系统 DLL，SHA-256 `f887b6fe5def8ffa40ce81e10a4b4b306fe10066a736357287b9ca8170c98a33`（本次 debug build，含调试信息，非可发布发行包）。原始构建日志 `（external validation archive）`。它证明 Windows GNU CLI 已成功真实交叉编译链接，不证明 Windows 实机执行或 Windows MSVC/GPUI release 安装成功。此开发检查未提供该中间二进制作为 V1 产品。

本轮 `cargo check --locked --offline -p litshop-gui --tests --target x86_64-pc-windows-gnu -j 2` 实际检查通过，耗时 11m39s，日志 `（external validation archive）`。这是 Windows 目标完整 GUI Rust 与测试目标的编译检查，不等于 GUI 链接、真实桌面运行或 Native Windows SDK 验收。

Wave5 最新源码 Windows GNU x64 CLI 真实交叉构建/链接通过（9m19s，禁用调试信息，未优化 dev，真正 MinGW GCC14-posix Windows C 依赖）。`file` 为 PE32+ x86-64 console，9 sections，约116 MiB，SHA256 `6f11f6ad44fc232756e0c77b60363a75403150d9d3e0f2b10ec70188d0663b17`，实际导入系统 DLL（`objdump -p`），日志 `（external validation archive）`。未在 Windows 执行、非 MSVC release。Wave5 新版 GUI Windows GNU x64 完整目标和测试图 `cargo check --locked --offline -p litshop-gui --tests --target x86_64-pc-windows-gnu -j 2` 实际通过（12m49s，exit0），日志 `（external validation archive）`。未链接 Windows GUI、未在 Windows 执行，不是 MSVC 验收。

Wave7 当前 Core（包括 V2/V3 本地缓存兼容、可选 exact negative 搜索、Windows reparse point 拒绝）在真实 MinGW-w64 GCC14-posix + Rust `x86_64-pc-windows-gnu` 目标下执行 `cargo check --locked --offline -p litshop-core --target x86_64-pc-windows-gnu -j2`，exit0，2m10s，使用真实 bundled SQLite C 编译。日志 `（external validation archive）`。仅 Core 目标编译检查，不是当前全 CLI 或 GPUI 链接、MSVC Windows 运行、GUI DPI/IME/SDK 或 Windows 真实故障测试。Windows 真实强文件身份未验收之前校验缓存始终实际哈希，避免把仅可修改时间/大小当证明。
Wave7 current full native CLI actual `cargo build --locked --offline -p litshop --target x86_64-pc-windows-gnu -j4`, dev debug information disabled/incremental disabled, **exit0 in 4m31s** using actual MinGW GCC14-posix and genuine native dependencies, target warm from current Core check. PE32+ Windows x64 console, 9 sections, 128 MiB, SHA256 `2f316a1c95c34ea43e6623dff120b74614b5aef6616311e039553a3166048a56`; actual objdump import table includes ADVAPI32, bcrypt, KERNEL32, msvcrt, USERENV, WS2_32. Evidence `（external validation archive）` and `windows-gnu-cli-pe-verification.txt`. No execution on real Windows and not MSVC release. Current GPUI Windows-target full source/test typecheck separately started (bounded time); cannot substitute for actual Windows native link/runtime/installer acceptance.
Wave7 current full Windows GNU GPUI source/test target check attempted after successful current CLI link on the same target, timebox 275s exit124, reached actual `gpui v0.2.2` dependency compilation, not a completed typecheck or link. No reported code failure before timebox. Warm generated target retained for next continuation. Raw `（external validation archive）`.
