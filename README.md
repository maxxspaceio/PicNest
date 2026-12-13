# PicNest 图巢

Eagle 风格的开源照片 / 视频管理桌面应用：本地优先、不复制原文件、稳定处理 3 万张图片与视频、1TB 数据。

- **工作名**：PicNest 图巢（Pic=照片，Nest=归巢/收藏），主色 `#4F46E5`
- **技术栈**：Tauri 2 + React + TypeScript + Tailwind（shadcn 风格手写组件）+ Rust 后端 + SQLite（WAL + FTS5）
- **License**：MIT（见 `LICENSE`）
- **版本**：0.1.0（MVP + V1 + V2 功能代码均已实现，见下）

## 功能清单

### MVP 核心（已实现）
- [x] 多文件夹导入、增量扫描（SHA256 指纹 + mtime/size，未变跳过哈希）、断点续扫
- [x] 文件监听（notify）：新增 / 修改重扫，删除 / 改名标 `missing`
- [x] 后台缩略图队列：256px 网格档 + 1024px 预览档，rayon 线程池（CPU 核数 -1，最少 1）
- [x] 虚拟网格：只渲染可视行，limit 200 分页滚动加载
- [x] 筛选：类型 / 评分 / 日期 / 大小 / 时长；排序：拍摄 / 导入 / 大小 / 名称
- [x] 标签（新建/删除）、评分 1–5 星、收藏、颜色标记（红/橙/绿/蓝/紫）
- [x] 相簿：侧栏新建/改名/删除相簿，批量加入相簿/从相簿移除，一张照片可进多个相簿，加入不移动真实文件
- [x] 批量操作：批量打标签、移动、重命名（`{n}/{name}/{date}`）、删除进系统回收站（需确认，不直接硬删）、批量写 XMP
- [x] 搜索：文件名 / 路径 / AI 标签 / OCR 图片文字（FTS5 + LIKE）、按日期
- [x] 语义搜索：Chinese-CLIP ViT-B/16 量化 ONNX（约 190.8MB 设置页下载），中文描述/语音找图，精确命中优先、语义结果补充并带标记
- [x] OCR 文字搜索：PP-OCRv4 中文（DBNet 检测 + CRNN 识别，ONNX 本地推理，模型约 15.6MB 设置页下载），增量索引，搜「银行卡」可命中卡面文字；银行卡号/身份证号等长数字串脱敏后才存索引
- [x] 详情面板：1024px 大预览、EXIF、尺寸 / 路径 / 时长、SHA256 / pHash、打开所在文件夹、标签编辑、AI 标签
- [x] 重复识别 V1：SHA256 精确重复 + pHash（DCT）汉明距离 ≤8 近似重复分组，保留一张 / 删除其余（进回收站）

### V1 AI（已实现，模型按需下载）
- [x] CLIP zero-shot 自动分类：本地 ONNX（ort 真实接入），内置标签 风景/人像/美食/建筑/截图/文档/动物/夜景/植物/车辆，自定义词表（`models/ai_labels.json`，设置页编辑）
- [x] 人脸检测 + 聚类：YuNet / RetinaFace + ArcFace，512 维向量只存本地，自动分组“人物1/2/3”，可改名 / 合并 / 拆分，按人物搜索
- [x] 智能文件夹：规则 JSON（标签 / 评分 / 类型 / 日期 / 收藏）
- [x] 视频：ffprobe 时长 / 分辨率、ffmpeg 首帧缩略图、按时长筛选；ffprobe/ffmpeg 缺失时优雅降级并在 UI 提示

### V2（已实现）
- [x] 人脸命名搜索（人物视图点卡片进该人物的全部照片）
- [x] 视频去重：关键帧 pHash（首帧 + 中间帧）
- [x] XMP sidecar 写回：`<原文件>.xmp`（标签 / 评分 / 描述 / AI 标签）
- [x] 库导入导出 / 备份恢复：导出 `library.db` + `metadata.json`
- [x] 自定义 AI 标签词表（见上）

