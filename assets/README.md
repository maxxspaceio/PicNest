# PicNest 图标

- 源文件：`assets/icon.svg`（主色 `#4F46E5`，大圆角全幅，单视觉中心：
  照片卡 resting in 巢——山景+太阳的照片卡被三层弧线托住）。
- 产物：`src-tauri/icons/` 下 `32x32.png` / `128x128.png` /
  `128x128@2x.png`（256）/ `icon.png`（512）/ `icon.ico`
  （16/32/48/64/128/256 多尺寸）/ `icon.icns`
  （16~1024），`tauri.conf.json` 的 `bundle.icon` 已全部引用。
- 重新生成：用任意 SVG 渲染器（本次用 headless Chrome 按尺寸逐档
  渲染，透明底）导出 16/32/48/64/128/256/512/1024 PNG，再用
  Pillow 打包 ICO/ICNS：
  `Image.open(icon-256).save('icon.ico', sizes=[(16,16),(32,32),(48,48),(64,64),(128,128),(256,256)])`，
  ICNS 同理以 1024 图为源。逐档渲染而不是缩放大图，保证 32px
  描边不糊；32px 下照片卡+太阳+巢弧仍可辨识（拼图自检见截图目录）。
- 改图标只改 SVG 后重新生成，不要手改产物 PNG。
