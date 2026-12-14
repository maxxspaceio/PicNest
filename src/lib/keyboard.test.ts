import { describe, expect, it } from "vitest";
import { gridKeyScope, isEditableTarget } from "./keyboard";

const base = {
  target: { tagName: "DIV" },
  viewerOpen: false,
  dialogOpen: false,
  menuOpen: false,
  viewType: "all",
  smartManageOpen: false,
};

describe("isEditableTarget", () => {
  it("输入类元素", () => {
    for (const tagName of ["INPUT", "TEXTAREA", "SELECT"]) {
      expect(isEditableTarget({ tagName })).toBe(true);
    }
    expect(isEditableTarget({ tagName: "DIV", isContentEditable: true })).toBe(true);
    expect(isEditableTarget({ tagName: "DIV" })).toBe(false);
    expect(isEditableTarget(null)).toBe(false);
    expect(isEditableTarget(undefined)).toBe(false);
  });
});

describe("gridKeyScope", () => {
  it("网格视图默认可用", () => {
    expect(gridKeyScope(base)).toBe("grid");
    expect(gridKeyScope({ ...base, viewType: "album" })).toBe("grid");
    expect(gridKeyScope({ ...base, viewType: "collection" })).toBe("grid");
  });
  it("弹窗/查看器/菜单/智能文件夹管理页打开时不穿透", () => {
    expect(gridKeyScope({ ...base, dialogOpen: true })).toBe("ignore");
    expect(gridKeyScope({ ...base, viewerOpen: true })).toBe("ignore");
    expect(gridKeyScope({ ...base, menuOpen: true })).toBe("ignore");
    expect(gridKeyScope({ ...base, smartManageOpen: true })).toBe("ignore");
    expect(gridKeyScope({ ...base, target: { tagName: "INPUT" } })).toBe("ignore");
  });
  it("非网格视图只允许全局键", () => {
    for (const viewType of ["duplicates", "settings", "persons", "recently_deleted"]) {
      expect(gridKeyScope({ ...base, viewType })).toBe("global");
    }
  });
  it("非网格视图叠加弹窗仍是 ignore", () => {
    expect(gridKeyScope({ ...base, viewType: "settings", dialogOpen: true })).toBe("ignore");
  });
});

import { toggleInfoOpen, viewerEscapeAction } from "./keyboard";

describe("viewerEscapeAction", () => {
  it("信息面板开着时 Esc 先关面板，不退出预览", () => {
    expect(viewerEscapeAction({ infoOpen: true, modalOpen: false })).toBe("close-info");
  });
  it("面板关闭时 Esc 退出查看器", () => {
    expect(viewerEscapeAction({ infoOpen: false, modalOpen: false })).toBe("close-viewer");
  });
  it("模态弹窗打开时 Esc 交给弹窗", () => {
    expect(viewerEscapeAction({ infoOpen: true, modalOpen: true })).toBe("ignore");
    expect(viewerEscapeAction({ infoOpen: false, modalOpen: true })).toBe("ignore");
  });
  it("信息开关切换", () => {
    expect(toggleInfoOpen(false)).toBe(true);
    expect(toggleInfoOpen(true)).toBe(false);
  });
});
