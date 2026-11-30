# VICE · VI Command and Edit

Windows 本地模组项目工作台。当前里程碑只管理项目并只读浏览文件，不要求安装游戏，不读取游戏安装目录。

## 开发

使用 Rust MSVC 工具链、Visual Studio C++ 构建工具、Windows SDK 和 CMake。在仓库根目录运行：

```powershell
cargo run --locked -p vice-app
cargo test --locked --workspace
cargo fmt --all -- --check
```

`vice-app` 通过 GPUI-Kit 0.11 的 facade 使用 GPUI，负责原生窗口、焦点、命令和异步目录树；`vice-core` 不依赖 UI，可单独运行 `cargo test --locked -p vice-core`。

## 首次使用与验收

1. 首页选择“新建项目”（Ctrl+Shift+N）。选择父目录，输入**尚不存在**的目录名。VICE 创建目录及其 `vice.project.json`，不会接管现有目录。
2. 使用系统文件管理器向项目添加子目录和文本文件，回到工作区刷新，展开目录并选择文件。支持右键复制相对路径，不跟随链接。
3. 拖动资源浏览器分隔条；在设置中切换深浅主题、行距和默认父目录。关闭窗口再启动，从首页的最近项目继续。
4. 项目移动后，用“打开项目”（Ctrl+O）选择新位置的清单。项目 ID 不随位置变化。打开损坏的清单应报告错误，并保留原项目。

项目清单属于项目本身。本机偏好和最近项目分别位于 `%LOCALAPPDATA%\VICE\settings.json`、`history.json`。如果本机记录损坏，应用提示错误并保留原文件，不自动覆盖。移除或修复出错文件后重启可恢复写入。

当前没有文本编辑、游戏部署或插件执行能力。
