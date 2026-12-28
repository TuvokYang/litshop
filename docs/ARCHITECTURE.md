# 实施架构

- `litshop-core`：独立文献域、文件仓储、版本化原生清单、SQLite 查询投影、.lit 打包与恢复。
- `litshop-external`：只读显示副本、授权另存目录、稳定 PDF 差异资源捕获。
- `litshop-import`：读取 Zotero 一致性副本，映射条目、关系和附件，不修改旧数据库。
- `litshop-sync`：WebDAV、认证加密、默认 64 MiB 分片、可恢复上传和下载、锁和条件提交。
- `litshop-mcp`：内置环回 MCP 服务及本地 OAuth，明确授权与最小权限。
- `litshop-plugins`：ACP 客户端、引用数据导出、版本化插件契约。
- `litshop-gui`：GPUI 原生桌面工作台。
- `litshop`：统一 CLI，供诊断、初始化、导出、迁移和同步使用。
  
目标设计与本次实现须区分：原生文献目录不复用 Zotero schema，原件只读，批注及变化作为独立记录；全库索引可重建。本次 WebDAV 主路径是完整归档级同步，后续将引入同一文献的文件粒度不可变修订，以及跨文献库级事务日志。不要直接将 SQLite 或用户工作目录挂载 WebDAV。

## 依赖与构建兼容

固定 Cargo.lock；GUI 的 `gpui=0.2.2`、`gpui-component=0.5.1` 为公开第三方依赖。Linux 检查发现 GPUI 间接依赖 xattr 0.2.3 与当前 libc 的历史别名不兼容，因此仅对该依赖采用最小平台兼容补丁（Linux/Android ENOATTR → ENODATA），原许可及补丁说明附在 `crates/litshop-gui/vendor/xattr`。没有修改 Zotero 代码，也未将其用作链接依赖。
