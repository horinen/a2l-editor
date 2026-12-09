# AGENTS.md - A2L Editor 项目指南

## 项目概述

A2L Editor 是一个从 ELF/DWARF 调试信息生成 A2L 文件的桌面工具。
- 后端: Rust (Tauri 2.x + 核心库)
- 前端: Svelte 5 + TypeScript + Tailwind CSS + SvelteKit (adapter-static)
- 评论语言: 中文

## 构建命令

```bash
# Rust 核心库 + CLI
cargo build                        # 开发构建
cargo test                         # 运行所有测试
cargo test test_name               # 运行单个测试（匹配函数名子串）
cargo run --bin a2l-cli -- --help  # CLI 工具

# Tauri 应用（从仓库根目录运行）
npm install                        # 安装前端依赖
npm run tauri dev                  # 开发模式（热重载，端口 5173）
npm run tauri build                # 生产构建

# 仅前端
npm run dev                        # 前端开发服务器
npm run build                      # 前端生产构建
```

### 提交前验证

```bash
cargo build && cargo test                                  # Rust 核心库 + CLI 的编译和测试
cargo build -p a2l-editor-tauri --no-default-features      # 桌面程序入口能编译（根目录的 cargo build 不会编它）
cd src-ui && npm run check                                 # Svelte 类型检查（svelte-check）
```

提交前钩子 `.githooks/pre-commit` 会拦下本机路径、邮箱、密钥和样件里的真实标识符。每个克隆要先启用一次：

```bash
git config core.hooksPath .githooks
```

### Linux 系统依赖

```bash
sudo apt-get install libgtk-3-dev libwebkit2gtk-4.1-dev libayatana-appindicator3-dev librsvg2-dev
```

## 架构

三个 Cargo target 共享一个核心库：

```
src/lib/mod.rs          → a2l_editor crate (lib)
src/bin/a2l_cli.rs      → a2l-cli binary (CLI 工具)
src-tauri/src/main.rs   → a2l-editor-tauri binary (Tauri 桌面应用)
```

`src-tauri` 依赖根 `a2l_editor` crate（`Cargo.toml` 中 `a2l-editor = { path = ".." }`）。

### 前端结构

- `src-ui/` 是一个 SvelteKit 项目，使用 `adapter-static` 输出到 `src-ui/build/`
- `src-ui/src/lib/` — 共享库：types.ts, commands.ts, stores.ts, themes.ts
- `src-ui/src/lib/components/` — 所有 Svelte 组件
- `src-ui/src/routes/+page.svelte` — 唯一页面入口
- 前端通过 `withGlobalTauri: true` 暴露 Tauri API，组件中直接使用 `$lib/` 导入

### IPC 边界

Tauri 命令定义在 `src-tauri/src/commands.rs`，前端调用在 `src-ui/src/lib/commands.ts`。
命名映射：Rust `snake_case` → TypeScript `camelCase`（如 `load_elf` → `loadElf`）。

### 状态管理

`AppState` 在 `commands.rs` 中定义，通过 `Mutex<AppState>` 管理。不持久化，每次启动重置。
前端使用 Svelte stores（`src-ui/src/lib/stores.ts`）。

## 关键约定

### Rust
- 错误处理：核心库用 `anyhow::Result` + `.context()`；Tauri 命令返回 `Result<T, String>` + `.map_err(|e| e.to_string())?`
- Builder 模式：用 `with_*` 方法链式调用（见 `types.rs` 中 `StructMember`）
- 非 MSVC 目标使用 jemalloc 全局分配器（`src/lib/mod.rs`）
- Release profile: LTO + codegen-units=1 + strip + panic=abort

### TypeScript / Svelte
- 使用 Svelte 5 runes：`$state()`, `$derived()`, `$effect()`
- Store 用 `writable`/`derived`，组件中 `$storeName` 自动订阅
- 导入顺序：Svelte 内置 → 外部库 → `$lib/` 内部模块
- 组件文件命名：`PascalCase.svelte`
- 代码注释使用中文

## 易错点

