# PicNest 优化轮报告（2026-12-13，loop 最终阶段）

基线 `7edeaa5`（审计最终版）→ 本轮 18 笔 commit（批次 C 7 + 性能 4 + UX/图标 7），
64 files changed, +8209/−375。最终全量回归在本机复跑（见下），随后 push 并以
GitHub Actions 最新 run 为准（CI 结果不在本文预填）。

## 本轮 commit（18 笔）

### 批次 C（功能补齐）
| commit | 内容 |
|---|---|
| `6d90dc9` | 非破坏编辑：旋转/翻转/裁剪/校正/色彩/滤镜，参数入库、缩略图与预览重渲染、批量应用、还原原图 |
| `18645e3` | 地点：EXIF GPS 入库与旧库回填、30km 聚类、离线城市表命名、散点图与地点网格 |
| `8d37442` | 回忆/旅行：时间间隔+地点跳变分段、封面精选、隐藏持久化 |
| `ac9a47c` | 重复合并：元数据汇聚、推荐保留最清晰、禁止删全部副本、可撤销恢复 |
| `c9e55f9` | 人物合并建议（质心余弦、一键合并/忽略持久化）与手动封面 |
| `4a98601` | 导出（格式/尺寸/质量/去位置/应用编辑/冲突改名或跳过/库目录与隐藏守卫/进度报告）与幻灯片（全屏/间隔/淡入/键盘/视频封面点播） |
| `9982549` | 宠物集合：CN-CLIP 语义判定猫/狗等、AI 判定可纠正、误判移出持久化不回加、手动加入、无模型为空说明、侧栏计数 |

### 性能（详见 [perf-2026-12-13.md](perf-2026-12-13.md)）
| commit | 内容 |
|---|---|
| `9b5f116` | 网格滚动方向缩略图预取+速度感知分页提前、查看器相邻 ±2 预加载 |
| `8408e44` | 启动快速路径/覆盖索引/导入并行/搜索去重收窄 |
| `f3af2a0` | CLIP 批推理/预处理并行/写库批事务/线程上限 |
| `dbf467a` | 性能阶段前后数字表与方法/限制 |

关键数字（同机同方法 median，引 perf 文档）：启动关键路径
init+首屏+统计+时间桶 244.0→**39.5ms**；首屏分页 18.7→8.0ms；
库统计 122.2→22.9ms；1875 张子集导入 15.4/12.3s→**9.6/9.7s**；
语义索引 357→**170ms/张**、分类（复用向量）35.8→5.4ms/张、
OCR 144→88ms/张、人脸 49.5→41.2ms/张。代价：模型段 RSS 峰值
488→614MB（批推理 arena+四模型常驻）；批向量与单张余弦约 0.97
（量化动态 scale，非实现错误，守卫测试阈值 0.95）。

### UX / 图标
| commit | 内容 |
|---|---|
| `195bbfb` | 搜索建议（人物/地点/标签/AI 标签/相簿/收藏/类型/评分/时间预设，键盘上下回车 Esc）与组合筛选 chips（多值 AND、地点 ids 交集、面板与侧栏颜色统一读写 chips、无结果引导清除） |
| `22eb23c` | 网格多选指针拖拽到侧栏相簿/标签归类（落点高亮/ghost/撤销 toast）；文件夹/图片视频拖入窗口（Tauri drag-drop 事件+后端 classify_import_paths 分类+确认弹窗走统一导入路径，单文件不注册库文件夹）；拖出到资源管理器无可靠 API 不做 |
| `0f31662` | 网格悬停约 0.5s 大图浮层（日期/地点/人物/说明/评分收藏），视频悬停静音循环预览（失败回封面）；离开/滚动/右键/按下即关，定位翻边钳制有单测 |
| `24ee89a` | 空库三步引导与各视图空状态；深色模式浅/深/跟随系统（持久化、首帧防白闪）；窗口大小/位置/最大化与侧栏宽度持久化恢复（屏外位置不恢复）；无障碍焦点可见/aria-current/aria-label/对比度 |
| `de85baa` | 正式图标：主色 #4F46E5 大圆角全幅，照片卡+巢单视觉中心，SVG 源 `assets/icon.svg`，逐档渲染 32/128/128@2x/512 png+多尺寸 ico+icns 并加入 bundle 引用，32px 可辨识拼图自检 |
| `5404e84` | 截图冒烟修复：搜索建议下拉被月份吸顶条遮挡（header relative z-20）、深色分段选中态改浅底、悬停预览改 pointerType 判断（触摸不触发） |
| `a452f8c` | README 同步 UI/UX 阶段功能清单与正式图标状态 |

## 最终全量回归（2026-12-13 本机复跑）

本机无 libwebkit2gtk-4.1 开发库，cargo 用 stub 库变量跑（真实 GTK 运行库
符号链接 + webkit/soup/javascriptcore stub .pc/.so，仅供链接；测试逻辑不
触碰 webview）。Windows 打包以 CI 为准。

