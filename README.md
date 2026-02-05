# OpenWork CN Builder

OpenWork CN Builder 是一个桌面工具，用于自动获取 OpenWork 英文/中文最新发布版，完成汉化同步并一键打包。

## 功能简介

- 自动拉取英文仓库与中文仓库最新 release
- 汉化同步（覆盖同路径 + 补齐新增文件）
- 自动安装依赖并打包（macOS/Windows）
- 输出产物到桌面目录，并显示构建日志

## 使用方法

### 运行开发模式

```bash
pnpm install
pnpm tauri dev
```

### 打包桌面应用

```bash
pnpm tauri build --bundles app
```

## 应用内流程

1. 点击“开始汉化并打包”
2. 等待自动完成：检查版本 → 汉化同步 → 安装依赖 → 构建打包
3. 产物输出目录：`~/Desktop/OpenWork_Builds/<version>`

## 版本与发布

- 使用语义化版本（例如 `v0.1.0`、`v0.1.1`）
- 每次发布包含：功能更新说明、已知问题与兼容性提示
- Release 页面默认提供源码下载，可按需附加打包产物

## 注意事项

- 默认不签名，macOS/Windows 可能出现安全提示，可在系统提示中允许打开
- 汉化同步会保留英文仓库版本号，避免触发升级弹窗