- **前端类型检查** 必须在 `src-ui/` 目录下运行 `npm run check`，不在根目录
- **Tauri 命令** 在根 `package.json` 中通过 `npm run tauri dev` / `npm run tauri build` 调用，不是 `npm run tauri:dev`
- **工作区结构**：根 `package.json` 使用 npm workspaces，`src-ui` 是子包。根目录脚本会代理到 workspace，如 `npm run build` → `npm run build --workspace=src-ui`
- **测试** 全部是 Rust 单元测试（`#[cfg(test)]` 模块），前端无测试框架
- **CLI binary name** 是 `a2l-cli`，不是 `a2l_editor`。运行方式：`cargo run --bin a2l-cli`
- **`src-tauri/src/main.rs`** 是 Tauri 应用入口的实体文件，不要改成符号链接：Windows 上 `core.symlinks=false` 时检出后会变成只含路径的纯文本，编译报 `expected item`
- **线性系数设置**的前端在 `src-ui/src/lib/conversionRules.ts`（规则列表、校验、批量动作）和 `A2lEditor.svelte`，只支持 LINEAR。不支持的 COMPU_METHOD 类型（FORM / RAT_FUNC 等）由解析器记到变量的 `compu_type`，前端据此只读保护，不要当成 LINEAR
- **批量改变量**走 `A2lGenerator::modify_variables` 一次扫描；逐个调用 `modify_variable` 在大文件上极慢（56MB 文件 300 个变量约 186 秒）
- **字节序**是按变量的属性（变量块里的 `BYTE_ORDER`，写入只用旧拼写 `MSB_LAST` / `MSB_FIRST`），没有全局开关。ELF 的字节序在生成数据包时记进 meta（`ElfParser::read_endianness` 只读文件头）；没记这一项的旧数据包按不兼容处理（`DataPackage::probe_stale` 判为过期，引导重新生成），不给旧 schema 加回退。新写入的变量取 ELF 的字节序并显式写出。**手改只做用户字面上的那一项**：改字节序只动 `BYTE_ORDER` 这一行，不自动重算 `BIT_MASK` 或别的属性。前端的批量逻辑在 `src-ui/src/lib/byteOrder.ts`
- **`CompuMethodPanel.svelte`** 没有入口，是未启用的旧面板；转换规则的日常操作走 `A2lEditor.svelte`
- **A2L 列表是后端搜索的一窗结果**：搜索、排序在后端做，前端 `a2lVariables` 里只有排在前面的一窗（`A2L_LIST_WINDOW`，10000 条），不是文件里的全部变量。界面各处刷新列表统一走 `reloadA2lList()` / `runA2lSearch()`，按名字取变量详情（编辑区、批量设置、复制地址、Excel 导入）走 `ensureVariableDetails()`，都在 `src-ui/src/lib/a2lList.ts`。不要写 `searchA2lVariables('', 0, N)` 再当成全量用，v0.3.12 及之前就是这样把第 10001 个以后的变量弄丢的
- **A2L 列表的字典序**在核心库 `cmp_identifier`：`_` < `.` < 数字 < 字母（不分大小写），小写在前。这是 ICU 根排序对 ASCII 标识符的顺序，和界面原先 `localeCompare` 的结果一致；Rust 的字节序会把小写开头的名字整体排到最后，不能直接用 `str::cmp`
- **这是公开仓库，样件的真实标识符和本机路径不能入库**。样件（`temp/` 下的客户 ELF / A2L / map）里的变量名、类型名、成员名、函数名、源文件名、项目代号，都不要写进代码、注释、文档和单元测试，举例一律用编造的名字；带用户名的主目录绝对路径（home 目录、Users 目录下的那种）也不写。提交前钩子会拿样件现生成词表来比对暂存内容，报了通用词的误报就加进 `.githooks/identifier-allowlist.txt`，本机特有的词写在 `.git/info/sensitive-extra.txt`
- **e2e 测试资产不入库**：`.tauri-driver-test/` 整个目录被忽略，里面的用例带着样件的真实名字和本机路径。目录本身是一个独立的私有仓库（目前不挂远端），用例、执行器、样例准备脚本的改动都在那个仓库里提交
- `src-ui/vite.test.config.ts` 用于 tauri-driver 测试时 mock Tauri API，非日常开发使用

## Tauri 命令参考

所有命令定义在 `src-tauri/src/commands.rs`，当前命令列表：

| 命令 | 用途 |
|------|------|
| `load_elf` | 加载 ELF 文件 |
| `load_package` | 加载 .a2ldata 数据包 |
| `generate_package` | 从 ELF 生成数据包 |
| `load_a2l` | 加载 A2L 文件 |
| `search_elf_entries` | 搜索 ELF 条目 |
| `get_elf_count` | 获取 ELF 条目总数 |
| `search_a2l_variables` | 搜索 A2L 变量，返回从 `offset` 起最多 `limit` 条；传了 `sort`（排序键数组）时先排序，不传按文件顺序 |
| `search_a2l_count` | 当前搜索词匹配到的 A2L 变量数（空串为总数） |
| `get_a2l_variables` | 按名字批量取 A2L 变量详情，文件里没有的名字不返回 |
| `export_entries` | 导出条目到 A2L |
| `delete_variables` | 删除 A2L 变量 |
| `save_a2l_changes` | 保存 A2L 编辑（修改和删除各一次扫描处理一批） |
| `list_compu_methods` | 列出转换规则（读缓存，加载和保存后随变量一起刷新） |
| `get_compu_method` | 获取单条转换规则 |
| `save_compu_method_cmd` | 新建规则；修改已有线性规则时只原地替换 F/OFFSET/单位 |
| `delete_compu_method_cmd` | 删除转换规则 |
| `preview_compu_method_cmd` | 转换预览 |

## CI

- 触发：推送 `v*` tag
- 三个平台并行构建：Linux (AppImage), Windows (exe), macOS (dmg)
- 使用 Node 20 + stable Rust