| 项 | 方法 | 结果 |
|---|---|---|
| 后端全量 | `cargo test -j 2`（lib+集成+doc） | **lib 95 passed / 0 failed / 7 ignored**；verify_flow 集成 **1 passed**（6.54s）；bench_30k/perf_bench/perf_stage 3 ignored（基准，数字见 perf 文档）；doc 0 |
| 前端单测 | `npm test`（vitest） | **92 passed / 12 files**（undo/grid/chips/filter/theme/contract/keyboard/windowState/format/edit/drag/hover） |
| 前端构建 | `npm run build`（tsc -b && vite build） | 通过，70 modules，JS 347.14kB / gzip 108.68kB，CSS 38.70kB / gzip 7.10kB |
| invoke 契约 | 静态提取前端 invoke 命令 vs 后端 generate_handler 注册表 | **86 = 86 精确一致**，无前端多调/后端闲置；参数 camelCase 由 contract.test.ts 守卫（vitest 内） |
| capabilities | 前端插件/窗口调用 vs `src-tauri/capabilities/default.json` + gen/schemas/acl-manifests.json | 前端仅 dialog 插件（open/save）→ `dialog:allow-open/save`；窗口读（isMaximized/innerSize/outerPosition/scaleFactor）与 drag-drop 事件监听（onDragDropEvent）在 `core:default`（core:window:default+core:event:default）内；写操作 setSize/setPosition/maximize 有显式 `core:window:allow-set-size/set-position/maximize`；fs/opener/shell 仅后端注册、前端无调用，无需授权 |
| 图标 | tauri.conf.json bundle.icon 引用 vs src-tauri/icons/ 实文件 | 6/6 存在：32x32.png(32²)、128x128.png(128²)、128x128@2x.png(256²)、icon.png(512²)、icon.ico（6 档 16–256）、icon.icns（193KB）；SVG 源 `assets/icon.svg` 在仓 |
| 工作区 | `git status` | 干净（dist/target 不入仓） |

### 真实模型 ignored（能跑的跑，样本问题如实记录）

原样本目录 `/tmp/picnest-samples` 已不在本机；用现存模型
（`~/workspace/picnest-models-test` 的 CN-CLIP/OCR + ReelIsle 工具目录的
YuNet/SFace）与合成样本图组装复跑：

- `real_batch_encode_matches_single` **通过**：4 图批/单余弦
  0.965/0.975/0.986/0.982，4 标签 0.980–0.990，均 >0.95 守卫阈值。
- `real_ocr_bank_card` 失败于样本不一致（非回归，perf 文档已记录）：
  现样本识别为「中国建设银行 / 银行卡DEBITCARD / 6222 **** **** 7890」，
  断言按原样本要求「中国银行+持卡人+有效期」；OCR 本身与卡号脱敏正常。
- `real_semantic_ranking` 失败于样本不一致：合成小图下「银行卡」top1 为
  document.png（0.3954）对 bankcard.png（0.3937），差距 0.002；
  原样本集上审计日为 4/4 top1 正确（见审计报告）。
- 未跑（样本缺失）：`real_yunet_sface`、`real_cnclip_zero_shot_classify`
  （需 lena.jpg/group.jpg 等原样本）、HEIC 两项（需 PICNEST_HEIC_SAMPLE
  真实 .heic）。不冒充通过；审计日数字见 feature-audit-2026-12-12.md。

## 截图

`~/workspace/your_files/picnest-screenshots-v4/`（7 张，1440×900 headless
Chrome，dist + `__TAURI_INTERNALS__` mock，**全部样本数据、非真实图库**）：
01 浅色主界面、02 搜索建议、03 筛选 chip、04 悬停预览、05 深色主界面、
06 空库三步引导、07 图标多尺寸拼图。方法与限制见该目录 README.md。

## 外部项（只能 Maxx 实机/实网验证，未冒充通过）

1. **Windows 实机手感**：安装、导入对话框、网格滚动（30k）与预取命中、
   查看器缩放/胶片条/相邻预加载、右键菜单、时间轨拖动、键盘/IME、
   回收站删除、托盘（如有）。
2. **拖入窗口**：文件夹/图片视频拖入的真实 drag-drop 事件、确认弹窗与
   导入结果；网格拖拽归类在真实窗口的手感。
3. **窗口状态恢复**：大小/位置/最大化/侧栏宽度在真实多显示器/DPI 下的恢复。
4. **视频解码**：WebView2 硬件解码、悬停静音预览、系统播放器兜底。
5. **其网络镜像速度**：hf-mirror/官方在其网络下的模型下载速度与稳定性。
6. **SmartScreen**：未签名 NSIS 安装包的拦截提示程度。
7. **真实 1TB 库**：真实照片尺寸/格式分布下的导入耗时、缩略图体积、
   内存占用（合成 30k 仅量级参考）。
8. **宠物真实判定校准**：真实猫狗照片上 CN-CLIP 宠物集合的误判/漏判率，
   及误判移出后不回加的实机确认。
9. **iPhone grid HEIC**：iPhone 实拍 HEIC（grid 分块）解码与方向。
