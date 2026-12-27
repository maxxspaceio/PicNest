import { describe, expect, it } from "vitest";
import { formatDate, formatDuration, formatSize, formatUtcDate, parseUtcNaive } from "./format";

describe("formatDuration", () => {
  it("空/零/负数显示为空", () => {
    expect(formatDuration(0)).toBe("");
    expect(formatDuration(-3)).toBe("");
  });
  it("59.6 秒进位为 1:00，不出现 0:60（审计回归）", () => {
    expect(formatDuration(59.6)).toBe("1:00");
    expect(formatDuration(59.4)).toBe("0:59");
    expect(formatDuration(60)).toBe("1:00");
  });
  it("分钟补零与长时长", () => {
    expect(formatDuration(5)).toBe("0:05");
    expect(formatDuration(125)).toBe("2:05");
    expect(formatDuration(3661)).toBe("1:01:01");
  });
});

describe("formatSize", () => {
  it("各量级边界", () => {
    expect(formatSize(0)).toBe("0 B");
    expect(formatSize(1023)).toBe("1023 B");
    expect(formatSize(1024)).toBe("1.0 KB");
    expect(formatSize(1024 * 1024)).toBe("1.0 MB");
    expect(formatSize(1024 * 1024 * 1024)).toBe("1.00 GB");
    expect(formatSize(2.5 * 1024 * 1024 * 1024)).toBe("2.50 GB");
    expect(formatSize(1024 * 1024 * 1024 * 1024)).toBe("1.00 TB");
    expect(formatSize(1.5 * 1024 * 1024 * 1024 * 1024)).toBe("1.50 TB");
  });
});

describe("parseUtcNaive / formatUtcDate", () => {
  it("UTC 裸字符串按 UTC 解析", () => {
    expect(parseUtcNaive("2026-12-12T00:00:00").getTime()).toBe(Date.UTC(2026, 11, 12));
  });
  it("带 Z 或偏移时不重复补 Z", () => {
    expect(parseUtcNaive("2026-12-12T00:00:00Z").getTime()).toBe(Date.UTC(2026, 11, 12));
    expect(parseUtcNaive("2026-12-12T08:00:00+08:00").getTime()).toBe(Date.UTC(2026, 11, 12));
  });
  it("空值与非法值", () => {
    expect(formatUtcDate(null)).toBe("—");
    expect(formatUtcDate("not-a-date")).toBe("not-a-date");
    expect(formatDate(null)).toBe("—");
    expect(formatDate("not-a-date")).toBe("not-a-date");
  });
});