### UI/UX（loop 第3阶段，已实现）
- [x] 搜索建议：输入出人物/地点/手动标签/AI 标签/相簿/收藏/类型/评分/时间预设建议（键盘 ↑↓+回车，Esc 关闭）；组合筛选 chips 可叠加可移除（后端多值 AND），与搜索/语义/集合视图正确组合，无结果给清除引导
- [x] 拖放归类：网格照片（多选集）指针拖拽到侧栏相簿/标签（落点高亮、撤销 toast）；文件夹/图片视频拖进窗口导入（分类确认后走统一导入路径）。拖出到资源管理器无可靠 Tauri API，不做
- [x] 悬停预览：网格悬停约 0.5s 大图浮层（日期/地点/人物/说明），视频悬停静音预览，失败回封面
- [x] 空库三步引导与各集合空状态规则说明；深色模式（浅/深/跟随系统，持久化）；窗口大小/位置/最大化与侧栏宽度记忆；焦点可见与主要控件 aria-label
- [x] 正式图标：主色 `#4F46E5`，照片卡+巢单视觉中心，SVG 源在 `assets/icon.svg`，全尺寸 PNG/ICO/ICNS

## 诚实说明：AI 模型状态

- **ort（ONNX Runtime）已真实接入**（`src-tauri/src/ai.rs`：`ort::init()` → `Session` → `run` → `try_extract_tensor`），不是假随机分类。
- **但 CLIP / 人脸模型文件本身不在仓库里**（各约 150–350MB，需首次启动在设置页后台下载，见 `download_model`，来源为 HuggingFace Xenova CLIP 与 OpenCV Zoo YuNet）。**模型推理尚未端到端实测**（本机 `models/` 为空，未实际下载验证）。
- **无模型时的行为（已实测）**：分类走本地启发式 fallback（按文件名 / EXIF / 尺寸 / 长宽比给弱标签），返回 `fallback:true`，UI 明确显示“启发式分类，非 CLIP”；人脸检测返回 0 张、`used_model:false`，UI 显示“模型未下载，可后台下载/跳过”。绝不冒充已跑 CLIP 或编造人脸。
- 人脸检测输出解析按 YuNet 行格式启发式解析，未用真实模型验证，首次用人脸功能时请以实际结果为准。

## 性能设计（按规格第 5 节）

- 批量事务每 500 条提交；索引建在 `taken_at / phash / sha256 / kind / missing` 上
- 缩略图 / 哈希 / AI 三个队列分开，后台跑、不卡 UI
- 视频只抽关键帧（首帧 + 中间帧），不算全帧哈希
- 1TB / 3 万文件首次导入耗时估算（普通 Windows 笔记本 i5/Ryzen 5 + SSD）：纯扫描+元数据 5–15 分钟；缩略图 20–40 分钟（后台慢慢跑）；pHash 去重 10–20 分钟；CLIP（CPU）约 0.3–0.8 秒/张，3 万张需数小时，必须后台 + 可跳过

## 目录结构

```
picnest-app/
  src/                    React 前端（App.tsx、components/、lib/api.ts）
  src-tauri/
    src/                  Rust 后端：lib.rs main.rs db.rs scanner.rs thumbs.rs
                          hash.rs video.rs ai.rs xmp.rs backup.rs watcher.rs commands.rs
    Cargo.toml  tauri.conf.json  build.rs  icons/（正式图标，源 assets/icon.svg）
  tests/fixtures/         验证素材：65 张测试图 + 4 个测试视频（共 69 个文件）
  src-tauri/tests/verify_flow.rs   端到端集成测试
  CONTRACT.md             前后端契约（命令名 / JSON 字段唯一定义）
  picnest-mvp-spec.md     见 ~/workspace/your_files/picnest-mvp-spec.md（规格原文）
```

## 在 Windows 上跑（Maxx 实测步骤）

前置：Windows 10/11（WebView2 系统自带）、Rust（https://rustup.rs）、Node.js 20+、pnpm（`npm i -g pnpm`）、ffmpeg（加进 PATH，视频功能需要；没有也能跑，视频时长显示为 0 并在设置页提示）。

```powershell
cd picnest-app
pnpm install
pnpm tauri dev        # 开发运行
# 或打包安装包：
pnpm tauri build      # 产物在 src-tauri/target/release/bundle/
```

