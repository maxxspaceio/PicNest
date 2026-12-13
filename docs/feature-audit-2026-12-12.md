# PicNest 全功能审计报告（最终版，2026-12-13 定稿）

触发：Maxx Windows 实测反馈两个 bug（导入 ACL、CLIP 下载断连），要求把现有所有功能点
测试一遍、有问题依次修复；随后 /loop 要求全部功能测试 OK 后才交付验证。
方法：后端 cargo test（临时库+真实小文件）+ 集成 verify_flow（65 图+4 视频真实 fixtures）
+ 真实模型 ignored 测试（本地模型+样本）+ 前端 vitest/tsc/vite build + 前后端契约静态核对
+ 30k 合成基准 + GUI 冒烟截图。真实 Windows 手感等外部项单列文末，不冒充已验证。

## 最终回归结果（2026-12-13 本机复跑）

| 项 | 命令/方法 | 结果 |
|---|---|---|
| 后端单元 | `cargo test --lib`（stub 库变量） | **77 passed / 0 failed / 6 ignored**（4.1s） |
| 集成端到端 | `cargo test --test verify_flow`（导入→增量→缩略图→搜索/标签/批量→去重→视频→AI fallback→XMP→备份） | **1 passed**（7.5s） |
| 真实模型 | `cargo test --lib -- --ignored`（PICNEST_MODELS_DIR/SAMPLES_DIR/HEIC_SAMPLE/OCR_TEST_DIR） | **6 passed / 0 failed**（14.2s；初跑发现 OCR 断言与样本原文不符，`551418a` 修正后复测全过） |
| 前端构建 | `npm run build`（tsc -b && vite build） | 通过（53 modules，JS 281.0kB / gzip 87.2kB） |
| 前端单测 | `npm test`（vitest） | **53 passed / 6 files**（filter/undo/grid/keyboard/format/contract） |
| invoke 契约 | 静态提取前端 invoke 命令 vs 后端 generate_handler 注册表 | **70 = 70 精确一致**，无前端多调/后端闲置；含新增 `get_task_progress`/`cancel_task`；参数 camelCase 由 contract.test.ts 守卫（>40 调用、>50 键、无 snake_case） |
| capabilities | 逐项核对插件调用 vs `src-tauri/capabilities/default.json` | 前端仅 dialog 插件（open/save），权限 `core:default + dialog:allow-open/save` 全覆盖；fs/opener/shell 仅后端注册、前端无调用 |
| pnpm lock | pnpm 11.29.1 `install --lockfile-only` + 副本 `--frozen-lockfile` 实装 | 通过（含 vitest 2.1.9），`231fb73`；CI 顺序 pnpm install → pnpm test → tauri build 正确 |
| GUI 冒烟 | dist 副本 + `__TAURI_INTERNALS__` mock 样本数据（28 项），headless Chrome 1440×900 | 主界面渲染正常（侧栏/月份分组/颜色点/收藏/时间轨），无 pageerror；截图 `picnest-screenshots-v3/01-main-sample-data.png`。本机无真实 libwebkit2gtk-4.1，Tauri 原生窗口无法启动，属环境限制（见外部项） |
| 30k 基准 | `cargo test --test bench_30k -- --ignored`（合成 30000 JPEG 真实导入） | 见下节 |

## 功能清单（测试方法 / 结果 / 修复 commit）

### 第一波：审计修复（2026-12-12）
| # | 功能/问题 | 测试方法 | 结果 / commit |
|---|---|---|---|
| 1 | 导入文件夹 ACL（无 capabilities） | 静态核对+权限名查插件定义 | `6c22235` 新增 capabilities/default.json |
| 2 | 模型下载断连（单次请求、无重试/续传） | 单元测试（镜像/续传决策）+ 真实下载 | `d67471b` hf-mirror 优先+官方兜底、Range 续传、5 次退避、保留断点 |
| 3 | invoke 参数 snake_case（13 方法必失败） | contract 静态扫描 | `65b0873` api.ts 参数改 camelCase |
| 4 | 弹窗键盘穿透/子菜单出屏/删标签不刷新/排序 NULL | 代码审计+单测 | `11eaadb` |
| 5 | 时长 0:60、UTC 时间差 8h、备份名 .zip 实为目录 | 审计+format 单测 | `832c8f0` |
| 6 | 导出/备份覆盖原库、WAL 不一致 | 回归测试 | `7b22e7e` 拒绝覆盖+VACUUM INTO |
| 7 | 搜索清空不清除已生效搜索 | 审计 | `a9e487b` 清除按钮+同步清除 |
| 8 | 重命名路径穿越、移动 DB 失败静默、未知智能文件夹退化全库、无 busy_timeout | 回归测试 | `6097f35` |
| 9 | 隐藏泄漏（人物/相簿/AI 标签/重复/统计）、彻底删除不核对文件、XMP 覆盖、下载 4xx 不换源 | 回归测试 | `dafa589` |
| 10 | OCR 脱敏绕过（全角/点号/换行）、空 ids 处理全库、Windows 打开经 cmd | 回归测试 | `9299a29` |
| 11 | 恢复文件 missing 不清、内容未变失效索引、旧库 FTS 未回填 | 回归测试 | `2f4f9be` |
| 12 | bin test 目标构建失败 | CI | `8ababa8` 关闭 bin test |

