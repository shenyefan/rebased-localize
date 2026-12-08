# Rebased Localize

使用 **Rust + Rune + 官方 rune-kit** 的原生桌面小工具，从本机 JetBrains IDE 的内置语言包生成可安装到 Rebased 的插件 ZIP。面向 Windows、macOS、Linux，不依赖 WebView、Java 或系统压缩命令。

## 使用

1. 启动后自动扫描 IDE；自定义位置可点击「添加 IDE…」选择安装目录或其父目录。
2. 选择语言及来源 IDE，默认优先中文；扫描中也可选择。
3. 自动检测 Rebased 平台构建号，也可填写如 `RB-262.10968.63`。留空时原样导出。
4. 选择输出目录，默认下载目录下的 `Rebased Localize`，点击「导出插件 ZIP」。
5. 超出声明范围时，确认后改写暂存副本的构建范围并移除严格上限。
6. 在 Rebased 的 Settings → Plugins → Install Plugin from Disk 中安装导出的 ZIP 并重启。

导出后可打开输出目录、复制 SHA-256。每次生成独立文件名；扫描及导出可取消，临时文件自动清理。构建范围匹配不能保证产品依赖及运行兼容性，最终由目标 IDE 检查。

开启「忽略构建版本限制」可生成通用包：保留规范要求的 `idea-version`，将 `since-build` 设为 `0`，移除 `until-build` 和 `strict-until-build`，忽略目标构建号，文件名带 `any-build`。只修改导出副本；这个选项绕过版本范围检查，不能保证不同平台构建间的 API 或插件依赖兼容。

## 构建与验证

需要 Rust stable。Windows 使用 MSVC 工具链及 Visual Studio C++ Build Tools。

```sh
cargo run --locked
cargo build --release --locked
cargo test --locked
cargo clippy --all-targets --locked -- -D warnings
```

Linux 运行需要 `libxkbcommon0`、`libwayland-client0`；X11 还需 `libxkbcommon-x11-0`，GPU 渲染需要 Vulkan 驱动。文件选择使用桌面 portal。macOS 打包最低版本为 14。

打包：Windows 运行 `./scripts/build.ps1`，macOS/Linux 运行 `bash scripts/build.sh`，需要 Python 3.11+。产物在 `build/`：Windows 可执行文件 ZIP、macOS `.app` ZIP、Linux 二进制与 `.desktop` ZIP，附 SHA-256。macOS 仅作 ad-hoc 签名，未公证。GitHub Actions 配置了三个系统的构建、测试和打包；其他系统仍需实际 runner 验证。

推送 `main` 或创建 PR 自动验证三平台构建。推送 `v*` 版本标签时，三个平台全部通过后自动创建 GitHub Release，上传所有系统的 ZIP 和 SHA-256。发布说明位于 `docs/release-notes.md`。

## Rune AI 调试工具

Rune 及全部上游补丁固定于提交 `86c9e3dfa3f930455ac4ecea2ae1ee7f7da1fe90`。官方源码和 CLI 存放于忽略的本地目录，不随应用打包。

```powershell
./scripts/setup-rune.ps1
./.tools/bin/rune.exe doctor
./.tools/bin/rune.exe check --pins-only
./.tools/bin/rune.exe dev
```

macOS/Linux 运行 `bash scripts/setup-rune.sh`，再使用 `.tools/bin/rune`。Windows 使用官方 watch-and-restart 开发循环，无需 Dioxus CLI。

Rune 的 AI 工具集成在 debug 应用中：真实渲染截图、元素/无障碍树、脚本输入。先创建 `artifacts/`：

```sh
cargo run -- --scene ready --snap artifacts/ready.png --settle
cargo run -- --scene confirm --tree artifacts/confirm.json --settle
cargo run -- --scene outside --script scripts/ui-smoke.json --snap artifacts/smoke.png --settle
```

`ready`、`outside`、`confirm`、`unrestricted`、`invalid`、`error` 是确定性演示状态，不扫描本机。真实启动在首帧后后台扫描。`cargo test` 包含 Rune 无窗口交互测试，核心测试可单独运行 `cargo test --no-default-features --test core`。

只读诊断真实安装：

```sh
cargo run --no-default-features --example scan
cargo run --no-default-features --example scan -- /custom/JetBrains
```

扫描覆盖系统、用户安装目录及 JetBrains Toolbox；macOS 补充 Spotlight。链接目录不会递归进入，自定义位置可手动添加。

## 代码结构

- `src/descriptor.rs`：XML 安全解析、构建号比较、SNAPSHOT、通配符和严格上限。
- `src/discovery.rs`：跨平台 IDE 发现、增量扫描、目标构建读取。
- `src/archive.rs`：ZIP/JAR 结构检查、CRC/SHA-256、路径检查及描述符替换。
- `src/export.rs`：源/副本清单比对、暂存改写、逐文件校验及排他发布。
- `src/ui.rs`：Rune 应用及官方 rune-kit 组件，后台任务通过 AppHandle 更新。
