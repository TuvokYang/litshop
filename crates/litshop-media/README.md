# Lit Media：内部原生视频/音频播放

此 crate 通过 `libloading` 调用维护中的本机 libmpv C ABI 2.x（client/render API），实际加载用户选定的本地媒体附件，提供播放/暂停、精确跳转、音量、内嵌音轨及字幕轨选择、时间锚点及 CPU 软件 RGBA 视频缓冲供 GPUI 使用。不启动外部播放器进程，不调用 shell；构建 Rust crate 时不需要本机 mpv SDK 导入库。

## 安装运行时

**Windows x64**：从 [mpv 官方 v0.42.0 发布](https://github.com/mpv-player/mpv/releases/tag/v0.42.0) 下载 [Windows x64 LGPL libmpv](https://github.com/mpv-player/mpv/releases/download/v0.42.0/libmpv-v0.42.0-x86_64-w64-mingw32-lgpl.zip)（包含 libmpv-2.dll、LICENSE.LGPL 和公开 ABI 头文件）。该资产本次直接下载实测 SHA-256：

`8e5f77430efc53ef175804ba6618527e3af0448a0dcabf04d3cc72659d1a6fce`

头文件已核验 API 2.6，与测试过的 Linux 2.5 软件渲染参数兼容。上述为下载实测校验值，不是发布方签名验证。Windows 原生 DLL 未在 Linux 上运行。显式安装示例：

```powershell
$url = 'https://github.com/mpv-player/mpv/releases/download/v0.42.0/libmpv-v0.42.0-x86_64-w64-mingw32-lgpl.zip'
Invoke-WebRequest $url -OutFile .\libmpv-win-x64.zip
$sha=(Get-FileHash .\libmpv-win-x64.zip -Algorithm SHA256).Hash.ToLower()
if ($sha -ne '8e5f77430efc53ef175804ba6618527e3af0448a0dcabf04d3cc72659d1a6fce') { throw 'libmpv archive hash mismatch' }
Expand-Archive .\libmpv-win-x64.zip -DestinationPath .\mpv-runtime
$env:LIT_MPV_PATH=(Resolve-Path .\mpv-runtime\libmpv-2.dll).Path
```

也可使用其他有维护的 ABI 2.x + SW renderer 版本，部署前应实际验证。Windows 优先绝对路径或执行文件相邻 DLL，动态加载限制为 DLL 同目录和系统默认安全搜索目录。软件渲染不要求 ANGLE/OpenGL 绑定，但高分辨率 CPU 性能有限。

Linux（例如 Debian 13）安装发行版 `libmpv2`、音频设备依赖；本次实测 Debian 13 的 `libmpv2 0.40.0-3+deb13u1`，客户端 ABI 2.5。发行版包管理会同时安装相关依赖。也可指定可信 `libmpv.so.2` 绝对路径。开发环境测试直接使用 [Debian 固定包](https://deb.debian.org/debian/pool/main/m/mpv/libmpv2_0.40.0-3+deb13u1_amd64.deb)，实测 SHA-256：
`62e6dca41f7b28a6d5e28ce9e15ebb7c27dae0f0b194df4715816ab0720e49a4`。

- 原生媒体库由用户显式安装。此源码包不包含、不会自动下载或静默执行 mpv DLL/可执行程序。
- 如将 libmpv、FFmpeg 等原生库重新分发，需遵守其实际许可证/相应源码要求；官方示例 Windows LGPL 包不等于本项目已完成第三方授权审计。
- API 官方参考：[client.h](https://github.com/mpv-player/mpv/blob/v0.40.0/include/mpv/client.h)、[render.h](https://github.com/mpv-player/mpv/blob/v0.40.0/include/mpv/render.h)。

## 行为与限制

- `MediaPlayer::open(local_path, runtime_path, MediaOptions::default())` 从暂停模式开始，有声轨的源媒体可输出到系统音频设备。用户控制何时播放；测试只用无音轨的自制视觉样例。
- `poll` 查询时长、进度、暂停状态、音量、尺寸、音轨/字幕信息；`play`、`pause`、`seek`、`set_volume` 控制播放，`tracks`、`select_audio`、`select_subtitle` 选择内嵌轨，`time_anchor` 返回毫秒时间与当前字幕。时间锚点为近似播放器进度，不是视频帧精确 PTS。
- `render_frame` 在软件渲染器获取规范 RGBA（8-bit，alpha=255），最大像素预算 4K，按 SDK 要求地址/行距 64 字节对齐。播放器不跨线程共享，复用 owner 线程并在 UI 更新时传送帧。软件渲染不是硬件加速方案。
- 输入仅限已存在的本地普通文件、受支持容器后缀且文件头相符：MP4/MOV/M4A、Matroska/WebM、WAV、MP3、FLAC、OGG/Opus、AAC、AVI、AIFF、MPEG/TS。不同运行库具体编码器支持可能有差异。
- 禁用配置、用户脚本、外部资源引用、自动加载外部字幕/音轨、yt-dlp、危险播放列表、保存播放位置；指定容器解析器及 FFmpeg file 协议白名单。URL/播放列表/Windows UNC 网络路径不进入本地接口。此策略**不是 OS 沙箱**；恶意或异常媒体仍应在未来隔离进程内解析，当前仅处理可信用户文件。
- 保留原文件，不覆盖媒体或自动修改文献。内置字幕只读显示，不写字幕或媒体文件；独立文献时间批注由 Rust 核心持久化。

## 测试

```sh
cargo test -p litshop-media
# Linux 安装正常发行版 libmpv2 后：
LIT_MPV_PATH=/usr/lib/x86_64-linux-gnu/libmpv.so.2 cargo test -p litshop-media --test native -- --ignored --nocapture
```

真实 Linux libmpv 0.40.0 测试：使用 FFmpeg 生成无音轨的 3 秒动态测试图案及自制简单字幕，实际播放、暂停、跳转、不同帧的 RGBA、音量属性、内嵌字幕轨选择、时间锚点、源文件逐字节不改及文件类型/尺寸保护均通过。未生成音频；系统音频设备输出在此测试未实测。Windows MSVC 目标静态代码检查通过，Windows 原生播放未实机测试。