### 第二波：/loop 深化（2026-12-12~13）
| # | 功能 | 测试方法 | 结果 / commit |
|---|---|---|---|
| 13 | EXIF 方向摆正（1/3/6/8）、搜索中文子串回退、去重 pHash 9 带分桶+并查集、跨盘移动 SHA 校验回滚、watcher 启动对账、颜色筛选 AssetFilter.color | cargo 单测 | `a1409bc`（当时 cargo 42） |
| 14 | 前端：刷新保持窗口、时间轨拖动、加载竞态、查看器计数、撤销恢复原状态、BatchBar 窄窗、颜色标记网格标识 | vitest 53 + build | `eedad5c`（vitest 进 CI） |
| 15 | HEIC/HEIF 真解码（heifer 纯 Rust）：缩略图/pHash/AI 读图全链路、irot 防双重旋转、1 亿像素上限、失败明确降级 | 真实样本 ignored | `cde809d`；样本 1280×854，解码 177ms（首测）/706ms（最终回归含冷启动），缩略图 small 256×171 / large 1024×683，phash 正常 |
| 16 | 人脸 YuNet+SFace 重做：多输出解码、landmark 对齐、质心聚类、ignored 防复活、重检保护人工整理 | 真实模型 ignored | `ee9e29c`；Lena 框 (209.4,181.6,142.2,205.8) score **0.914**，同人余弦 **0.975**、异人 **0.185**，水果图 0 误检 |
| 17 | CN-CLIP zero-shot 分类（真推理替代启发式）、语义阈值 0.32+中心裁剪 | 真实模型 ignored | `ee9e29c`；6 样本 top1 全对（银行卡→文档 0.354、日落→风景 0.397、文档→文档 0.381、森林→风景 0.425、Lena→人像 0.414、水果→美食 0.388） |
| 18 | 模型下载防护：416 重启、大小校验、跨源冲突防护 | 单元测试（download_one_416_restart_and_resume 等）+ 真实下载 | `ee9e29c`；四种模型镜像顺序下载成功（hf-mirror 实际 308 跳官方），cnclip 中断 Range 续传逐字节一致 |
| 19 | OCR（PP-OCRv4）：识别+卡号脱敏入库 | 真实模型 ignored | 样本 4 行全对：「中国银行银行卡 / 6222 **** **** 7890 / 持卡人张三 / 有效期12/30」，完整卡号不入索引；断言修正 `551418a` |
| 20 | 语义搜索（CN-CLIP 文本-图像） | 真实模型 ignored | 4 查询 top1 全对：银行卡→bankcard 0.378、海边日落→sunset 0.417、一份文档→document 0.366、森林里的树→forest 0.426 |
| 21 | 长任务异步化：47 个 command spawn_blocking、进度（get_task_progress）、协作取消（cancel_task，不标未处理）、同类互斥、模型会话缓存、自动队列触发补齐（含下载后） | cargo 单测（tasks/index_queue 取消/互斥/暂停）+ 契约核对 | `6ad79e1`（当时 cargo 69、前端 53） |
| 22 | 30k 性能：缩略图不放大、FTS 触发器 WHEN、embedding 拆表、bigram 搜索、排序索引、全选专用路径 | 30k 基准 ignored + 单测（排序索引 EXPLAIN、FTS WHEN、embedding 迁移） | `62be576`（cargo 77）；优化倍数见下节 |

### 既有功能覆盖（verify_flow + 单测 + 审计，均通过）
- 库：导入/增量扫描/watcher/移除/离线 missing/缩略图两档/HEIC 入库。
- 网格：虚拟滚动/分页/全选含未加载项/Shift 连选/密度持久化/年月分组/时间轨/排序/组合筛选。
- 查看器：光标缩放/切换/胶片条/视频内嵌+系统播放器兜底/Esc/计数。
- 组织：标签/相簿/智能文件夹全规则/收藏/评分/颜色标记+筛选/说明/改拍摄日期（rescan 安全）/隐藏（确认+不泄漏）。
- 集合：全部/图片/视频/收藏/截屏/自拍/人像（EXIF 判定）/全景/动图/最近添加/已隐藏/最近删除（30 天恢复，标签评分保留）。
- 搜索：文件名/路径/标签/AI 标签/说明/OCR（脱敏）/语义/人物/组合，FTS+bigram+子串回退。
- AI：四种模型下载（镜像/续传/重试）/分类建议（只建议不自动打标）/人脸聚类+人工修正持久化/OCR/语义/后台索引队列（可暂停）/清除索引。
- 重复：精确（SHA256）/近似（pHash 分桶）/视频/保留清理/危险确认。
- 批量：移动冲突/跨盘校验/批量重命名/删除/XMP sidecar/导出备份（防覆盖）。
- 交互：右键菜单/键盘系统/撤销（恢复原状态）/确认弹窗/设置页/任务进度与取消。

