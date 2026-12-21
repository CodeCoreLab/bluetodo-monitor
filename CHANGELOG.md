# 变更日志 — BlueTodo Monitor（bluetodo）

本文件记录本项目的变更。

格式参考 [Keep a Changelog](https://keepachangelog.com/zh-CN/1.1.0/)，
版本号遵循 [语义化版本](https://semver.org/lang/zh-CN/)。

## [2.0.0] - 2026-12-02

### 新增

- **Tauri 2 + Rust 重写宿主**：替换 v1 的 WinForms + WebView2，产物 4.1 MB 单文件，无需安装运行时
- **双 crate 架构**：`bluetodo-core` 承载全部规则（日期算术、周期滚动、schema 迁移、校验、原子写、附件路径安全），不依赖 Tauri / 窗口 / 显示服务器；`src-tauri` 只留平台胶水
- **JSON 信封 IPC 协议**：`{id, ok, data|code|message, retryable}` 取代 v1 的 31 条字符串前缀协议，前端按稳定错误码判定是否重试
- **`btimg://` 自定义协议**：附件经名称白名单服务给 webview，取代 v1 的 `file://`
- **无头自检 `--selftest`**：对已发货的二进制跑 35 项检查（存储、附件全链路、窗口几何、schema 门控、损坏主文件从备份恢复），CI 每次发布前执行
- **零依赖 ESM 前端**：无打包器、无运行时依赖，浏览器直解模块图；`build-web.mjs` 只做复制与字典内联，线上产物可逐行阅读
- **规范化窗口几何**：`window.ini` 存逻辑像素并在恢复时 clamp，修复 v1 显示器变更后窗口跑到屏幕外

### 变更

- **边缘缩放改由平台实现**：`start_resize_dragging` / `start_dragging` 取代 131 行 P/Invoke 与手写 `WM_NCHITTEST` 命中测试，自动尊重 DPI、贴靠布局与多显示器边界
- **归档撤销按批次时间戳定位**：一次「清除已完成」产生一个批次戳，撤销只还原该批次
- **前端日期层与 Rust 语义逐条对齐**：civil date 采用 Howard Hinnant 算法，两侧各实现一份并保持周期键（daily `YYYY-MM-DD`、weekly 取周一、monthly `YYYY-MM`）一致

### 修复

- **属性注入**：v1 只校验 `typeof id === "string"` 就把 id 插进 `data-*` 属性，构造的备份文件可伪造 DOM 属性。现 id 限制为 `[A-Za-z0-9_-]{1,40}`，不合规即重新生成；前端改用 `el()` + `textContent` 建节点，注入路径在结构上不存在
- **`save` 会接受任意 JSON 对象**：`State` 全部字段带 `#[serde(default)]`，`{"nope":true}` 能被反序列化成空文档，一次客户端 bug 即可清空用户数据。现前置 `is_document_shaped` 校验，非文档形状直接拒绝
- **不可重试错误被标成可重试**：准备数据目录失败原先报 `E_IO`（前端不会重试），现映射为 `E_STORE_WRITE`，符合「目录暂不可写」的语义
- **归档撤销按钮无效**：`lastArchiveStamp` 从未赋值，撤销无匹配目标，点击无任何效果

### 安全

- 附件文件名走白名单（禁 `..`、`/`、`\`，限长度），导入与serving 两侧都校验
- 文档 schema 版本前向门控：遇到更高版本直接拒绝，不猜测字段语义
- 归档保留上限 2000 条，避免文档无限增长

