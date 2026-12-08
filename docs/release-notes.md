Rebased Localize 使用 Rust + Rune 完整重构，界面采用官方 rune-kit 组件。

- Windows、macOS、Linux 原生桌面应用，替代旧 SwiftUI/Xcode 工程。
- 自动扫描 JetBrains IDE 和 Toolbox，支持手动添加自定义安装目录。
- 读取 Rebased 平台构建号，检查语言包声明的兼容范围。
- 新增「忽略构建版本限制」开关：将最低构建设为 0，移除最高及严格上限，生成带 `any-build` 名称的通用包。
- 导出只修改暂存副本，逐文件验证 ZIP/JAR，并提供 SHA-256。
- 接入 Rune 官方 CLI、截图、元素树及脚本交互调试工具。

下载对应系统的 ZIP，解压后运行应用。macOS 产物仅作 ad-hoc 签名，未公证；Linux 运行依赖及使用方法见 ZIP 内 README。

在 Rebased 的 Settings → Plugins → Install Plugin from Disk 中安装导出的语言包并重启。通用包绕过构建范围检查，实际插件依赖及运行兼容性仍由目标 IDE 验证。
