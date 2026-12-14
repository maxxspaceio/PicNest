import { describe, expect, it } from "vitest";
import apiSource from "./api.ts?raw";
import appSource from "../App.tsx?raw";
import batchBarSource from "../components/BatchBar.tsx?raw";
import viewerSource from "../components/Viewer.tsx?raw";
import virtualGridSource from "../components/VirtualGrid.tsx?raw";

/**
 * invoke 参数 camelCase 契约（审计 #3 回归）：
 * Tauri 把 Rust snake_case 参数映射为 JS camelCase，
 * api.ts 里 invoke 第二参的键出现 snake_case 即必失败。
 */
describe("invoke 参数 camelCase 契约", () => {
  const wrappers = apiSource.slice(
    apiSource.indexOf("Invoke wrappers"),
    apiSource.indexOf("// ---------- Helpers"),
  );
  const calls = [...wrappers.matchAll(/invoke(?:<[^>]*>)?\(\s*"[^"]+"\s*,\s*\{([^{}]*)\}/g)];
  const keys = calls.flatMap((m) =>
    m[1]
      .split(",")
      .map((seg) => seg.trim().match(/^([A-Za-z_$][A-Za-z0-9_$]*)\s*(?::|$)/)?.[1])
      .filter((k): k is string => !!k),
  );

  it("扫描到足够多的 invoke 调用（防正则失效假绿）", () => {
    expect(calls.length).toBeGreaterThan(40);
    expect(keys.length).toBeGreaterThan(50);
  });

  it("全部 invoke 命令名可扫描（含嵌套泛型）且无重复", () => {
    const names: string[] = [];
    let idx = 0;
    while (true) {
      const at = wrappers.indexOf("invoke", idx);
      if (at < 0) break;
      const m = wrappers.slice(at).match(/"([a-z][a-z0-9_]*)"/);
      if (m) names.push(m[1]);
      idx = at + 6;
    }
    expect(names.length).toBeGreaterThanOrEqual(88);
    expect(new Set(names).size).toBe(names.length);
    for (const n of ["list_assets", "list_memories", "classify_import_paths", "duplicate_recommendation", "merge_duplicates", "update_smart_folder", "get_asset_paths"]) {
      expect(names).toContain(n);
    }
  });

  it("invoke 参数键无 snake_case", () => {
    expect(keys.filter((k) => k.includes("_"))).toEqual([]);
  });

  it("关键多词参数为 camelCase", () => {
    for (const key of [
      "tagIds",
      "tagId",
      "destDir",
      "takenAt",
      "albumId",
      "assetIds",
      "personId",
      "faceId",
      "faceIds",
      "sourceId",
      "targetId",
    ]) {
      expect(keys).toContain(key);
    }
  });

  it("AssetFilter 含 color 筛选字段", () => {
    expect(apiSource).toMatch(/color\?: string \| null/);
  });

  it("组件不绕过 api.ts 直接 invoke", () => {
    for (const src of [appSource, batchBarSource, viewerSource, virtualGridSource]) {
      expect(src).not.toMatch(/\binvoke\s*\(/);
    }
  });
});

describe("BatchBar 窄窗不溢出（静态断言）", () => {
  it("容器可换行且限宽，不再 nowrap", () => {
    expect(batchBarSource).toContain("flex-wrap");
    expect(batchBarSource).toContain("max-w-[calc(100%-2rem)]");
    expect(batchBarSource).not.toContain("whitespace-nowrap");
  });
});

describe("网格颜色点与时间轨手势（静态断言）", () => {
  it("网格渲染颜色标记点", () => {
    expect(virtualGridSource).toContain("colorMark(asset.color)");
  });
  it("时间轨使用 pointer capture 且处理 cancel", () => {
    expect(virtualGridSource).toContain("setPointerCapture");
    expect(virtualGridSource).toContain("onPointerCancel");
  });
});