## 30k 基准与优化数字

合成 30000 张真实小 JPEG（256×192，EXIF 日期 2018–2025 共 96 个年月、8 类中文文件名、
约 1% 精确重复、0.5% 近似重复），走真实 scanner 导入+增量，元数据批量补齐后测查询段
（`src-tauri/tests/bench_30k.rs`，ignored 手动运行）。

优化前后倍数（`62be576`，5k 复测口径）：**缩略图 21x、增量扫描 12.7x、全选 ids 27x、
稀有词搜索 8x**。

最终回归复跑原始数字（本机 1.5 CPU 共享、debug+opt1 构建，仅作量级参考）：

| 段 | 耗时 | 备注 |
|---|---|---|
| 首次导入 30000 | 189.9s（6.33ms/文件） | scanned/added=30000，errors=0；含缩略图两档+SHA256+pHash+EXIF |
| 增量扫描（无变化） | 0.90s | skipped=30000 |
| 分页 list（首/中/末页） | 20.6 / 22.2 / 20.2 ms（中位数） | 偏移不敏感（排序索引） |
| 搜索：常用词/稀有词/子串/OCR 短语/无命中 | 25.2 / 3.9 / 25.7 / 16.3 / 4.4 ms | |
| 筛选：AI 标签/标签/收藏+5星 | 34.6 / 17.0 / 20.1 ms | |
| 时间桶（全部/带搜索） | 23.4 / 13.7 ms | |
| 全选 ids（全部/收藏） | 688.9 / 100.5 ms | 专用路径 |
| 库统计 / AI 标签计数 | 142.6 / 51.1 ms | |
| 去重全量 | 339.1 ms | 精确组 296、近似组 148（296 资产） |
| 语义向量搜索 n=30000 | 20.3 ms | 512 维点积+排序（不含文本编码）；embedding 冷加载 104.6ms |
| 体积/内存 | 库目录 378MB（缩略图 195MB）、峰值 RSS 332MB | 合成小图口径 |


## 真实模型验证数字汇总

- 人脸：Lena score 0.914；同人 0.975 / 异人 0.185（聚类阈值两侧余量充足）；水果图 0 误检。
- 分类：6/6 top1 正确（分数 0.35–0.43）。
- 语义：4/4（另含首测 5 查询）top1 正确（0.37–0.43，次名均低 0.01–0.09）。
- OCR：银行卡 4 行全对，卡号脱敏为 `6222 **** **** 7890`。
- HEIC：1280×854 真解码，缩略图/pHash/尺寸全链路正常。
- 下载：四种模型（CN-CLIP 190.8MB、SFace 38.7MB、YuNet 0.23MB、PP-OCR det 4.7MB/rec 10.8MB）
  镜像顺序下载成功；中断续传逐字节一致。
- 模型不随安装包分发，设置页下载；无模型时启发式降级且不误标已处理。

## 已知限制（非外部项，产品内）

- 安装包未签名（SmartScreen 提示，见外部项）；占位图标未换正式图标。
- WebView2 视频编解码受系统 codec 限制，已有系统播放器兜底。
- HEIC 为纯 Rust 解码，大图（>1 亿像素）拒绝并明确降级；grid 型 iPhone HEIC 未实测（外部项）。

## 外部项（只能 Maxx 实机/实网验证，未冒充通过）

1. **Windows 实机手感**：安装、导入对话框、网格滚动（30k）、查看器缩放/胶片条、右键菜单、
   时间轨拖动、键盘/IME、回收站删除、视频硬件解码、托盘（如有）。
2. **其网络镜像速度**：hf-mirror/官方在其网络下的实际下载速度与稳定性（本机镜像 308 跳官方）。
3. **SmartScreen**：未签名 NSIS 安装包的拦截提示程度。
4. **真实 1TB 库**：真实照片尺寸/格式分布下的导入耗时、缩略图体积、内存占用（合成 30k 仅量级参考）。
5. **iPhone grid HEIC**：iPhone 实拍 HEIC（grid 分块）解码与方向（现样本为单图 HEIF 1280×854）。

## 后续优化轮（2026-12-13）

审计定稿后又完成一轮 18 笔 commit（批次 C 功能补齐 7 + 性能 4 + UX/图标 7），
含非破坏编辑/地点/回忆/重复合并/人物合并建议/导出与幻灯片/宠物集合、
启动与索引性能优化、搜索建议与组合筛选 chips/拖拽/悬停预览/深色模式与
窗口状态恢复/空状态引导/正式图标（上文「占位图标未换正式图标」已 supersede）。
全量回归、性能前后数字、截图与外部项见
[optimization-2026-12-13.md](optimization-2026-12-13.md) 与
[perf-2026-12-13.md](perf-2026-12-13.md)。