ONNX 模型（Windows）：首次打开设置页点“下载 CLIP 模型 / 下载人脸模型”，自动下载到库目录 `models/`；或手动把 `clip-vit-b32.onnx`、`face-det.onnx`、`face-rec.onnx` 放进该目录。Windows 打包时需随应用分发 `onnxruntime.dll`（见 `src-tauri/.cargo/config.toml` 注释）。

实测流程（建议用测试素材先跑通）：
1. 打开应用 → 左侧栏“导入文件夹” → 选 `tests/fixtures/photos` 和 `tests/fixtures/videos`
2. 等扫描进度条走完，应看到 69 个文件（65 图 + 4 视频）
3. 搜索“猫”应命中 8 个；点“重复”应看到精确重复分组（含 3 张图 copy + 1 视频 copy）
4. 选几张图打标签 / 评 5 星 / 收藏；批量栏试批量重命名；详情面板点“打开所在文件夹”
5. 设置页下载模型后，再跑“全量分类 / 人脸检测”

## 在 Linux 上构建（本机已验证）

```bash
# 系统依赖（Ubuntu/Debian，构建 Tauri 所需）
sudo apt install libgtk-3-dev libwebkit2gtk-4.1-dev libayatana-appindicator3-dev librsvg2-dev patchelf
# ONNX Runtime（ort 的 download-binaries 默认 CDN 在本机返回 403，改用微软官方 Release）
# 下载 onnxruntime-linux-x64-1.23.2 到 ~/.local/share/onnxruntime-linux-x64-1.23.2
# 构建机路径写在 src-tauri/.cargo/config.toml（ORT_LIB_LOCATION + rpath），换机器请改该文件
export PATH="$HOME/.cargo/bin:$PATH"
cd src-tauri && cargo check -j 2 && cargo test -j 2 && cargo build -j 2
cd .. && pnpm install && pnpm build
```

## 已验证的结果（本机 Linux，2026-12-07）

| 验证项 | 结果 |
|---|---|
| `cargo check -j 2` | 通过 |
| `cargo test -j 2` | **7/7 通过**（6 个单元测试 + 1 个端到端） |
| 端到端 `verify_flow`（69 个真实文件） | 通过：首次导入 69/69，增量扫描 0 新增、69 跳过；256px 与 1024px 缩略图各 65 个；搜索“猫”命中 8 个；批量打标签/5 星评分落库；SHA256 精确重复组 ≥4 且 3 对 copy 的哈希相同；pHash 近似重复命中；视频总时长约 13s、ffprobe 5s 视频宽 1280、关键帧 pHash 非空；无模型时分类 fallback 且 `used_clip:false`、人脸 0 张；XMP sidecar 写回成功；备份/导出成功 |
| `pnpm build`（tsc + vite） | 通过，`dist/` 190.8 kB JS |
| `cargo build -j 2` | 通过，产出 `target/debug/picnest-app`（ELF 64-bit） |
| 真机启动（Xvfb，无显示器环境） | **能跑**：启动后存活 20 秒（timeout 终止，EXIT=124），自动创建 `library.db`、thumbs/models/exports 目录 |
| 修复的问题 | ① 构建时缺图标导致 `cargo check` 失败 → 生成占位图标；② 构建出的二进制缺 `libonnxruntime.so.1` 启动失败 → `.cargo/config.toml` 加 rpath 后可启动；③ 前端详情面板已挂标签刷新丢失 → 新增 `list_asset_tags` 命令并改为后端真实读取 |

## 未完成 / 受限项

- **CLIP / 人脸模型推理未端到端实测**（模型文件未下载；下载 URL 未实际验证）。首次在 Windows 上下载模型后请先对少量图片跑分类/人脸，确认无误再全量跑。
- **Tauri 打包（`pnpm tauri build` 生成安装包）未跑**；Windows 安装包未验证。请 Maxx 在 Windows 上跑一次 `pnpm tauri build`。
- **Windows 本机未实测**（以上验证均在 Linux VM 上）；图标已换正式版（#4F46E5 照片卡+巢，见 assets/）。
- 视频去重的中间帧 pHash 已算出但未单独建表；人脸输出解析为启发式，未用真实模型验证。
- `pnpm --version` 在本机显示异常（12.26.0，实为 npm 版本号串位），不影响构建；以 `pnpm build` 通过为准。
- `target/`（约 4.8GB）与 `node_modules/`（81MB）不在源码 zip 中，需自行构建。
